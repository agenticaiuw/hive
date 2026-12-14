//! Peer-to-peer Hive transport over Iroh (QUIC + Ed25519 keys, zero accounts or port forwarding)
//! with zero-company direct UDP + Ed25519-pinned direct TLS-443 fallback when `*.iroh.link` relays are blocked.
//!
//! Wire contract (`ALPN = b"hive/http/1"`): each QUIC stream or direct TLS-443 connection carries raw HTTP/1.1
//! (including WebSocket upgrade on `/phone/device`). Servers bridge streams to an internal-only loopback
//! socket tagged with `IROH <bridge_secret> <remote_endpoint_id>\n`; clients expose a local loopback TCP
//! port (`127.0.0.1:8791` on desktop, ephemeral on iOS) that forwards over QUIC or direct Ed25519-pinned TLS.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

pub const ALPN: &[u8] = b"hive/http/1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub endpoint_id: String,
    pub code: Option<String>,
    pub direct: Vec<String>,
}

/// Parses a Hive pairing ticket (`hive://<id>#<code>`, `hive://<id>?d=1.2.3.4:443#<code>`,
/// `hive://<id>?code=<code>&d=1.2.3.4:443`), saved peer address (`iroh://<id>`), or bare 64-hex Iroh EndpointId.
pub fn parse_ticket(raw: &str) -> Option<Ticket> {
    let s = raw.trim();
    let rest = s
        .strip_prefix("hive://")
        .or_else(|| s.strip_prefix("iroh://"))
        .unwrap_or(s);
    let (before_hash, hash) = match rest.split_once('#') {
        Some((l, r)) => (l, Some(r)),
        None => (rest, None),
    };
    let (host, query) = match before_hash.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (before_hash, None),
    };
    let (hash_code, hash_query) = match hash {
        Some(h) => match h.split_once('?') {
            Some((c, q)) => (Some(c), Some(q)),
            None => (Some(h), None),
        },
        None => (None, None),
    };
    let mut code = hash_code.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    let mut direct = Vec::new();
    for qs in [query, hash_query].into_iter().flatten() {
        for kv in qs.split('&') {
            if let Some(c) = kv.strip_prefix("code=") {
                if code.is_none() && !c.trim().is_empty() {
                    code = Some(c.trim().to_string());
                }
            } else if let Some(d) = kv.strip_prefix("d=").or_else(|| kv.strip_prefix("direct=")) {
                for part in d.split(',') {
                    if let Ok(sa) = part.trim().parse::<SocketAddr>() {
                        if !sa.ip().is_unspecified() {
                            let s = sa.to_string();
                            if !direct.contains(&s) {
                                direct.push(s);
                            }
                        }
                    }
                }
            }
        }
    }
    let id = host.trim_end_matches('/').to_ascii_lowercase();
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(Ticket { endpoint_id: id, code, direct })
}

pub fn format_ticket(endpoint_id: &str, code: &str) -> String {
    format!("hive://{endpoint_id}#{code}")
}

pub fn format_ticket_with_direct(endpoint_id: &str, code: &str, direct: &[String]) -> String {
    match direct.first().filter(|s| !s.is_empty()) {
        Some(d) => format!("hive://{endpoint_id}?d={d}#{code}"),
        None => format_ticket(endpoint_id, code),
    }
}

