//! Keeps downloads off internal addresses.
//!
//! Release assets and links point wherever their publisher wants, and their
//! hosts redirect wherever they want: without a check, a release could make
//! the server fetch `http://169.254.169.254/` or a service of its own
//! network. Hosts resolving to loopback, private, link-local or otherwise
//! internal addresses are refused, at every redirect too. The forge's own
//! address (scheme, host and port) is exempt, for forges on the local
//! network. Name resolution cannot tell ports apart, so clients guarded for
//! the forge refuse its host name off its address outright; requests
//! elsewhere go through `without_forge`, whose resolver judges that host on
//! the addresses it resolves to.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{ClientBuilder, Url};

use crate::origin::Origin;
use crate::types::ForgeError;

/// Redirects followed per request, as reqwest's default policy.
const MAX_REDIRECTS: usize = 10;

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// Up-front lookups run on blocking threads, which a timeout does not
/// free: a name that never answers must not tie them all up. A slot
/// covers a destination's lookup and, with a proxy given by name, the
/// proxy's, run together.
static LOOKUPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
/// Those of `check_resolved_waiting`, apart: saves cannot starve deliveries.
static WAITING_LOOKUPS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(WAITING_LOOKUP_SLOTS);
/// The lookup slots `check_resolved_waiting` shares.
pub const WAITING_LOOKUP_SLOTS: usize = 2;

/// The addresses of `host`.
async fn lookup(host: &str) -> std::io::Result<Vec<SocketAddr>> {
    #[cfg(feature = "test-hooks")]
    if let Some(fake) = test_hooks::find(host) {
        return Ok(fake
            .run()
            .await
            .into_iter()
            .map(|ip| SocketAddr::new(ip, 0))
            .collect());
    }
    tokio::net::lookup_host((host, 0))
        .await
        .map(Iterator::collect)
}

/// Lookups answered by the tests themselves, after a delay of their choice.
#[cfg(feature = "test-hooks")]
pub mod test_hooks {
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// The answer of a faked lookup, and how many of those sharing it ran
    /// at once at most.
    #[derive(Default)]
    pub struct FakeLookup {
        pub delay: Duration,
        pub addrs: Vec<IpAddr>,
        running: AtomicUsize,
        most: AtomicUsize,
    }

    impl FakeLookup {
        pub fn new(delay: Duration, addrs: Vec<IpAddr>) -> Arc<Self> {
            Arc::new(Self {
                delay,
                addrs,
                ..Self::default()
            })
        }

        pub fn most_at_once(&self) -> usize {
            self.most.load(Ordering::SeqCst)
        }

        pub(crate) async fn run(&self) -> Vec<IpAddr> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.running.fetch_sub(1, Ordering::SeqCst);
            self.addrs.clone()
        }
    }

    static FAKES: Mutex<Option<HashMap<String, Arc<FakeLookup>>>> = Mutex::new(None);

    /// Lookups of `host` answer as `fake` says from now on.
    pub fn fake_lookup(host: &str, fake: Arc<FakeLookup>) {
        FAKES
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(host.to_owned(), fake);
    }

    pub(crate) fn find(host: &str) -> Option<Arc<FakeLookup>> {
        FAKES.lock().unwrap().as_ref()?.get(host).cloned()
    }
}

/// What a check that may not conclude found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    Clear,
    /// It could not tell, for this reason.
    Inconclusive(String),
}

/// What is exempt from the check: the forge's origin, and whole hosts.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    origins: Arc<[Origin]>,
    hosts: Arc<[String]>,
    /// Resolved although internal, but refused as destinations: a proxy's.
    resolvable: Arc<[String]>,
    proxy: Option<Proxy>,
    /// The proxy resolves destinations itself (`http://`, `https://`,
    /// `socks5h://`): it may reach any address they resolve to.
    remote_resolution: bool,
}

/// The proxy every connection goes through; its URL may hold credentials.
#[derive(Clone)]
struct Proxy(reqwest::Proxy);

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Proxy(..)")
    }
}

/// `proxy` as a URL. Without `://`, what precedes a colon may be a user
/// name: such values are refused without being parsed further.
fn proxy_url(proxy: &str, expected: &str) -> Result<Url, String> {
    Url::parse(proxy)
        .ok()
        .filter(|_| proxy.contains("://"))
        .ok_or_else(|| format!("expected {expected}"))
}

/// Whether `host` only reads as an IPv4 address in another form than
/// four decimal numbers (`16843009`, `0x01010101`), which name resolution
/// may accept although it is not an IP literal here.
fn numeric_ipv4(host: &str) -> bool {
    host.parse::<IpAddr>().is_err()
        && Url::parse(&format!("http://{host}/"))
            .ok()
            .and_then(|u| u.host_str().map(|h| h.parse::<Ipv4Addr>().is_ok()))
            .unwrap_or(false)
}

/// `scheme://` when `proxy` starts with it, safe to repeat.
fn named_scheme(proxy: &str, url: &Url) -> Option<String> {
    let scheme = format!("{}://", url.scheme());
    proxy
        .get(..scheme.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(&scheme))
        .then_some(scheme)
}

impl Guard {
    /// No exemption: downloads from hosts no forge serves.
    pub fn strict() -> Self {
        Self::default()
    }

