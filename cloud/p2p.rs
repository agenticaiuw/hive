//! Peer-to-peer Hive transport over Iroh (QUIC + Ed25519 keys, zero accounts or port forwarding).
//!
//! Wire contract (`ALPN = b"hive/http/1"`): each QUIC bidirectional stream carries raw HTTP/1.1
//! (including WebSocket upgrade on `/phone/device`). Servers bridge streams to an internal-only
//! loopback socket tagged with `IROH <bridge_secret> <remote_endpoint_id>\n`; clients expose a
//! local loopback TCP port (`127.0.0.1:8791` on desktop, ephemeral on iOS) that forwards over QUIC.

pub const ALPN: &[u8] = b"hive/http/1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub endpoint_id: String,
    pub code: Option<String>,
}

/// Parses a Hive pairing ticket (`hive://<id>#<code>`, `hive://<id>?code=<code>`),
/// saved peer address (`iroh://<id>`), or bare 64-hex Iroh EndpointId.
pub fn parse_ticket(raw: &str) -> Option<Ticket> {
    let s = raw.trim();
    let rest = s
        .strip_prefix("hive://")
        .or_else(|| s.strip_prefix("iroh://"))
        .unwrap_or(s);
    let (host, code) = if let Some((h, c)) = rest.split_once('#') {
        (h, Some(c))
    } else if let Some((h, q)) = rest.split_once('?') {
        let c = q.split('&').find_map(|kv| kv.strip_prefix("code="));
        (h, c)
    } else {
        (rest, None)
    };
    let id = host.trim_end_matches('/').to_ascii_lowercase();
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let code = code.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    Some(Ticket { endpoint_id: id, code })
}

pub fn is_p2p_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("iroh://") || t.starts_with("hive://") || parse_ticket(t).is_some()
}

pub fn format_ticket(endpoint_id: &str, code: &str) -> String {
    format!("hive://{endpoint_id}#{code}")
}