pub fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_multicast()
                && !(v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && (v6.segments()[0] & 0xfe00) != 0xfc00
                && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

fn clean_addrs(list: &[String]) -> Vec<String> {
    let mut global = Vec::new();
    let mut local = Vec::new();
    for raw in list {
        let Ok(sa) = raw.trim().parse::<SocketAddr>() else { continue };
        if sa.ip().is_unspecified() || sa.ip().is_loopback() || sa.port() == 0 {
            continue;
        }
        let s = sa.to_string();
        if is_global_ip(sa.ip()) {
            if !global.contains(&s) {
                global.push(s);
            }
        } else if !local.contains(&s) {
            local.push(s);
        }
    }
    global.extend(local);
    global.truncate(12);
    global
}

pub fn hints_path_for(key_path: Option<&Path>) -> PathBuf {
    if let Some(dir) = key_path.and_then(|p| p.parent()) {
        return dir.join("p2p-hints.json");
    }
    crate::conf_path("p2p-hints")
}

type HintsMap = HashMap<PathBuf, (Option<SystemTime>, u64, Value)>;
static HINTS_CACHE: OnceLock<Mutex<HintsMap>> = OnceLock::new();
fn hints_cache() -> &'static Mutex<HintsMap> { HINTS_CACHE.get_or_init(Default::default) }

fn hints_doc(path: &Path) -> Option<Value> {
    let Ok(meta) = std::fs::metadata(path) else { hints_cache().lock().unwrap().remove(path); return None; };
    let key = (meta.modified().ok(), meta.len());
    if let Some((m, l, doc)) = hints_cache().lock().unwrap().get(path) {
        if (*m, *l) == key { return Some(doc.clone()); }
    }
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    hints_cache().lock().unwrap().insert(path.to_path_buf(), (key.0, key.1, doc.clone()));
    Some(doc)
}

/// Persists cached direct UDP and Ed25519-pinned TLS socket addresses for `endpoint_id`.
pub fn save_hints(path: &Path, endpoint_id: &str, udp: &[String], tls: &[String]) {
    let id = endpoint_id.trim().to_ascii_lowercase();
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    let mut root = hints_doc(path).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let prev = root.get(&id).cloned().unwrap_or_else(|| json!({}));
    let mut all_udp = udp.to_vec();
    if let Some(arr) = prev["udp"].as_array() {
        all_udp.extend(arr.iter().filter_map(Value::as_str).map(String::from));
    }
    let mut all_tls = tls.to_vec();
    if let Some(arr) = prev["tls"].as_array() {
        all_tls.extend(arr.iter().filter_map(Value::as_str).map(String::from));
    }
    let (u, t) = (clean_addrs(&all_udp), clean_addrs(&all_tls));
    if u.is_empty() && t.is_empty() {
        return;
    }
    root[id] = json!({ "udp": u, "tls": t });
    if crate::write_private_atomic(path, root.to_string().as_bytes()).is_ok() {
        if let Ok(m) = std::fs::metadata(path) {
            hints_cache().lock().unwrap().insert(path.to_path_buf(), (m.modified().ok(), m.len(), root));
        }
    }
}

/// Loads cached `(udp_addrs, tls_addrs)` for `endpoint_id` (empty if none cached yet).
pub fn load_hints(path: &Path, endpoint_id: &str) -> (Vec<SocketAddr>, Vec<SocketAddr>) {
    let id = endpoint_id.trim().to_ascii_lowercase();
    let Some(root) = hints_doc(path) else {
        return (Vec::new(), Vec::new());
    };
    let parse = |k: &str| {
        root[&id][k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str()?.parse::<SocketAddr>().ok())
            .collect::<Vec<_>>()
    };
    (parse("udp"), parse("tls"))
}

fn could_be_pair_post(b: &[u8]) -> bool {
    const P: &[u8] = b"POST /api/pair";
    if b.len() <= P.len() { P.starts_with(b) } else { b.starts_with(P) && matches!(b[P.len()], b' ' | b'?') }
}

/// Injects `Authorization: Bearer <token>\r\n` on loopback `POST /api/pair` from browser extensions when absent.
pub fn inject_extension_pair_auth(req: &[u8], token: &str) -> Option<Vec<u8>> {
    let tok = token.trim();
    if tok.is_empty() || tok.bytes().any(|b| b == b'\r' || b == b'\n' || b.is_ascii_control()) || req.len() <= 14 || !could_be_pair_post(req) { return None; }
    let end = req.windows(4).position(|w| w == b"\r\n\r\n")?;
    let (mut origins, mut ext_ok) = (0usize, false);
    for (i, line) in std::str::from_utf8(&req[..end]).ok()?.split("\r\n").enumerate() {
        if line.contains('\r') || line.contains('\n') { return None; }
        let Some((k, v)) = (i > 0).then(|| line.split_once(':')).flatten().map(|(k, v)| (k.trim(), v.trim())) else { continue };
        if k.eq_ignore_ascii_case("authorization") { return None; }
        if k.eq_ignore_ascii_case("origin") {
            origins += 1;
            ext_ok = !v.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
                && ["safari-web-extension://", "chrome-extension://", "moz-extension://"].iter().any(|p| v.starts_with(p) && v.len() > p.len());
        }
    }
    if origins != 1 || !ext_ok { return None; }
    let auth = format!("Authorization: Bearer {tok}\r\n");
    Some([&req[..end + 2], auth.as_bytes(), &req[end + 2..]].concat())
}

#[cfg(feature = "p2p")]
mod runtime {
    use super::{clean_addrs, hints_path_for, is_global_ip, load_hints, ALPN};
    use iroh::{
        address_lookup::AddrFilter,
        endpoint::{presets, Connection, RecvStream, SendStream},
        protocol::{AcceptError, ProtocolHandler, Router},
        Endpoint, EndpointAddr, EndpointId, PublicKey, RelayMap, RelayMode, RelayUrl, SecretKey, Signature,
    };
    use iroh_mainline_address_lookup::DhtAddressLookup;
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
    use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error as TlsError, ServerConfig, SignatureScheme};
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener as StdTcpListener};
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::{oneshot, Mutex};
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    const ED25519_SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
    const ED25519_PKCS8_PREFIX: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];

    fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len() + 4);
        out.push(tag);
        if body.len() < 128 {
            out.push(body.len() as u8);
        } else if body.len() < 256 {
            out.push(0x81);
            out.push(body.len() as u8);
        } else {
            out.push(0x82);
            out.push((body.len() >> 8) as u8);
            out.push((body.len() & 0xff) as u8);
        }
        out.extend_from_slice(body);
        out
    }

    fn der_seq(parts: &[&[u8]]) -> Vec<u8> {
        let mut body = Vec::new();
        for p in parts {
            body.extend_from_slice(p);
        }
        der_tlv(0x30, &body)
    }

    fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(bytes.len() + 1);
        body.push(0);
        body.extend_from_slice(bytes);
        der_tlv(0x03, &body)
    }

    fn ed25519_cert_and_key(key: &SecretKey) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let oid_ed25519 = [0x06u8, 0x03, 0x2b, 0x65, 0x70];
        let alg = der_seq(&[&oid_ed25519]);
        let mut spki = Vec::with_capacity(44);
        spki.extend_from_slice(&ED25519_SPKI_PREFIX);
        spki.extend_from_slice(key.public().as_bytes());
        let cn = der_seq(&[&der_tlv(0x31, &der_seq(&[&[0x06, 0x03, 0x55, 0x04, 0x03], &der_tlv(0x0c, b"hive")]))]);
        let validity = der_seq(&[&der_tlv(0x18, b"20200101000000Z"), &der_tlv(0x18, b"20991231235959Z")]);
        let ver = der_tlv(0xa0, &der_tlv(0x02, &[2]));
        let serial = der_tlv(0x02, &[1]);
        let tbs = der_seq(&[&ver, &serial, &alg, &cn, &validity, &cn, &spki]);
        let sig = key.sign(&tbs).to_bytes();
        let cert = der_seq(&[&tbs, &alg, &der_bit_string(&sig)]);
        let mut pkcs8 = Vec::with_capacity(48);
        pkcs8.extend_from_slice(&ED25519_PKCS8_PREFIX);
        pkcs8.extend_from_slice(&key.to_bytes());
        (CertificateDer::from(cert), PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8)))
    }

    fn extract_ed25519_pubkey(der: &[u8]) -> Option<[u8; 32]> {
        let pos = der.windows(ED25519_SPKI_PREFIX.len()).position(|w| w == ED25519_SPKI_PREFIX)?;
        let start = pos + ED25519_SPKI_PREFIX.len();
        der.get(start..start + 32)?.try_into().ok()
    }

    fn verify_ed25519_tls13(
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
        pinned: Option<[u8; 32]>,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        if dss.scheme != SignatureScheme::ED25519 {
            return Err(TlsError::InvalidCertificate(CertificateError::BadSignature));
        }
        let pk_bytes = extract_ed25519_pubkey(cert.as_ref())
            .ok_or_else(|| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        if let Some(want) = pinned {
            if pk_bytes != want {
                return Err(TlsError::InvalidCertificate(CertificateError::NotValidForName));
            }
        }
        let pk = PublicKey::from_bytes(&pk_bytes)
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        let sig_bytes: [u8; 64] = dss
            .signature()
            .try_into()
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadSignature))?;
        pk.verify(message, &Signature::from_bytes(&sig_bytes))
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadSignature))?;
        Ok(HandshakeSignatureValid::assertion())
    }

    #[derive(Debug)]
    struct Ed25519ServerPin([u8; 32]);

    impl ServerCertVerifier for Ed25519ServerPin {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, TlsError> {
            let pk = extract_ed25519_pubkey(end_entity.as_ref())
                .ok_or_else(|| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
            if pk != self.0 {
                return Err(TlsError::InvalidCertificate(CertificateError::NotValidForName));
            }
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
            Err(TlsError::InvalidCertificate(CertificateError::BadSignature))
        }
        fn verify_tls13_signature(&self, msg: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
            verify_ed25519_tls13(msg, cert, dss, Some(self.0))
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![SignatureScheme::ED25519]
        }
    }

    #[derive(Debug)]
    struct Ed25519ClientAuth;

    impl ClientCertVerifier for Ed25519ClientAuth {
        fn root_hint_subjects(&self) -> &[DistinguishedName] {
            &[]
        }
        fn verify_client_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: UnixTime) -> Result<ClientCertVerified, TlsError> {
            let pk = extract_ed25519_pubkey(end_entity.as_ref())
                .ok_or_else(|| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
            PublicKey::from_bytes(&pk).map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
            Ok(ClientCertVerified::assertion())
        }
        fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
            Err(TlsError::InvalidCertificate(CertificateError::BadSignature))
        }
        fn verify_tls13_signature(&self, msg: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
            verify_ed25519_tls13(msg, cert, dss, None)
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![SignatureScheme::ED25519]
        }
    }

    fn tls_server_config(key: &SecretKey) -> Result<Arc<ServerConfig>, String> {
        let (cert, pk) = ed25519_cert_and_key(key);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .with_client_cert_verifier(Arc::new(Ed25519ClientAuth))
            .with_single_cert(vec![cert], pk)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    }

    fn tls_client_config(key: &SecretKey, expected_server: EndpointId) -> Result<Arc<ClientConfig>, String> {
        let (cert, pk) = ed25519_cert_and_key(key);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Ed25519ServerPin(*expected_server.as_bytes())))
            .with_client_auth_cert(vec![cert], pk)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    }

    async fn inspect_pair_prefix(local: &mut TcpStream) -> Vec<u8> {
        let mut probe = [0u8; 15];
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), local.peek(&mut probe)).await else { return Vec::new() };
        if n == 0 || !super::could_be_pair_post(&probe[..n]) { return Vec::new(); }
        let (mut buf, mut tmp, deadline) = (Vec::with_capacity(1024), [0u8; 2048], tokio::time::Instant::now() + Duration::from_secs(2));
        while buf.len() < 16 * 1024 {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() { break; }
            let want = tmp.len().min(16 * 1024 - buf.len());
            let Ok(Ok(k)) = tokio::time::timeout(rem, local.read(&mut tmp[..want])).await else { break };
            if k == 0 { break; }
            buf.extend_from_slice(&tmp[..k]);
            if !super::could_be_pair_post(&buf) || buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
        }
        crate::load("node").and_then(|c| super::inject_extension_pair_auth(&buf, &c.token)).unwrap_or(buf)
    }

    async fn pump(mut local: TcpStream, prefix: &[u8], mut send: SendStream, mut recv: RecvStream) {
        let (mut lr, mut lw) = local.split();
        let to_quic = async {
            if !prefix.is_empty() && send.write_all(prefix).await.is_err() { return; }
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

    async fn pump_duplex<A, B>(mut a: A, prefix: &[u8], mut b: B)
    where
        A: AsyncRead + AsyncWrite + Unpin,
        B: AsyncRead + AsyncWrite + Unpin,
    {
        if !prefix.is_empty() && (b.write_all(prefix).await.is_err() || b.flush().await.is_err()) { return; }
        let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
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
        let key = SecretKey::generate();
        crate::write_private_atomic(path, &key.to_bytes()).map_err(|e| e.to_string())?;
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
                    pump(local, &[], send, recv).await;
                });
            }
            Ok(())
        }
    }

    pub struct ServerHandle {
        pub endpoint_id: String,
        pub addr: EndpointAddr,
        pub tls_port: Option<u16>,
        endpoint: Endpoint,
        stop: Option<oneshot::Sender<()>>,
    }

    impl ServerHandle {
        /// Returns live `(udp_addrs, tls_addrs)` preferring globally routable IPs first (plus optional `HIVE_PUBLIC_IP`).
        pub fn direct_hints(&self) -> (Vec<String>, Vec<String>) {
            let mut udp = Vec::new();
            let mut ips: Vec<IpAddr> = Vec::new();
            if let Ok(raw) = std::env::var("HIVE_PUBLIC_IP") {
                for part in raw.split(',') {
                    if let Ok(ip) = part.trim().parse::<IpAddr>() {
                        if !ips.contains(&ip) {
                            ips.push(ip);
                        }
                    }
                }
            }
            let mut udp_port = None;
            for sa in self.endpoint.addr().ip_addrs() {
                if sa.ip().is_loopback() || sa.ip().is_unspecified() {
                    continue;
                }
                if udp_port.is_none() {
                    udp_port = Some(sa.port());
                }
                if !ips.contains(&sa.ip()) {
                    ips.push(sa.ip());
                }
                udp.push(sa.to_string());
            }
            if let Some(up) = udp_port {
                for &ip in &ips {
                    if is_global_ip(ip) {
                        udp.push(SocketAddr::new(ip, up).to_string());
                    }
                }
            }
            let tls: Vec<String> = match self.tls_port {
                Some(tp) => ips.into_iter().map(|ip| SocketAddr::new(ip, tp).to_string()).collect(),
                None => Vec::new(),
            };
            (clean_addrs(&udp), clean_addrs(&tls))
        }
    }

    impl Drop for ServerHandle {
        fn drop(&mut self) {
            if let Some(tx) = self.stop.take() {
                let _ = tx.send(());
            }
        }
    }

    fn endpoint_builder(publish_direct: bool) -> iroh::endpoint::Builder {
        let mut b = Endpoint::builder(presets::N0);
        if !cfg!(test) {
            let dht = if publish_direct {
                DhtAddressLookup::builder().addr_filter(AddrFilter::unfiltered())
            } else {
                DhtAddressLookup::builder().no_publish()
            };
            b = b.address_lookup(dht);
        }
        if let Ok(raw) = std::env::var("HIVE_RELAY_URL") {
            let urls: Vec<RelayUrl> = raw.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if !urls.is_empty() {
                b = b.relay_mode(RelayMode::Custom(RelayMap::from_iter(urls)));
            }
        }
        b
    }

    async fn bind_server_endpoint(key: SecretKey) -> Result<Endpoint, String> {
        let ports: Vec<u16> = if cfg!(test) {
            vec![0]
        } else if let Ok(p) = std::env::var("HIVE_P2P_PORT").and_then(|s| s.trim().parse::<u16>().map_err(|_| std::env::VarError::NotPresent)) {
            vec![p, 0]
        } else {
            vec![443, 41641, 0]
        };
        let mut last_err = String::new();
        for port in ports {
            let mut b = endpoint_builder(true).secret_key(key.clone()).alpns(vec![ALPN.to_vec()]);
            if port > 0 {
                if let Ok(bound) = b.bind_addr(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)) {
                    b = bound;
                } else {
                    continue;
                }
            }
            match b.bind().await {
                Ok(ep) => return Ok(ep),
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(if last_err.is_empty() { "Couldn't bind Hive P2P endpoint.".into() } else { last_err })
    }

    fn bind_direct_tls_listener(explicit: Option<&str>) -> Option<StdTcpListener> {
        let target = match explicit {
            Some("off") => return None,
            Some(a) => a.to_string(),
            None => match std::env::var("HIVE_TLS_ADDR") {
                Ok(v) if v.trim().eq_ignore_ascii_case("off") => return None,
                Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
                _ if cfg!(test) => "127.0.0.1:0".to_string(),
                _ => "0.0.0.0:443".to_string(),
            },
        };
        let l = StdTcpListener::bind(&target).ok()?;
        l.set_nonblocking(true).ok()?;
        Some(l)
    }

    /// Starts the server-side Iroh endpoint + optional direct Ed25519-pinned TLS-443 fallback listener.
    pub fn start_server(
        key_path: PathBuf,
        bridge_addr: SocketAddr,
        bridge_secret: String,
    ) -> Result<ServerHandle, String> {
        start_server_with_tls(key_path, bridge_addr, bridge_secret, None)
    }

    pub fn start_server_with_tls(
        key_path: PathBuf,
        bridge_addr: SocketAddr,
        bridge_secret: String,
        tls_bind: Option<&str>,
    ) -> Result<ServerHandle, String> {
        let key = load_or_create_key(&key_path)?;
        let tls_cfg = tls_server_config(&key).ok();
        let tls_std = tls_cfg.as_ref().and_then(|_| bind_direct_tls_listener(tls_bind));
        let tls_port = tls_std.as_ref().and_then(|l| l.local_addr().ok()).map(|a| a.port());
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(String, EndpointAddr, Endpoint), String>>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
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
                    let ep = match bind_server_endpoint(key).await {
                        Ok(ep) => ep,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    let id = ep.id().to_string();
                    let ep_handle = ep.clone();
                    let router = Router::builder(ep)
                        .accept(ALPN, BridgeHandler { bridge_addr, bridge_secret: bridge_secret.clone() })
                        .spawn();
                    let addr = router.endpoint().addr();
                    let tls_task = match (tls_std, tls_cfg) {
                        (Some(std_l), Some(cfg)) => TcpListener::from_std(std_l).ok().map(|listener| {
                            let acceptor = TlsAcceptor::from(cfg);
                            let secret = bridge_secret.clone();
                            tokio::spawn(async move {
                                while let Ok((tcp, _)) = listener.accept().await {
                                    let acceptor = acceptor.clone();
                                    let secret = secret.clone();
                                    tokio::spawn(async move {
                                        let Ok(Ok(tls)) = tokio::time::timeout(Duration::from_secs(15), acceptor.accept(tcp)).await else { return };
                                        let Some(certs) = tls.get_ref().1.peer_certificates() else { return };
                                        let Some(pk) = certs.first().and_then(|c| extract_ed25519_pubkey(c.as_ref())) else { return };
                                        let Ok(remote_id) = EndpointId::from_bytes(&pk) else { return };
                                        let Ok(mut local) = TcpStream::connect(bridge_addr).await else { return };
                                        let header = format!("IROH {secret} {remote_id}\n");
                                        if local.write_all(header.as_bytes()).await.is_err() {
                                            return;
                                        }
                                        pump_duplex(local, &[], tls).await;
                                    });
                                }
                            })
                        }),
                        _ => None,
                    };
                    let _ = ready_tx.send(Ok((id, addr, ep_handle)));
                    let _ = (&mut stop_rx).await;
                    if let Some(t) = tls_task {
                        t.abort();
                    }
                    let _ = router.shutdown().await;
                });
            })
            .map_err(|e| e.to_string())?;
        let (endpoint_id, addr, endpoint) = ready_rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Timed out starting Hive P2P endpoint.".to_string())??;
        Ok(ServerHandle { endpoint_id, addr, tls_port, endpoint, stop: Some(stop_tx) })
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

    async fn open_iroh_stream(
        ep: &Endpoint,
        remote: &EndpointAddr,
        slot: &Mutex<Option<Connection>>,
        connect_timeout: Option<Duration>,
    ) -> Result<(SendStream, RecvStream), String> {
        for attempt in 0..2 {
            let (conn, reused) = {
                let mut guard = slot.lock().await;
                let reuse = guard.as_ref().filter(|c| c.close_reason().is_none()).cloned();
                if let Some(c) = reuse {
                    (c, true)
                } else {
                    let dial = ep.connect(remote.clone(), ALPN);
                    let c = match connect_timeout {
                        Some(limit) => tokio::time::timeout(limit, dial)
                            .await
                            .map_err(|_| "Iroh P2P timed out (Wi-Fi may be blocking *.iroh.link relays or UDP)".to_string())?
                            .map_err(|e| format!("P2P connect failed: {e}"))?,
                        None => dial.await.map_err(|e| format!("P2P connect failed: {e}"))?,
                    };
                    *guard = Some(c.clone());
                    (c, false)
                }
            };
            let open = if reused {
                match tokio::time::timeout(Duration::from_secs(2), conn.open_bi()).await {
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

    async fn connect_direct_tls(
        cfg: &Arc<ClientConfig>,
        addrs: &[SocketAddr],
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
        let connector = TlsConnector::from(cfg.clone());
        let mut last_err = String::from("no direct TLS addresses cached");
        for &addr in addrs {
            let sni = ServerName::try_from("hive.internal").map_err(|e| e.to_string())?;
            let step = async {
                let tcp = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
                connector.connect(sni, tcp).await.map_err(|e| e.to_string())
            };
            match tokio::time::timeout(Duration::from_secs(4), step).await {
                Ok(Ok(tls)) => return Ok(tls),
                Ok(Err(e)) => last_err = format!("{addr}: {e}"),
                Err(_) => last_err = format!("{addr}: timed out"),
            }
        }
        Err(format!("Direct TLS-443 fallback failed ({last_err})"))
    }

    /// Binds a local loopback TCP listener (`listen_addr`) that forwards each connection over Iroh QUIC
    /// (with cached direct UDP addrs + automatic Ed25519-pinned direct TLS-443 fallback) to `remote_id`.
    pub fn start_proxy(
        key_path: Option<PathBuf>,
        remote_id: &str,
        listen_addr: &str,
    ) -> Result<ProxyHandle, String> {
        let hints_file = hints_path_for(key_path.as_deref());
        let (clean_id, ticket_direct) = match super::parse_ticket(remote_id) {
            Some(t) => (t.endpoint_id, t.direct),
            None => (remote_id.trim().to_string(), Vec::new()),
        };
        if !ticket_direct.is_empty() {
            super::save_hints(&hints_file, &clean_id, &ticket_direct, &ticket_direct);
        }
        let remote: EndpointId = clean_id
            .parse()
            .map_err(|e| format!("Invalid Hive server ID: {e}"))?;
        start_proxy_with_hints(key_path, EndpointAddr::new(remote), Some(hints_file), Vec::new(), listen_addr)
    }

    pub fn start_proxy_addr(
        key_path: Option<PathBuf>,
        remote: EndpointAddr,
        listen_addr: &str,
    ) -> Result<ProxyHandle, String> {
        let hints_file = hints_path_for(key_path.as_deref());
        start_proxy_with_hints(key_path, remote, Some(hints_file), Vec::new(), listen_addr)
    }

    pub fn start_proxy_with_hints(
        key_path: Option<PathBuf>,
        remote: EndpointAddr,
        hints_file: Option<PathBuf>,
        extra_tls: Vec<SocketAddr>,
        listen_addr: &str,
    ) -> Result<ProxyHandle, String> {
        let key = match key_path {
            Some(p) => load_or_create_key(&p)?,
            None => SecretKey::generate(),
        };
        let tls_cfg = tls_client_config(&key, remote.id).ok();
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
                    let ep = match endpoint_builder(false).secret_key(key).bind().await {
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
                    let prefer_tls_until = Arc::new(Mutex::new(None::<Instant>));
                    let remote_id_str = remote.id.to_string();
                    loop {
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            accepted = listener.accept() => {
                                let Ok((mut local, peer)) = accepted else { break };
                                let ep = ep.clone();
                                let slot = slot.clone();
                                let prefer_tls = prefer_tls_until.clone();
                                let tls_cfg = tls_cfg.clone();
                                let mut target = remote.clone();
                                let mut tls_addrs = extra_tls.clone();
                                if let Some(ref hf) = hints_file {
                                    let (udp_h, tls_h) = load_hints(hf, &remote_id_str);
                                    for sa in udp_h {
                                        target = target.with_ip_addr(sa);
                                    }
                                    for sa in tls_h {
                                        if !tls_addrs.contains(&sa) {
                                            tls_addrs.push(sa);
                                        }
                                    }
                                }
                                tokio::spawn(async move {
                                    let prefix = if peer.ip().is_loopback() { inspect_pair_prefix(&mut local).await } else { Vec::new() };
                                    let use_tls_first = !tls_addrs.is_empty()
                                        && tls_cfg.is_some()
                                        && prefer_tls.lock().await.is_some_and(|t| Instant::now() < t);
                                    if use_tls_first {
                                        if let Some(ref cfg) = tls_cfg {
                                            if let Ok(tls) = connect_direct_tls(cfg, &tls_addrs).await {
                                                pump_duplex(local, &prefix, tls).await;
                                                return;
                                            }
                                            *prefer_tls.lock().await = None;
                                        }
                                    }
                                    let timeout = (!tls_addrs.is_empty() && tls_cfg.is_some()).then(|| Duration::from_secs(3));
                                    match open_iroh_stream(&ep, &target, &slot, timeout).await {
                                        Ok((send, recv)) => pump(local, &prefix, send, recv).await,
                                        Err(iroh_err) => {
                                            if let (Some(ref cfg), false) = (&tls_cfg, tls_addrs.is_empty()) {
                                                match connect_direct_tls(cfg, &tls_addrs).await {
                                                    Ok(tls) => {
                                                        *prefer_tls.lock().await = Some(Instant::now() + Duration::from_secs(60));
                                                        pump_duplex(local, &prefix, tls).await;
                                                        return;
                                                    }
                                                    Err(tls_err) => {
                                                        eprintln!("hive-p2p: {iroh_err}; {tls_err}");
                                                        return;
                                                    }
                                                }
                                            }
                                            eprintln!("hive-p2p: {iroh_err}");
                                        }
                                    }
                                });
                            }
                        }
                    }
                    ep.close().await;
                });
            })
            .map_err(|e| e.to_string())?;
        ready_rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Timed out starting Hive P2P proxy.".to_string())??;
        Ok(ProxyHandle { port, stop: Some(stop_tx) })
    }
}

