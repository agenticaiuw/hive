//! iOS Autopilot profiles, Apple DDM declarations, MDM command plists, pkg manifests, and Windows HKLM scripts.

use super::{det_uuid, hex_short, plist_wrap, xml_escape, IOS_APPLOCK_ID, IOS_AUTOPILOT_ID};
use hive_protocol::b64;
use serde_json::{json, Value};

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
