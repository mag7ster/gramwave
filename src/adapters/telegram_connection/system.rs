use base64::{Engine as _, engine::general_purpose::STANDARD};
use fast_socks5::{
    ReplyError, Socks5Command,
    client::{Config, Socks5Stream},
    server::Socks5ServerProtocol,
    util::target_addr::TargetAddr,
};
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

pub(in crate::adapters) const USERNAME: &str = "gramwave-system-proxy";
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub(in crate::adapters) enum Failure {
    Resolve,
    Connect,
}

pub(in crate::adapters) struct SystemProxy {
    listener: JoinHandle<()>,
    last_failure: Arc<Mutex<Option<Failure>>>,
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl SystemProxy {
    pub(in crate::adapters) async fn start() -> io::Result<(Self, Value)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let mut random = [0; 24];
        getrandom::fill(&mut random).map_err(|_| io::Error::other("proxy password generation"))?;
        let password = Arc::new(STANDARD.encode(random));
        let last_failure = Arc::new(Mutex::new(None));
        let proxy = json!({
            "@type": "proxy", "server": "127.0.0.1", "port": port,
            "type": {"@type": "proxyTypeSocks5", "username": USERNAME, "password": *password}
        });
        let failures = last_failure.clone();
        let listener = tokio::spawn(async move {
            let mut tunnels = JoinSet::new();
            loop {
                tokio::select! {
                    _ = tunnels.join_next(), if !tunnels.is_empty() => {}
                    result = listener.accept(), if tunnels.len() < 64 => {
                        let Ok((stream, _)) = result else { break };
                        tunnels.spawn(tunnel(stream, password.clone(), failures.clone()));
                    }
                }
            }
        });
        Ok((
            Self {
                listener,
                last_failure,
            },
            proxy,
        ))
    }

    pub(in crate::adapters) fn failure(&self) -> Option<Failure> {
        *self.last_failure.lock().unwrap()
    }
}

