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
        { let mut x = g.clone(); x[0] = 0x65; x },
        { let mut x = g.clone(); x[0] = 0x44; x },
        { let mut x = g.clone(); x[2] = 1; x },
        { let mut x = g.clone(); x[16] = 8; x },
        { let mut x = g; x[12] = 127; x },
    ];
    for mut p in bads {
        let b = p.clone();
        assert!(!reflect_ipv4(&mut p));
        assert_eq!(p, b);
    }
}
