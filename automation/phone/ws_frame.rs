//! RFC 6455 WebSocket framing and TCP/Edge-bridge transport loops for the iPhone relay.
use serde_json::json;
use std::{
    io::{ErrorKind, Read, Write},
    net::TcpStream,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub type WsFrame = (bool, u8, Vec<u8>, usize);

pub fn accept(key: &str) -> String {
    hive_protocol::b64::encode(
        ring::digest::digest(
            &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", key.trim()).as_bytes(),
        )
        .as_ref(),
    )
}

pub(crate) fn parse(b: &[u8]) -> Result<Option<WsFrame>, String> {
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
    Ok(Some((
        b[0] & 0x80 != 0,
        b[0] & 0x0f,
        p.iter().enumerate().map(|(k, x)| x ^ mask[k % 4]).collect(),
        i + len,
    )))
}

pub(crate) fn frame(w: &mut dyn Write, op: u8, p: &[u8]) -> std::io::Result<()> {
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

pub(crate) struct LinkHooks {
    pub(crate) fresh: fn(u64) -> bool,
    pub(crate) touch_rx: fn(u64),
    pub(crate) handle_inbound: fn(u64, &[u8]),
    pub(crate) clear_if: fn(u64, &str),
}

pub(crate) fn run_tcp_device(
    mut conn: TcpStream,
    me: u64,
    rx: Receiver<String>,
    ping_every: Duration,
    hooks: LinkHooks,
) {
    conn.set_read_timeout(Some(Duration::from_millis(25))).ok();
    conn.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let (mut buf, mut msg, mut last_ping, mut chunk) = (Vec::new(), Vec::new(), Instant::now(), vec![0u8; 64 << 10]);
    let _ = (|| -> Result<(), String> {
        while (hooks.fresh)(me) {
            while let Ok(t) = rx.try_recv() {
                frame(&mut conn, 1, t.as_bytes()).map_err(|e| e.to_string())?;
            }
            if last_ping.elapsed() >= ping_every {
                frame(&mut conn, 9, b"hb").map_err(|e| e.to_string())?;
                last_ping = Instant::now();
            }
            match conn.read(&mut chunk) {
                Ok(0) => return Err("closed".into()),
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    (hooks.touch_rx)(me);
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => return Err(e.to_string()),
            }
            while let Some((fin, op, p, used)) = parse(&buf)? {
                buf.drain(..used);
                match op {
                    0..=2 => {
                        msg.extend_from_slice(&p);
                        if fin {
                            (hooks.handle_inbound)(me, &msg);
                            msg.clear();
                        }
                    }
                    8 => return Ok(()),
                    9 => frame(&mut conn, 10, &p).map_err(|e| e.to_string())?,
                    10 => (hooks.touch_rx)(me),
                    _ => {}
                }
            }
        }
        let _ = frame(&mut conn, 8, &[]);
        Ok(())
    })();
    let _ = conn.shutdown(std::net::Shutdown::Both);
    (hooks.clear_if)(me, "closed");
}

pub(crate) fn spawn_bridge_loops(
    bridge: hive_protocol::p2p::EdgeWsBridge,
    me: u64,
    out_rx: Receiver<String>,
    ping_every: Duration,
    stale_after: Duration,
    hooks: LinkHooks,
) {
    let (edge_rx, edge_tx) = (bridge.rx, bridge.tx);
    let poll = (ping_every / 3).min(stale_after / 3).min(Duration::from_millis(250)).max(Duration::from_millis(10));
    let (fresh, touch_rx, handle_inbound, clear_if) = (hooks.fresh, hooks.touch_rx, hooks.handle_inbound, hooks.clear_if);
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
