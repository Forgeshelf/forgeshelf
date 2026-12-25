//! Through `FORGESHELF_FORGE_PROXY`, a `socks5://` proxy: the guard
//! resolves every destination, and the proxy is only handed addresses it
//! accepted.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use shelf_forge::Guard;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// What a SOCKS5 CONNECT asked for: an address, or a name for the proxy
/// to resolve.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    Addr(SocketAddr),
    Name(String, u16),
}

/// A SOCKS5 proxy without authentication, recording every request. It
/// connects IPv4 loopback targets as given and IPv6 ones to 127.0.0.1.
/// It listens on 127.0.0.2, away from the mock servers, unless reached by
/// name (`localhost`, on 127.0.0.1).
struct Socks {
    addr: SocketAddr,
    connections: Arc<Mutex<usize>>,
    targets: Arc<Mutex<Vec<Target>>>,
}

impl Socks {
    async fn start() -> Self {
        Self::on("127.0.0.2").await
    }

    async fn on(ip: &str) -> Self {
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(Mutex::new(0));
        let targets = Arc::new(Mutex::new(Vec::new()));
        let (count, seen) = (connections.clone(), targets.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                *count.lock().unwrap() += 1;
                let seen = seen.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, seen).await;
                });
            }
        });
        Self {
            addr,
            connections,
            targets,
        }
    }

    fn url(&self) -> String {
        format!("socks5://{}", self.addr)
    }

    fn connections(&self) -> usize {
        *self.connections.lock().unwrap()
    }

    /// What the proxy was asked for: addresses only, never a name left
    /// for it to resolve.
    fn targets(&self) -> Vec<Target> {
        let targets = self.targets.lock().unwrap().clone();
        assert!(
            targets.iter().all(|t| matches!(t, Target::Addr(_))),
            "{targets:?}"
        );
        targets
    }
}

async fn serve(mut client: TcpStream, seen: Arc<Mutex<Vec<Target>>>) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await?;
    client.write_all(&[5, 0]).await?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    let host = match request[3] {
        1 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            Ok(IpAddr::from(Ipv4Addr::from(ip)))
        }
        4 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            Ok(IpAddr::from(Ipv6Addr::from(ip)))
        }
        _ => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name).await?;
            Err(String::from_utf8_lossy(&name).into_owned())
        }
    };
    let port = client.read_u16().await?;
    let target = match host {
        Ok(ip) => Target::Addr(SocketAddr::new(ip, port)),
        Err(name) => Target::Name(name, port),
    };
    seen.lock().unwrap().push(target.clone());
    let upstream = match target {
        Target::Addr(addr) if addr.is_ipv4() && addr.ip().is_loopback() => {
            TcpStream::connect(addr).await.ok()
        }
        Target::Addr(addr) if addr.ip().is_loopback() => {
            TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok()
        }
        _ => None,
    };
    let Some(mut upstream) = upstream else {
        client.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Ok(());
    };
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

async fn upstream() -> MockServer {
    upstream_on("127.0.0.1").await
}