    /// Exempts `base_url`'s origin, the forge's address.
    pub fn for_forge(base_url: &str) -> Self {
        Self {
            origins: Origin::parse(base_url).into_iter().collect(),
            ..Self::default()
        }
    }

    /// The same exemptions but the forge's own: for requests away from it.
    pub(crate) fn without_forge(&self) -> Self {
        Self {
            origins: Arc::default(),
            ..self.clone()
        }
    }

    /// Exempts `host` as well, on any port.
    #[must_use]
    pub fn exempting(self, host: &str) -> Self {
        let mut hosts = self.hosts.to_vec();
        hosts.push(normalize(host));
        Self {
            hosts: hosts.into(),
            ..self
        }
    }

    /// Lets the client resolve `host`, a proxy's, without allowing it as a
    /// destination.
    #[must_use]
    pub fn resolving(self, host: &str) -> Self {
        let mut resolvable = self.resolvable.to_vec();
        resolvable.push(normalize(host));
        Self {
            resolvable: resolvable.into(),
            ..self
        }
    }

    /// Sends every connection through `proxy`, a `socks5://` URL, whose
    /// host may be internal. Errors never repeat the URL, which may hold
    /// credentials.
    pub fn through(self, proxy: &str) -> Result<Self, String> {
        const ONLY: &str =
            "only socks5:// proxies are supported, which leave name resolution to Forgeshelf";
        let url = proxy_url(proxy, "socks5://host:port")?;
        if url.scheme() != "socks5" {
            return Err(match named_scheme(proxy, &url) {
                Some(scheme) => format!("{ONLY}, not {scheme}"),
                None => ONLY.to_owned(),
            });
        }
        self.proxied_by(proxy)
    }

