//! macOS Autopilot `.mobileconfig` builder (PPPC, screen nag bypass, BTM, browser CRX forcelist, Santa).

use super::{
    det_uuid, plist_wrap, xml_escape, AutopilotConfig, MACOS_AUTOPILOT_ID, SANTA_TEAM_ID,
};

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
