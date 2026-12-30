//! Bonjour mDNS service advertisement for on-device iOS Remote Pairing.
use crate::Failure;

// kDNSServiceErr_PolicyDenied (-65570) fires when iOS Local Network permission is denied or missing NSBonjourServices.
#[cfg(any(target_vendor = "apple", test))]
pub(super) fn bonjour_error_to_failure(err: i32) -> Failure {
    if err == -65570 { Failure::LocalNetworkDenied } else { Failure::Discovery }
}

#[cfg(target_vendor = "apple")]
mod platform {
    use super::bonjour_error_to_failure;
    use crate::Failure;
    use std::{
        ffi::{CString, c_char, c_void},
        os::unix::io::RawFd,
        sync::atomic::{AtomicI32, Ordering},
    };

    #[repr(C)]
    pub struct Service {
        _p: [u8; 0],
    }
    #[repr(C)]
    struct PollFd {
        fd: RawFd,
        events: i16,
        revents: i16,
    }
    unsafe extern "C" {
        fn DNSServiceRegister(
            s: *mut *mut Service,
            f: u32,
            iface: u32,
            n: *const c_char,
            k: *const c_char,
            d: *const c_char,
            h: *const c_char,
            p: u16,
            tl: u16,
            t: *const c_void,
            cb: *const c_void,
            ctx: *mut c_void,
        ) -> i32;
        fn DNSServiceRefSockFD(s: *mut Service) -> RawFd;
        fn DNSServiceProcessResult(s: *mut Service) -> i32;
        fn DNSServiceRefDeallocate(s: *mut Service);
        fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
    }
    unsafe extern "C" fn on_reg(
        _: *mut Service,
        _: u32,
        err: i32,
        _: *const c_char,
        _: *const c_char,
        _: *const c_char,
        ctx: *mut c_void,
    ) {
        if !ctx.is_null() && err != 0 {
            unsafe { &*(ctx as *const AtomicI32) }.store(err, Ordering::Release);
        }
    }

    pub struct Advert {
        svc: *mut Service,
        async_err: Box<AtomicI32>,
    }
    // Safety: Service pointer is owned exclusively by Advert and processed on one thread at a time.
    unsafe impl Send for Advert {}
    impl Advert {
        pub fn new(name: &str, port: u16, txt: &[u8]) -> Result<Self, Failure> {
            let (n, k, mut svc) = (
                CString::new(name).map_err(|_| Failure::Discovery)?,
                CString::new(idevice::remote_pairing::PAIRABLE_HOST_SERVICE_TYPE.trim_end_matches(".local."))
                    .map_err(|_| Failure::Discovery)?,
                std::ptr::null_mut(),
            );
            let async_err = Box::new(AtomicI32::new(0));
            let ctx = (&*async_err as *const AtomicI32) as *mut c_void;
            let err = unsafe {
                DNSServiceRegister(
                    &mut svc,
                    0,
                    0,
                    n.as_ptr(),
                    k.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    port.to_be(),
                    u16::try_from(txt.len()).map_err(|_| Failure::Discovery)?,
                    txt.as_ptr().cast(),
                    on_reg as *const c_void,
                    ctx,
                )
            };
            if err != 0 || svc.is_null() {
                return Err(bonjour_error_to_failure(err));
            }
            let ad = Self { svc, async_err };
            if let Some(f) = ad.poll_error() {
                return Err(f);
            }
            Ok(ad)
        }
        pub fn poll_error(&self) -> Option<Failure> {
            let fd = unsafe { DNSServiceRefSockFD(self.svc) };
            if fd >= 0 {
                let mut pfd = PollFd { fd, events: 0x0001, revents: 0 };
                while unsafe { poll(&mut pfd, 1, 0) } > 0 && (pfd.revents & 0x0001) != 0 {
                    let rc = unsafe { DNSServiceProcessResult(self.svc) };
                    if rc != 0 {
                        return Some(bonjour_error_to_failure(rc));
                    }
                    pfd.revents = 0;
                }
            }
            match self.async_err.load(Ordering::Acquire) {
                0 => None,
                e => Some(bonjour_error_to_failure(e)),
            }
        }
    }
    impl Drop for Advert {
        fn drop(&mut self) {
            unsafe { DNSServiceRefDeallocate(self.svc) }
        }
    }
}

#[cfg(not(target_vendor = "apple"))]
mod platform {
    use crate::Failure;
    pub struct Advert;
    impl Advert {
        pub fn new(_: &str, _: u16, _: &[u8]) -> Result<Self, Failure> {
            Err(Failure::Discovery)
        }
        pub fn poll_error(&self) -> Option<Failure> {
            None
        }
    }
}

pub use platform::Advert;