    /// Sends every connection through `proxy`: `http://`, `https://`,
    /// `socks5://` or `socks5h://`, whose host may be internal. Only
    /// `socks5://` leaves destinations to the guard's resolver; through
    /// the others, use `check_resolved` first. Errors never repeat the URL.
    pub fn proxied_by(self, proxy: &str) -> Result<Self, String> {
        let url = proxy_url(proxy, "scheme://host:port")?;
        if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") {
            let supported = "http://, https://, socks5:// and socks5h:// proxies are supported";
            return Err(match named_scheme(proxy, &url) {
                Some(scheme) => format!("{supported}, not {scheme}"),
                None => supported.to_owned(),
            });
        }
        let host = url
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "no proxy host".to_owned())?
            .to_owned();
        if numeric_ipv4(&host) {
            return Err("write the proxy's IPv4 address in dotted form (1.2.3.4)".to_owned());
        }
        let remote_resolution = url.scheme() != "socks5";
        let proxy = reqwest::Proxy::all(url).map_err(|_| "not a proxy address".to_owned())?;
        Ok(Self {
            proxy: Some(Proxy(proxy)),
            remote_resolution,
            ..self
        }
        .resolving(&host))
    }

    /// Whether the resolver may return internal addresses for `host`.
    fn resolves_internal(&self, host: &str) -> bool {
        let host = normalize(host);
        self.hosts.contains(&host) || self.origins.iter().any(|o| normalize(o.host()) == host)
    }

    /// The proxy's hosts given as addresses.
    fn proxy_ips(&self) -> Vec<IpAddr> {
        self.resolvable
            .iter()
            .filter_map(|h| h.parse().ok())
            .collect()
    }

    /// The proxy's hosts given as names.
    fn proxy_names(&self) -> Vec<String> {
        self.resolvable
            .iter()
            .filter(|h| h.parse::<IpAddr>().is_err())
            .cloned()
            .collect()
    }

    fn is_exempt(&self, url: &Url) -> bool {
        url.host_str()
            .is_some_and(|h| self.hosts.contains(&normalize(h)))
            || Origin::of(url).is_some_and(|o| self.origins.contains(&o))
    }

    /// Why `url` is refused: it names the proxy, by name (which the
    /// resolver lets through) or by address, even when exempt; or an
    /// internal address itself (such hosts skip the resolver), or a host
    /// exempt at resolution on an origin that is not.
    fn refusal(&self, url: &Url) -> Option<&'static str> {
        let host = normalize(url.host_str()?);
        let ip = host.parse::<IpAddr>().ok();
        let proxy = match ip {
            Some(ip) => self.proxy_ips().into_iter().any(|p| same_host(p, ip)),
            None => self.resolvable.contains(&host),
        };
        if proxy {
            return Some("the proxy's host");
        }
        if self.is_exempt(url) {
            return None;
        }
        match ip {
            Some(ip) => is_internal(ip).then_some("an internal address"),
            None => self
                .resolves_internal(&host)
                .then_some("the forge's host off its own address"),
        }
    }

    /// Refuses `url` when it names an internal address.
    pub fn check(&self, url: &str) -> Result<(), ForgeError> {
        match Url::parse(url).ok().and_then(|u| self.refusal(&u)) {
            Some(reason) => Err(ForgeError::Network(format!(
                "refusing to download from {reason}"
            ))),
            None => Ok(()),
        }
    }

    /// Refuses `url` when its host is, or only resolves to, internal
    /// addresses, or when one of the addresses it would be reached at is
    /// the proxy's, whatever its other addresses. A name that does not
    /// resolve passes: the client's resolver checks it again when it is
    /// used. Busy (`RateLimited`) when
    /// too many lookups are under way.
    pub async fn check_resolved(&self, url: &str) -> Result<(), ForgeError> {
        self.resolved(url, false).await
    }

    /// As `check_resolved`, waiting up to 5 s for a lookup slot of its own.
    pub async fn check_resolved_waiting(&self, url: &str) -> Result<(), ForgeError> {
        self.resolved(url, true).await
    }

    /// As `check_resolved_waiting`, with a turn the caller takes so that
    /// no more of its checks run than there are slots: the lookup gives it
    /// back with its slot, when it really ends, even after the 5 s the
    /// check waits for it.
    pub async fn check_resolved_in_turn(
        &self,
        url: &str,
        turn: tokio::sync::SemaphorePermit<'static>,
    ) -> Result<(), ForgeError> {
        self.inspect_with(url, true, Some(turn)).await.map(|_| ())
    }

    /// As `check_resolved_waiting`, telling a check that passed from one
    /// that could not conclude: no lookup slot, a lookup failing or timing
    /// out, the proxy's name not resolving.
    pub async fn check_resolved_conclusively(&self, url: &str) -> Result<Checked, ForgeError> {
        match self.inspect(url, true).await {
            Err(ForgeError::RateLimited { .. }) => {
                Ok(Checked::Inconclusive("no lookup slot was free".to_owned()))
            }
            other => other,
        }
    }

    async fn resolved(&self, url: &str, wait: bool) -> Result<(), ForgeError> {
        self.inspect(url, wait).await.map(|_| ())
    }

    async fn inspect(&self, url: &str, wait: bool) -> Result<Checked, ForgeError> {
        self.inspect_with(url, wait, None).await
    }

    async fn inspect_with(
        &self,
        url: &str,
        wait: bool,
        turn: Option<tokio::sync::SemaphorePermit<'static>>,
    ) -> Result<Checked, ForgeError> {
        self.check(url)?;
        let Some((parsed, host)) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(normalize).map(|h| (u, h)))
        else {
            return Ok(Checked::Clear);
        };
        let exempt = self.is_exempt(&parsed);
        let literal = host.parse::<IpAddr>().ok();
        let (ips, names) = (self.proxy_ips(), self.proxy_names());
        // `check` compared literals with the proxy's own addresses; an
        // exempt name still has to be compared with them.
        if (exempt && ips.is_empty() && names.is_empty()) || (literal.is_some() && names.is_empty())
        {
            return Ok(Checked::Clear);
        }
        let permit = if wait {
            match tokio::time::timeout(RESOLVE_TIMEOUT, WAITING_LOOKUPS.acquire()).await {
                Ok(Ok(permit)) => permit,
                _ => return Err(busy()),
            }
        } else {
            LOOKUPS.try_acquire().map_err(|_| busy())?
        };
        let lookup = tokio::spawn(async move {
            let (addrs, proxies) = tokio::join!(
                async {
                    match literal {
                        Some(ip) => Ok(vec![ip]),
                        None => lookup(&host)
                            .await
                            .map(|a| a.iter().map(SocketAddr::ip).collect()),
                    }
                },
                proxy_addresses(ips, &names)
            );
            drop(permit);
            drop(turn);
            (host, addrs, proxies)
        });
        let Ok(Ok((host, addrs, (proxies, missing)))) =
            tokio::time::timeout(RESOLVE_TIMEOUT, lookup).await
        else {
            return Ok(Checked::Inconclusive("the lookup timed out".to_owned()));
        };
        let found = addrs.as_deref().unwrap_or_default();
        if let Some(reason) = refusal_of(&host, found, &proxies, exempt, self.remote_resolution) {
            return Err(ForgeError::Network(reason));
        }
        Ok(match (addrs.is_ok(), missing) {
            (false, _) => Checked::Inconclusive(format!("{host} does not resolve")),
            (true, Some(missing)) => Checked::Inconclusive(missing),
            (true, None) => Checked::Clear,
        })
    }

    /// A client builder resolving and redirecting through this guard. It
    /// ignores the proxy environment, as a proxy would resolve destinations
    /// itself: only the one given to `through` or `proxied_by` is used.
    pub fn client(&self) -> ClientBuilder {
        self.client_following(|_, _| true)
    }

    /// Like `client`, following a redirect only when `allowed(first URL
    /// of the request, next URL)` holds as well: otherwise the redirect
    /// itself is the response.
    pub(crate) fn client_following(
        &self,
        allowed: impl Fn(&Url, &Url) -> bool + Send + Sync + 'static,
    ) -> ClientBuilder {
        let guard = self.clone();
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
            .no_proxy();
        if let Some(Proxy(proxy)) = &self.proxy {
            builder = builder.proxy(proxy.clone());
        }
        builder
            .dns_resolver(Arc::new(Resolver {
                guard: self.clone(),
            }))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if let Some(reason) = guard.refusal(attempt.url()) {
                    attempt.error(format!("redirect to {reason}"))
                } else if !attempt
                    .previous()
                    .first()
                    .is_none_or(|first| allowed(first, attempt.url()))
                {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
    }
}

