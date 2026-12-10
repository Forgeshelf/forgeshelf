//! Keeps downloads off internal addresses.
//!
//! Release assets and links point wherever their publisher wants, and their
//! hosts redirect wherever they want: without a check, a release could make
//! the server fetch `http://169.254.169.254/` or a service of its own
//! network. Hosts resolving to loopback, private, link-local or otherwise
//! internal addresses are refused, at every redirect too. The forge's own
//! host is exempt, for forges on the local network.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{ClientBuilder, Url};

use crate::types::ForgeError;

/// Redirects followed per request, as reqwest's default policy.
const MAX_REDIRECTS: usize = 10;

/// The hosts exempt from the check: those of the forge itself.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    exempt: Arc<[String]>,
}

impl Guard {
    /// No exemption: downloads from hosts no forge serves.
    pub fn strict() -> Self {
        Self::default()
    }

    /// Exempts the host of `base_url`, the forge's address.
    pub fn for_forge(base_url: &str) -> Self {
        Self {
            exempt: Url::parse(base_url)
                .ok()
                .and_then(|u| u.host_str().map(normalize))
                .into_iter()
                .collect(),
        }
    }

    /// Exempts `host` as well.
    #[must_use]
    pub fn exempting(self, host: &str) -> Self {
        let mut exempt = self.exempt.to_vec();
        exempt.push(normalize(host));
        Self {
            exempt: exempt.into(),
        }
    }

    fn is_exempt(&self, host: &str) -> bool {
        let host = normalize(host);
        self.exempt.contains(&host)
    }

    /// Whether `url` names an internal address itself: such hosts skip the
    /// resolver, so they are checked here.
    fn blocked(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        match normalize(host).parse::<IpAddr>() {
            Ok(ip) => is_internal(ip) && !self.is_exempt(host),
            Err(_) => false,
        }
    }

    /// Refuses `url` when it names an internal address.
    pub fn check(&self, url: &str) -> Result<(), ForgeError> {
        match Url::parse(url) {
            Ok(u) if self.blocked(&u) => Err(ForgeError::Network(
                "refusing to download from an internal address".into(),
            )),
            _ => Ok(()),
        }
    }

    /// A client builder resolving and redirecting through this guard.
    pub fn client(&self) -> ClientBuilder {
        let guard = self.clone();
        reqwest::Client::builder()
            .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
            .dns_resolver(Arc::new(Resolver {
                guard: self.clone(),
            }))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if guard.blocked(attempt.url()) {
                    attempt.error("redirect to an internal address")
                } else {
                    attempt.follow()
                }
            }))
    }
}

fn normalize(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

struct Resolver {
    guard: Guard,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let exempt = self.guard.is_exempt(&host);
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| exempt || !is_internal(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves to internal addresses only").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Loopback, private, link-local, shared, unspecified, multicast and other
/// addresses no public download lives on.
pub fn is_internal(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => internal_v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => internal_v4(v4),
            None => internal_v6(ip),
        },
    }
}

fn internal_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        // 0.0.0.0/8, 100.64.0.0/10 (carrier-grade NAT), 192.0.0.0/24,
        // 198.18.0.0/15 (benchmarks), 240.0.0.0/4 (reserved).
        || a == 0
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && ip.octets()[2] == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn internal_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // fc00::/7 unique local, fe80::/10 link-local, 2001:db8::/32
        // documentation, 64:ff9b::/96 NAT64 (an IPv4 address behind it).
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || (first == 0x2001 && ip.segments()[1] == 0x0db8)
        || (first == 0x0064 && ip.segments()[1] == 0xff9b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_addresses_are_told_from_public_ones() {
        for internal in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(is_internal(internal.parse().unwrap()), "{internal}");
        }
        for public in [
            "140.82.112.3",
            "1.1.1.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(!is_internal(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn literal_internal_hosts_are_refused_but_the_forge_s() {
        let strict = Guard::strict();
        assert!(strict.check("http://169.254.169.254/latest").is_err());
        assert!(strict.check("http://[::1]:8080/x").is_err());
        assert!(strict.check("https://example.org/x.deb").is_ok());
        let forge = Guard::for_forge("http://127.0.0.1:3000");
        assert!(forge.check("http://127.0.0.1:3000/attachments/x").is_ok());
        assert!(forge.check("http://127.0.0.2/x").is_err());
    }

    #[tokio::test]
    async fn redirects_to_internal_addresses_are_not_followed() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        // The mock listens on 127.0.0.1: exempt as the forge, and the
        // redirect leaves for another internal address.
        let server = MockServer::start().await;
        Mock::given(path("/asset"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("Location", "http://10.0.0.1/secret"),
            )
            .mount(&server)
            .await;
        let client = Guard::for_forge(&server.uri()).client().build().unwrap();
        let err = client
            .get(format!("{}/asset", server.uri()))
            .send()
            .await
            .unwrap_err();
        assert!(err.is_redirect(), "{err}");
        // A name resolving to an internal address is refused as well.
        let strict = Guard::strict().client().build().unwrap();
        let err = strict.get("http://localhost:1/").send().await.unwrap_err();
        assert!(
            format!("{err:?}").contains("internal addresses only"),
            "{err:?}"
        );
    }
}
