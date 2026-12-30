//! CI helper (phone.yml): generate iOS development provisioning profiles & entitlements via App Store Connect API.
use hive_protocol::b64;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const API: &str = "https://api.appstoreconnect.apple.com/v1";
fn env(k: &str) -> Result<String, String> {
    std::env::var(k).map_err(|_| format!("{k} isn't set"))
}
fn b64url(d: &[u8]) -> String {
    b64::encode(d).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

fn token() -> Result<String, String> {
    let bad = || "ASC_KEY_P8 isn't an App Store Connect .p8 key".to_string();
    let raw = env("ASC_KEY_P8")?;
    let pem = if raw.contains("-----BEGIN") {
        raw
    } else {
        String::from_utf8(b64::decode(&raw).ok_or_else(bad)?).map_err(|_| bad())?
    };
    let der = b64::decode(&pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>()).ok_or_else(bad)?;
    let (rng, now) = (ring::rand::SystemRandom::new(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs());
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).map_err(|_| bad())?;
    let body = format!(
        "{}.{}",
        b64url(json!({"alg":"ES256","kid":env("ASC_KEY_ID")?,"typ":"JWT"}).to_string().as_bytes()),
        b64url(
            json!({"iss":env("ASC_ISSUER_ID")?,"iat":now,"exp":now+1200,"aud":"appstoreconnect-v1"})
                .to_string()
                .as_bytes()
        )
    );
    Ok(format!("{body}.{}", b64url(key.sign(&rng, body.as_bytes()).map_err(|_| bad())?.as_ref())))
}

struct Asc(String);
impl Asc {
    fn call(&self, m: &str, p: &str, b: Option<Value>) -> Result<Value, (u16, String)> {
        let r = ureq::request(m, &format!("{API}/{p}")).set("Authorization", &format!("Bearer {}", self.0));
        match match b {
            Some(v) => r.set("Content-Type", "application/json").send_string(&v.to_string()),
            None => r.call(),
        } {
            Ok(r) => Ok(serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or(Value::Null)),
            Err(ureq::Error::Status(s, r)) => {
                let e: Value = serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or(Value::Null);
                Err((s, e["errors"][0]["code"].as_str().unwrap_or("").into()))
            }
            Err(e) => Err((0, e.kind().to_string())),
        }
    }
    fn must(&self, m: &str, p: &str, b: Option<Value>) -> Result<Value, String> {
        self.call(m, p, b)
            .map_err(|(s, c)| format!("ASC refused {m} {} ({s} {c})", p.split(['?', '/']).next().unwrap_or(p)))
    }
    fn list(&self, p: &str) -> Result<Vec<Value>, String> {
        Ok(self.must("GET", p, None)?["data"].as_array().cloned().unwrap_or_default())
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("::error title=iPhone signing::{e}");
        std::process::exit(1);
    }
}

fn device_name(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '\''))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let clipped: String = cleaned.chars().take(50).collect();
    let trimmed = clipped.trim();
    if trimmed.is_empty() { "iOS device".into() } else { trimmed.into() }
}

