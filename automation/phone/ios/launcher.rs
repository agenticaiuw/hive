//! iOS Launcher Rust FFI: DDI mount over loopback VPN, on-device Remote Pairing (iOS 27+), and IPv4 reflection.
use idevice::{
    RsdService,
    remote_pairing::{RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native},
    rsd::RsdHandshake,
    services::{
        cryptexd::{self, Cryptex1Assets},
        lockdown::LockdownClient,
        mobile_image_mounter::ImageMounter,
    },
    tcp::adapter::Adapter,
};
use std::{
    ffi::{CStr, c_char},
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    time::Duration,
};
use tokio::net::TcpStream;

#[path = "launcher/pair.rs"]
mod pair;
#[cfg(test)]
#[path = "launcher/tests.rs"]
mod tests;

const PHONE: [u8; 4] = [10, 7, 0, 1];
const HIVE: [u8; 4] = [10, 7, 1, 1];
const STEP_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

async fn timed<T, E>(dur: Duration, err: Failure, fut: impl std::future::Future<Output = Result<T, E>>) -> Result<T, Failure> {
    match tokio::time::timeout(dur, fut).await { Ok(Ok(v)) => Ok(v), Ok(Err(_)) => Err(err), Err(_) => Err(Failure::Timeout) }
}

#[repr(i32)]
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Arguments = 1,
    Identity = 2,
    Unreachable = 3,
    Verification = 4,
    Tunnel = 5,
    Discovery = 6,
    Assets = 7,
    Mount = 8,
    Timeout = 9,
    Runtime = 10,
    LocalNetworkDenied = 11,
    Cancelled = 12,
}

pub async fn ensure_mounted(port: u16, identity: &Path, assets: &Path, cryptex: bool) -> Result<(), Failure> {
    let mut id = RpPairingFile::read_from_file(identity).await.map_err(|_| Failure::Identity)?;
    let ep = SocketAddr::from((Ipv4Addr::from(PHONE), port));
    let stream = timed(STEP_TIMEOUT, Failure::Unreachable, TcpStream::connect(ep)).await?;
    let mut pairing = RemotePairingClient::new(RpPairingSocket::new(stream), "Hive");
    timed(STEP_TIMEOUT, Failure::Verification, pairing.attempt_pair_verify()).await?;
    timed(STEP_TIMEOUT, Failure::Verification, pairing.validate_pairing(&mut id)).await?;
    let tport = timed(STEP_TIMEOUT, Failure::Tunnel, pairing.create_tcp_listener()).await?;
    let tstream = timed(STEP_TIMEOUT, Failure::Tunnel, TcpStream::connect(SocketAddr::new(ep.ip(), tport))).await?;
    let tunnel = timed(HANDSHAKE_TIMEOUT, Failure::Tunnel, connect_tls_psk_tunnel_native(tstream, pairing.encryption_key())).await?;
    let (cip, sip, mtu, rsd) = (
        tunnel.info.client_address.parse().map_err(|_| Failure::Tunnel)?,
        tunnel.info.server_address.parse().map_err(|_| Failure::Tunnel)?,
        usize::from(tunnel.info.mtu),
        tunnel.info.server_rsd_port,
    );
    if mtu <= 60 {
        return Err(Failure::Tunnel);
    }
    let mut adp = Adapter::new(Box::new(tunnel.into_inner()), cip, sip);
    adp.set_mss(mtu.min(8192) - 60);
    let mut adp = adp.to_async_handle();
    let rsd_s = timed(HANDSHAKE_TIMEOUT, Failure::Discovery, adp.connect(rsd)).await?;
    let mut hs = timed(HANDSHAKE_TIMEOUT, Failure::Discovery, RsdHandshake::new(rsd_s)).await?;
    if cryptex {
        if cryptexd::installed_ddi(&mut adp, &mut hs).await.map_err(|_| Failure::Mount)?.is_some() {
            return Ok(());
        }
        let a = Cryptex1Assets::load(assets).await.map_err(|_| Failure::Assets)?;
        cryptexd::install_ddi(&mut adp, &mut hs, &a).await.map_err(|_| Failure::Mount)?;
    } else {
        let mut mounter = ImageMounter::connect_rsd(&mut adp, &mut hs).await.map_err(|_| Failure::Mount)?;
        if has_developer_image(&mounter.copy_devices().await.map_err(|_| Failure::Mount)?) {
            return Ok(());
        }
        let chip = LockdownClient::connect_rsd(&mut adp, &mut hs)
            .await
            .map_err(|_| Failure::Discovery)?
            .get_value(Some("UniqueChipID"), None)
            .await
            .map_err(|_| Failure::Discovery)?
            .as_unsigned_integer()
            .ok_or(Failure::Discovery)?;
        let (img, cache, man) = (
            tokio::fs::read(assets.join("Image.dmg")).await.map_err(|_| Failure::Assets)?,
            tokio::fs::read(assets.join("Image.dmg.trustcache")).await.map_err(|_| Failure::Assets)?,
            tokio::fs::read(assets.join("BuildManifest.plist")).await.map_err(|_| Failure::Assets)?,
        );
        mounter
            .mount_personalized_rsd(&mut adp, &mut hs, img, cache, &man, None, chip)
            .await
            .map_err(|_| Failure::Mount)?;
        if !has_developer_image(&mounter.copy_devices().await.map_err(|_| Failure::Mount)?) {
            return Err(Failure::Mount);
        }
    }
    Ok(())
}

