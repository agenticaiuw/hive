//! Pure-Rust Apple MDM/DDM profile builders, Windows HKLM extension policy script, and CRX3 packer.
//! Zero Cloudflare dependencies; 100% self-hosted inside `hive-server`.
use flate2::Crc;
use hive_protocol::b64;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

pub const MACOS_AUTOPILOT_ID: &str = "app.hive.autopilot.macos";
pub const IOS_AUTOPILOT_ID: &str = "app.hive.autopilot.ios";
pub const IOS_APPLOCK_ID: &str = "app.hive.autopilot.ios.wake";
pub const SANTA_TEAM_ID: &str = "ZMCG7MLDV9";

#[derive(Clone, Debug)]
pub struct AutopilotConfig {
    pub enabled: bool,
    pub server_host: String,
    pub team_id: String,
    pub santa_enabled: bool,
    pub santa_auto_allow_generated: bool,
    pub ios_supervision_enabled: bool,
    pub browser_forcelist: bool,
    pub apple_events_apps: Vec<(String, String)>,
    pub protected_paths: Vec<String>,
}

impl Default for AutopilotConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_host: String::new(),
            team_id: String::new(),
            santa_enabled: false,
            santa_auto_allow_generated: true,
            ios_supervision_enabled: false,
            browser_forcelist: true,
            apple_events_apps: default_apple_events_apps(),
            protected_paths: default_protected_paths(),
        }
    }
}

