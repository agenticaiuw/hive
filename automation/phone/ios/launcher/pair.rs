//! On-device Remote Pairing (iOS 27+) TCP listener, dual-stack accept loop, and generation cancellation.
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

#[path = "bonjour.rs"]
mod bonjour;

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
        assert_eq!(bonjour::bonjour_error_to_failure(-65570), Failure::LocalNetworkDenied);
        assert_eq!(bonjour::bonjour_error_to_failure(-65537), Failure::Discovery);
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
            assert!(
                v6.is_ok() || v6.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse),
                "v6 bind failed: {:?}",
                v6.err()
            );
        });
    }
}