#[cfg(feature = "p2p")]
mod runtime {
    use super::ALPN;
    use iroh::{
        endpoint::{presets, Connection, RecvStream, SendStream},
        protocol::{AcceptError, ProtocolHandler, Router},
        Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey,
    };
    use std::net::{SocketAddr, TcpListener as StdTcpListener};
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc};
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::{oneshot, Mutex};

    async fn pump(mut local: TcpStream, mut send: SendStream, mut recv: RecvStream) {
        let (mut lr, mut lw) = local.split();
        let to_quic = async {
            let _ = tokio::io::copy(&mut lr, &mut send).await;
            let _ = send.finish();
            let _ = send.stopped().await;
        };
        let to_tcp = async {
            let _ = tokio::io::copy(&mut recv, &mut lw).await;
            let _ = lw.shutdown().await;
        };
        let _ = tokio::join!(to_quic, to_tcp);
    }

    pub fn load_or_create_key(path: &Path) -> Result<SecretKey, String> {
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.len() == 32 {
                let arr: [u8; 32] = bytes.try_into().unwrap();
                return Ok(SecretKey::from_bytes(&arr));
            }
            if let Ok(text) = std::str::from_utf8(&bytes) {
                if let Ok(key) = text.trim().parse::<SecretKey>() {
                    return Ok(key);
                }
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let key = SecretKey::generate();
        let raw = key.to_bytes();
        std::fs::write(path, raw).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).ok();
        }
        Ok(key)
    }

    #[derive(Clone, Debug)]
    struct BridgeHandler {
        bridge_addr: SocketAddr,
        bridge_secret: String,
    }

    impl ProtocolHandler for BridgeHandler {
        async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
            let remote_id = connection.remote_id().to_string();
            while let Ok((send, recv)) = connection.accept_bi().await {
                let addr = self.bridge_addr;
                let header = format!("IROH {} {}\n", self.bridge_secret, remote_id);
                tokio::spawn(async move {
                    let Ok(mut local) = TcpStream::connect(addr).await else { return };
                    if local.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    pump(local, send, recv).await;
                });
            }
            Ok(())
        }
    }

    pub struct ServerHandle {
        pub endpoint_id: String,
        pub addr: EndpointAddr,
        stop: Option<oneshot::Sender<()>>,
    }

    impl Drop for ServerHandle {
        fn drop(&mut self) {
            if let Some(tx) = self.stop.take() {
                let _ = tx.send(());
            }
        }
    }

    fn endpoint_builder() -> iroh::endpoint::Builder {
        let mut b = Endpoint::builder(presets::N0);
        if let Ok(raw) = std::env::var("HIVE_RELAY_URL") {
            let urls: Vec<RelayUrl> = raw.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if !urls.is_empty() {
                b = b.relay_mode(RelayMode::Custom(RelayMap::from_iter(urls)));
            }
        }
        b
    }

    /// Starts the server-side Iroh endpoint and bridges each incoming QUIC stream to `bridge_addr`.
    pub fn start_server(
        key_path: PathBuf,
        bridge_addr: SocketAddr,
        bridge_secret: String,
    ) -> Result<ServerHandle, String> {
        let key = load_or_create_key(&key_path)?;
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(String, EndpointAddr), String>>();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("hive-p2p-server".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                rt.block_on(async move {
                    let ep = match endpoint_builder()
                        .secret_key(key)
                        .alpns(vec![ALPN.to_vec()])
                        .bind()
                        .await
                    {
                        Ok(ep) => ep,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let id = ep.id().to_string();
                    let router = Router::builder(ep)
                        .accept(ALPN, BridgeHandler { bridge_addr, bridge_secret })
                        .spawn();
                    let addr = router.endpoint().addr();
                    let _ = ready_tx.send(Ok((id, addr)));
                    let _ = stop_rx.await;
                    let _ = router.shutdown().await;
                });
            })
            .map_err(|e| e.to_string())?;
        let (endpoint_id, addr) = ready_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|_| "Timed out starting Hive P2P endpoint.".to_string())??;
        Ok(ServerHandle { endpoint_id, addr, stop: Some(stop_tx) })
    }

    pub struct ProxyHandle {
        pub port: u16,
        stop: Option<oneshot::Sender<()>>,
    }

    impl Drop for ProxyHandle {
        fn drop(&mut self) {
            if let Some(tx) = self.stop.take() {
                let _ = tx.send(());
            }
        }
    }

    async fn open_stream(
        ep: &Endpoint,
        remote: &EndpointAddr,
        slot: &Mutex<Option<Connection>>,
    ) -> Result<(SendStream, RecvStream), String> {
        for attempt in 0..2 {
            let (conn, reused) = {
                let mut guard = slot.lock().await;
                let reuse = guard.as_ref().filter(|c| c.close_reason().is_none()).cloned();
                if let Some(c) = reuse {
                    (c, true)
                } else {
                    let c = ep.connect(remote.clone(), ALPN).await.map_err(|e| format!("P2P connect failed: {e}"))?;
                    *guard = Some(c.clone());
                    (c, false)
                }
            };
            let open = if reused {
                match tokio::time::timeout(std::time::Duration::from_secs(2), conn.open_bi()).await {
                    Ok(r) => r.map_err(|e| e.to_string()),
                    Err(_) => Err("stale connection timed out".into()),
                }
            } else {
                conn.open_bi().await.map_err(|e| e.to_string())
            };
            match open {
                Ok(pair) => return Ok(pair),
                Err(e) => {
                    *slot.lock().await = None;
                    if attempt == 1 {
                        return Err(format!("P2P stream failed: {e}"));
                    }
                }
            }
        }
        Err("P2P stream failed".into())
    }

    /// Binds a local loopback TCP listener (`listen_addr`) that forwards each connection over Iroh QUIC to `remote_id`.
    pub fn start_proxy(
        key_path: Option<PathBuf>,
        remote_id: &str,
        listen_addr: &str,
    ) -> Result<ProxyHandle, String> {
        let remote: EndpointId = remote_id
            .trim()
            .parse()
            .map_err(|e| format!("Invalid Hive server ID: {e}"))?;
        start_proxy_addr(key_path, EndpointAddr::new(remote), listen_addr)
    }

    pub fn start_proxy_addr(
        key_path: Option<PathBuf>,
        remote: EndpointAddr,
        listen_addr: &str,
    ) -> Result<ProxyHandle, String> {
        let key = match key_path {
            Some(p) => Some(load_or_create_key(&p)?),
            None => None,
        };
        let std_listener = StdTcpListener::bind(listen_addr).map_err(|e| format!("Couldn't bind {listen_addr}: {e}"))?;
        std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("hive-p2p-proxy".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                rt.block_on(async move {
                    let mut b = endpoint_builder();
                    if let Some(k) = key {
                        b = b.secret_key(k);
                    }
                    let ep = match b.bind().await {
                        Ok(ep) => ep,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let listener = match TcpListener::from_std(std_listener) {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            ep.close().await;
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    let slot = Arc::new(Mutex::new(None::<Connection>));
                    loop {
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            accepted = listener.accept() => {
                                let Ok((local, _)) = accepted else { break };
                                let ep = ep.clone();
                                let slot = slot.clone();
                                let remote = remote.clone();
                                tokio::spawn(async move {
                                    let (send, recv) = match open_stream(&ep, &remote, &slot).await {
                                        Ok(pair) => pair,
                                        Err(e) => {
                                            eprintln!("hive-p2p: {e}");
                                            return;
                                        }
                                    };
                                    pump(local, send, recv).await;
                                });
                            }
                        }
                    }
                    ep.close().await;
                });
            })
            .map_err(|e| e.to_string())?;
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|_| "Timed out starting Hive P2P proxy.".to_string())??;
        Ok(ProxyHandle { port, stop: Some(stop_tx) })
    }
}

