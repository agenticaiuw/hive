//! WebSocket & Edge-bridge link state, request multiplexing, and liveness tracking for iPhone WDA.
pub use crate::ws_frame::accept;
use crate::ws_frame::{run_tcp_device, spawn_bridge_loops, LinkHooks};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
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
    for (id, f) in hooks { if !f(live) { dead.push(id); } }
    if !dead.is_empty() {
        HOOKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| !dead.contains(id));
    }
}

fn log_connect(transport: &str, me: u64, version: &str, build: u64) {
    let ver = if version.trim().is_empty() { "unknown" } else { version.trim() };
    eprintln!("phone ws: {transport} connected (id={me}, version={ver}, build={build})");
}
fn log_disconnect(me: u64, reason: &str) { eprintln!("phone ws: disconnected (id={me}, reason={reason})"); }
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
    if evicted { log_disconnect(me, "stale_timeout"); notify_change(false); }
    alive
}
fn clear_if(me: u64, reason: &str) {
    let cleared = {
        let mut g = LINK.lock().unwrap();
        if g.as_ref().is_some_and(|l| l.id == me) { *g = None; true } else { false }
    };
    if cleared { log_disconnect(me, reason); notify_change(false); }
}
fn send_to(me: u64, msg: String) -> bool { LINK.lock().unwrap().as_ref().filter(|l| l.id == me).is_some_and(|l| l.out.send(msg).is_ok()) }

pub fn connected() -> bool {
    let (ok, evicted) = {
        let mut g = LINK.lock().unwrap();
        let ev = g.as_ref().filter(|l| l.stale()).map(|l| l.id);
        if ev.is_some() { *g = None; }
        (g.is_some(), ev)
    };
    if let Some(id) = evicted { log_disconnect(id, "stale_timeout"); notify_change(false); }
    ok
}

#[cfg(test)]
pub fn call(method: &str, path: &str, body: &str, secs: u64) -> Result<(u16, String), String> {
    call_timeout(method, path, body, Duration::from_secs(secs))
}

pub(crate) fn call_timeout(method: &str, path: &str, body: &str, timeout: Duration) -> Result<(u16, String), String> {
    let ((tx, rx), id) = (channel(), NEXT.fetch_add(1, Ordering::Relaxed));
    let (mut stale_evicted, mut closed_evicted) = (None, None);
    let prep = {
        let mut g = LINK.lock().unwrap();
        if let Some(lid) = g.as_ref().filter(|l| l.stale()).map(|l| l.id) { *g = None; stale_evicted = Some(lid); }
        match g.as_mut() {
            None => Err("phone offline: Hive Phone isn't connected".to_string()),
            Some(l) if l.pending.len() >= 4 => Err("the phone is busy".to_string()),
            Some(l) => {
                let (lid, seq) = (l.id, l.rx_seq);
                l.pending.insert(id, tx);
                if l.out.send(json!({"id":id.to_string(),"method":method,"path":path,"body":body}).to_string()).is_err() {
                    *g = None; closed_evicted = Some(lid); Err("phone disconnected".to_string())
                } else { Ok((lid, seq)) }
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
                    l.pending.remove(&id); l.chunks.remove(&id);
                    if l.rx_seq == rx_before { *g = None; ev = true; }
                }
                ev
            };
            if evicted { log_disconnect(link_id, "unresponsive_timeout"); notify_change(false); }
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

pub fn device(conn: TcpStream, version: String, build: u64) { device_with_timeouts(conn, version, build, PING_INTERVAL, STALE_TIMEOUT); }

pub(crate) fn device_with_timeouts(conn: TcpStream, version: String, build: u64, ping_every: Duration, stale_after: Duration) {
    let (me, (out, rx)) = (NEXT.fetch_add(1, Ordering::Relaxed), channel::<String>());
    *LINK.lock().unwrap() = Some(Link::new(me, out, stale_after));
    log_connect("device", me, &version, build);
    notify_change(true);
    spawn_update_check(me, version, build);
    run_tcp_device(conn, me, rx, ping_every, LinkHooks { fresh, touch_rx, handle_inbound, clear_if });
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
    spawn_bridge_loops(bridge, me, out_rx, ping_every, stale_after, LinkHooks { fresh, touch_rx, handle_inbound, clear_if });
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

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