async fn upstream_on(ip: &str) -> MockServer {
    let listener = std::net::TcpListener::bind((ip, 0)).unwrap();
    let server = MockServer::builder().listener(listener).start().await;
    Mock::given(path("/file"))
        .respond_with(ResponseTemplate::new(200).set_body_string("file"))
        .mount(&server)
        .await;
    Mock::given(path("/away"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "http://localhost:1/secret"),
        )
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn allowed_destinations_go_through_the_proxy_as_addresses() {
    let socks = Socks::start().await;
    let server = upstream().await;
    let port = server.address().port();
    let client = Guard::strict()
        .exempting("localhost")
        .through(&socks.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    let body = client
        .get(format!("http://localhost:{port}/file"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "file");
    let targets = socks.targets();
    assert_eq!(targets.len(), 1, "{targets:?}");
    assert!(
        matches!(targets[0], Target::Addr(a) if a.ip().is_loopback() && a.port() == port),
        "resolved by the guard, not by the proxy: {targets:?}"
    );
    // localhost resolves to ::1 as well: IPv4 goes first, as reqwest hands
    // the proxy the first address only.
    assert!(
        matches!(targets[0], Target::Addr(a) if a.is_ipv4()),
        "{targets:?}"
    );
    assert!(server.received_requests().await.unwrap().len() == 1);
}

#[tokio::test]
async fn ipv6_destinations_go_through_the_proxy() {
    let socks = Socks::start().await;
    let server = upstream().await;
    let port = server.address().port();
    let client = Guard::strict()
        .exempting("::1")
        .through(&socks.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    let body = client
        .get(format!("http://[::1]:{port}/file"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "file");
    assert_eq!(
        socks.targets(),
        [Target::Addr(SocketAddr::new(
            Ipv6Addr::LOCALHOST.into(),
            port
        ))]
    );
}

#[tokio::test]
async fn redirects_to_allowed_hosts_go_through_the_proxy() {
    let socks = Socks::start().await;
    let first = MockServer::start().await;
    let second = upstream().await;
    Mock::given(path("/hop"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", format!("{}/file", second.uri())),
        )
        .mount(&first)
        .await;
    let client = Guard::strict()
        .exempting("127.0.0.1")
        .through(&socks.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    let body = client
        .get(format!("{}/hop", first.uri()))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "file");
    assert_eq!(
        socks.targets(),
        [
            Target::Addr(*first.address()),
            Target::Addr(*second.address())
        ]
    );
}

#[tokio::test]
async fn internal_destinations_never_reach_the_proxy() {
    let socks = Socks::start().await;
    let client = Guard::strict()
        .through(&socks.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    for url in [
        "http://localhost:1/",
        "https://localhost:1/",
        "http://127.0.0.1:1/",
        "http://10.0.0.1/",
        "http://169.254.169.254/latest",
        "http://[::1]:1/",
    ] {
        let err = client.get(url).send().await.unwrap_err();
        assert!(
            format!("{err:?}").contains("internal addresses only"),
            "{url}: {err:?}"
        );
    }
    assert_eq!(socks.connections(), 0);
    assert!(socks.targets().is_empty());
}

#[tokio::test]
async fn redirects_to_internal_names_are_refused() {
    let socks = Socks::start().await;
    let server = upstream().await;
    let client = Guard::for_forge(&server.uri())
        .through(&socks.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    let err = client
        .get(format!("{}/away", server.uri()))
        .send()
        .await
        .unwrap_err();
    assert!(
        format!("{err:?}").contains("internal addresses only"),
        "{err:?}"
    );
    assert_eq!(
        socks.targets(),
        [Target::Addr(*server.address())],
        "only the forge went through the proxy"
    );
}

#[tokio::test]
async fn the_proxy_s_host_is_never_a_destination() {
    let socks = Socks::on("127.0.0.1").await;
    let server = upstream_on("127.0.0.3").await;
    let port = socks.addr.port();
    let by_name = format!("socks5://localhost:{port}");
    let guard = Guard::for_forge(&server.uri()).through(&by_name).unwrap();
    for url in [
        format!("http://localhost:{port}/"),
        format!("http://LOCALHOST.:{}/file", server.address().port()),
        format!("http://127.0.0.1:{port}/"),
    ] {
        assert!(guard.check(&url).is_err(), "{url}");
        assert!(guard.check_resolved(&url).await.is_err(), "{url}");
    }
    let client = guard.client().build().unwrap();
    // The proxy's own name resolves although internal.
    assert_eq!(
        client
            .get(format!("{}/file", server.uri()))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "file"
    );
    let redirect = Guard::for_forge(&server.uri()).through(&by_name).unwrap();
    Mock::given(path("/to-proxy"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("http://localhost:{port}/")),
        )
        .mount(&server)
        .await;
    let err = redirect
        .client()
        .build()
        .unwrap()
        .get(format!("{}/to-proxy", server.uri()))
        .send()
        .await
        .unwrap_err();
    assert!(err.is_redirect(), "{err:?}");
    assert_eq!(socks.targets().len(), 2, "{:?}", socks.targets());
}

/// The resolver cannot tell the proxy's name as a destination from the
/// proxy itself: only `Guard::check`, which every request path calls
/// first, refuses it. A request skipping it reaches the proxy.
#[tokio::test]
async fn only_the_check_keeps_the_proxy_s_name_from_being_a_destination() {
    let socks = Socks::on("127.0.0.1").await;
    let server = upstream().await;
    let port = server.address().port();
    let guard = Guard::strict()
        .through(&format!("socks5://localhost:{}", socks.addr.port()))
        .unwrap();
    let url = format!("http://localhost:{port}/file");
    assert!(guard.check(&url).is_err());
    let unchecked = guard.client().build().unwrap().get(&url).send().await;
    assert!(unchecked.is_ok(), "{unchecked:?}");
    assert_eq!(
        socks.targets(),
        [Target::Addr(SocketAddr::new(
            Ipv4Addr::LOCALHOST.into(),
            port
        ))]
    );
}

#[tokio::test]
async fn the_proxy_s_addresses_are_never_destinations() {
    let by_address = Socks::start().await;
    let client = Guard::strict()
        .exempting("127.0.0.2")
        .through(&by_address.url())
        .unwrap()
        .client()
        .build()
        .unwrap();
    for url in ["http://127.0.0.2:22/", "http://[::ffff:127.0.0.2]:22/"] {
        let err = client.get(url).send().await.unwrap_err();
        assert!(
            format!("{err:?}").contains("the proxy's address"),
            "{url}: {err:?}"
        );
    }
    assert_eq!(by_address.connections(), 0);

    let by_name = Socks::on("127.0.0.1").await;
    let server = upstream().await;
    let client = Guard::strict()
        .exempting("127.0.0.1")
        .through(&format!("socks5://localhost:{}", by_name.addr.port()))
        .unwrap()
        .client()
        .build()
        .unwrap();
    let err = client
        .get(format!("{}/file", server.uri()))
        .send()
        .await
        .unwrap_err();
    assert!(
        format!("{err:?}").contains("the proxy's address"),
        "{err:?}"
    );
    assert_eq!(by_name.connections(), 0);
}