fn has_developer_image(devices: &[plist::Value]) -> bool {
    devices.iter().any(|v| {
        v.as_dictionary()
            .and_then(|d| d.get("MountPath"))
            .and_then(plist::Value::as_string)
            .is_some_and(|p| matches!(p, "/Developer" | "/System/Developer"))
    })
}

/// # Safety
/// `identity` and `assets` must be null or valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hive_mount_ddi(
    port: u16,
    identity: *const c_char,
    assets: *const c_char,
    cryptex: bool,
) -> i32 {
    if identity.is_null() || assets.is_null() {
        return Failure::Arguments as i32;
    }
    let (Ok(id), Ok(assets)) =
        (unsafe { CStr::from_ptr(identity).to_str() }, unsafe { CStr::from_ptr(assets).to_str() })
    else {
        return Failure::Arguments as i32;
    };
    let (id, assets) = (id.to_owned(), assets.to_owned());
    let h = std::thread::Builder::new().stack_size(16 << 20).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            return Failure::Runtime as i32;
        };
        match rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(300),
                ensure_mounted(port, Path::new(&id), Path::new(&assets), cryptex),
            )
            .await
        }) {
            Ok(Ok(())) => 0,
            Ok(Err(e)) => e as i32,
            Err(_) => Failure::Timeout as i32,
        }
    });
    match h.map(|t| t.join()) {
        Ok(Ok(c)) => c,
        _ => Failure::Runtime as i32,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hive_cancel_pair_on_device() {
    pair::cancel();
}

/// # Safety
/// `identity` must be null or a valid NUL-terminated C string; `device` must be null or writable for `capacity` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hive_pair_on_device(identity: *const c_char, device: *mut c_char, capacity: usize) -> i32 {
    if identity.is_null() || device.is_null() {
        return Failure::Arguments as i32;
    }
    let Ok(id) = unsafe { CStr::from_ptr(identity) }.to_str().map(str::to_owned) else {
        return Failure::Arguments as i32;
    };
    let attempt_id = pair::next_generation();
    let h = std::thread::Builder::new().stack_size(16 << 20).spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Failure::Runtime)?
            .block_on(pair::pair_on_device(attempt_id))
    });
    let (bytes, udid) = match h.map(|t| t.join()) {
        Ok(Ok(Ok(p))) => p,
        Ok(Ok(Err(f))) => return f as i32,
        _ => return Failure::Runtime as i32,
    };
    if udid.len() >= capacity || udid.contains('\0') {
        return Failure::Verification as i32;
    }
    let tmp = format!("{id}.partial");
    if Path::new(&id).exists() || std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &id)).is_err() {
        std::fs::remove_file(&tmp).ok();
        return Failure::Identity as i32;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(udid.as_ptr().cast::<c_char>(), device, udid.len());
        *device.add(udid.len()) = 0;
    }
    0
}

fn reflect_ipv4(p: &mut [u8]) -> bool {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return false;
    }
    let (hdr, len) = (usize::from(p[0] & 15) * 4, usize::from(u16::from_be_bytes([p[2], p[3]])));
    if hdr < 20 || len < hdr || len != p.len() || p[12..16] != HIVE || p[16..20] != PHONE {
        return false;
    }
    for o in 0..4 {
        p.swap(12 + o, 16 + o);
    }
    true
}

/// # Safety
/// `bytes` must be null or point to `count` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hive_reflect_ipv4(bytes: *mut u8, count: usize) -> bool {
    if bytes.is_null() || count > 65535 {
        return false;
    }
    reflect_ipv4(unsafe { std::slice::from_raw_parts_mut(bytes, count) })
}
