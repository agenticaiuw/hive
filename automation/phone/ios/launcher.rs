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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hive_reflect_ipv4(bytes: *mut u8, count: usize) -> bool {
    if bytes.is_null() || count > 65535 {
        return false;
    }
    reflect_ipv4(unsafe { std::slice::from_raw_parts_mut(bytes, count) })
}

mod pair {
    use crate::Failure;
    use idevice::{
        IdeviceError,
        remote_pairing::{PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket},
    };
    use std::{
        hash::{BuildHasher, RandomState},
        net::{IpAddr, Ipv4Addr, Ipv6Addr},
        sync::atomic::{AtomicU64, Ordering},
        time::Duration,
    };
    use tokio::net::TcpListener;

    static PAIR_GEN: AtomicU64 = AtomicU64::new(0);
    pub fn next_generation() -> u64 { PAIR_GEN.fetch_add(1, Ordering::SeqCst) + 1 }
    pub fn cancel() { PAIR_GEN.fetch_add(1, Ordering::SeqCst); }

    pub async fn pair_on_device(attempt_id: u64) -> Result<(Vec<u8>, String), Failure> {
        if PAIR_GEN.load(Ordering::Acquire) != attempt_id { return Err(Failure::Cancelled); }
        let v4 = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.map_err(|_| Failure::Unreachable)?;
        let port = v4.local_addr().map_err(|_| Failure::Unreachable)?.port();
        // Bind IPv6 on the same port when available so iOS 27 remoted can connect over IPv6 or IPv4.
        let v6 = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await.ok();
        let id = RpPairingFile::generate(&format!("Hive-{:016x}", RandomState::new().hash_one(port)));
        let mut host = PairableHostInfo::generate("Hive", "Mac17,7");
        host.allows_pinless_pairing = true;
        let txt = txt(&host.mdns_txt_records(&id.identifier)).ok_or(Failure::Discovery)?;
        let ad = bonjour::Advert::new(&id.identifier, port, &txt)?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if PAIR_GEN.load(Ordering::Acquire) != attempt_id { return Err(Failure::Cancelled); }
            if let Some(f) = ad.poll_error() { return Err(f); }
            let (stream, peer) = tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return Err(Failure::Timeout),
                _ = tick.tick() => continue,
                r = async {
                    match &v6 {
                        Some(l6) => tokio::select! { r = v4.accept() => r, r = l6.accept() => r },
                        None => v4.accept().await,
                    }
                } => r.map_err(|_| Failure::Unreachable)?,
            };
            if !stream.local_addr().is_ok_and(|l| same_device(peer.ip(), l.ip())) {
                continue;
            }
            let (mut attempt, mut pairing) =
                (id.clone(), PairableHost::new(RpPairingSocket::new_device(stream), host.clone()));
            match tokio::time::timeout(Duration::from_secs(90), pairing.accept(&mut attempt, |_| async {})).await {
                Ok(Ok(phone)) => return Ok((attempt.to_bytes(), phone.remotepairing_udid)),
                Ok(Err(IdeviceError::Socket(io))) if matches!(io.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) => continue,
                Ok(Err(_)) => return Err(Failure::Verification),
                Err(_) => return Err(Failure::Timeout),
            }
        }
    }

    fn same_device(peer: IpAddr, local: IpAddr) -> bool {
        let plain = |ip: IpAddr| match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            v4 => v4,
        };
        let (p, l) = (plain(peer), plain(local));
        p == l || p.is_loopback() || l.is_loopback()
    }

    fn txt(entries: &[(String, String)]) -> Option<Vec<u8>> {
        let mut rec = vec![];
        for (k, v) in entries {
            let e = format!("{k}={v}");
            rec.push(u8::try_from(e.len()).ok()?);
            rec.extend_from_slice(e.as_bytes());
        }
        (rec.len() <= usize::from(u16::MAX)).then_some(rec)
    }

    #[cfg(target_vendor = "apple")]
    mod bonjour {
        use crate::Failure;
        use std::{ffi::{CString, c_char, c_void}, os::unix::io::RawFd, sync::atomic::{AtomicI32, Ordering}};

        #[repr(C)]
        pub struct Service { _p: [u8; 0] }
        #[repr(C)]
        struct PollFd { fd: RawFd, events: i16, revents: i16 }
        unsafe extern "C" {
            fn DNSServiceRegister(s: *mut *mut Service, f: u32, iface: u32, n: *const c_char, k: *const c_char, d: *const c_char, h: *const c_char, p: u16, tl: u16, t: *const c_void, cb: *const c_void, ctx: *mut c_void) -> i32;
            fn DNSServiceRefSockFD(s: *mut Service) -> RawFd;
            fn DNSServiceProcessResult(s: *mut Service) -> i32;
            fn DNSServiceRefDeallocate(s: *mut Service);
            fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
        }
        unsafe extern "C" fn on_reg(_: *mut Service, _: u32, err: i32, _: *const c_char, _: *const c_char, _: *const c_char, ctx: *mut c_void) {
            if !ctx.is_null() && err != 0 { unsafe { &*(ctx as *const AtomicI32) }.store(err, Ordering::Release); }
        }
        pub struct Advert { svc: *mut Service, async_err: Box<AtomicI32> }
        // Safety: Service pointer is owned exclusively by Advert and processed on one thread at a time.
        unsafe impl Send for Advert {}
        impl Advert {
            pub fn new(name: &str, port: u16, txt: &[u8]) -> Result<Self, Failure> {
                let (n, k, mut svc) = (
                    CString::new(name).map_err(|_| Failure::Discovery)?,
                    CString::new(idevice::remote_pairing::PAIRABLE_HOST_SERVICE_TYPE.trim_end_matches(".local.")).map_err(|_| Failure::Discovery)?,
                    std::ptr::null_mut(),
                );
                let async_err = Box::new(AtomicI32::new(0));
                let ctx = (&*async_err as *const AtomicI32) as *mut c_void;
                let err = unsafe { DNSServiceRegister(&mut svc, 0, 0, n.as_ptr(), k.as_ptr(), std::ptr::null(), std::ptr::null(), port.to_be(), u16::try_from(txt.len()).map_err(|_| Failure::Discovery)?, txt.as_ptr().cast(), on_reg as *const c_void, ctx) };
                if err != 0 || svc.is_null() { return Err(super::bonjour_error_to_failure(err)); }
                let ad = Self { svc, async_err };
                if let Some(f) = ad.poll_error() { return Err(f); }
                Ok(ad)
            }
            pub fn poll_error(&self) -> Option<Failure> {
                let fd = unsafe { DNSServiceRefSockFD(self.svc) };
                if fd >= 0 {
                    let mut pfd = PollFd { fd, events: 0x0001, revents: 0 };
                    while unsafe { poll(&mut pfd, 1, 0) } > 0 && (pfd.revents & 0x0001) != 0 {
                        let rc = unsafe { DNSServiceProcessResult(self.svc) };
                        if rc != 0 { return Some(super::bonjour_error_to_failure(rc)); }
                        pfd.revents = 0;
                    }
                }
                match self.async_err.load(Ordering::Acquire) { 0 => None, e => Some(super::bonjour_error_to_failure(e)) }
            }
        }
        impl Drop for Advert { fn drop(&mut self) { unsafe { DNSServiceRefDeallocate(self.svc) } } }
    }
    #[cfg(not(target_vendor = "apple"))]
    mod bonjour {
        use crate::Failure;
        pub struct Advert;
        impl Advert {
            pub fn new(_: &str, _: u16, _: &[u8]) -> Result<Self, Failure> { Err(Failure::Discovery) }
            pub fn poll_error(&self) -> Option<Failure> { None }
        }
    }

    // kDNSServiceErr_PolicyDenied (-65570) fires when iOS Local Network permission is denied or missing NSBonjourServices.
    #[cfg(any(target_vendor = "apple", test))]
    fn bonjour_error_to_failure(err: i32) -> Failure {
        if err == -65570 { Failure::LocalNetworkDenied } else { Failure::Discovery }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn answers_only_this_iphone() {
            let ip = |s: &str| s.parse::<IpAddr>().unwrap();
            assert!(
                same_device(ip("192.168.1.20"), ip("192.168.1.20"))
                    && same_device(ip("::ffff:192.168.1.20"), ip("192.168.1.20"))
                    && same_device(ip("fe80::1"), ip("fe80::1"))
                    && same_device(ip("127.0.0.1"), ip("192.168.1.20"))
                    && same_device(ip("::1"), ip("fe80::1"))
            );
            assert!(
                !same_device(ip("192.168.1.21"), ip("192.168.1.20"))
                    && !same_device(ip("::ffff:192.168.1.21"), ip("::ffff:192.168.1.20"))
            );
        }
        #[test]
        fn maps_local_network_policy_denial() {
            assert_eq!(bonjour_error_to_failure(-65570), Failure::LocalNetworkDenied);
            assert_eq!(bonjour_error_to_failure(-65537), Failure::Discovery);
        }
        #[test]
        fn txt_record_is_length_prefixed() {
            assert_eq!(
                txt(&[("name".into(), "Hive".into()), ("flags".into(), "1".into())]).unwrap(),
                b"\x09name=Hive\x07flags=1"
            );
            assert!(txt(&[("k".into(), "v".repeat(254))]).is_none());
        }
        #[cfg(target_os = "macos")]
        #[test]
        fn advertises_hive_as_a_pairable_host() {
            let (id, host) =
                (RpPairingFile::generate("Hive-test-advert"), PairableHostInfo::generate("Hive", "Mac17,7"));
            let rec = txt(&host.mdns_txt_records(&id.identifier)).unwrap();
            let _ad = bonjour::Advert::new(&id.identifier, 49999, &rec).unwrap();
            assert_eq!(_ad.poll_error(), None);
            let kind = idevice::remote_pairing::PAIRABLE_HOST_SERVICE_TYPE.trim_end_matches(".local.");
            let mut lookup = std::process::Command::new("dns-sd")
                .args(["-L", &id.identifier, kind, "local."])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_secs(3));
            lookup.kill().unwrap();
            let out = String::from_utf8_lossy(&lookup.wait_with_output().unwrap().stdout).into_owned();
            assert!(
                out.contains(":49999")
                    && out.contains("name=Hive")
                    && out.contains(&format!("identifier={}", id.identifier)),
                "{out}"
            );
        }
        #[test]
        fn cancel_invalidates_active_generation_and_dual_stack_binds() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let g = next_generation();
            cancel();
            assert_eq!(rt.block_on(pair_on_device(g)), Err(Failure::Cancelled));
            rt.block_on(async {
                let v4 = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
                let v6 = TcpListener::bind((Ipv6Addr::UNSPECIFIED, v4.local_addr().unwrap().port())).await;
                #[cfg(target_vendor = "apple")]
                assert!(v6.is_ok(), "v6 bind failed: {:?}", v6.err());
                #[cfg(not(target_vendor = "apple"))]
                assert!(v6.is_ok() || v6.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse), "v6 bind failed: {:?}", v6.err());
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_mount_does_not_skip_developer_mount() {
        let m = |p: &str| {
            let mut d = plist::Dictionary::new();
            d.insert("MountPath".into(), p.into());
            plist::Value::Dictionary(d)
        };
        assert!(
            !has_developer_image(&[])
                && !has_developer_image(&[m("/private/var/other")])
                && has_developer_image(&[m("/System/Developer")])
                && has_developer_image(&[m("/Developer")])
        );
    }
    #[test]
    fn timed_step_bounds_stalled_handshake_and_maps_inner_errors() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            assert_eq!(timed(Duration::from_millis(50), Failure::Tunnel, async { Ok::<_, ()>(42) }).await, Ok(42));
            assert_eq!(timed(Duration::from_millis(50), Failure::Verification, async { Err::<(), _>(()) }).await, Err(Failure::Verification));
            assert_eq!(timed(Duration::from_millis(25), Failure::Unreachable, std::future::pending::<Result<(), ()>>()).await, Err(Failure::Timeout));
        });
    }
    #[test]
    fn invalid_identity_returns_without_touching_network() {
        let missing = std::ffi::CString::new("/nonexistent/hive-pairing.plist").unwrap();
        assert_eq!(unsafe { hive_mount_ddi(1, missing.as_ptr(), missing.as_ptr(), false) }, Failure::Identity as i32);
    }
    #[test]
    fn null_ffi_arguments_fail_without_accessing_device() {
        assert_eq!(unsafe { hive_mount_ddi(1, std::ptr::null(), std::ptr::null(), false) }, Failure::Arguments as i32);
        let mut device = [0 as c_char; 8];
        assert_eq!(unsafe { hive_pair_on_device(std::ptr::null(), device.as_mut_ptr(), 8) }, Failure::Arguments as i32);
        assert_eq!(unsafe { hive_pair_on_device(c"x".as_ptr(), std::ptr::null_mut(), 8) }, Failure::Arguments as i32);
    }
    fn packet() -> Vec<u8> {
        let mut p = vec![0; 40];
        p[0] = 0x45;
        p[2..4].copy_from_slice(&40u16.to_be_bytes());
        p[12..16].copy_from_slice(&HIVE);
        p[16..20].copy_from_slice(&PHONE);
        p[20..24].copy_from_slice(&[0xab, 0xcd, 0xc0, 0x00]);
        p
    }
    #[test]
    fn reflection_keeps_ports_payload_and_checksum_sum() {
        let (mut p, orig) = (packet(), packet());
        let sum = |p: &[u8]| p.chunks_exact(2).map(|x| u16::from_be_bytes([x[0], x[1]]) as u32).sum::<u32>();
        assert!(reflect_ipv4(&mut p));
        assert_eq!(
            (&p[12..16], &p[16..20], &p[20..], sum(&p)),
            (&orig[16..20], &orig[12..16], &orig[20..], sum(&orig))
        );
    }
    #[test]
    fn invalid_or_unrelated_packets_are_unchanged() {
        let g = packet();
        let bads = [
            vec![],
            vec![0; 19],
            {
                let mut x = g.clone();
                x[0] = 0x65;
                x
            },
            {
                let mut x = g.clone();
                x[0] = 0x44;
                x
            },
            {
                let mut x = g.clone();
                x[2] = 1;
                x
            },
            {
                let mut x = g.clone();
                x[16] = 8;
                x
            },
            {
                let mut x = g;
                x[12] = 127;
                x
            },
        ];
        for mut p in bads {
            let b = p.clone();
            assert!(!reflect_ipv4(&mut p));
            assert_eq!(p, b);
        }
    }
}
