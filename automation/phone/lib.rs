//! iPhone node driver (hosted inside hive-server): WebSocket relay, WDA tools, pairing identity store, OTA updates.
use hive_protocol::{n, s, tool};
pub use link::{accept, connected, device, device_bridge, on_change, set_on_change};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub const SITE: &str = "https://hive-releases.pages.dev";
pub const SITE_FALLBACK: &str = "https://agenticaiuw.github.io/hive";
pub const REGISTER: &str = "https://hive-releases.pages.dev/";

fn tools() -> Vec<Value> {
    let mut t = vec![
        tool("phone_unlock", "Unlock iPhone with saved passcode (blind-typed).", json!({}), &[]),
        tool("phone_screenshot", "See the iPhone screen (x/y pixels).", json!({}), &[]),
        tool("phone_input", "Interact with iPhone: read(query?,bundle_id?) for fast UI tree, tap(index|x,y|taps), swipe(x,y,to_x,to_y), type(index?,text,bundle_id?), or home. Always use type (or taps batch) instead of tapping keyboard keys one by one.",
            json!({"action":s("read|tap|swipe|type|home"),"query":s("filter (read)"),"bundle_id":s("optional foreground app bundle id for read/type"),"index":n("element index"),"x":n("x"),"y":n("y"),"taps":{"type":"array","items":{"type":"object","properties":{"x":n("x"),"y":n("y")}}},"to_x":n("end x"),"to_y":n("end y"),"text":s("text"),"screenshot":{"type":"boolean"}}), &["action"]),
        tool("phone_open_app", "Open iPhone app by bundle_id.", json!({"bundle_id":s("bundle id"),"screenshot":{"type":"boolean"}}), &["bundle_id"]),
    ];
    for x in &mut t {
        x["lock"] = json!("touch");
        x["timeout"] = json!(180);
    }
    t
}

pub fn start(state: PathBuf, conf: hive_protocol::Conf) {
    std::thread::spawn(move || {
        let p = phone::Phone::new(state);
        hive_protocol::run(
            conf,
            hive_protocol::Node {
                kind: "phone",
                name: "iPhone".into(),
                package: "",
                tools: tools(),
                notes: "The owner's iPhone: phone_* tools.".into(),
            },
            move |t, a| p.call(t, a),
        )
    });
}