pub fn default_protected_paths() -> Vec<String> {
    [
        "~/.ssh",
        "~/Library/Keychains",
        "**/.env",
        "**/SPECS.md",
        "**/AGENTS.md",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

pub fn default_apple_events_apps() -> Vec<(String, String)> {
    let apple = |id: &str| (id.to_string(), format!(r#"identifier "{id}" and anchor apple"#));
    let dev = |id: &str, team: &str| {
        (
            id.to_string(),
            format!(r#"identifier "{id}" and anchor apple generic and certificate leaf[subject.OU] = "{team}""#),
        )
    };
    vec![
        apple("com.apple.Safari"),
        apple("com.apple.mail"),
        apple("com.apple.MobileSMS"),
        apple("com.apple.Notes"),
        apple("com.apple.finder"),
        apple("com.apple.systemevents"),
        apple("com.apple.Terminal"),
        apple("com.apple.iCal"),
        apple("com.apple.reminders"),
        apple("com.apple.Music"),
        apple("com.apple.TextEdit"),
        apple("com.apple.Preview"),
        apple("com.apple.Keynote"),
        apple("com.apple.Pages"),
        apple("com.apple.Numbers"),
        dev("com.google.Chrome", "EQHXZ8M8AV"),
        dev("com.brave.Browser", "KL8N8XSYF4"),
        dev("com.microsoft.edgemac", "UBF8T346G9"),
        dev("com.microsoft.VSCode", "UBF8T346G9"),
        dev("com.spotify.client", "2FNC3A47ZF"),
        dev("com.tinyspeck.slackmacgap", "BQR82RBBHL"),
        dev("com.hnc.Discord", "53Q6R32WPB"),
        dev("us.zoom.xos", "BJ4HAAB9B3"),
        dev("notion.id", "LBQJ96FQ8D"),
        dev("md.obsidian", "6JSW4SJWN9"),
    ]
}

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

fn plist_wrap(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n{body}\n</plist>\n"
    )
}

fn hive_code_req(bundle_or_id: &str, team_id: &str) -> String {
    let t = team_id.trim();
    if t.is_empty() {
        format!(r#"identifier "{bundle_or_id}" and anchor apple generic"#)
    } else {
        format!(
            r#"identifier "{bundle_or_id}" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "{t}""#
        )
    }
}

fn pppc_entry(ident: &str, id_type: &str, code_req: &str, auth: &str, extra: &str) -> String {
    format!(
        "<dict><key>Identifier</key><string>{}</string><key>IdentifierType</key><string>{}</string><key>CodeRequirement</key><string>{}</string><key>Authorization</key><string>{}</string>{extra}</dict>",
        xml_escape(ident), xml_escape(id_type), xml_escape(code_req), xml_escape(auth)
    )
}

/// Builds the zero-wipe Mac Autopilot `.mobileconfig` profile:
/// - Full PPPC (`SystemPolicyAllFiles`, `Accessibility`, `PostEvent`, EventKit, curated `AppleEvents`, standard-user `ScreenCapture`/`ListenEvent`)
/// - `forceBypassScreenCaptureAlert = true` (kills monthly macOS 15+ Screen Recording nags)
/// - Managed Login Items (`app.hive.daemon` + `app.hive.rootd`) + BTM notification silencing
/// - Self-hosted CRX3 `ExtensionInstallForcelist` + `ExtensionSettings` for Chrome, Brave & Edge
/// - Optional North Pole Security Santa NonRemovableSystemExtensions + PPPC FDA + FAA WatchItems
pub fn build_macos_autopilot_profile(cfg: &AutopilotConfig, crx_ext_id: Option<&str>) -> String {
    let host = cfg.server_host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    let req_app = hive_code_req("app.hive.mac", &cfg.team_id);
    let req_cli = hive_code_req("hive", &cfg.team_id);
    let req_rootd = hive_code_req("app.hive.rootd", &cfg.team_id);

    let targets = [
        ("app.hive.mac", "bundleID", req_app.as_str()),
        ("/Applications/Hive.app/Contents/MacOS/hive", "path", req_cli.as_str()),
        ("/Library/PrivilegedHelperTools/app.hive.rootd", "path", req_rootd.as_str()),
    ];
    let allow_services = [
        "SystemPolicyAllFiles",
        "SystemPolicySysAdminFiles",
        "SystemPolicyAppData",
        "SystemPolicyAppBundles",
        "SystemPolicyDesktopFolder",
        "SystemPolicyDocumentsFolder",
        "SystemPolicyDownloadsFolder",
        "SystemPolicyNetworkVolumes",
        "SystemPolicyRemovableVolumes",
        "Accessibility",
        "PostEvent",
        "Calendar",
        "Reminders",
        "AddressBook",
        "Photos",
        "MediaLibrary",
        "SpeechRecognition",
    ];
    let mut services_xml = String::new();
    for svc in allow_services {
        services_xml.push_str(&format!("<key>{svc}</key><array>"));
        for (id, typ, req) in &targets {
            services_xml.push_str(&pppc_entry(id, typ, req, "Allow", ""));
        }
        if svc == "SystemPolicyAllFiles" && cfg.santa_enabled {
            let santa_req = format!(
                r#"identifier "com.northpolesec.santa.daemon" and anchor apple generic and certificate leaf[subject.OU] = "{SANTA_TEAM_ID}""#
            );
            services_xml.push_str(&pppc_entry("com.northpolesec.santa.daemon", "bundleID", &santa_req, "Allow", ""));
        }
        services_xml.push_str("</array>");
    }
    // Apple strictly forbids Authorization=Allow for ScreenCapture and ListenEvent.
    for svc in ["ScreenCapture", "ListenEvent"] {
        services_xml.push_str(&format!("<key>{svc}</key><array>"));
        for (id, typ, req) in &targets[..2] {
            services_xml.push_str(&pppc_entry(id, typ, req, "AllowStandardUserToSetSystemService", ""));
        }
        services_xml.push_str("</array>");
    }
    // AppleEvents requires explicit per-receiver rules (wildcards are rejected by macOS).
    services_xml.push_str("<key>AppleEvents</key><array>");
    for (recv_id, recv_req) in &cfg.apple_events_apps {
        let extra = format!(
            "<key>AEReceiverIdentifier</key><string>{}</string><key>AEReceiverIdentifierType</key><string>bundleID</string><key>AEReceiverCodeRequirement</key><string>{}</string>",
            xml_escape(recv_id), xml_escape(recv_req)
        );
        services_xml.push_str(&pppc_entry("app.hive.mac", "bundleID", &req_app, "Allow", &extra));
        services_xml.push_str(&pppc_entry("/Applications/Hive.app/Contents/MacOS/hive", "path", &req_cli, "Allow", &extra));
    }
    services_xml.push_str("</array>");

    let pppc_payload = format!(
        "<dict><key>PayloadType</key><string>com.apple.TCC.configuration-profile-policy</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.pppc</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Zero-Prompt Permissions (PPPC)</string><key>Services</key><dict>{services_xml}</dict></dict>",
        det_uuid("hive.macos.pppc")
    );
    let bypass_screen_nag = format!(
        "<dict><key>PayloadType</key><string>com.apple.applicationaccess</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.screen</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Screen Capture Continuity</string><key>forceBypassScreenCaptureAlert</key><true/></dict>",
        det_uuid("hive.macos.screen")
    );
    let svc_mgmt = format!(
        "<dict><key>PayloadType</key><string>com.apple.servicemanagement</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.servicemgmt</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Managed Background Daemons</string><key>Rules</key><array><dict><key>RuleType</key><string>LabelPrefix</string><key>RuleValue</key><string>app.hive.</string><key>Comment</key><string>Hive daemon and privileged root helper</string></dict></array></dict>",
        det_uuid("hive.macos.servicemgmt")
    );
    let silence_btm = format!(
        "<dict><key>PayloadType</key><string>com.apple.notificationsettings</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.btm</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Silence Background Item Alerts</string><key>NotificationSettings</key><array><dict><key>BundleIdentifier</key><string>com.apple.BTMNotificationAgent</string><key>NotificationsEnabled</key><false/></dict></array></dict>",
        det_uuid("hive.macos.btm")
    );

    let mut payloads = vec![pppc_payload, bypass_screen_nag, svc_mgmt, silence_btm];

    if cfg.browser_forcelist {
        if let (Some(ext_id), false) = (crx_ext_id.filter(|s| s.len() == 32), host.is_empty()) {
            let update_url = format!("https://{host}/ext/updates.xml");
            let entry = format!("{ext_id};{update_url}");
            for browser in ["com.google.Chrome", "com.brave.Browser", "com.microsoft.edgemac"] {
                payloads.push(format!(
                    "<dict><key>PayloadType</key><string>{browser}</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.ext.{browser}</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Browser Extension ({browser})</string><key>ExtensionInstallForcelist</key><array><string>{}</string></array><key>ExtensionSettings</key><dict><key>{ext_id}</key><dict><key>installation_mode</key><string>force_installed</string><key>update_url</key><string>{}</string></dict></dict></dict>",
                    det_uuid(&format!("hive.macos.ext.{browser}")),
                    xml_escape(&entry),
                    xml_escape(&update_url),
                ));
            }
        }
    }

    if cfg.santa_enabled {
        let sync_url = if host.is_empty() {
            "https://127.0.0.1:8790/santa/".to_string()
        } else {
            format!("https://{host}/santa/")
        };
        let sysext = format!(
            "<dict><key>PayloadType</key><string>com.apple.system-extension-policy</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.santa.sysext</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>North Pole Santa System Extensions</string><key>AllowUserOverrides</key><true/><key>AllowedSystemExtensions</key><dict><key>{SANTA_TEAM_ID}</key><array><string>com.northpolesec.santa.daemon</string><string>com.northpolesec.santa.netd</string></array></dict><key>NonRemovableSystemExtensions</key><dict><key>{SANTA_TEAM_ID}</key><array><string>com.northpolesec.santa.daemon</string><string>com.northpolesec.santa.netd</string></array></dict></dict>",
            det_uuid("hive.macos.santa.sysext")
        );
        let santa_cfg = format!(
            "<dict><key>PayloadType</key><string>com.northpolesec.santa</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}.santa.cfg</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Santa Kernel Guardrails</string><key>SyncBaseURL</key><string>{}</string><key>ClientMode</key><integer>1</integer><key>EnableBundles</key><true/><key>FileAccessPolicyUpdateIntervalSec</key><integer>60</integer><key>FileAccessGlobalLogsPerSec</key><integer>60</integer></dict>",
            det_uuid("hive.macos.santa.cfg"),
            xml_escape(&sync_url)
        );
        payloads.push(sysext);
        payloads.push(santa_cfg);
    }

    plist_wrap(&format!(
        "<dict><key>PayloadType</key><string>Configuration</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{MACOS_AUTOPILOT_ID}</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Autopilot (macOS)</string><key>PayloadDescription</key><string>Zero-prompt permissions, persistent Accessibility across updates, automatic browser extensions, and optional Santa guardrails. Zero wipe; removable anytime.</string><key>PayloadOrganization</key><string>Hive Self-Hosted</string><key>PayloadRemovalDisallowed</key><false/><key>PayloadContent</key><array>{}</array></dict>",
        det_uuid("hive.macos.root"),
        payloads.join("\n")
    ))
}

/// Builds the opt-in Supervised iOS / iPadOS Autopilot `.mobileconfig` profile:
/// - Pre-authorized Loopback Packet Tunnel (`app.hive.xctrunner.loopback`) — zero VPN prompt
/// - USB Accessories allowed while locked (`allowUSBRestrictedMode = false`)
pub fn build_ios_autopilot_profile() -> String {
    let vpn = format!(
        "<dict><key>PayloadType</key><string>com.apple.vpn.managed</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{IOS_AUTOPILOT_ID}.loopback</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Loopback Tunnel</string><key>UserDefinedName</key><string>Hive Loopback</string><key>VPNType</key><string>VPN</string><key>VPNSubType</key><string>app.hive.xctrunner.loopback</string><key>VPN</key><dict><key>ProviderType</key><string>packet-tunnel</string><key>RemoteAddress</key><string>127.0.0.1</string><key>AuthenticationMethod</key><string>Password</string></dict><key>VendorConfig</key><dict><key>hive_loopback</key><true/></dict></dict>",
        det_uuid("hive.ios.loopback")
    );
    let usb = format!(
        "<dict><key>PayloadType</key><string>com.apple.configurator.usbrestrictedmode</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{IOS_AUTOPILOT_ID}.usb</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive USB Pairing Access</string><key>allowUSBRestrictedMode</key><false/></dict>",
        det_uuid("hive.ios.usb")
    );
    plist_wrap(&format!(
        "<dict><key>PayloadType</key><string>Configuration</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{IOS_AUTOPILOT_ID}</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Autopilot (Supervised iOS)</string><key>PayloadDescription</key><string>Pre-authorizes Hive's local loopback tunnel and keeps USB developer pairing active. Optional power-user profile.</string><key>PayloadOrganization</key><string>Hive Self-Hosted</string><key>PayloadRemovalDisallowed</key><false/><key>PayloadContent</key><array>{vpn}\n{usb}</array></dict>",
        det_uuid("hive.ios.root")
    ))
}

/// Builds a transient Single App Mode (`com.apple.app.lock`) profile to remotely wake suspended Hive iOS.
pub fn build_ios_applock_wake_profile() -> String {
    let lock = format!(
        "<dict><key>PayloadType</key><string>com.apple.app.lock</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{IOS_APPLOCK_ID}.lock</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Wake Hive iOS</string><key>App</key><dict><key>Identifier</key><string>app.hive.xctrunner</string></dict></dict>",
        det_uuid("hive.ios.applock.lock")
    );
    plist_wrap(&format!(
        "<dict><key>PayloadType</key><string>Configuration</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{IOS_APPLOCK_ID}</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Remote Wake</string><key>PayloadOrganization</key><string>Hive Self-Hosted</string><key>PayloadContent</key><array>{lock}</array></dict>",
        det_uuid("hive.ios.applock.root")
    ))
}

/// Builds Apple Declarative Device Management (DDM) JSON declarations for Safari `AlwaysOn` extension policy.
pub fn build_ddm_safari_declaration(team_id: &str) -> Value {
    let suffix = if team_id.trim().is_empty() { String::new() } else { format!(" ({})", team_id.trim()) };
    let mac_key = format!("app.hive.mac.safari{suffix}");
    let ios_key = format!("app.hive.xctrunner.safari{suffix}");
    let rule = json!({
        "State": "AlwaysOn",
        "PrivateBrowsing": "AlwaysOn",
        "AllowedDomains": ["*"]
    });
    let payload = json!({
        "ManagedExtensions": {
            mac_key: rule,
            ios_key: rule
        }
    });
    let tok = hex_short(&payload.to_string());
    json!({
        "Type": "com.apple.configuration.safari.extensions.settings",
        "Identifier": "app.hive.ddm.safari-extensions",
        "ServerToken": tok,
        "Payload": payload
    })
}

pub fn build_ddm_activation(team_id: &str) -> Value {
    let payload = json!({
        "StandardConfigurations": ["app.hive.ddm.safari-extensions"]
    });
    let tok = hex_short(&format!("{team_id}:{}", payload));
    json!({
        "Type": "com.apple.activation.simple",
        "Identifier": "app.hive.ddm.activation",
        "ServerToken": tok,
        "Payload": payload
    })
}

/// Builds an MDM command XML plist ready for Apple `/mdm/connect` delivery.
pub fn build_mdm_command_plist(command_uuid: &str, command_type: &str, params: &Value) -> String {
    let body = match command_type {
        "InstallProfile" => {
            let xml = params["payload_xml"].as_str().unwrap_or("");
            format!("<key>RequestType</key><string>InstallProfile</string><key>Payload</key><data>{}</data>", b64::encode(xml.as_bytes()))
        }
        "RemoveProfile" => {
            let id = params["identifier"].as_str().unwrap_or(IOS_APPLOCK_ID);
            format!("<key>RequestType</key><string>RemoveProfile</string><key>Identifier</key><string>{}</string>", xml_escape(id))
        }
        "InstallApplication" | "InstallEnterpriseApplication" => {
            let url = params["manifest_url"].as_str().unwrap_or("");
            format!(
                "<key>RequestType</key><string>{command_type}</string><key>ManifestURL</key><string>{}</string><key>ManagementFlags</key><integer>0</integer>",
                xml_escape(url)
            )
        }
        "InstalledApplicationList" => {
            "<key>RequestType</key><string>InstalledApplicationList</string><key>ManagedAppsOnly</key><false/>".into()
        }
        "DeviceInformation" => {
            "<key>RequestType</key><string>DeviceInformation</string><key>Queries</key><array><string>DeviceName</string><string>OSVersion</string><string>BuildVersion</string><string>ModelName</string><string>IsSupervised</string></array>".into()
        }
        "ManagedAppConfig" => {
            let bundle_id = params["bundle_id"].as_str().unwrap_or("app.hive.xctrunner");
            let url = params["url"].as_str().unwrap_or("");
            let tok = params["token"].as_str().unwrap_or("");
            format!(
                "<key>RequestType</key><string>Settings</string><key>Settings</key><array><dict><key>Item</key><string>ApplicationConfiguration</string><key>Identifier</key><string>{}</string><key>Configuration</key><dict><key>url</key><string>{}</string><key>token</key><string>{}</string></dict></dict></array>",
                xml_escape(bundle_id), xml_escape(url), xml_escape(tok)
            )
        }
        "DeclarativeManagement" => {
            "<key>RequestType</key><string>DeclarativeManagement</string>".into()
        }
        other => format!("<key>RequestType</key><string>{}</string>", xml_escape(other)),
    };
    plist_wrap(&format!(
        "<dict><key>CommandUUID</key><string>{}</string><key>Command</key><dict>{body}</dict></dict>",
        xml_escape(command_uuid)
    ))
}

/// Builds an `InstallEnterpriseApplication` manifest plist for silent root `.pkg` installs on macOS.
pub fn build_pkg_manifest_plist(pkg_url: &str, version: &str, sha256_hex: &str, size_bytes: u64) -> String {
    plist_wrap(&format!(
        "<dict><key>items</key><array><dict><key>assets</key><array><dict><key>kind</key><string>software-package</string><key>url</key><string>{}</string><key>md5-size</key><integer>{size_bytes}</integer><key>sha256</key><string>{}</string></dict></array><key>metadata</key><dict><key>bundle-identifier</key><string>app.hive.mac</string><key>bundle-version</key><string>{}</string><key>kind</key><string>software</string><key>title</key><string>Hive</string></dict></dict></array></dict>",
        xml_escape(pkg_url), xml_escape(sha256_hex), xml_escape(version)
    ))
}

/// Builds a 1-click Windows HKLM Registry policy script forcing Chrome/Edge/Brave to auto-install Hive's CRX3.
pub fn build_windows_extension_policy_ps1(host: &str, ext_id: &str) -> String {
    let clean = host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    let entry = format!("{ext_id};https://{clean}/ext/updates.xml");
    format!(
        "# Hive Browser Extension Zero-Click Policy (Windows — Chrome, Edge & Brave)\n\
         # Run once as Administrator; zero unzipping or Developer Mode required.\n\
         $entry = '{entry}'\n\
         $paths = @(\n\
           'HKLM:\\SOFTWARE\\Policies\\Google\\Chrome\\ExtensionInstallForcelist',\n\
           'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge\\ExtensionInstallForcelist',\n\
           'HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave\\ExtensionInstallForcelist'\n\
         )\n\
         foreach ($p in $paths) {{\n\
           New-Item -Path $p -Force | Out-Null\n\
           New-ItemProperty -Path $p -Name '1' -Value $entry -PropertyType String -Force | Out-Null\n\
         }}\n\
         Write-Host 'Hive browser extension policy installed for Chrome, Edge, and Brave.'\n"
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

// --- Pure-Rust CRX3 Packer (ring RSA_PKCS1_SHA256 + flate2 CRC32 ZIP store, zero Python) ---

fn encode_varint(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
}

fn encode_pb_bytes(field_num: usize, data: &[u8], out: &mut Vec<u8>) {
    encode_varint((field_num << 3) | 2, out);
    encode_varint(data.len(), out);
    out.extend_from_slice(data);
}

fn der_len(len: usize, out: &mut Vec<u8>) {
    if len < 128 {
        out.push(len as u8);
    } else if len < 256 {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
}

/// Wraps an RSA PKCS#1 SubjectPublicKey (`RSAPublicKey`) into X.509 `SubjectPublicKeyInfo` DER.
pub fn rsa_pkcs1_to_spki_der(pkcs1: &[u8]) -> Vec<u8> {
    const RSA_ALG_ID: &[u8] = &[0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut bit_str = Vec::with_capacity(pkcs1.len() + 5);
    bit_str.push(0x03);
    der_len(pkcs1.len() + 1, &mut bit_str);
    bit_str.push(0x00);
    bit_str.extend_from_slice(pkcs1);
    let mut seq = Vec::with_capacity(RSA_ALG_ID.len() + bit_str.len() + 4);
    seq.push(0x30);
    der_len(RSA_ALG_ID.len() + bit_str.len(), &mut seq);
    seq.extend_from_slice(RSA_ALG_ID);
    seq.extend_from_slice(&bit_str);
    seq
}

pub fn extension_id_from_spki(spki_der: &[u8]) -> String {
    let hash = Sha256::digest(spki_der);
    let mut out = String::with_capacity(32);
    for &b in &hash[..16] {
        out.push((b'a' + ((b >> 4) & 0x0f)) as char);
        out.push((b'a' + (b & 0x0f)) as char);
    }
    out
}

fn build_store_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let mut crc = Crc::new();
        crc.update(data);
        let sum = crc.sum();
        let nb = name.as_bytes();
        let len = data.len() as u32;
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&sum.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_offset = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn load_or_generate_crx_pkcs8(key_der_path: &Path) -> Result<Vec<u8>, String> {
    if let Ok(bytes) = std::fs::read(key_der_path) {
        if !bytes.is_empty() {
            return Ok(bytes);
        }
    }
    if let Some(p) = key_der_path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let out = Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-outform", "DER"])
        .output()
        .map_err(|e| format!("openssl genpkey failed: {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err("openssl genpkey did not return RSA-2048 PKCS#8 DER".into());
    }
    hive_protocol::write_private_atomic(key_der_path, &out.stdout).map_err(|e| e.to_string())?;
    Ok(out.stdout)
}

fn collect_ext_files(root: &Path, dir: &Path, host: Option<&str>, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for ent in entries {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".test.cjs") || name == "SPECS.md" {
            continue;
        }
        if p.is_dir() {
            collect_ext_files(root, &p, host, out)?;
        } else {
            let rel = p.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            let mut bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
            if rel == "manifest.json" {
                if let Some(h) = host.filter(|s| !s.is_empty()) {
                    if let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) {
                        v["update_url"] = json!(format!("https://{h}/ext/updates.xml"));
                        if let Ok(b) = serde_json::to_vec_pretty(&v) {
                            bytes = b;
                        }
                    }
                }
            }
            out.push((rel, bytes));
        }
    }
    Ok(())
}

/// Packs an unpacked Chromium extension directory into a signed CRX3 binary and returns `(crx_bytes, ext_id, version)`.
pub fn pack_crx3(ext_dir: &Path, key_der_path: &Path, host: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
    let pkcs8 = load_or_generate_crx_pkcs8(key_der_path)?;
    let key = RsaKeyPair::from_pkcs8(&pkcs8)
        .or_else(|_| RsaKeyPair::from_der(&pkcs8))
        .map_err(|e| format!("invalid RSA key DER: {e}"))?;
    let spki_der = rsa_pkcs1_to_spki_der(key.public().as_ref());
    let crx_id = &Sha256::digest(&spki_der)[..16];
    let ext_id = extension_id_from_spki(&spki_der);

    let mut files = Vec::new();
    collect_ext_files(ext_dir, ext_dir, host, &mut files)?;
    let version = files
        .iter()
        .find(|(n, _)| n == "manifest.json")
        .and_then(|(_, b)| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v["version"].as_str().map(String::from))
        .unwrap_or_else(|| "1.0.0".into());
    let zip_bytes = build_store_zip(&files);

    let mut signed_data = Vec::new();
    encode_pb_bytes(1, crx_id, &mut signed_data);

    let mut sign_input = Vec::with_capacity(16 + 4 + signed_data.len() + zip_bytes.len());
    sign_input.extend_from_slice(b"CRX3 SignedData\0");
    sign_input.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    sign_input.extend_from_slice(&signed_data);
    sign_input.extend_from_slice(&zip_bytes);

    let rng = SystemRandom::new();
    let mut sig = vec![0u8; key.public().modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &rng, &sign_input, &mut sig)
        .map_err(|e| format!("CRX3 RSA sign failed: {e}"))?;

    let mut proof = Vec::new();
    encode_pb_bytes(1, &spki_der, &mut proof);
    encode_pb_bytes(2, &sig, &mut proof);

    let mut header = Vec::new();
    encode_pb_bytes(2, &proof, &mut header);
    encode_pb_bytes(10000, &signed_data, &mut header);

    let mut crx = Vec::with_capacity(12 + header.len() + zip_bytes.len());
    crx.extend_from_slice(b"Cr24");
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
    crx.extend_from_slice(&header);
    crx.extend_from_slice(&zip_bytes);
    Ok((crx, ext_id, version))
}

pub fn build_crx_updates_xml(host: &str, ext_id: &str, version: &str) -> String {
    let clean = host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    format!(
        "<?xml version='1.0' encoding='UTF-8'?>\n<gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'>\n  <app appid='{}'>\n    <updatecheck codebase='https://{}/ext/hive.crx' version='{}'/>\n  </app>\n</gupdate>\n",
        xml_escape(ext_id), xml_escape(clean), xml_escape(version)
    )
}
