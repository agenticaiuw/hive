//! C ABI bridge exposing Hive's Iroh P2P loopback proxy to iOS (`HiveApp.framework`).
use hive_protocol::p2p::ProxyHandle;
use std::ffi::{c_char, c_int, CStr};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static ACTIVE: OnceLock<Mutex<Option<(String, ProxyHandle)>>> = OnceLock::new();

fn write_err(buf: *mut c_char, len: usize, msg: &str) {
    if buf.is_null() || len == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let n = bytes.len().min(len - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n);
        *buf.add(n) = 0;
    }
}

#[no_mangle]
pub extern "C" fn hive_p2p_start(
    state_dir: *const c_char,
    endpoint_id: *const c_char,
    err_buf: *mut c_char,
    err_len: usize,
) -> c_int {
    if state_dir.is_null() || endpoint_id.is_null() {
        write_err(err_buf, err_len, "null argument");
        return -1;
    }
    let dir = match unsafe { CStr::from_ptr(state_dir) }.to_str() {
        Ok(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
        _ => {
            write_err(err_buf, err_len, "invalid state directory");
            return -1;
        }
    };
    let id = match unsafe { CStr::from_ptr(endpoint_id) }.to_str() {
        Ok(s) => s.trim().to_ascii_lowercase(),
        Err(_) => {
            write_err(err_buf, err_len, "invalid endpoint id");
            return -1;
        }
    };
    let slot = ACTIVE.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if let Some((ref cur_id, ref handle)) = *guard {
        if cur_id == &id {
            return handle.port as c_int;
        }
    }
    *guard = None;
    match hive_protocol::p2p::start_proxy(Some(dir.join("p2p.key")), &id, "127.0.0.1:0") {
        Ok(handle) => {
            let port = handle.port as c_int;
            *guard = Some((id, handle));
            port
        }
        Err(e) => {
            write_err(err_buf, err_len, &e);
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn hive_p2p_port() -> c_int {
    ACTIVE
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.as_ref().map(|(_, h)| h.port as c_int))
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn hive_p2p_stop() {
    if let Some(m) = ACTIVE.get() {
        if let Ok(mut g) = m.lock() {
            *g = None;
        }
    }
}