pub fn listing(udid: &str) -> String {
    let u = udid.trim().replace('-', "").to_ascii_uppercase();
    ring::digest::digest(&ring::digest::SHA256, u.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn release() -> Value {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((_, v)) = last.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(600)) {
        return v.clone();
    }
    let v = [SITE, SITE_FALLBACK]
        .iter()
        .find_map(|base| {
            ureq::get(&format!("{base}/phone.json"))
                .timeout(Duration::from_secs(20))
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .filter(|v| v["install"].as_str().is_some())
        })
        .unwrap_or(Value::Null);
    *last = Some((Instant::now(), v.clone()));
    v
}

pub fn update(version: &str, build: u64) -> Option<String> {
    if version.len() < 7 {
        return None;
    }
    published_update(&release(), version, build)
}

fn published_update(r: &Value, version: &str, build: u64) -> Option<String> {
    if version.len() < 7 || (build > 0 && r["build"].as_u64().unwrap_or(0) <= build) {
        return None;
    }
    let (want, link) = (r["version"].as_str()?, r["install"].as_str()?);
    (want.len() >= 7 && !want.starts_with(version) && !version.starts_with(want)).then(|| link.into())
}

pub fn seen(state: &Path, udid: &str) {
    let f = state.join("iphones");
    let known = std::fs::read_to_string(&f).unwrap_or_default();
    if bootstrap::valid(udid) && !known.lines().any(|l| l == udid) {
        std::fs::write(&f, format!("{known}{udid}\n")).ok();
    }
}

pub fn status(state: &Path) -> Value {
    let r = release();
    let listed = r["devices"].as_array().cloned().unwrap_or_default();
    let known = std::fs::read_to_string(state.join("iphones")).unwrap_or_default();
    let unreg: Vec<&str> = known.lines().filter(|u| !listed.contains(&json!(listing(u)))).collect();
    json!({"connected":link::connected(),"passcode":state.join(phone::PASSCODE).exists(),"paused":state.join(phone::PAUSED).exists(),"unregistered":unreg,"register":REGISTER,"install":r["install"]})
}

pub fn save_passcode(state: &Path, passcode: &str) -> Result<(), String> {
    std::fs::remove_file(state.join(phone::PAUSED)).ok();
    if passcode.is_empty() {
        std::fs::remove_file(state.join(phone::PASSCODE)).ok();
        return Ok(());
    }
    if !(4..=32).contains(&passcode.len()) || !passcode.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return Err("That isn't a passcode.".into());
    }
    let dev = phone::wda("/wda/device/info", "GET", None, phone::TIMEOUT_ACTION).map_err(|_| "Open Hive Phone on the iPhone first.")?;
    hive_protocol::write_private_atomic(
        &state.join(phone::PASSCODE),
        json!({"device":dev["value"]["uuid"],"passcode":passcode}).to_string().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

mod link {
    use serde_json::{json, Value};
    use std::{
        collections::HashMap,
        io::{ErrorKind, Read, Write},
        net::TcpStream,
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc::{channel, RecvTimeoutError, Sender},
            Arc, Mutex,
        },
        time::{Duration, Instant},
    };

    const PING_INTERVAL: Duration = Duration::from_secs(12);
    const STALE_TIMEOUT: Duration = Duration::from_secs(28);

    struct Link {
        id: u64,
        out: Sender<String>,
        pending: HashMap<u64, Sender<(u16, String)>>,
        chunks: HashMap<u64, (u16, usize, Vec<Option<String>>)>,
        last_rx: Instant,
        rx_seq: u64,
        stale_after: Duration,
    }
    impl Link {
        fn new(id: u64, out: Sender<String>, stale_after: Duration) -> Self {
            Self { id, out, pending: HashMap::new(), chunks: HashMap::new(), last_rx: Instant::now(), rx_seq: 0, stale_after }
        }
        fn stale(&self) -> bool { self.last_rx.elapsed() > self.stale_after }
    }
    static LINK: Mutex<Option<Link>> = Mutex::new(None);
    static ON_CHANGE: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    type ChangeHook = Arc<dyn Fn(bool) -> bool + Send + Sync>;
    static HOOKS: Mutex<Vec<(u64, ChangeHook)>> = Mutex::new(Vec::new());
    #[cfg(test)]
    pub(crate) static TEST_GUARD: Mutex<()> = Mutex::new(());

    pub fn set_on_change(cb: Arc<dyn Fn() + Send + Sync>) { *ON_CHANGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(cb); }

    /// Registers a connect/disconnect listener; returning `false` prunes dropped listeners.
    pub fn on_change(f: impl Fn(bool) -> bool + Send + Sync + 'static) {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        HOOKS.lock().unwrap_or_else(|e| e.into_inner()).push((id, Arc::new(f)));
    }

    fn notify_change(live: bool) {
        if let Some(cb) = ON_CHANGE.lock().unwrap_or_else(|e| e.into_inner()).clone() { cb(); }
        let hooks = HOOKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if hooks.is_empty() { return; }
        let mut dead = Vec::new();
        for (id, f) in hooks {
            if !f(live) { dead.push(id); }
        }
        if !dead.is_empty() {
            HOOKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| !dead.contains(id));
        }
    }

    fn log_connect(transport: &str, me: u64, version: &str, build: u64) {
        let ver = if version.trim().is_empty() { "unknown" } else { version.trim() };
        eprintln!("phone ws: {transport} connected (id={me}, version={ver}, build={build})");
    }

    fn log_disconnect(me: u64, reason: &str) {
        eprintln!("phone ws: disconnected (id={me}, reason={reason})");
    }

    fn touch_rx(me: u64) {
        if let Some(l) = LINK.lock().unwrap().as_mut().filter(|l| l.id == me) {
            l.last_rx = Instant::now();
            l.rx_seq = l.rx_seq.wrapping_add(1);
        }
    }
    fn fresh(me: u64) -> bool {
        let (alive, evicted) = {
            let mut g = LINK.lock().unwrap();
            let ev = g.as_ref().is_some_and(|l| l.id == me && l.stale());
            if ev { *g = None; }
            (g.as_ref().is_some_and(|l| l.id == me), ev)
        };
        if evicted {
            log_disconnect(me, "stale_timeout");
            notify_change(false);
        }
        alive
    }
    fn clear_if(me: u64, reason: &str) {
        let cleared = {
            let mut g = LINK.lock().unwrap();
            if g.as_ref().is_some_and(|l| l.id == me) { *g = None; true } else { false }
        };
        if cleared {
            log_disconnect(me, reason);
            notify_change(false);
        }
    }
    fn send_to(me: u64, msg: String) -> bool { LINK.lock().unwrap().as_ref().filter(|l| l.id == me).is_some_and(|l| l.out.send(msg).is_ok()) }
    pub fn connected() -> bool {
        let (ok, evicted) = {
            let mut g = LINK.lock().unwrap();
            let ev = g.as_ref().filter(|l| l.stale()).map(|l| l.id);
            if ev.is_some() { *g = None; }
            (g.is_some(), ev)
        };
        if let Some(id) = evicted {
            log_disconnect(id, "stale_timeout");
            notify_change(false);
        }
        ok
    }

    pub fn accept(key: &str) -> String {
        hive_protocol::b64::encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", key.trim()).as_bytes(),
            )
            .as_ref(),
        )
    }

    #[cfg(test)]
    pub fn call(method: &str, path: &str, body: &str, secs: u64) -> Result<(u16, String), String> {
        call_timeout(method, path, body, Duration::from_secs(secs))
    }

    pub(crate) fn call_timeout(method: &str, path: &str, body: &str, timeout: Duration) -> Result<(u16, String), String> {
        let ((tx, rx), id) = (channel(), NEXT.fetch_add(1, Ordering::Relaxed));
        let mut stale_evicted = None;
        let mut closed_evicted = None;
        let prep = {
            let mut g = LINK.lock().unwrap();
            if let Some(lid) = g.as_ref().filter(|l| l.stale()).map(|l| l.id) {
                *g = None;
                stale_evicted = Some(lid);
            }
            match g.as_mut() {
                None => Err("phone offline: Hive Phone isn't connected".to_string()),
                Some(l) if l.pending.len() >= 4 => Err("the phone is busy".to_string()),
                Some(l) => {
                    let (lid, seq) = (l.id, l.rx_seq);
                    l.pending.insert(id, tx);
                    if l.out.send(json!({"id":id.to_string(),"method":method,"path":path,"body":body}).to_string()).is_err() {
                        *g = None;
                        closed_evicted = Some(lid);
                        Err("phone disconnected".to_string())
                    } else {
                        Ok((lid, seq))
                    }
                }
            }
        };
        if let Some(lid) = stale_evicted { log_disconnect(lid, "stale_timeout"); notify_change(false); }
        if let Some(lid) = closed_evicted { log_disconnect(lid, "closed"); notify_change(false); }
        let (link_id, rx_before) = prep?;
        match rx.recv_timeout(timeout) {
            Ok(v) => Ok(v),
            Err(RecvTimeoutError::Timeout) => {
                let evicted = {
                    let mut g = LINK.lock().unwrap();
                    let mut ev = false;
                    if let Some(l) = g.as_mut().filter(|l| l.id == link_id) {
                        l.pending.remove(&id);
                        l.chunks.remove(&id);
                        if l.rx_seq == rx_before { *g = None; ev = true; }
                    }
                    ev
                };
                if evicted {
                    log_disconnect(link_id, "unresponsive_timeout");
                    notify_change(false);
                }
                Err(if evicted { "phone unresponsive: timed out with no response" } else { "phone request timed out" }.into())
            }
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(l) = LINK.lock().unwrap().as_mut().filter(|l| l.id == link_id) { l.pending.remove(&id); l.chunks.remove(&id); }
                Err("phone disconnected".into())
            }
        }
    }

    fn spawn_update_check(me: u64, version: String, build: u64) {
        std::thread::spawn(move || {
            let mut told = None;
            while LINK.lock().unwrap().as_ref().is_some_and(|l| l.id == me) {
                let link = crate::update(&version, build);
                if told.as_ref() != Some(&link) {
                    if !send_to(me, json!({"update":link}).to_string()) { break; }
                    told = Some(link);
                }
                std::thread::sleep(Duration::from_secs(60));
            }
        });
    }

    pub fn device(conn: TcpStream, version: String, build: u64) {
        device_with_timeouts(conn, version, build, PING_INTERVAL, STALE_TIMEOUT);
    }

    pub(crate) fn device_with_timeouts(mut conn: TcpStream, version: String, build: u64, ping_every: Duration, stale_after: Duration) {
        let (me, (out, rx)) = (NEXT.fetch_add(1, Ordering::Relaxed), channel::<String>());
        *LINK.lock().unwrap() = Some(Link::new(me, out, stale_after));
        log_connect("device", me, &version, build);
        notify_change(true);
        spawn_update_check(me, version, build);
        conn.set_read_timeout(Some(Duration::from_millis(25))).ok();
        conn.set_write_timeout(Some(Duration::from_secs(5))).ok();
        let (mut buf, mut msg, mut last_ping, mut chunk) = (Vec::new(), Vec::new(), Instant::now(), vec![0u8; 64 << 10]);
        let _ = (|| -> Result<(), String> {
            while fresh(me) {
                while let Ok(t) = rx.try_recv() { frame(&mut conn, 1, t.as_bytes()).map_err(|e| e.to_string())?; }
                if last_ping.elapsed() >= ping_every {
                    frame(&mut conn, 9, b"hb").map_err(|e| e.to_string())?;
                    last_ping = Instant::now();
                }
                match conn.read(&mut chunk) {
                    Ok(0) => return Err("closed".into()),
                    Ok(n) => { buf.extend_from_slice(&chunk[..n]); touch_rx(me); }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(e) => return Err(e.to_string()),
                }
                while let Some((fin, op, p, used)) = parse(&buf)? {
                    buf.drain(..used);
                    match op {
                        0..=2 => { msg.extend_from_slice(&p); if fin { handle_inbound(me, &msg); msg.clear(); } }
                        8 => return Ok(()),
                        9 => frame(&mut conn, 10, &p).map_err(|e| e.to_string())?,
                        10 => touch_rx(me),
                        _ => {}
                    }
                }
            }
            let _ = frame(&mut conn, 8, &[]);
            Ok(())
        })();
        let _ = conn.shutdown(std::net::Shutdown::Both);
        clear_if(me, "closed");
    }

    /// Registers an Edge-tunneled iPhone WebSocket bridge synchronously (so `connected()` is true
    /// before the 101 upgrade completes) and forwards JSON text messages bidirectionally until close.
    pub fn device_bridge(bridge: hive_protocol::p2p::EdgeWsBridge, version: String, build: u64) {
        device_bridge_with_timeouts(bridge, version, build, PING_INTERVAL, STALE_TIMEOUT);
    }

    pub(crate) fn device_bridge_with_timeouts(bridge: hive_protocol::p2p::EdgeWsBridge, version: String, build: u64, ping_every: Duration, stale_after: Duration) {
        let (me, (out, out_rx)) = (NEXT.fetch_add(1, Ordering::Relaxed), channel::<String>());
        *LINK.lock().unwrap() = Some(Link::new(me, out, stale_after));
        log_connect("device_bridge", me, &version, build);
        notify_change(true);
        spawn_update_check(me, version, build);
        let (edge_rx, edge_tx) = (bridge.rx, bridge.tx);
        let poll = (ping_every / 3).min(stale_after / 3).min(Duration::from_millis(250)).max(Duration::from_millis(10));
        std::thread::spawn(move || {
            let (mut last_ping, mut seq) = (Instant::now(), 0u64);
            while fresh(me) {
                match out_rx.recv_timeout(poll) {
                    Ok(t) => if edge_tx.send(t).is_err() { break; },
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if !fresh(me) { break; }
                if last_ping.elapsed() >= ping_every {
                    seq += 1;
                    if edge_tx.send(json!({"ping": seq}).to_string()).is_err() { break; }
                    last_ping = Instant::now();
                }
            }
            clear_if(me, "closed");
        });
        std::thread::spawn(move || {
            while fresh(me) {
                match edge_rx.recv_timeout(poll) {
                    Ok(t) => { touch_rx(me); handle_inbound(me, t.as_bytes()); }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            clear_if(me, "closed");
        });
    }

    fn handle_inbound(me: u64, text: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(text) else { return };
        if !v["ping"].is_null() { let _ = send_to(me, json!({"pong": v["ping"]}).to_string()); return; }
        if !v["pong"].is_null() { return; }
        answer(me, v);
    }

    fn answer(me: u64, v: Value) {
        let Some(id) = v["id"].as_str().and_then(|i| i.parse::<u64>().ok()) else { return };
        let status = v["status"].as_u64().unwrap_or(502) as u16;
        if let (Some(idx), Some(total), Some(part)) = (
            v["chunk_idx"].as_u64().map(|n| n as usize),
            v["chunk_total"].as_u64().map(|n| n as usize),
            v["chunk"].as_str(),
        ) {
            if total == 0 || total > 64 || idx >= total { return; }
            let done = {
                let mut g = LINK.lock().unwrap();
                let Some(l) = g.as_mut().filter(|l| l.id == me) else { return };
                let entry = l.chunks.entry(id).or_insert_with(|| (status, total, vec![None; total]));
                if entry.1 != total { *entry = (status, total, vec![None; total]); }
                entry.2[idx] = Some(part.to_string());
                if entry.2.iter().all(Option::is_some) {
                    let (st, _, parts) = l.chunks.remove(&id).unwrap();
                    let full: String = parts.into_iter().flatten().collect();
                    l.pending.remove(&id).map(|tx| (tx, st, full))
                } else { None }
            };
            if let Some((tx, st, full)) = done { tx.send((st, full)).ok(); }
            return;
        }
        if let Some(tx) = LINK.lock().unwrap().as_mut().filter(|l| l.id == me).and_then(|l| l.pending.remove(&id)) {
            tx.send((status, v["body"].as_str().unwrap_or("").into())).ok();
        }
    }

    type WsFrame = (bool, u8, Vec<u8>, usize);

    fn parse(b: &[u8]) -> Result<Option<WsFrame>, String> {
        if b.len() < 2 {
            return Ok(None);
        }
        let (len, mut i) = match b[1] & 0x7f {
            126 if b.len() >= 4 => (u16::from_be_bytes([b[2], b[3]]) as usize, 4),
            127 if b.len() >= 10 => (u64::from_be_bytes(b[2..10].try_into().unwrap()) as usize, 10),
            126 | 127 => return Ok(None),
            n => (n as usize, 2),
        };
        if len > 32 << 20 {
            return Err("frame too large".into());
        }
        let mask = if b[1] & 0x80 != 0 {
            i += 4;
            b.get(i - 4..i).map(|m| [m[0], m[1], m[2], m[3]])
        } else {
            Some([0; 4])
        };
        let (Some(mask), Some(p)) = (mask, b.get(i..i + len)) else {
            return Ok(None);
        };
        Ok(Some((b[0] & 0x80 != 0, b[0] & 0x0f, p.iter().enumerate().map(|(k, x)| x ^ mask[k % 4]).collect(), i + len)))
    }

    fn frame(w: &mut dyn Write, op: u8, p: &[u8]) -> std::io::Result<()> {
        let mut h = vec![0x80 | op];
        match p.len() {
            n if n < 126 => h.push(n as u8),
            n if n < 65536 => {
                h.push(126);
                h.extend((n as u16).to_be_bytes());
            }
            n => {
                h.push(127);
                h.extend((n as u64).to_be_bytes());
            }
        }
        w.write_all(&h)?;
        w.write_all(p)?;
        w.flush()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn accepts_the_rfc_example() {
            assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        }
        #[test]
        fn passes_calls_to_the_phone_and_back() {
            let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = l.local_addr().unwrap();
            std::thread::spawn(move || device(l.accept().unwrap().0, "dev".into(), 0));
            let mut phone = TcpStream::connect(addr).unwrap();
            phone.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            while !connected() {
                std::thread::sleep(Duration::from_millis(10));
            }
            let read = |p: &mut TcpStream| {
                let mut b = Vec::new();
                let mut c = [0u8; 4096];
                loop {
                    let n = p.read(&mut c).unwrap();
                    b.extend_from_slice(&c[..n]);
                    if let Some(f) = parse(&b).unwrap() {
                        return f;
                    }
                }
            };
            let send = |p: &mut TcpStream, op: u8, data: &[u8]| {
                let m = [9u8, 8, 7, 6];
                let mut f = vec![0x80 | op, 0x80 | 126];
                f.extend((data.len() as u16).to_be_bytes());
                f.extend(m);
                f.extend(data.iter().enumerate().map(|(k, x)| x ^ m[k % 4]));
                p.write_all(&f).unwrap()
            };
            let (_, op, update, _) = read(&mut phone);
            assert_eq!((op, serde_json::from_slice::<Value>(&update).unwrap()), (1, json!({"update": null})));
            let caller = std::thread::spawn(|| call("GET", "/status", "", 5));
            let (_, op, asked, _) = read(&mut phone);
            let asked: Value = serde_json::from_slice(&asked).unwrap();
            assert_eq!((op, asked["path"].as_str()), (1, Some("/status")));
            send(
                &mut phone,
                1,
                json!({ "id": asked["id"], "status": 200, "body": "{\"value\":{\"ready\":true}}" })
                    .to_string()
                    .as_bytes(),
            );
            assert_eq!(caller.join().unwrap().unwrap(), (200, "{\"value\":{\"ready\":true}}".to_string()));
            send(&mut phone, 9, b"hi");
            assert_eq!(read(&mut phone).1, 10);
            drop(phone);
            let t0 = Instant::now();
            while connected() && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!connected());
        }
        #[test]
        fn device_bridge_connects_roundtrips_and_disconnects_cleanly() {
            let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            let ((in_tx, in_rx), (out_tx, out_rx)) = (channel::<String>(), channel::<String>());
            device_bridge(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0);
            assert!(connected(), "connected() must be true immediately after device_bridge registers");
            let first: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
            assert_eq!(first, json!({"update": null}));
            let caller = std::thread::spawn(|| call("GET", "/status", "", 5));
            let asked: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
            assert_eq!((asked["method"].as_str(), asked["path"].as_str()), (Some("GET"), Some("/status")));
            in_tx
                .send(json!({ "id": asked["id"], "status": 200, "body": "{\"value\":{\"ready\":true}}" }).to_string())
                .unwrap();
            assert_eq!(caller.join().unwrap().unwrap(), (200, "{\"value\":{\"ready\":true}}".to_string()));
            // Chunked multi-frame response reassembly (keeps large screenshots/trees below Edge 1 MiB frame limits).
            let caller2 = std::thread::spawn(|| call("GET", "/screenshot", "", 5));
            let asked2: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
            in_tx.send(json!({ "id": asked2["id"], "status": 200, "chunk_idx": 1, "chunk_total": 2, "chunk": "WORLD\"}" }).to_string()).unwrap();
            in_tx.send(json!({ "id": asked2["id"], "status": 200, "chunk_idx": 0, "chunk_total": 2, "chunk": "{\"value\":\"HELLO_" }).to_string()).unwrap();
            assert_eq!(caller2.join().unwrap().unwrap(), (200, "{\"value\":\"HELLO_WORLD\"}".to_string()));
            drop(in_tx);
            let t0 = Instant::now();
            while connected() && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!connected(), "connected() must return to false immediately on bridge close");
        }
        #[test]
        fn stale_tcp_and_bridge_links_ping_and_evict_when_silent() {
            let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            // 1. Direct TCP WebSocket: sends RFC 6455 Ping (op=9), stays alive on Pong (op=10), evicts on silence.
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = l.local_addr().unwrap();
            std::thread::spawn(move || device_with_timeouts(l.accept().unwrap().0, "dev".into(), 0, Duration::from_millis(80), Duration::from_millis(450)));
            let mut phone = TcpStream::connect(addr).unwrap();
            phone.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            while !connected() { std::thread::sleep(Duration::from_millis(5)); }
            let (mut buf, mut c) = (Vec::new(), [0u8; 4096]);
            let mut next_frame = |p: &mut TcpStream| loop {
                if let Some((_, op, data, used)) = parse(&buf).unwrap() { buf.drain(..used); return (op, data); }
                let n = p.read(&mut c).unwrap(); assert!(n > 0); buf.extend_from_slice(&c[..n]);
            };
            assert_eq!(next_frame(&mut phone).0, 1); // initial {"update":null}
            let (ping_op, payload) = next_frame(&mut phone);
            assert_eq!(ping_op, 9, "server must send periodic WebSocket Ping frames");
            let m = [1u8, 2, 3, 4];
            let mut pong = vec![0x80 | 10, 0x80 | (payload.len() as u8)];
            pong.extend(m); pong.extend(payload.iter().enumerate().map(|(k, x)| x ^ m[k % 4]));
            phone.write_all(&pong).unwrap();
            std::thread::sleep(Duration::from_millis(120));
            assert!(connected(), "fresh pong must keep TCP link connected");
            let t0 = Instant::now();
            while connected() && t0.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(15)); }
            assert!(!connected(), "stale TCP link with no pong past timeout must be evicted");
            drop(phone);
            // 2. Cloudflare Edge bridge: sends JSON ping, stays alive on pong, evicts + closes outbound on silence.
            let ((in_tx, in_rx), (out_tx, out_rx)) = (channel::<String>(), channel::<String>());
            device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_millis(80), Duration::from_millis(450));
            assert_eq!(serde_json::from_str::<Value>(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap(), json!({"update": null}));
            let ping: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
            assert!(ping["ping"].is_u64(), "bridge must send periodic ping keepalive: {ping}");
            in_tx.send(json!({"pong": ping["ping"]}).to_string()).unwrap();
            std::thread::sleep(Duration::from_millis(120));
            assert!(connected(), "pong reply must keep Edge bridge link alive");
            let t1 = Instant::now();
            while connected() && t1.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(15)); }
            assert!(!connected(), "stale Edge bridge link with no pong must be evicted");
            let closed = (0..10).any(|_| matches!(out_rx.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Disconnected)));
            assert!(closed, "evicted bridge must drop outbound channel to close Edge tunnel");
            drop(in_tx);
        }
        #[test]
        fn reads_masked_frames_whole_or_waits() {
            let (mask, text) = ([1u8, 2, 3, 4], b"hello");
            let mut f = vec![0x81, 0x80 | 5];
            f.extend(mask);
            f.extend(text.iter().enumerate().map(|(k, x)| x ^ mask[k % 4]));
            assert_eq!(parse(&f[..6]).unwrap(), None);
            assert_eq!(parse(&f).unwrap(), Some((true, 1, text.to_vec(), f.len())));
        }
    }
}