#[cfg(feature = "p2p")]
pub use runtime::{load_or_create_key, start_proxy, start_proxy_addr, start_server, ProxyHandle, ServerHandle};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pairing_tickets_and_peer_addresses() {
        let id = "a".repeat(64);
        assert_eq!(
            parse_ticket(&format!("hive://{id}#secret123")),
            Some(Ticket { endpoint_id: id.clone(), code: Some("secret123".into()) })
        );
        assert_eq!(
            parse_ticket(&format!("hive://{id}?code=abc")),
            Some(Ticket { endpoint_id: id.clone(), code: Some("abc".into()) })
        );
        assert_eq!(
            parse_ticket(&format!("iroh://{}", id.to_uppercase())),
            Some(Ticket { endpoint_id: id.clone(), code: None })
        );
        assert_eq!(parse_ticket(&id), Some(Ticket { endpoint_id: id, code: None }));
        assert_eq!(parse_ticket("http://127.0.0.1:8790"), None);
        assert_eq!(parse_ticket("hive://short#code"), None);
    }

    #[cfg(feature = "p2p")]
    #[test]
    fn bridges_tcp_streams_over_iroh_quic_with_authenticated_peer_header() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let tmp = std::env::temp_dir().join(format!("hive-p2p-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bridge = TcpListener::bind("127.0.0.1:0").unwrap();
        let bridge_addr = bridge.local_addr().unwrap();
        let secret = "bridge-test-secret".to_string();
        let expected_secret = secret.clone();
        let srv_thread = std::thread::spawn(move || {
            let (stream, _) = bridge.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let mut body = [0u8; 5];
            reader.read_exact(&mut body).unwrap();
            assert!(header.starts_with(&format!("IROH {expected_secret} ")), "bad header: {header}");
            let peer_id = header.trim().split_whitespace().nth(2).unwrap().to_string();
            assert_eq!(peer_id.len(), 64);
            assert_eq!(&body, b"hello");
            let mut w = stream;
            w.write_all(format!("pong:{peer_id}").as_bytes()).unwrap();
            w.flush().unwrap();
        });
        let srv = start_server(tmp.join("server.key"), bridge_addr, secret).unwrap();
        let proxy = start_proxy_addr(Some(tmp.join("client.key")), srv.addr.clone(), "127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        client.write_all(b"hello").unwrap();
        client.flush().unwrap();
        let _ = client.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("pong:"), "unexpected resp: {resp}");
        assert_eq!(resp.len(), 5 + 64);
        srv_thread.join().unwrap();
        drop(proxy);
        drop(srv);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