async fn tunnel(stream: TcpStream, password: Arc<String>, failure: Arc<Mutex<Option<Failure>>>) {
    let handshake = async {
        let (protocol, _) = Socks5ServerProtocol::accept_password_auth(stream, |user, pass| {
            user == USERNAME && pass == *password
        })
        .await?;
        protocol.read_command().await
    };
    let Ok(Ok((protocol, command, target))) = timeout(CONNECT_TIMEOUT, handshake).await else {
        return;
    };
    if command != Socks5Command::TCPConnect {
        let _ = protocol.reply_error(&ReplyError::CommandNotSupported).await;
        return;
    }
    let mut upstream = match upstream(target).await {
        Ok(stream) => {
            *failure.lock().unwrap() = None;
            stream
        }
        Err(error) => {
            *failure.lock().unwrap() = Some(error);
            let _ = protocol.reply_error(&ReplyError::HostUnreachable).await;
            return;
        }
    };
    if let Ok(mut stream) = protocol
        .reply_success(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
    {
        let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
    }
}

async fn upstream(target: TargetAddr) -> Result<Box<dyn Tunnel>, Failure> {
    let authority = target.to_string();
    let target_url = format!("https://{authority}/");
    let routes = tokio::task::spawn_blocking(move || resolve(&target_url))
        .await
        .map_err(|_| Failure::Resolve)??;
    connect_routes(routes, &target, &authority).await
}

async fn connect_routes(
    routes: Vec<String>,
    target: &TargetAddr,
    authority: &str,
) -> Result<Box<dyn Tunnel>, Failure> {
    for route in routes {
        if let Ok(Ok(socket)) = timeout(CONNECT_TIMEOUT, dial(&route, target, authority)).await {
            return Ok(socket);
        }
    }
    Err(Failure::Connect)
}

fn resolve(target_url: &str) -> Result<Vec<String>, Failure> {
    use proxyres::config;
    let mut resolver = proxyres::resolver::Resolver::new();
    // TCP tunnels can use a manually configured HTTP proxy even when the OS
    // has no separate HTTPS entry. PAC receives the original destination URL.
    let mut scheme = "https";
    if config::auto_config_url().is_none() {
        let https = config::proxy("https");
        let http = config::proxy("http");
        let socks = config::proxy("socks");
        let distinct_socks = socks.is_some() && socks != http && socks != https;
        if distinct_socks && (cfg!(target_os = "macos") || https.is_none()) {
            scheme = "socks";
        } else if https.is_none() && http.is_some() {
            scheme = "http";
        }
    }
    let url = target_url.replacen("https://", &format!("{scheme}://"), 1);
    resolver
        .get_proxies_for_url(&url)
        .map_err(|_| Failure::Resolve)?;
    if !resolver.wait(Some(LOOKUP_TIMEOUT)) || resolver.error().is_some() {
        resolver.cancel();
        return Err(Failure::Resolve);
    }
    let routes: Vec<_> = std::iter::from_fn(|| resolver.next_proxy())
        .map(|route| {
            if scheme == "socks" {
                route.replacen("http://", "socks5://", 1)
            } else {
                route
            }
        })
        .collect();
    if routes.is_empty() {
        Err(Failure::Resolve)
    } else {
        Ok(routes)
    }
}

trait Tunnel: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Tunnel for T {}

async fn dial(
    route: &str,
    target: &TargetAddr,
    authority: &str,
) -> Result<Box<dyn Tunnel>, Box<dyn std::error::Error + Send + Sync>> {
    if route == "direct://" {
        return Ok(Box::new(TcpStream::connect(authority).await?));
    }
    let url = url::Url::parse(route)?;
    let host = url
        .host_str()
        .ok_or_else(|| io::Error::other("missing proxy host"))?;
    let host = host.trim_matches(['[', ']']);
    let user = percent_encoding::percent_decode_str(url.username()).decode_utf8()?;
    let password =
        percent_encoding::percent_decode_str(url.password().unwrap_or_default()).decode_utf8()?;
    match url.scheme() {
        "socks" | "socks5" | "socks5h" => {
            let endpoint = (host, url.port().unwrap_or(1080));
            let (target_host, target_port) = match target {
                TargetAddr::Ip(address) => (address.ip().to_string(), address.port()),
                TargetAddr::Domain(host, port) => (host.clone(), *port),
            };
            let stream = if user.is_empty() && password.is_empty() {
                Socks5Stream::connect(endpoint, target_host, target_port, Config::default()).await?
            } else {
                Socks5Stream::connect_with_password(
                    endpoint,
                    target_host,
                    target_port,
                    user.into_owned(),
                    password.into_owned(),
                    Config::default(),
                )
                .await?
            };
            Ok(Box::new(stream))
        }
        "http" | "https" => {
            let tcp =
                TcpStream::connect((host, url.port_or_known_default().unwrap_or(8080))).await?;
            let transport: Box<dyn Tunnel> = if url.scheme() == "https" {
                let tls = tokio_native_tls::native_tls::TlsConnector::new()?;
                Box::new(
                    tokio_native_tls::TlsConnector::from(tls)
                        .connect(host, tcp)
                        .await?,
                )
            } else {
                Box::new(tcp)
            };
            let (mut client, conn) =
                hyper::client::conn::http1::handshake(TokioIo::new(transport)).await?;
            tokio::spawn(conn.with_upgrades());
            let mut request = Request::builder()
                .method(Method::CONNECT)
                .uri(authority)
                .header("host", authority);
            if !user.is_empty() || !password.is_empty() {
                request = request.header(
                    "proxy-authorization",
                    format!("Basic {}", STANDARD.encode(format!("{user}:{password}"))),
                );
            }
            let response = client
                .send_request(request.body(http_body_util::Empty::<hyper::body::Bytes>::new())?)
                .await?;
            if !response.status().is_success() {
                return Err(io::Error::other("proxy refused CONNECT").into());
            }
            Ok(Box::new(TokioIo::new(hyper::upgrade::on(response).await?)))
        }
        _ => Err(io::Error::other("unsupported proxy protocol").into()),
    }
}

#[cfg(all(test, feature = "native-tests"))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn tries_system_routes_in_order_and_tunnels_to_the_requested_address() {
        let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let authority = "192.0.2.10:443";
        let target = TargetAddr::Ip(authority.parse().unwrap());
        let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
        let fake_proxy = tokio::spawn(async move {
            let (mut client, _) = proxy.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(client.read_u8().await.unwrap());
                assert!(request.len() < 4096);
            }
            assert!(request.starts_with(b"CONNECT 192.0.2.10:443 HTTP/1.1\r\n"));
            client
                .write_all(b"HTTP/1.1 200 OK\r\n\r\nhello")
                .await
                .unwrap();
        });
        let mut tunnel = connect_routes(
            vec!["unsupported://localhost".into(), proxy_url],
            &target,
            authority,
        )
        .await
        .unwrap();
        let mut response = [0; 5];
        tunnel.read_exact(&mut response).await.unwrap();
        assert_eq!(&response, b"hello");
        fake_proxy.await.unwrap();
    }
}
