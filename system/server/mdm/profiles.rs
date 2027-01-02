//! Pure-Rust Apple MDM/DDM profile builders, Windows HKLM extension policy script, and CRX3 packer.
//! Zero Cloudflare dependencies; 100% self-hosted inside `hive-server`.

use sha2::{Digest, Sha256};

mod apple;
mod crx3;
mod macos;

pub const MACOS_AUTOPILOT_ID: &str = "app.hive.autopilot.macos";
pub const IOS_AUTOPILOT_ID: &str = "app.hive.autopilot.ios";
pub const IOS_APPLOCK_ID: &str = "app.hive.autopilot.ios.wake";
pub const SANTA_TEAM_ID: &str = "ZMCG7MLDV9";

pub use crate::db::config::{default_apple_events_apps, default_protected_paths, AutopilotConfig};
pub use super::enrollment::{build_enrollment_profile, ENROLLMENT_PROFILE_ID};
pub use super::santa_policy::SantaMode;
pub use apple::{
    build_ddm_activation, build_ddm_safari_declaration, build_ios_applock_wake_profile,
    build_ios_autopilot_profile, build_mdm_command_plist, build_pkg_manifest_plist,
    build_windows_extension_policy_ps1,
};
pub use crx3::{
    build_crx_updates_xml, extension_id_from_spki, load_or_generate_crx_pkcs8, pack_crx3,
    rsa_pkcs1_to_spki_der,
};
pub use macos::{build_macos_autopilot_profile, build_macos_autopilot_profile_with_mode};

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn det_uuid(seed: &str) -> String {
    let h = Sha256::digest(seed.as_bytes());
    let b = &h[..16];
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-4{:01X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6] & 0x0f, b[7], (b[8] & 0x3f) | 0x80, b[9],
        b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub(super) fn plist_wrap(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n{body}\n</plist>\n"
    )
}

/// Extracts a `<key>NAME</key><string>VAL</string>` or `<data>VAL</data>` from an Apple XML plist.
pub fn plist_extract(xml: &str, key: &str, tag: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let idx = xml.find(&needle)?;
    let rest = &xml[idx + needle.len()..];
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = rest.find(&open)? + open.len();
    let e = rest[s..].find(&close)?;
    Some(rest[s..s + e].trim().to_string())
}

pub fn hex_short(s: &str) -> String {
    let h = Sha256::digest(s.as_bytes());
    h[..8].iter().map(|b| format!("{b:02x}")).collect()
}
