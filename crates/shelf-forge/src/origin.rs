//! Scheme, host and port of a URL: where a forge's credentials may go.

use reqwest::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    pub(crate) fn parse(url: &str) -> Option<Self> {
        Self::of(&Url::parse(url).ok()?)
    }

    pub(crate) fn of(url: &Url) -> Option<Self> {
        Some(Self {
            scheme: url.scheme().to_owned(),
            host: url.host_str()?.to_owned(),
            port: url.port_or_known_default()?,
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn contains(&self, url: &str) -> bool {
        Self::parse(url).as_ref() == Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::Origin;

    #[test]
    fn scheme_host_and_port_all_count() {
        let forge = Origin::parse("https://git.example.org").unwrap();
        assert!(forge.contains("https://git.example.org/a/b"));
        assert!(forge.contains("https://GIT.example.org:443/a"));
        for other in [
            "http://git.example.org/a",
            "https://git.example.org:8443/a",
            "http://git.example.org:443/a",
            "https://other.example.org/a",
            "https://git.example.org.evil/a",
            // An absolute name: another host to reqwest and to the resolver.
            "https://git.example.org./a",
            "not a url",
        ] {
            assert!(!forge.contains(other), "{other}");
        }
    }
}