#[cfg(feature = "p2p")]
pub use runtime::{
    load_or_create_key, start_proxy, start_proxy_addr, start_proxy_with_hints, start_server, start_server_with_tls,
    ProxyHandle, ServerHandle,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pairing_tickets_and_peer_addresses() {
        let id = "a".repeat(64);
        assert_eq!(
            parse_ticket(&format!("hive://{id}#secret123")),
            Some(Ticket { endpoint_id: id.clone(), code: Some("secret123".into()), direct: vec![] })
        );
        assert_eq!(
            parse_ticket(&format!("hive://{id}?d=203.0.113.10:443#secret123")),
            Some(Ticket {
                endpoint_id: id.clone(),
                code: Some("secret123".into()),
                direct: vec!["203.0.113.10:443".into()],
            })
        );
        assert_eq!(
            parse_ticket(&format!("hive://{id}?code=abc&d=1.2.3.4:443")),
            Some(Ticket {
                endpoint_id: id.clone(),
                code: Some("abc".into()),
                direct: vec!["1.2.3.4:443".into()],
            })
        );
        assert_eq!(
            parse_ticket(&format!("iroh://{}", id.to_uppercase())),
            Some(Ticket { endpoint_id: id.clone(), code: None, direct: vec![] })
        );
        assert_eq!(parse_ticket(&id), Some(Ticket { endpoint_id: id, code: None, direct: vec![] }));
        assert_eq!(parse_ticket("http://127.0.0.1:8790"), None);
        assert_eq!(parse_ticket("hive://short#code"), None);
    }

    #[test]
    fn hints_are_saved_privately_and_reloaded_when_updated() {
        let dir = std::env::temp_dir().join(format!("hive-p2p-hints-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("p2p-hints.json");
        let id = "b".repeat(64);
        save_hints(&path, &id, &["1.2.3.4:443".into()], &["1.2.3.4:8443".into()]);
        assert_eq!(load_hints(&path, &id), (vec!["1.2.3.4:443".parse().unwrap()], vec!["1.2.3.4:8443".parse().unwrap()]));
        save_hints(&path, &id, &["5.6.7.8:443".into()], &[]);
        let (udp, tls) = load_hints(&path, &id);
        assert!(udp.contains(&"5.6.7.8:443".parse().unwrap()) && tls.contains(&"1.2.3.4:8443".parse().unwrap()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn injects_extension_pair_auth_only_for_extension_origins() {
        for origin in ["safari-web-extension://A1-B2", "chrome-extension://abcdef", "moz-extension://12-34"] {
            let req = format!("POST /api/pair HTTP/1.1\r\nHost: 127.0.0.1:8791\r\nOrigin: {origin}\r\n\r\n{{\"kind\":\"browser\"}}");
            assert!(String::from_utf8(inject_extension_pair_auth(req.as_bytes(), "desk-tok").unwrap()).unwrap().ends_with(&format!("Origin: {origin}\r\nAuthorization: Bearer desk-tok\r\n\r\n{{\"kind\":\"browser\"}}")));
        }
        assert!(String::from_utf8(inject_extension_pair_auth(b"POST /api/pair?x=1 HTTP/1.1\r\norigin: safari-web-extension://abc\r\n\r\n{}", "t").unwrap()).unwrap().contains("Authorization: Bearer t\r\n\r\n{}"));
        for bad in ["POST /api/pair HTTP/1.1\r\nOrigin: https://evil.example\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nOrigin: http://127.0.0.1:8791\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nHost: 127.0.0.1:8791\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nOrigin: chrome-extension://\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nOrigin: https://evil.example\r\nOrigin: chrome-extension://x\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nOrigin: chrome-extension://x\r\nAuthorization: Bearer old\r\n\r\n{}", "GET /api/pair HTTP/1.1\r\nOrigin: chrome-extension://x\r\n\r\n", "POST /api/pair/sub HTTP/1.1\r\nOrigin: chrome-extension://x\r\n\r\n{}", "POST /api/requests HTTP/1.1\r\nOrigin: chrome-extension://x\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nX-A: 1\nOrigin: chrome-extension://x\r\n\r\n{}", "POST /api/pair HTTP/1.1\r\nOrigin: chrome-extension://x\r\n"] {
            assert_eq!(inject_extension_pair_auth(bad.as_bytes(), "desk-tok"), None, "rejected: {bad:?}");
        }
        assert_eq!((inject_extension_pair_auth(b"POST /api/pair HTTP/1.1\r\nOrigin: safari-web-extension://a\r\n\r\n{}", ""), inject_extension_pair_auth(b"POST /api/pair HTTP/1.1\r\nOrigin: safari-web-extension://a\r\n\r\n{}", "a\r\nb")), (None, None));
    }

    #[cfg(feature = "p2p")]
    fn start_test_bridge(
        tag: &str,
        secret: &str,
        payload: &'static [u8],
        reply_prefix: &'static str,
    ) -> (PathBuf, SocketAddr, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let tmp = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bridge = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let bridge_addr = bridge.local_addr().unwrap();
        let expected_secret = secret.to_string();
        let srv_thread = std::thread::spawn(move || {
            let (mut stream, _) = bridge.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let mut body = vec![0u8; payload.len()];
            reader.read_exact(&mut body).unwrap();
            assert!(header.starts_with(&format!("IROH {expected_secret} ")), "bad header: {header}");
            let peer_id = header.split_whitespace().nth(2).unwrap().to_string();
            assert_eq!(peer_id.len(), 64);
            assert_eq!(body.as_slice(), payload);
            stream.write_all(format!("{reply_prefix}:{peer_id}").as_bytes()).unwrap();
            stream.flush().unwrap();
        });
        (tmp, bridge_addr, srv_thread)
    }

    #[cfg(feature = "p2p")]
    #[test]
    fn bridges_tcp_streams_over_iroh_quic_with_authenticated_peer_header() {
        use std::io::{Read, Write};
        let (tmp, bridge_addr, srv_thread) = start_test_bridge("p2p-test", "bridge-test-secret", b"hello", "pong");
        let srv = start_server(tmp.join("server.key"), bridge_addr, "bridge-test-secret".into()).unwrap();
        let proxy = start_proxy_addr(Some(tmp.join("client.key")), srv.addr.clone(), "127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        client.write_all(b"hello").unwrap();
        client.flush().unwrap();
        let _ = client.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("pong:") && resp.len() == 5 + 64, "unexpected resp: {resp}");
        srv_thread.join().unwrap();
        drop((proxy, srv));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "p2p")]
    #[test]
    fn direct_tls_fallback_bridges_with_ed25519_pinning_without_iroh_relay() {
        use std::io::{Read, Write};
        let (tmp, bridge_addr, srv_thread) = start_test_bridge("tls-fallback", "tls-fallback-secret", b"ping", "tls");
        let srv = start_server_with_tls(tmp.join("server.key"), bridge_addr, "tls-fallback-secret".into(), Some("127.0.0.1:0")).unwrap();
        let tls_port = srv.tls_port.expect("direct TLS listener must bind");
        // Dial with ONLY the EndpointId + direct TLS socket: verifies Ed25519-pinned direct TLS-443 fallback without relay.
        let tls_addr: SocketAddr = format!("127.0.0.1:{tls_port}").parse().unwrap();
        let proxy = start_proxy_with_hints(Some(tmp.join("client.key")), iroh::EndpointAddr::new(srv.addr.id), None, vec![tls_addr], "127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        client.write_all(b"ping").unwrap();
        client.flush().unwrap();
        let _ = client.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("tls:") && resp.len() == 4 + 64, "unexpected tls fallback resp: {resp}");
        srv_thread.join().unwrap();

        // Wrong pinned EndpointId MUST be rejected by Ed25519 TLS pinning!
        let wrong_id = load_or_create_key(&tmp.join("wrong.key")).unwrap().public();
        let bad_proxy = start_proxy_with_hints(Some(tmp.join("client.key")), iroh::EndpointAddr::new(wrong_id), None, vec![tls_addr], "127.0.0.1:0").unwrap();
        let mut bad_client = std::net::TcpStream::connect(("127.0.0.1", bad_proxy.port)).unwrap();
        bad_client.write_all(b"ping").unwrap();
        let _ = bad_client.shutdown(std::net::Shutdown::Write);
        let mut bad_resp = String::new();
        let _ = bad_client.read_to_string(&mut bad_resp);
        assert!(bad_resp.is_empty(), "wrong EndpointId must be rejected, got: {bad_resp}");

        drop((bad_proxy, proxy, srv));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