fn normalize_udid(raw: &str) -> Result<String, String> {
    let u = raw.trim().to_ascii_uppercase();
    if hive_phone::bootstrap::valid(&u) {
        Ok(u)
    } else {
        Err("Invalid iOS device UDID format.".into())
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (out, ids) =
        args.split_first().filter(|(_, ids)| !ids.is_empty()).ok_or("usage: hive-provision <out> <bundle id>...")?;
    let (out, asc) = (std::path::Path::new(out), Asc(token()?));
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let ev: Value = std::env::var("GITHUB_EVENT_PATH")
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let raw_udid = ev["inputs"]["udid"].as_str().unwrap_or("").trim();
    let udid = if raw_udid.is_empty() { String::new() } else { normalize_udid(raw_udid)? };
    if !udid.is_empty() {
        let name = device_name(ev["inputs"]["name"].as_str());
        // ASC API groups both iPhone and iPad devices under platform "IOS" (there is no "IPADOS" enum).
        match asc.call(
            "POST",
            "devices",
            Some(json!({"data":{"type":"devices","attributes":{"name":name,"udid":udid,"platform":"IOS"}}})),
        ) {
            Ok(_) | Err((409, _)) => {}
            Err((s, c)) => return Err(format!("Register failed ({s} {c})")),
        }
    }
    // Returns both enabled iPhone and iPad devices in the team.
    let devices = asc.list("devices?filter[platform]=IOS&filter[status]=ENABLED&limit=200")?;
    let listed: Vec<String> =
        devices.iter().map(|d| hive_phone::listing(d["attributes"]["udid"].as_str().unwrap_or(""))).collect();
    if !udid.is_empty() && !listed.contains(&hive_phone::listing(&udid)) {
        return Err("iOS device not registered or disabled in ASC; check UDID.".into());
    }
    if devices.is_empty() {
        return Err("No iOS devices registered.".into());
    }
    let identity = env("HIVE_IOS_IDENTITY")?.to_ascii_uppercase();
    let cert = asc
        .list("certificates?filter[certificateType]=DEVELOPMENT,IOS_DEVELOPMENT&limit=200")?
        .into_iter()
        .find(|c| {
            let der = b64::decode(c["attributes"]["certificateContent"].as_str().unwrap_or("")).unwrap_or_default();
            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &der)
                .as_ref()
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<String>()
                == identity
        })
        .ok_or("IOS_CERTIFICATE not found in ASC team.")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    for id in ids {
        let b_obj = match asc.list(&format!("bundleIds?filter[identifier]={id}&limit=200"))?.into_iter().find(|b| b["attributes"]["identifier"] == id.as_str()) {
            Some(b) => b, None => asc.must("POST", "bundleIds", Some(json!({"data":{"type":"bundleIds","attributes":{"identifier":id,"name":format!("Hive {id}").replace('.'," "),"platform":"IOS"}}})))?["data"].clone(),
        };
        let (bundle, bid) = (json!({"type":"bundleIds","id":b_obj["id"]}), b_obj["id"].as_str().unwrap_or(""));
        if !id.ends_with(".safari")
            && !asc
                .list(&format!("bundleIds/{bid}/bundleIdCapabilities"))?
                .iter()
                .any(|c| c["attributes"]["capabilityType"] == "NETWORK_EXTENSIONS")
        {
            asc.must("POST", "bundleIdCapabilities", Some(json!({"data":{"type":"bundleIdCapabilities","attributes":{"capabilityType":"NETWORK_EXTENSIONS"},"relationships":{"bundleId":{"data":bundle}}}})))?;
        }
        for old in asc.list(&format!("bundleIds/{bid}/profiles?limit=200"))? {
            if old["attributes"]["name"].as_str().is_some_and(|n| n.starts_with("Hive CI ")) {
                if let Err(e) = asc.must("DELETE", &format!("profiles/{}", old["id"].as_str().unwrap_or("")), None) { eprintln!("warn: skipped deleting stale ASC profile: {e}"); }
            }
        }
        let made = asc.must("POST", "profiles", Some(json!({"data":{"type":"profiles","attributes":{"name":format!("Hive CI {id} {now}"),"profileType":"IOS_APP_DEVELOPMENT"},"relationships":{"bundleId":{"data":bundle},"certificates":{"data":[{"type":"certificates","id":cert["id"]}]},"devices":{"data":devices.iter().map(|d| json!({"type":"devices","id":d["id"]})).collect::<Vec<_>>()}}}})))?;
        let prof =
            b64::decode(made["data"]["attributes"]["profileContent"].as_str().unwrap_or("")).ok_or("no profile")?;
        let ent = entitlements(&prof).ok_or("no entitlements")?;
        std::fs::write(out.join(format!("{id}.mobileprovision")), &prof).map_err(|e| e.to_string())?;
        let mut xml = vec![];
        plist::to_writer_xml(&mut xml, &ent).map_err(|e| e.to_string())?;
        std::fs::write(out.join(format!("{id}.entitlements")), xml).map_err(|e| e.to_string())?;
    }
    std::fs::write(out.join("devices.json"), json!(listed).to_string()).map_err(|e| e.to_string())?;
    println!("Profiles for {} bundle ids, listing {} iOS devices.", ids.len(), devices.len());
    Ok(())
}

fn entitlements(profile: &[u8]) -> Option<plist::Value> {
    let find = |s: &[u8]| profile.windows(s.len()).position(|w| w == s);
    let (a, b) = (find(b"<?xml")?, find(b"</plist>")? + "</plist>".len());
    plist::from_bytes::<plist::Value>(profile.get(a..b)?).ok()?.as_dictionary()?.get("Entitlements").cloned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_entitlements_inside_a_profile() {
        let mut p = b"\x30\x82junk<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>Entitlements</key><dict><key>get-task-allow</key><true/></dict></dict></plist>\x00more".to_vec();
        let e = super::entitlements(&p).unwrap();
        assert_eq!(e.as_dictionary().unwrap().get("get-task-allow").and_then(|v| v.as_boolean()), Some(true));
        p.truncate(20);
        assert!(super::entitlements(&p).is_none());
    }
    #[test]
    fn base64url_has_no_padding_or_url_characters() {
        assert_eq!(super::b64url(&[0xfb, 0xff]), "-_8");
    }
    #[test]
    fn sanitizes_device_name_and_validates_udid() {
        assert_eq!(super::device_name(Some("Owner's  iPad Pro")), "Owner's iPad Pro");
        assert_eq!(super::device_name(Some("示例的iPad")), "iPad");
        assert_eq!(super::device_name(Some("示例")), "iOS device");
        assert_eq!(super::device_name(None), "iOS device");
        assert_eq!(super::device_name(Some(&"a".repeat(80))).len(), 50);
        assert_eq!(super::normalize_udid(" 00008110-001a2b3c00000000 ").unwrap(), "00008110-001A2B3C00000000");
        assert!(super::normalize_udid("not-a-udid!").is_err());
        assert!(super::normalize_udid("1234").is_err());
    }
    #[test]
    fn ios_bundle_targets_both_iphone_and_ipad() {
        let pbx = include_str!("../../automation/phone/ios/HivePhone.xcodeproj/project.pbxproj");
        assert!(pbx.contains("TARGETED_DEVICE_FAMILY = \"1,2\";"), "project.pbxproj must target iPhone and iPad");
        let build = include_str!("../../automation/phone/ios/build.sh");
        assert!(!build.contains("<key>UIDeviceFamily</key><array><integer>1</integer></array>"), "appex plist must include iPad (2)");
        assert!(!build.contains("\"UIDeviceFamily\": [1]"), "appstore Info.plist must include iPad (2)");
        assert!(build.matches("<key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>").count() >= 2);
        assert!(build.contains("--target-device iphone --target-device ipad"));
        assert!(build.contains("\"UISupportedInterfaceOrientations~ipad\""));
        assert!(build.contains("ensure_universal \"$app\""));
    }
}