/// Too many lookups under way: retry shortly.
fn busy() -> ForgeError {
    ForgeError::RateLimited {
        reset_at: chrono::Utc::now() + RESOLVE_TIMEOUT,
    }
}

fn normalize(host: &str) -> String {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(ip) => ip.to_canonical().to_string(),
        Err(_) => host,
    }
}

struct Resolver {
    guard: Guard,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        // Through a SOCKS proxy, IPv6 literals arrive bracketed.
        let host = name
            .as_str()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        // A proxy given by address is connected to without resolution:
        // only a destination asks for that address here.
        let own =
            host.parse::<IpAddr>().is_err() && self.guard.resolvable.contains(&normalize(&host));
        let exempt = own || self.guard.resolves_internal(&host);
        let proxied = self.guard.proxy.is_some();
        let (ips, names) = (self.guard.proxy_ips(), self.guard.proxy_names());
        Box::pin(async move {
            let compare = !own && !(ips.is_empty() && names.is_empty());
            let (found, proxies) = tokio::join!(lookup(&host), async {
                if compare {
                    // Connecting to the proxy needs its name resolved anyway.
                    match proxy_addresses(ips, &names).await {
                        (_, Some(missing)) => Err(missing),
                        (proxies, None) => Ok(Some(proxies)),
                    }
                } else {
                    Ok(None)
                }
            });
            let found = found?;
            let proxies = proxies?.unwrap_or_default();
            let mut addrs = accepted(&host, &found, &proxies, exempt)?;
            if proxied {
                prefer_ipv4(&mut addrs);
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Whether `ip` is kept for a host: always when `exempt`, when public
/// otherwise.
fn keeps(ip: IpAddr, exempt: bool) -> bool {
    exempt || !is_internal(ip)
}

/// Why `host`, resolving to `found`, is refused: it keeps none of them,
/// or one of those it keeps is the proxy's; one of all of them, when the
/// proxy resolves `host` itself (`all`) and may pick any.
fn refusal_of(
    host: &str,
    found: &[IpAddr],
    proxies: &[IpAddr],
    exempt: bool,
    all: bool,
) -> Option<String> {
    let kept: Vec<IpAddr> = found
        .iter()
        .copied()
        .filter(|ip| keeps(*ip, exempt))
        .collect();
    let compared = if all { found } else { &kept };
    if compared
        .iter()
        .any(|ip| proxies.iter().any(|p| same_host(*p, *ip)))
    {
        return Some(format!("{host} resolves to the proxy's address"));
    }
    (!found.is_empty() && kept.is_empty())
        .then(|| format!("{host} resolves to internal addresses only"))
}

/// The addresses the resolver hands out for `host`, as `refusal_of`
/// judges them.
fn accepted(
    host: &str,
    found: &[SocketAddr],
    proxies: &[IpAddr],
    exempt: bool,
) -> Result<Vec<SocketAddr>, String> {
    if found.is_empty() {
        return Err(format!("{host} does not resolve"));
    }
    let ips: Vec<IpAddr> = found.iter().map(SocketAddr::ip).collect();
    if let Some(reason) = refusal_of(host, &ips, proxies, exempt, false) {
        return Err(reason);
    }
    Ok(found
        .iter()
        .copied()
        .filter(|a| keeps(a.ip(), exempt))
        .collect())
}

/// The proxy's addresses: those it is given by, and those its names
/// resolve to now; and why it is incomplete, when a name resolves to
/// nothing.
async fn proxy_addresses(mut ips: Vec<IpAddr>, names: &[String]) -> (Vec<IpAddr>, Option<String>) {
    let mut missing = None;
    for name in names {
        let found: Vec<IpAddr> = match tokio::net::lookup_host((name.as_str(), 0)).await {
            Ok(found) => found.map(|a| a.ip()).collect(),
            Err(_) => Vec::new(),
        };
        if found.is_empty() {
            missing.get_or_insert_with(|| format!("the proxy's host {name} does not resolve"));
        }
        ips.extend(found);
    }
    (ips, missing)
}

/// Whether `a` and `b` reach the same host, IPv4 addresses embedded in
/// IPv6 ones (IPv4-mapped, NAT64, 6to4) included.
fn same_host(a: IpAddr, b: IpAddr) -> bool {
    let (a, b) = (a.to_canonical(), b.to_canonical());
    a == b || embedded_v4(a).is_some_and(|v4| embedded_v4(b) == Some(v4))
}

fn embedded_v4(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) => {
            let (s, o) = (v6.segments(), v6.octets());
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                Some(Ipv4Addr::new(o[12], o[13], o[14], o[15]))
            } else if s[0] == 0x2002 {
                Some(Ipv4Addr::new(o[2], o[3], o[4], o[5]))
            } else {
                None
            }
        }
    }
}

/// A SOCKS proxy is handed the first address only, with no fallback: IPv4
/// first, as the network may reach out over IPv4 alone.
fn prefer_ipv4(addrs: &mut [SocketAddr]) {
    addrs.sort_by_key(SocketAddr::is_ipv6);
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
        // documentation, 64:ff9b::/32 NAT64: the IPv4 address behind
        // 64:ff9b::/96 decides, the rest (64:ff9b:1::/48 local use) is
        // internal.
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || (first == 0x2001 && ip.segments()[1] == 0x0db8)
        || (first == 0x0064 && ip.segments()[1] == 0xff9b && nat64_internal(ip))
        // ::/96 IPv4-compatible, fec0::/10 site-local, 2002::/16 6to4 (an
        // IPv4 address in the next 32 bits).
        || ip.segments()[..6] == [0; 6]
        || (first & 0xffc0) == 0xfec0
        || (first == 0x2002 && {
            let o = ip.octets();
            internal_v4(Ipv4Addr::new(o[2], o[3], o[4], o[5]))
        })
        // ::ffff:0:0:0/96 SIIT, 2001::/32 Teredo, 100::/64 discard-only.
        || ip.segments()[..6] == [0, 0, 0, 0, 0xffff, 0]
        || (first == 0x2001 && ip.segments()[1] == 0)
        || ip.segments()[..4] == [0x0100, 0, 0, 0]
        // 2001:2::/48 benchmarking, 2001:10::/28 ORCHID, 3fff::/20
        // documentation, 5f00::/16 SRv6 segment identifiers.
        || ip.segments()[..3] == [0x2001, 0x0002, 0]
        || (first == 0x2001 && ip.segments()[1] & 0xfff0 == 0x0010)
        || (first == 0x3fff && ip.segments()[1] & 0xf000 == 0)
        || first == 0x5f00
}

fn nat64_internal(ip: Ipv6Addr) -> bool {
    if ip.segments()[2..6] != [0; 4] {
        return true;
    }
    let o = ip.octets();
    internal_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]))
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
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "::10.0.0.1",
            "::1.1.1.1",
            "fec0::1",
            "2002:a00:1::1",
            "2002:c0a8:101::",
            "::ffff:0:101:101",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "100::1",
            "64:ff9b:0:1::101:101",
            "2001:2::1",
            "2001:1f::1",
            "3fff:fff::1",
            "5f00::1",
        ] {
            assert!(is_internal(internal.parse().unwrap()), "{internal}");
        }
        for public in [
            "140.82.112.3",
            "1.1.1.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "2002:101:101::1",
            "64:ff9b::101:101",
            "2001:4860::8888",
        ] {
            assert!(!is_internal(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn the_proxy_s_address_is_refused_however_it_is_written() {
        let proxied = Guard::strict().resolving("1.1.1.1");
        for url in [
            "http://1.1.1.1:22/",
            "http://[::ffff:1.1.1.1]:22/",
            "http://[::ffff:101:101]/",
            "http://[64:ff9b::101:101]/",
            "http://[2002:101:101::1]/",
        ] {
            let err = proxied.check(url).unwrap_err();
            assert!(err.to_string().contains("the proxy's host"), "{url}: {err}");
        }
        assert!(proxied.check("http://[2606:4700::1111]/").is_ok());
        assert!(same_host(
            "::ffff:1.1.1.1".parse().unwrap(),
            "1.1.1.1".parse().unwrap()
        ));
        assert!(!same_host(
            "1.1.1.1".parse().unwrap(),
            "1.0.0.1".parse().unwrap()
        ));
    }

    async fn resolve(guard: &Guard, host: &str) -> Result<Vec<SocketAddr>, String> {
        let resolver = Resolver {
            guard: guard.clone(),
        };
        match resolver.resolve(host.parse().unwrap()).await {
            Ok(addrs) => Ok(addrs.collect()),
            Err(e) => Err(e.to_string()),
        }
    }

    #[tokio::test]
    async fn destinations_never_resolve_to_the_proxy_s_addresses() {
        // A name resolving to the proxy's address, allowed though it is.
        let by_address = Guard::strict()
            .exempting("localhost")
            .resolving("127.0.0.1")
            .resolving("::1");
        let err = resolve(&by_address, "localhost").await.unwrap_err();
        assert!(err.contains("the proxy's address"), "{err}");
        // The address of a proxy given by name, as a literal.
        let by_name = Guard::strict()
            .exempting("127.0.0.1")
            .exempting("::1")
            .resolving("localhost");
        for literal in ["127.0.0.1", "[::1]", "::ffff:127.0.0.1"] {
            let err = resolve(&by_name, literal).await.unwrap_err();
            assert!(err.contains("the proxy's address"), "{literal}: {err}");
        }
        assert!(
            resolve(&by_name, "localhost").await.is_ok(),
            "the proxy itself"
        );
        let _slots = SLOTS.lock().await;
        let err = by_name
            .check_resolved("http://127.0.0.1:22/")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("the proxy's address"), "{err}");
    }

    #[tokio::test]
    async fn any_proxy_is_reached_over_ipv4_first_but_only_socks5_resolves_here() {
        for proxy in [
            "http://squid:3128",
            "https://squid:3128",
            "socks5h://socks:1080",
            "socks5://socks:1080",
        ] {
            assert!(Guard::strict().proxied_by(proxy).is_ok(), "{proxy}");
        }
        assert!(Guard::strict().through("socks5://socks:1080").is_ok());
        for proxy in ["http://squid:3128", "socks5h://socks:1080"] {
            assert!(Guard::strict().through(proxy).is_err(), "{proxy}");
        }
        for numeric in [
            "socks5://16843009:1080",
            "socks5://0x01010101:1080",
            "socks5h://1.1.257:1080",
            "socks5://017700000001:1080",
        ] {
            let err = Guard::strict().proxied_by(numeric).unwrap_err();
            assert!(err.contains("dotted"), "{numeric}: {err}");
        }
        assert!(Guard::strict().through("socks5://1.1.1.1:1080").is_ok());
        assert!(
            Guard::strict()
                .through("socks5://[2606:4700::1111]:1080")
                .is_ok()
        );
        for refused in [
            "ftp://bot:pr0xy@squid",
            "bot:pr0xy@squid:3128",
            "socks4://socks:1080",
        ] {
            let err = Guard::strict().proxied_by(refused).unwrap_err();
            assert!(!err.contains("pr0xy"), "{err}");
        }
        let proxied = Guard::strict()
            .exempting("localhost")
            .proxied_by("http://127.0.0.2:3128")
            .unwrap();
        let addrs = resolve(&proxied, "localhost").await.unwrap();
        assert!(addrs[0].is_ipv4(), "{addrs:?}");
    }

    #[tokio::test]
    async fn allowed_names_resolving_to_a_proxy_given_by_address_are_refused() {
        let _slots = SLOTS.lock().await;
        let guard = Guard::strict()
            .exempting("localhost")
            .resolving("127.0.0.1")
            .resolving("::1");
        let err = guard
            .check_resolved("http://localhost:8080/")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("the proxy's address"), "{err}");
        assert!(
            Guard::strict()
                .exempting("localhost")
                .check_resolved("http://localhost:8080/")
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn embedded_forms_of_the_proxy_s_address_are_refused_by_the_resolver() {
        let nat64 = "64:ff9b::7f00:2";
        let six_to_four = "2002:7f00:2::1";
        let guard = Guard::strict()
            .exempting(nat64)
            .exempting(six_to_four)
            .resolving("127.0.0.2");
        for literal in [nat64, six_to_four] {
            let err = resolve(&guard, literal).await.unwrap_err();
            assert!(err.contains("the proxy's address"), "{literal}: {err}");
        }
        let elsewhere = Guard::strict().exempting(nat64).resolving("127.0.0.3");
        assert!(resolve(&elsewhere, nat64).await.is_ok());
    }

    #[test]
    fn the_resolver_refuses_what_the_up_front_check_refuses() {
        let ips =
            |list: &[&str]| -> Vec<IpAddr> { list.iter().map(|a| a.parse().unwrap()).collect() };
        let at = |ips: &[IpAddr]| -> Vec<SocketAddr> {
            ips.iter().map(|ip| SocketAddr::new(*ip, 0)).collect()
        };
        let (internal_proxy, public_proxy) = (ips(&["10.0.0.9"]), ips(&["1.1.1.1"]));
        for (found, proxy, exempt) in [
            (ips(&["140.82.112.3", "10.0.0.9"]), &internal_proxy, true),
            (
                ips(&["140.82.112.3", "::ffff:10.0.0.9"]),
                &internal_proxy,
                true,
            ),
            (ips(&["140.82.112.3", "1.1.1.1"]), &public_proxy, false),
            (ips(&["140.82.112.3", "1.1.1.1"]), &public_proxy, true),
        ] {
            let err = accepted("forge.lan", &at(&found), proxy, exempt).unwrap_err();
            assert!(err.contains("the proxy's address"), "{found:?}: {err}");
            for all in [false, true] {
                assert_eq!(
                    refusal_of("forge.lan", &found, proxy, exempt, all),
                    Some(err.clone())
                );
            }
        }
        let internal = ips(&["10.0.0.5", "fd00::5"]);
        let err = accepted("forge.lan", &at(&internal), &internal_proxy, false).unwrap_err();
        assert!(err.contains("internal addresses only"), "{err}");
        assert_eq!(
            refusal_of("forge.lan", &internal, &internal_proxy, false, false),
            Some(err)
        );
        // Internal addresses are dropped before the comparison, the
        // proxy's as any other, unless the proxy resolves the host itself.
        let behind = ips(&["10.0.0.9", "140.82.112.3"]);
        let err = refusal_of("forge.lan", &behind, &internal_proxy, false, true).unwrap();
        assert!(err.contains("the proxy's address"), "{err}");
        for mixed in [behind, ips(&["10.0.0.5", "140.82.112.3"])] {
            assert_eq!(
                refusal_of("forge.lan", &mixed, &internal_proxy, false, false),
                None
            );
            assert_eq!(
                accepted("forge.lan", &at(&mixed), &internal_proxy, false).unwrap(),
                at(&mixed[1..])
            );
        }
        let other = ips(&["10.0.0.5", "140.82.112.3"]);
        assert_eq!(
            refusal_of("forge.lan", &other, &internal_proxy, false, true),
            None
        );
        assert_eq!(
            accepted("forge.lan", &at(&other), &internal_proxy, true)
                .unwrap()
                .len(),
            2
        );
        let scoped = SocketAddr::V6(std::net::SocketAddrV6::new(
            "fe80::1".parse().unwrap(),
            0,
            0,
            2,
        ));
        assert_eq!(
            accepted("forge.lan", &[scoped], &internal_proxy, true).unwrap(),
            [scoped]
        );
        let err = accepted("forge.lan", &[], &internal_proxy, false).unwrap_err();
        assert!(err.contains("does not resolve"), "{err}");
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn the_resolver_refuses_a_host_resolving_partly_to_the_proxy() {
        use test_hooks::{FakeLookup, fake_lookup};
        let answer = |host: &str, addrs: &[&str]| {
            fake_lookup(
                host,
                FakeLookup::new(
                    Duration::ZERO,
                    addrs.iter().map(|a| a.parse().unwrap()).collect(),
                ),
            );
        };
        answer("partly.guard.test", &["140.82.112.3", "1.1.1.1"]);
        answer("loopback-proxy.guard.test", &["127.0.0.1", "140.82.112.3"]);
        answer("loopback-other.guard.test", &["127.0.0.2", "140.82.112.3"]);
        answer("nothing.guard.test", &[]);
        let _slots = SLOTS.lock().await;
        let public = Guard::strict().resolving("1.1.1.1");
        let allowed = public.clone().exempting("partly.guard.test");
        for guard in [&public, &allowed] {
            let err = resolve(guard, "partly.guard.test").await.unwrap_err();
            assert!(err.contains("the proxy's address"), "{err}");
            let err = guard
                .check_resolved("http://partly.guard.test/")
                .await
                .unwrap_err();
            assert!(err.to_string().contains("the proxy's address"), "{err}");
        }
        let loopback = Guard::strict().resolving("127.0.0.1");
        for host in ["loopback-proxy.guard.test", "loopback-other.guard.test"] {
            let addrs = resolve(&loopback, host).await.unwrap();
            assert_eq!(addrs, ["140.82.112.3:0".parse().unwrap()], "{host}");
            assert!(
                loopback
                    .check_resolved(&format!("http://{host}/"))
                    .await
                    .is_ok(),
                "{host}"
            );
        }
        let err = resolve(&loopback, "nothing.guard.test").await.unwrap_err();
        assert!(err.contains("does not resolve"), "{err}");

        // Behind a proxy resolving names itself, every address counts.
        answer("behind.guard.test", &["10.0.0.9", "140.82.112.3"]);
        let url = "http://behind.guard.test/";
        for proxy in ["http://10.0.0.9:3128", "socks5h://10.0.0.9:1080"] {
            let remote = Guard::strict().proxied_by(proxy).unwrap();
            let err = remote.check_resolved(url).await.unwrap_err();
            assert!(
                err.to_string().contains("the proxy's address"),
                "{proxy}: {err}"
            );
        }
        let socks = Guard::strict()
            .proxied_by("socks5://10.0.0.9:1080")
            .unwrap();
        assert!(socks.check_resolved(url).await.is_ok());
        assert_eq!(
            resolve(&socks, "behind.guard.test").await.unwrap(),
            ["140.82.112.3:0".parse().unwrap()]
        );
    }

    #[tokio::test]
    async fn destinations_fail_when_the_proxy_s_name_does_not_resolve() {
        // .invalid never resolves (RFC 6761).
        let guard = Guard::strict()
            .exempting("localhost")
            .resolving("proxy.invalid");
        let err = resolve(&guard, "localhost").await.unwrap_err();
        assert!(err.contains("does not resolve"), "{err}");
    }

    #[tokio::test]
    async fn a_forge_on_the_proxy_s_host_is_refused() {
        let _slots = SLOTS.lock().await;
        for (forge, proxy) in [
            ("http://localhost:3000", "socks5://localhost:1080"),
            ("http://localhost:3000", "socks5://127.0.0.1:1080"),
            ("http://127.0.0.1:3000", "socks5://localhost:1080"),
        ] {
            let guard = Guard::for_forge(forge).through(proxy).unwrap();
            assert!(
                guard.check_resolved_waiting(forge).await.is_err(),
                "{forge} {proxy}"
            );
        }
        let elsewhere = Guard::for_forge("http://127.0.0.3:3000")
            .through("socks5://127.0.0.2:1080")
            .unwrap();
        assert!(
            elsewhere
                .check_resolved_waiting("http://127.0.0.3:3000")
                .await
                .is_ok()
        );
    }

    #[test]
    fn a_socks_proxy_gets_ipv4_addresses_first() {
        let mut addrs: Vec<SocketAddr> = [
            "[2606:4700::1]:0",
            "1.1.1.1:0",
            "[2001:4860::8888]:0",
            "8.8.8.8:0",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        prefer_ipv4(&mut addrs);
        let order: Vec<String> = addrs.iter().map(ToString::to_string).collect();
        assert_eq!(
            order,
            [
                "1.1.1.1:0",
                "8.8.8.8:0",
                "[2606:4700::1]:0",
                "[2001:4860::8888]:0"
            ]
        );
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
        assert!(forge.check("http://127.0.0.1:6379/x").is_err());
        assert!(forge.check("https://127.0.0.1:3000/x").is_err());
    }

    #[test]
    fn the_forge_s_host_name_is_exempt_on_its_own_origin_only() {
        let forge = Guard::for_forge("https://git.lan");
        assert!(forge.check("https://git.lan/a/b").is_ok());
        assert!(forge.check("https://git.lan:443/a/b").is_ok());
        assert!(forge.check("https://git.lan:6379/x").is_err());
        assert!(forge.check("http://git.lan/x").is_err());
        assert!(forge.check("https://git.lan./x").is_err());
        assert!(forge.check("https://example.org:8443/x").is_ok());
        let elsewhere = forge.without_forge();
        assert!(elsewhere.check("https://git.lan:6379/x").is_ok());
        assert!(elsewhere.check("http://git.lan/x").is_ok());
        assert!(elsewhere.check("http://10.0.0.1/x").is_err());
        let err = forge.check("https://git.lan:6379/x").unwrap_err();
        assert!(err.to_string().contains("off its own address"), "{err}");
        let any_port = Guard::strict().exempting("git.lan");
        assert!(any_port.check("http://git.lan:6379/x").is_ok());
    }

    #[test]
    fn exemptions_match_hosts_whatever_their_spelling() {
        let guard = Guard::strict()
            .exempting("Hooks.LAN.")
            .exempting("[FD00:0:0::0001]");
        assert!(guard.is_exempt(&Url::parse("http://hooks.lan:6379/").unwrap()));
        assert!(!guard.is_exempt(&Url::parse("http://ci.hooks.lan/").unwrap()));
        assert!(guard.check("http://[fd00::1]:9000/x").is_ok());
        assert!(guard.check("http://[fd00::2]/x").is_err());
    }

    /// Tests taking lookup slots run one at a time.
    static SLOTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn free(slots: &tokio::sync::Semaphore, count: usize) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while slots.available_permits() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("lookup slots freed within 10 s");
    }

    #[tokio::test]
    async fn names_resolving_to_internal_addresses_are_refused_up_front() {
        let _slots = SLOTS.lock().await;
        let strict = Guard::strict();
        assert!(
            strict
                .check_resolved("http://localhost:6379/")
                .await
                .is_err()
        );
        assert!(strict.check_resolved("http://10.0.0.5/").await.is_err());
        let allowed = Guard::strict().exempting("localhost");
        assert!(
            allowed
                .check_resolved("http://localhost:6379/")
                .await
                .is_ok()
        );

        free(&LOOKUPS, 4).await;
        let held: Vec<_> = (0..4).map(|_| LOOKUPS.try_acquire().unwrap()).collect();
        assert!(matches!(
            strict.check_resolved("http://localhost/").await,
            Err(ForgeError::RateLimited { .. })
        ));
        assert!(matches!(
            strict.check_resolved_waiting("http://localhost/").await,
            Err(ForgeError::Network(_))
        ));
        drop(held);
    }

    #[tokio::test]
    async fn a_proxy_s_host_is_resolved_but_never_a_destination() {
        let _slots = SLOTS.lock().await;
        let proxied = Guard::strict().resolving("localhost").resolving("10.0.0.1");
        assert!(proxied.check("http://10.0.0.1:3128/").is_err());
        assert!(proxied.check("http://localhost:3128/").is_err());
        let public = Guard::strict()
            .resolving("1.1.1.1")
            .resolving("[2606:4700:0::1111]");
        for url in ["http://1.1.1.1:1080/", "https://[2606:4700::1111]/x"] {
            let err = public.check(url).unwrap_err();
            assert!(err.to_string().contains("the proxy's host"), "{url}: {err}");
        }
        assert!(public.check("http://1.0.0.1/").is_ok());
        let allowed = Guard::strict()
            .exempting("squid.lan")
            .resolving("squid.lan")
            .exempting("10.0.0.5")
            .resolving("10.0.0.5");
        for url in ["http://squid.lan:3128/", "http://10.0.0.5/x"] {
            let err = allowed.check(url).unwrap_err();
            assert!(err.to_string().contains("the proxy's host"), "{url}: {err}");
        }
        assert!(
            proxied
                .check_resolved("http://10.0.0.1:3128/")
                .await
                .is_err()
        );
        assert!(
            proxied
                .check_resolved("http://localhost:3128/")
                .await
                .is_err()
        );
        assert!(
            proxied
                .check_resolved_waiting("http://LOCALHOST./")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn deliveries_wait_for_a_lookup_slot_then_give_up() {
        let _slots = SLOTS.lock().await;
        let strict = Guard::strict();
        free(&WAITING_LOOKUPS, 2).await;
        let held: Vec<_> = (0..2)
            .map(|_| WAITING_LOOKUPS.try_acquire().unwrap())
            .collect();
        let started = std::time::Instant::now();
        assert!(matches!(
            strict.check_resolved_waiting("http://localhost/").await,
            Err(ForgeError::RateLimited { .. })
        ));
        assert!(started.elapsed() >= RESOLVE_TIMEOUT);

        let mut held = held.into_iter();
        let one = held.next().unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(one);
        });
        assert!(matches!(
            strict.check_resolved_waiting("http://localhost/").await,
            Err(ForgeError::Network(_))
        ));
        drop(held);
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
        // So does the forge's own host on another port.
        Mock::given(path("/port"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("Location", "http://127.0.0.1:1/secret"),
            )
            .mount(&server)
            .await;
        let err = client
            .get(format!("{}/port", server.uri()))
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