mod phone {
    use crate::link;
    use serde_json::{json, Value};
    use std::{
        path::PathBuf,
        sync::Mutex,
        time::{Duration, Instant},
    };

    pub struct Phone {
        state: PathBuf,
        sid: Mutex<Option<String>>,
        scale: Mutex<Option<f64>>,
        ui: Mutex<Vec<UiElem>>,
        kbd_taps: Mutex<u8>,
    }
    #[derive(Clone, Debug, PartialEq)]
    struct UiElem {
        role: String,
        label: String,
        value: String,
        cx: i64,
        cy: i64,
        enabled: bool,
    }

    pub(crate) const TIMEOUT_FAST: u64 = 10;
    pub(crate) const TIMEOUT_ACTION: u64 = 15;
    pub(crate) const TIMEOUT_SCREENSHOT: u64 = 18;
    const DOWN: &str = "The iPhone isn't connected to Hive: open Hive Phone on the iPhone.";
    const UNRESPONSIVE: &str = "iPhone automation didn't respond (iOS may have suspended Hive Phone while another app was open). Reopen Hive Phone or tap Resume automation on your iPhone.";
    const PROMPT: &str = "type == 'XCUIElementTypeStaticText' AND visible == 1 AND (label CONTAINS[c] 'enter passcode' OR label CONTAINS[c] 'enter iphone passcode')";
    const NOT_LOCK: [&str; 13] = [
        "incorrect",
        "try again",
        "failed",
        "attempts remaining",
        "unavailable",
        "disabled",
        "new passcode",
        "change passcode",
        "reset",
        "erase",
        "payment",
        "pay ",
        "purchase",
    ];
    pub const PASSCODE: &str = "phone-passcode";
    pub const PAUSED: &str = "phone-unlock-paused";

    fn no_entry(why: &str) -> String {
        format!("{why} No passcode was entered.")
    }
    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms))
    }

    pub fn wda(path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
        wda_timeout(path, method, body, Duration::from_secs(secs))
    }

    fn wda_timeout(path: &str, method: &str, body: Option<Value>, timeout: Duration) -> Result<Value, String> {
        let res = match link::call_timeout(method, path, &body.map(|b| b.to_string()).unwrap_or_default(), timeout) {
            Err(e) => Err(e),
            Ok((st, text)) => {
                let v: Value = serde_json::from_str(&text).unwrap_or(json!({}));
                if !v["value"]["error"].is_null() {
                    Err(v["value"]["message"].as_str().or(v["value"]["error"].as_str()).unwrap_or("phone error").into())
                } else if st >= 400 {
                    Err(v["error"].as_str().unwrap_or("phone command failed").into())
                } else {
                    Ok(v)
                }
            }
        };
        res.map_err(|f| {
            let l = f.to_lowercase();
            if ["offline", "disconnected", "not connected", "unavailable"].iter().any(|w| l.contains(w)) {
                DOWN.into()
            } else if l.contains("unresponsive") {
                UNRESPONSIVE.into()
            } else if l.contains("timed out") {
                format!("iPhone automation didn't respond to {method} {path} within {}s (foreground app may be blocking automation). Reopen Hive Phone or inspect the screen before retrying.", timeout.as_secs().max(1))
            } else {
                f.lines().next().unwrap_or("").chars().take(300).collect()
            }
        })
    }

    impl Phone {
        pub fn new(state: PathBuf) -> Phone {
            Phone { state, sid: Mutex::new(None), scale: Mutex::new(None), ui: Mutex::new(Vec::new()), kbd_taps: Mutex::new(0) }
        }
        fn wda(&self, path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
            wda(path, method, body, secs)
        }

        fn session(&self) -> Result<String, String> {
            if let Some(s) = self.sid.lock().unwrap().clone() { return Ok(s); }
            let st = self.wda("/status", "GET", None, TIMEOUT_FAST)?;
            let sid = match st["sessionId"].as_str() {
                Some(s) => s.into(),
                None => {
                    let m = self.wda("/session", "POST", Some(json!({"capabilities":{"alwaysMatch":{"shouldWaitForQuiescence":false}}})), TIMEOUT_ACTION)?;
                    m["sessionId"].as_str().or(m["value"]["sessionId"].as_str()).ok_or("no phone session")?.to_string()
                }
            };
            *self.sid.lock().unwrap() = Some(sid.clone());
            Ok(sid)
        }

        fn in_session(&self, path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
            let sid = self.session()?;
            match self.wda(&format!("/session/{sid}{path}"), method, body.clone(), secs) {
                Err(e) if e.to_lowercase().contains("session") => {
                    *self.sid.lock().unwrap() = None;
                    let sid = self.session()?;
                    self.wda(&format!("/session/{sid}{path}"), method, body, secs)
                }
                r => r,
            }
        }

        fn screenshot(&self) -> Result<String, String> {
            let b64 = self.wda("/screenshot", "GET", None, TIMEOUT_SCREENSHOT)?["value"]
                .as_str().filter(|s| !s.is_empty()).ok_or("no screenshot")?.to_string();
            let need_scale = self.scale.lock().unwrap().is_none();
            let decoded = hive_protocol::b64::decode(if need_scale { &b64 } else { &b64[..b64.len().min(16)] }).unwrap_or_default();
            let (mime, w_px) = detect_image(&decoded);
            if need_scale {
                if let Some(w_px) = w_px {
                    if let Some(pw) = self.in_session("/window/size", "GET", None, TIMEOUT_FAST).ok().and_then(|v| v["value"]["width"].as_f64()).filter(|x| *x > 0.0) {
                        *self.scale.lock().unwrap() = Some(w_px as f64 / pw);
                    }
                }
            }
            Ok(format!("data:{mime};base64,{b64}"))
        }

        fn points(&self, x: f64, y: f64) -> Result<(i64, i64), String> {
            if self.scale.lock().unwrap().is_none() { self.screenshot()?; }
            let s = self.scale.lock().unwrap().unwrap_or(1.0);
            Ok(((x / s).round() as i64, (y / s).round() as i64))
        }

        fn locked(&self) -> Result<bool, String> {
            self.wda("/wda/locked", "GET", None, TIMEOUT_FAST)?["value"].as_bool().ok_or("lock state unknown".into())
        }

        fn touch(&self, moves: Vec<Value>) -> Result<(), String> {
            self.in_session("/actions", "POST", Some(json!({"actions":[{"type":"pointer","id":"finger","parameters":{"pointerType":"touch"},"actions":moves}]})), TIMEOUT_ACTION).map(|_| ())
        }

        fn passcode(&self) -> Result<String, String> {
            let saved: Value = std::fs::read(self.state.join(PASSCODE))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .ok_or_else(|| no_entry("No passcode saved on dashboard (Nodes)."))?;
            if self.state.join(PAUSED).exists() {
                return Err(no_entry("Unlocking is paused; re-save passcode on dashboard (Nodes)."));
            }
            if self.wda("/wda/device/info", "GET", None, TIMEOUT_FAST)?["value"]["uuid"] != saved["device"] {
                return Err(no_entry("Hive Phone reinstalled; re-save passcode on dashboard."));
            }
            Ok(saved["passcode"].as_str().unwrap_or("").into())
        }

        fn unlock(&self) -> Result<(), String> {
            if !self.locked()? { return Ok(()); }
            let pin = self.passcode()?;
            let find = |q: &str| -> Result<Vec<Value>, String> {
                Ok(self.in_session("/elements", "POST", Some(json!({"using":"predicate string","value":q})), TIMEOUT_ACTION)?["value"].as_array().cloned().unwrap_or_default())
            };
            if find(PROMPT)?.is_empty() {
                self.in_session("/wda/pressButton", "POST", Some(json!({"name":"home"})), TIMEOUT_FAST)?;
                sleep(400);
                let sz = self.in_session("/window/size", "GET", None, TIMEOUT_FAST)?;
                let (w, h) = (sz["value"]["width"].as_f64().unwrap_or(0.0), sz["value"]["height"].as_f64().unwrap_or(0.0));
                if !(w > 0.0 && h > 0.0) { return Err(no_entry("No screen size.")); }
                let x = (w / 2.0).round();
                self.touch(vec![
                    json!({"type":"pointerMove","duration":0,"x":x,"y":(h-11.0).round()}),
                    json!({"type":"pointerDown","button":0}),
                    json!({"type":"pointerMove","duration":300,"x":x,"y":(h*0.2).round()}),
                    json!({"type":"pointerUp","button":0}),
                ])?;
                let until = Instant::now() + Duration::from_secs(6);
                while find(PROMPT)?.is_empty() {
                    if !self.locked()? { return Ok(()); }
                    if Instant::now() > until { return Err(no_entry("Passcode keypad did not appear.")); }
                    sleep(200);
                }
            }
            if self.wda("/wda/activeAppInfo", "GET", None, TIMEOUT_FAST)?["value"]["bundleId"] != "com.apple.springboard" {
                return Err(no_entry("Not on system passcode screen."));
            }
            let labels = visible_labels(self.in_session("/source", "GET", None, TIMEOUT_ACTION)?["value"].as_str().unwrap_or(""));
            if NOT_LOCK.iter().any(|w| labels.contains(w))
                || !(labels.contains("enter passcode") || labels.contains("enter iphone passcode"))
            {
                return Err(no_entry("Not plain unlock prompt."));
            }
            let fields = find("type == 'XCUIElementTypeSecureTextField' AND visible == 1")?;
            if fields.len() != 1 { return Err(no_entry("Passcode screen does not show one secure field.")); }
            let field = fields[0]["ELEMENT"]
                .as_str()
                .or(fields[0]["element-6066-11e4-a52e-4f735466cecf"].as_str())
                .filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .ok_or_else(|| no_entry("Invalid passcode field."))?
                .to_string();
            std::fs::write(self.state.join(PAUSED), "").map_err(|e| no_entry(&format!("Couldn't pause ({e}).")))?;
            self.in_session(&format!("/element/{field}/value"), "POST", Some(json!({"value":[pin]})), TIMEOUT_ACTION)?;
            for _ in 0..12 {
                sleep(500);
                if !self.locked()? { std::fs::remove_file(self.state.join(PAUSED)).ok(); return Ok(()); }
            }
            Err("iPhone didn't confirm unlock. Unlocking paused; re-save passcode on dashboard.".into())
        }

        fn tap_point(&self, x: i64, y: i64) -> Result<(), String> {
            self.touch(vec![
                json!({"type":"pointerMove","duration":0,"x":x,"y":y}),
                json!({"type":"pointerDown","button":0}),
                json!({"type":"pause","duration":60}),
                json!({"type":"pointerUp","button":0}),
            ])
        }

        fn read_ui(&self, query: &str, bundle_id: &str) -> Result<String, String> {
            let src = if bundle_id.trim().is_empty() { "/source".to_string() } else { format!("/source?bundleId={}", bundle_id.trim()) };
            let elems = parse_ui_tree(self.in_session(&src, "GET", None, TIMEOUT_ACTION)?["value"].as_str().unwrap_or(""));
            let app = if !bundle_id.trim().is_empty() { bundle_id.trim().to_string() } else { self.wda("/wda/activeAppInfo", "GET", None, TIMEOUT_FAST).ok().and_then(|v| v["value"]["bundleId"].as_str().map(String::from)).unwrap_or_default() };
            let text = format_ui_tree(&app, &elems, query);
            *self.ui.lock().unwrap() = elems;
            Ok(text)
        }

        fn cached_elem(&self, idx: usize) -> Result<UiElem, String> {
            let ui = self.ui.lock().unwrap();
            ui.get(idx).cloned().ok_or_else(|| {
                format!(
                    "No cached iPhone UI element [{idx}] ({} cached). Call phone_input(action=\"read\") first.",
                    ui.len()
                )
            })
        }

        fn finish(&self, msg: &str, shot: bool) -> Result<Value, String> {
            if shot {
                sleep(600);
                Ok(json!({"text":msg,"images":[self.screenshot()?]}))
            } else {
                sleep(250);
                let t = self.read_ui("", "").unwrap_or_default();
                Ok(json!({"text": if t.is_empty() { msg.into() } else { format!("{msg}\n{t}") }}))
            }
        }

        pub fn call(&self, tool: &str, a: &Value) -> Result<Value, String> {
            let f = |k: &str| a[k].as_f64().unwrap_or(0.0);
            let op = if tool == "phone_input" { a["action"].as_str().unwrap_or("") } else { tool.strip_prefix("phone_").unwrap_or(tool) };
            if op != "tap" || a["index"].is_u64() || a["taps"].is_array() { *self.kbd_taps.lock().unwrap() = 0; }
            match op {
                "unlock" => {
                    let r = self.unlock();
                    *self.sid.lock().unwrap() = None;
                    r.map(|_| json!({"text":"The iPhone is unlocked."}))
                        .map_err(|e| format!("The phone didn't unlock ({e}). Don't retry; stop and say why."))
                }
                "screenshot" => Ok(json!({"text":"The iPhone's screen.","images":[self.screenshot()?]})),
                "read" => Ok(json!({"text": self.read_ui(a["query"].as_str().unwrap_or(""), a["bundle_id"].as_str().unwrap_or(""))?})),
                "tap" => {
                    if let Some(arr) = a["taps"].as_array().filter(|v| !v.is_empty()) {
                        for (idx, pt) in arr.iter().take(48).enumerate() {
                            let (x, y) = self.points(pt["x"].as_f64().unwrap_or(0.0), pt["y"].as_f64().unwrap_or(0.0))?;
                            self.tap_point(x, y)?;
                            if idx + 1 < arr.len() { sleep(60); }
                        }
                        self.finish(&format!("Tapped {} points.", arr.len().min(48)), a["screenshot"].as_bool().unwrap_or(true))
                    } else if let Some(i) = a["index"].as_u64() {
                        let e = self.cached_elem(i as usize)?;
                        self.tap_point(e.cx, e.cy)?;
                        self.finish(&format!("Tapped [{i}] {} {:?}.", e.role, e.label), a["screenshot"].as_bool().unwrap_or(false))
                    } else {
                        let (x, y) = self.points(f("x"), f("y"))?;
                        self.tap_point(x, y)?;
                        let streak = { let mut k = self.kbd_taps.lock().unwrap(); if y >= 520 { *k = k.saturating_add(1); } else { *k = 0; } *k };
                        let (msg, def_shot) = if streak >= 2 { ("Tapped.\nEFFICIENCY WARNING: Do not tap on-screen keyboard keys one letter at a time. Call phone_input(action=\"type\", text=\"...\", bundle_id=\"<app.bundle.id>\") to type the full string in one call, or pass taps:[{x,y},...] to batch taps with one final screenshot.", false) } else { ("Tapped.", true) };
                        self.finish(msg, a["screenshot"].as_bool().unwrap_or(def_shot))
                    }
                }
                "swipe" => {
                    let ((ax, ay), (bx, by)) = (self.points(f("x"), f("y"))?, self.points(f("to_x"), f("to_y"))?);
                    self.touch(vec![
                        json!({"type":"pointerMove","duration":0,"x":ax,"y":ay}),
                        json!({"type":"pointerDown","button":0}),
                        json!({"type":"pointerMove","duration":300,"x":bx,"y":by}),
                        json!({"type":"pointerUp","button":0}),
                    ])?;
                    self.finish("Swiped.", a["screenshot"].as_bool().unwrap_or(true))
                }
                "type" => {
                    let (mut msg, mut shot) = ("Typed.".to_string(), true);
                    if let Some(i) = a["index"].as_u64() {
                        let e = self.cached_elem(i as usize)?;
                        self.tap_point(e.cx, e.cy)?;
                        sleep(150);
                        msg = format!("Typed into [{i}] {} {:?}.", e.role, e.label);
                        shot = false;
                    }
                    let chars: Vec<String> = a["text"].as_str().unwrap_or("").chars().map(String::from).collect();
                    let mut pay = json!({"value": chars});
                    if let Some(bid) = a["bundle_id"].as_str().map(str::trim).filter(|s| !s.is_empty()) { pay["bundleId"] = json!(bid); }
                    self.in_session("/wda/keys", "POST", Some(pay), TIMEOUT_ACTION)?;
                    self.finish(&msg, a["screenshot"].as_bool().unwrap_or(shot))
                }
                "home" => {
                    if self.locked()? {
                        return Err("iPhone locked; call phone_unlock first.".into());
                    }
                    self.wda("/wda/homescreen", "POST", Some(json!({})), TIMEOUT_ACTION)?;
                    self.finish("Home screen.", a["screenshot"].as_bool().unwrap_or(true))
                }
                "open_app" => {
                    if self.locked()? {
                        return Err("iPhone locked; call phone_unlock first.".into());
                    }
                    self.in_session("/wda/apps/activate", "POST", Some(json!({"bundleId":a["bundle_id"]})), TIMEOUT_ACTION)?;
                    self.finish("Opened.", a["screenshot"].as_bool().unwrap_or(true))
                }
                _ => Err(format!("no phone tool {tool}")),
            }
        }
    }

    fn jpeg_width(b: &[u8]) -> Option<u32> {
        let mut i = if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 { 2 } else { return None };
        while i + 1 < b.len() {
            while i < b.len() && b[i] != 0xFF { i += 1; }
            while i < b.len() && b[i] == 0xFF { i += 1; }
            if i >= b.len() { break; }
            let m = b[i]; i += 1;
            if matches!(m, 0xD9 | 0xDA) { break; }
            if matches!(m, 0x00 | 0x01 | 0xD0..=0xD8) { continue; }
            if i + 2 > b.len() { break; }
            let len = u16::from_be_bytes([b[i], b[i + 1]]) as usize;
            if len < 2 || i + len > b.len() { break; }
            if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) && len >= 7 {
                return Some(u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32).filter(|&w| w > 0);
            }
            i += len;
        }
        None
    }

    fn detect_image(b: &[u8]) -> (&'static str, Option<u32>) {
        if b.starts_with(b"\x89PNG") { ("image/png", (b.len() >= 20).then(|| u32::from_be_bytes([b[16], b[17], b[18], b[19]])).filter(|&w| w > 0)) }
        else if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xD8 { ("image/jpeg", jpeg_width(b)) }
        else { ("image/png", None) }
    }

    fn unescape_xml(s: &str) -> String {
        s.replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&#10;", " ")
            .replace("&amp;", "&")
    }

    fn clean_text(raw: &str, max: usize) -> String {
        let s: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.chars().count() > max {
            format!("{}…", s.chars().take(max).collect::<String>().trim_end())
        } else {
            s
        }
    }

    fn parse_ui_tree(xml: &str) -> Vec<UiElem> {
        let mut out = Vec::new();
        for part in xml.split("<XCUIElementType").skip(1) {
            if out.len() >= 160 {
                break;
            }
            let hdr = part.split('>').next().unwrap_or("");
            let kind = hdr.split_whitespace().next().unwrap_or("").trim_end_matches('/');
            let attr = |k: &str| {
                hdr.split(&format!(" {k}=\""))
                    .nth(1)
                    .and_then(|v| v.split('"').next())
                    .map(unescape_xml)
                    .unwrap_or_default()
            };
            if attr("visible") != "true" {
                continue;
            }
            let (x, y, w, h): (i64, i64, i64, i64) = (
                attr("x").parse().unwrap_or(0),
                attr("y").parse().unwrap_or(0),
                attr("width").parse().unwrap_or(0),
                attr("height").parse().unwrap_or(0),
            );
            if w <= 0
                || h <= 0
                || matches!(
                    kind,
                    "Any"
                        | "Application"
                        | "Window"
                        | "Group"
                        | "ScrollView"
                        | "Table"
                        | "CollectionView"
                        | "NavigationBar"
                        | "TabBar"
                        | "Toolbar"
                        | "StatusBar"
                        | "Keyboard"
                        | "WebView"
                        | "LayoutArea"
                        | "LayoutItem"
                        | "ScrollBar"
                )
            {
                continue;
            }
            let (lr, nr) = (attr("label"), attr("name"));
            let label = clean_text(if !lr.is_empty() { &lr } else { &nr }, 80);
            let value =
                if kind.to_lowercase().contains("secure") { String::new() } else { clean_text(&attr("value"), 80) };
            let inter = matches!(
                kind,
                "Button"
                    | "TextField"
                    | "SecureTextField"
                    | "SearchField"
                    | "TextView"
                    | "Link"
                    | "Switch"
                    | "Toggle"
                    | "CheckBox"
                    | "RadioButton"
                    | "Slider"
                    | "Cell"
                    | "Tab"
                    | "MenuItem"
                    | "Icon"
                    | "Key"
                    | "PickerWheel"
                    | "Stepper"
                    | "SegmentedControl"
            );
            if (!inter || kind == "Other") && label.is_empty() && value.is_empty() {
                continue;
            }
            out.push(UiElem {
                role: if kind == "StaticText" { "text".into() } else { kind.to_lowercase() },
                label,
                value,
                cx: x + w / 2,
                cy: y + h / 2,
                enabled: attr("enabled") != "false",
            });
        }
        out
    }

    fn format_ui_tree(app: &str, elems: &[UiElem], query: &str) -> String {
        let q = query.trim().to_lowercase();
        let hdr = if app.is_empty() { "iPhone".into() } else { format!("iPhone ({app})") };
        let lines: Vec<String> = elems
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                q.is_empty()
                    || e.role.contains(&q)
                    || e.label.to_lowercase().contains(&q)
                    || e.value.to_lowercase().contains(&q)
            })
            .map(|(i, e)| {
                let mut l = format!("[{i}] {}", e.role);
                if !e.label.is_empty() {
                    l += &format!(" {:?}", e.label);
                }
                if !e.value.is_empty() && e.value != e.label {
                    l += &format!(" value={:?}", e.value);
                }
                l += &format!(" @({},{})", e.cx, e.cy);
                if !e.enabled {
                    l += " [disabled]";
                }
                l
            })
            .collect();
        let sum = if q.is_empty() {
            format!("{hdr} — {} elements", lines.len())
        } else {
            format!("{hdr} — {} matching {query:?} (of {} cached)", lines.len(), elems.len())
        };
        if lines.is_empty() {
            format!("{sum}\n(no matching elements)")
        } else {
            format!("{sum}\n{}", lines.join("\n"))
        }
    }

    fn visible_labels(tree: &str) -> String {
        let mut out = String::new();
        for tag in tree.split("<XCUIElementType").skip(1) {
            let t = tag.split('>').next().unwrap_or("");
            let attr = |k: &str| t.split(&format!(" {k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("");
            if attr("visible") == "true" {
                out += &attr("label").to_lowercase();
                out.push(' ');
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parses_phone_ui_tree_redacts_secure_and_filters() {
            let xml = r#"<?xml version="1.0" encoding="UTF-8"?><AppiumAUT>
                <XCUIElementTypeApplication name="Settings" label="Settings" value="" enabled="true" visible="true" x="0" y="0" width="390" height="844">
                    <XCUIElementTypeSearchField name="Search" label="Search" value="Wi&amp;Fi" enabled="true" visible="true" x="16" y="100" width="358" height="36"/>
                    <XCUIElementTypeSecureTextField name="Password" label="Password" value="topsecret" enabled="true" visible="true" x="16" y="150" width="358" height="40"/>
                    <XCUIElementTypeButton name="Continue" label="Continue" value="" enabled="true" visible="true" x="100" y="220" width="190" height="44"/>
                    <XCUIElementTypeButton name="Hidden" label="Hidden" value="" enabled="true" visible="false" x="0" y="0" width="50" height="50"/>
                </XCUIElementTypeApplication></AppiumAUT>"#;
            let elems = parse_ui_tree(xml);
            assert_eq!(elems.len(), 3);
            assert_eq!(
                (elems[0].role.as_str(), elems[0].value.as_str(), elems[0].cx, elems[0].cy),
                ("searchfield", "Wi&Fi", 195, 118)
            );
            assert_eq!((elems[1].role.as_str(), elems[1].value.as_str()), ("securetextfield", ""));
            assert_eq!((elems[2].label.as_str(), elems[2].cx, elems[2].cy), ("Continue", 195, 242));
            let filtered = format_ui_tree("com.apple.Preferences", &elems, "continue");
            assert!(
                filtered.contains("1 matching \"continue\" (of 3 cached)")
                    && filtered.contains("[2] button \"Continue\" @(195,242)")
                    && !filtered.contains("topsecret")
            );
        }
        #[test]
        fn screenshot_detects_jpeg_png_survives_size_failure_and_alive_ping_not_evicted() {
            let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
            png.extend_from_slice(&786u32.to_be_bytes()); png.extend_from_slice(&1704u32.to_be_bytes());
            let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F', 0xFF, 0xE2, 0x00, 0x06, 0, 0, 0, 0, 0xFF, 0xC0, 0x00, 0x0B, 8];
            jpg.extend_from_slice(&852u16.to_be_bytes()); jpg.extend_from_slice(&393u16.to_be_bytes()); jpg.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
            assert_eq!((detect_image(&png), detect_image(&jpg)), (("image/png", Some(786)), ("image/jpeg", Some(393))));
            let _guard = link::TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            let changes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let c2 = changes.clone();
            link::set_on_change(std::sync::Arc::new(move || { c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }));
            let ((in_tx, in_rx), (out_tx, out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
            link::device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_millis(40), Duration::from_secs(5));
            assert!(changes.load(std::sync::atomic::Ordering::SeqCst) >= 1);
            let _ = out_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let (jpg_b64, png_b64) = (hive_protocol::b64::encode(&jpg), hive_protocol::b64::encode(&png));
            let (j2, p2, stop) = (jpg_b64.clone(), png_b64.clone(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
            let stop2 = stop.clone();
            let h = std::thread::spawn(move || {
                let mut shot_n = 0;
                while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                    let Ok(raw) = out_rx.recv_timeout(Duration::from_millis(50)) else { continue };
                    let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                    if !v["ping"].is_null() { let _ = in_tx.send(json!({"pong": v["ping"]}).to_string()); continue; }
                    let Some(id) = v["id"].as_str() else { continue };
                    match v["path"].as_str().unwrap_or("") {
                        "/screenshot" if shot_n == 0 => { shot_n = 1; let _ = in_tx.send(json!({"id": id, "status": 200, "body": json!({"value": &j2}).to_string()}).to_string()); }
                        "/screenshot" if shot_n == 1 => { shot_n = 2; let _ = in_tx.send(json!({"id": id, "status": 200, "body": json!({"value": &p2}).to_string()}).to_string()); }
                        "/status" if shot_n == 1 => { let _ = in_tx.send(json!({"id": id, "status": 500, "body": "{\"error\":\"busy\"}"}).to_string()); }
                        "/status" => { let _ = in_tx.send(json!({"id": id, "status": 200, "body": "{\"sessionId\":\"s1\",\"value\":{\"ready\":true}}"}).to_string()); }
                        "/session/s1/window/size" => { let _ = in_tx.send(json!({"id": id, "status": 200, "body": "{\"value\":{\"width\":393,\"height\":852}}"}).to_string()); }
                        _ => {}
                    }
                }
                drop(in_tx);
            });
            let p = Phone::new(std::env::temp_dir());
            assert_eq!(p.screenshot().unwrap(), format!("data:image/jpeg;base64,{jpg_b64}"));
            assert!(p.scale.lock().unwrap().is_none());
            assert_eq!(p.screenshot().unwrap(), format!("data:image/png;base64,{png_b64}"));
            assert_eq!(*p.scale.lock().unwrap(), Some(2.0));
            // Slow call while pong advances rx_seq must time out WITHOUT evicting link.
            assert_eq!(link::call_timeout("GET", "/screenshot", "", Duration::from_millis(160)).unwrap_err(), "phone request timed out");
            assert!(link::connected());
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            h.join().unwrap();
            let t0 = Instant::now();
            while link::connected() && t0.elapsed() < Duration::from_secs(2) { std::thread::sleep(Duration::from_millis(10)); }
            assert!(!link::connected());
        }
        #[test]
        fn hung_wda_request_times_out_within_budget_and_evicts_unresponsive_link() {
            const _: () = assert!(TIMEOUT_FAST <= 15 && TIMEOUT_ACTION <= 15 && TIMEOUT_SCREENSHOT <= 20);
            let _guard = link::TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            let ((_in_tx, in_rx), (out_tx, out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
            link::device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_secs(5), Duration::from_secs(30));
            assert!(link::connected());
            let _ = out_rx.recv_timeout(Duration::from_secs(2)).unwrap(); // initial {"update":null}
            let t0 = Instant::now();
            let err = wda_timeout("/screenshot", "GET", None, Duration::from_millis(120)).unwrap_err();
            assert!(t0.elapsed() < Duration::from_secs(1) && err == UNRESPONSIVE, "unexpected timeout result: {:?} ({err})", t0.elapsed());
            assert!(!link::connected(), "unresponsive link with zero traffic must be evicted on timeout");
            // Subsequent phone tool call fails immediately as offline instead of hanging again.
            let p = Phone::new(std::env::temp_dir());
            let t1 = Instant::now();
            let err2 = p.call("phone_input", &json!({"action": "read"})).unwrap_err();
            assert!(t1.elapsed() < Duration::from_millis(50) && err2 == DOWN, "expected immediate offline error, got: {err2}");
        }
    }
}

pub mod bootstrap {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::{
        io::Write,
        path::{Path, PathBuf},
        sync::Mutex,
    };

    static STORE: Mutex<()> = Mutex::new(());

    pub fn valid(device: &str) -> bool {
        (8..=80).contains(&device.len()) && device.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
    }

    fn path(state: &Path, device: &str) -> Result<PathBuf, &'static str> {
        if !valid(device) {
            Err("Invalid iPhone identifier.")
        } else {
            Ok(state.join("developer-pairing").join(format!("{device}.plist")))
        }
    }

    fn identity(bytes: &[u8]) -> Result<plist::Value, &'static str> {
        const BAD: &str = "Invalid Remote Pairing identity.";
        if bytes.len() > 16384 {
            return Err(BAD);
        }
        let value: plist::Value = plist::from_bytes(bytes).map_err(|_| BAD)?;
        let d = value.as_dictionary().ok_or(BAD)?;
        let (seed, pubk, id) = (
            d.get("private_key").and_then(plist::Value::as_data).ok_or(BAD)?,
            d.get("public_key").and_then(plist::Value::as_data).ok_or(BAD)?,
            d.get("identifier").and_then(plist::Value::as_string).ok_or(BAD)?,
        );
        let key = Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| BAD)?;
        if key.public_key().as_ref() != pubk || id.is_empty() || id.len() > 128 {
            return Err(BAD);
        }
        Ok(value)
    }

    pub fn load(state: &Path, device: &str) -> Result<Option<Vec<u8>>, &'static str> {
        let _g = STORE.lock().map_err(|_| "Pairing store unavailable.")?;
        match std::fs::read(path(state, device)?) {
            Ok(b) => {
                identity(&b)?;
                Ok(Some(b))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("Couldn't read the saved pairing identity."),
        }
    }

    pub fn save(state: &Path, device: &str, bytes: &[u8]) -> Result<(), &'static str> {
        let proposed = identity(bytes)?;
        let _g = STORE.lock().map_err(|_| "Pairing store unavailable.")?;
        let p = path(state, device)?;
        match std::fs::read(&p) {
            Ok(cur) => {
                return if identity(&cur)? == proposed {
                    Ok(())
                } else {
                    Err("This iPhone already has a different saved pairing identity.")
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Couldn't read the saved pairing identity."),
        }
        let dir = p.parent().unwrap();
        std::fs::create_dir_all(dir).map_err(|_| "Couldn't save the pairing identity.")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| "Couldn't protect pairing store.")?;
        }
        let tmp = p.with_extension("partial");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(|_| "Couldn't save the pairing identity.")?;
        f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|_| "Couldn't save the pairing identity.")?;
        std::fs::rename(tmp, p).map_err(|_| "Couldn't save the pairing identity.")
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn credential(seed: u8) -> Vec<u8> {
            let seed = [seed; 32];
            let key = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
            let mut d = plist::Dictionary::new();
            d.insert("private_key".into(), plist::Value::Data(seed.to_vec()));
            d.insert("public_key".into(), plist::Value::Data(key.public_key().as_ref().to_vec()));
            d.insert("identifier".into(), "Hive-test".into());
            let mut bytes = vec![];
            plist::to_writer_xml(&mut bytes, &d).unwrap();
            bytes
        }
        #[test]
        fn identity_is_private_and_cannot_be_replaced() {
            let root = std::env::temp_dir().join(format!("hive-pairing-test-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            let device = "00008110-001A2B3C00000000";
            assert!(load(&root, "../escape").is_err() && save(&root, device, b"not a credential").is_err());
            let original = credential(1);
            save(&root, device, &original).unwrap();
            save(&root, device, &original).unwrap();
            assert!(save(&root, device, &credential(2)).is_err());
            assert_eq!(load(&root, device).unwrap().unwrap(), original);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path(&root, device).unwrap()).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
