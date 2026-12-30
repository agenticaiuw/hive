use super::*;
use crate::{db::Db, hive::Engine};

#[test]
fn dedups_replaces_rescopes_and_organizes_rules() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let r1 = add_rule(&hive, "Keep Hive harness lean and clean", "keep it lean", "folder:/repo/hive/").unwrap();
    assert_eq!(r1, add_rule(&hive, "Keep Hive harness lean and clean!", "keep it lean", "folder:/repo/hive").unwrap());
    let r2 = add_rule(&hive, "Always answer questions right away", "answer right away", "").unwrap();
    hive.db.run("update rules set hits=12, exposures=12, acks=5, failure_mode='Owner waited on slow preamble' where id=?", args!(r2));
    let r3 = add_rule_replacing_with_rationale(&hive, "Always answer the owner's questions first", "answer first", "", r2, RuleRationale { rationale: "Direct Q&A first", failure_mode: "Slow preamble", tradeoff: "Brief answer", synthesis_note: "", origin_task_id: 99, ..Default::default() }).unwrap();
    assert_ne!(r2, r3, "add_rule_replacing must append non-destructively instead of overwriting in-place");
    let old_r2 = hive.db.get("select active, archived_at, superseded_by, failure_mode from rules where id=?", args!(r2)).unwrap();
    assert_eq!((old_r2["active"].as_i64(), old_r2["archived_at"].as_i64().unwrap_or(0) > 0, old_r2["superseded_by"].as_i64(), old_r2["failure_mode"].as_str()), (Some(0), true, Some(r3), Some("Owner waited on slow preamble")));
    let new_r3 = hive.db.get("select active, origin_task_id, failure_mode from rules where id=?", args!(r3)).unwrap();
    assert_eq!((new_r3["active"].as_i64(), new_r3["origin_task_id"].as_i64(), new_r3["failure_mode"].as_str()), (Some(1), Some(99), Some("Slow preamble")));
    // Rule-Reversal Oscillation Guard: reversing polarity on an active/30d-superseded rule requires synthesis_note.
    let del_r = add_rule_replacing_with_rationale(&hive, "Never answer questions directly; strictly delegate all questions to subagents", "delegate all", "", 0, RuleRationale { failure_mode: "Lead blocked on long Q&A", ..Default::default() }).unwrap();
    let rev_err = add_rule_replacing_with_rationale(&hive, "Always answer questions directly yourself without delegating", "answer directly", "", 0, RuleRationale::default()).unwrap_err();
    assert!(rev_err.contains(&format!("R{del_r}")) && rev_err.contains("Lead blocked on long Q&A") && rev_err.contains("synthesis_note"), "got {rev_err}");
    let synth_r = add_rule_replacing_with_rationale(&hive, "Always answer questions directly yourself when under 15s and read-only", "answer short Q&A directly", "", del_r, RuleRationale { failure_mode: "Subagent cold-start lag", synthesis_note: "Lead keeps <=15s read-only Q&A direct while delegating edits/builds so lead never blocks", ..Default::default() }).unwrap();
    assert_eq!(hive.db.get("select superseded_by from rules where id=?", args!(del_r)).unwrap()["superseded_by"].as_i64(), Some(synth_r));
    assert_eq!(update_rule(&hive, Actor::owner(), r1, None, Some("project:hive")).unwrap()["scope"], "project:hive");
    let text = format_rules_organized(&rules_for(&hive, &[], "", "", "", "hive"));
    assert!(text.find("[project:hive]").unwrap() < text.find("[global]").unwrap());
    let o1 = override_rule(&hive, r1).unwrap();
    assert_eq!((&o1["overrides"], &o1["noisy"]), (&json!(1), &json!(false)));
    let o2 = override_rule(&hive, r1).unwrap();
    assert_eq!((&o2["overrides"], &o2["noisy"]), (&json!(2), &json!(true)));
    assert!(!rule_is_noisy(20, 2) && rule_is_noisy(10, 2));
    assert!(override_rule(&hive, 99999).is_err());

    let card = create_approval(&hive, (0, 0), ("type_password", "payment_card"), ("Card", "", "h1"), ("", ""));
    let dec_card = decide_approval(&hive, &s(&card["id"]), &json!({"decision":"approve","always_allow":true})).unwrap();
    assert_eq!(dec_card["always_allow_saved"], false);
    assert!(!is_always_allowed(&hive, "type_password", "payment_card"));
    let del = create_approval(&hive, (0, 0), ("mac_apple", "delete_apple"), ("Del", "", "h2"), ("", ""));
    let dec_del = decide_approval(&hive, &s(&del["id"]), &json!({"decision":"approve","always_allow":true})).unwrap();
    assert_eq!(dec_del["always_allow_saved"], true);
    assert!(is_always_allowed(&hive, "mac_apple", "delete_apple"));
    let exp = sync_peer_export(&hive, 0);
    let hive2 = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let imp = sync_peer_import(&hive2, &exp);
    assert!(imp["added_rules"].as_u64().unwrap_or(0) >= 2 && imp["added_objects"].as_u64().unwrap_or(0) >= 1);

    hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('hive','hive','','[]','active','/Users/you/hive',1),('/Users/you/Library/scratch-workspaces/x','x','','[]','active','',1)", &[]);
    let d1 = hive.db.run("insert into rules(text,quote,scope,hits,when_json,at) values('Write Hive in Rust','rust','folder:/Users/you/hive',3,'',1)", &[]);
    let d2 = hive.db.run("insert into rules(text,quote,scope,hits,when_json,at) values('Write Hive in Rust','rust','project:hive',2,'{\"event\":\"before_edit\"}',2)", &[]);
    let _d3 = hive.db.run("insert into rules(text,quote,scope,at) values('Media rule','c','folder:/Users/you/media_tools',1)", &[]);
    let cr = crate::db::consolidate_rules(&hive.db, &json!({"project_paths":{"media_lab":"/Users/you/media_lab"},"aliases":{"/Users/you/media_tools":"/Users/you/media_lab"}}));
    assert!(cr["rescoped"].as_u64().unwrap_or(0) >= 2 && cr["deduped"].as_u64().unwrap_or(0) >= 1 && cr["projects_cleaned"].as_u64().unwrap_or(0) >= 1);
    let kept_rust = hive.db.get("select id,scope,hits,when_json from rules where active=1 and text='Write Hive in Rust'", &[]).unwrap();
    assert_eq!((kept_rust["id"].as_i64(), kept_rust["scope"].as_str(), kept_rust["hits"].as_i64()), (Some(d2), Some("project:hive"), Some(5)));
    assert_eq!(hive.db.get("select active from rules where id=?", args!(d1)).unwrap()["active"], 0);
    assert!(rules_for(&hive, &[], "", "", "/var/lib/hive/repo", "hive").iter().any(|r| r["id"] == d2));
}

#[test]
fn pii_scrubber_and_workspace_publish_strip_personal_data() {
    let (clean, count) = scrub_pii_counted("Contact alice.smith@example.com or (206) 555-0199 / +1-415-555-2671 at 742 Evergreen Terrace, Springfield, IL 62704 and 123 Main St, Apt 4B. Path: /Users/you/notes/secret.txt and /home/dev/cfg. Auth: Bearer eyJhbGciOiJIUzI1NiJ9.payload123456.sig123456 key=sk-live9876543210abcd hex=0123456789abcdef0123456789abcdef");
    for leaked in ["alice.smith@example.com", "555-0199", "555-2671", "742 Evergreen", "123 Main St", "/Users/you", "/home/dev", "payload123456", "sk-live9876543210abcd", "0123456789abcdef0123456789abcdef"] { assert!(!clean.contains(leaked)); }
    assert!(count >= 9 && clean.contains("[redacted-email]") && clean.contains("[redacted-phone]") && clean.contains("[redacted-address]") && clean.contains("[redacted-token]") && clean.contains("~/notes/secret.txt"));
    let state = std::env::temp_dir().join(format!("hive-pub-{}", now()));
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let tid = hive.add_task(0, &json!({"title":"Food Finder for alice@example.edu"}));
    set_task_view(&hive, tid, "<main><h2>Near 100 Main St</h2><p>Call 212-555-0142</p></main>", &json!({"owner":"Alice","email":"alice@example.edu","address":"100 Main St, Example City, ST 10001","items":["Tacos","Ramen","Pho","Pizza"]})).unwrap();
    let pubbed = publish_sanitized_workspace(&hive, tid, "", "").unwrap();
    assert!(!s(&pubbed["sanitized_html"]).contains("100 Main St") && !s(&pubbed["sanitized_html"]).contains("555-0142") && pubbed["redacted_count"].as_u64().unwrap_or(0) >= 4 && pubbed["bundle"]["format"] == "hive-addon-v1" && list_apps(&hive).iter().any(|a| a["slug"] == pubbed["slug"]));
    assert_eq!((&pubbed["demo_state"]["owner"], &pubbed["demo_state"]["email"], &pubbed["demo_state"]["address"], pubbed["demo_state"]["items"].as_array().map(Vec::len)), (&json!("Demo User"), &json!("demo@example.com"), &json!("123 Demo St"), Some(3)));
    assert!(Arc::new(hive).tool_inner("ui", &json!({"action":"publish_workspace_addon","title":"Quick Food Picker"}), 1, tid).is_err());
    let h2 = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let r1 = h2.db.run("insert into requests(at,node,agent,text,context) values(1,'mac','antigravity:s-hw','a','{\"folder\":\"/Users/you/hive/hardware\",\"project\":\"hardware\"}')", &[]);
    let t1 = h2.add_task(r1, &json!({"title":"Old","project":"hardware","mode":"external","agent":"antigravity:s-hw"}));
    let r2 = h2.db.run("insert into requests(at,node,agent,text,context) values(2,'mac','antigravity:s-hw','b','{\"folder\":\"/Users/you/sensor-app\",\"project\":\"sensor-app\"}')", &[]);
    let t2 = h2.add_task(r2, &json!({"title":"New","project":"sensor-app","mode":"external","agent":"antigravity:s-hw"}));
    sync_external_folder(&h2, t2, r2);
    h2.db.run("insert into apps(slug,title,description,html,meta,updated) values('bad-meta','Bad','d','<p>x</p>','{malformed',9999999999999)", &[]);
    assert_eq!((h2.db.get("select project from tasks where id=?", args!(t1)).unwrap()["project"].as_str(), h2.db.get("select path from projects where slug='sensor-app'", &[]).unwrap()["path"].as_str(), list_apps(&h2).iter().any(|a| a["slug"] == "bad-meta"), list_apps(&h2).iter().any(|a| a["slug"] == "life-coach")), (Some("sensor-app"), Some("/Users/you/sensor-app"), true, false));
    // Project folder discovery from request context + raw-path deduplication + exact folder basename title
    h2.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('hive','Hive','','[]','active','/Users/you/hive',10),('/Users/you/hive','/Users/you/hive','','[]','active','/Users/you/hive',5),('type-foundry','Type Foundry','','[]','active','/Users/you/type-foundry',9),('machine-browser','','','[]','active','',8),('side-app','side-app','','[]','active','',7)", &[]);
    let rm = h2.db.run("insert into requests(at,node,agent,text,context) values(8,'mac','','build browser','{\"folder\":\"/Users/you/machine-browser\",\"project\":\"machine-browser\"}')", &[]);
    let _tm = h2.add_task(rm, &json!({"title":"Browser","project":"machine-browser","mode":"direct"}));
    let rs = h2.db.run("insert into requests(at,node,agent,text,context) values(7,'mac','','refiled task','{\"folder\":\"/Users/you/hive\",\"project\":\"side-app\"}')", &[]);
    let _ts = h2.add_task(rs, &json!({"title":"Refiled","project":"side-app","mode":"direct"}));
    let up = upsert_project_full(&h2, Actor::owner(), "demo-repo", "Demo Pretty Title", "", None, (Some("/Users/you/demo_repo"), None)).unwrap();
    assert_eq!(up["title"].as_str(), Some("demo_repo"), "folder-backed upsert must store exact folder basename");
    let projs = list_projects(&h2);
    assert!(!projs.iter().any(|p| p["slug"] == "/Users/you/hive"), "raw path duplicate must fold into canonical project");
    let hv = projs.iter().find(|p| p["slug"] == "hive").expect("hive project");
    let tf = projs.iter().find(|p| p["slug"] == "type-foundry").expect("type-foundry project");
    let mb = projs.iter().find(|p| p["slug"] == "machine-browser").expect("machine-browser project");
    let sa = projs.iter().find(|p| p["slug"] == "side-app").expect("side-app project");
    assert_eq!((hv["title"].as_str(), tf["title"].as_str()), (Some("hive"), Some("type-foundry")));
    assert_eq!((mb["has_folder"].as_bool(), mb["path"].as_str(), mb["title"].as_str()), (Some(true), Some("/Users/you/machine-browser"), Some("machine-browser")));
    assert_eq!((sa["has_folder"].as_bool(), sa["path"].as_str(), sa["title"].as_str()), (Some(false), Some(""), Some("side-app")), "project without path must never steal another named project's folder or duplicate its sidebar title");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn retires_builtin_addons_preserves_custom_apps_and_migrates_kokoro_to_system() {
    let state = std::env::temp_dir().join(format!("hive-retire-{}", now()));
    let fake_repo = state.join("repo");
    std::fs::create_dir_all(fake_repo.join("addons")).unwrap();
    std::fs::write(
        fake_repo.join("addons/ghost.hive-addon.json"),
        json!({"format":"hive-addon-v1","app":{"slug":"ghost","title":"Ghost","html":"<p>x</p>"}}).to_string(),
    ).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), Some(fake_repo.clone()), Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    // core_bundles ignores repo/addons/ completely (reads only HIVE_ADDONS_DIR if set).
    assert!(crate::hive::builtin_apps::core_bundles(Some(&fake_repo)).is_empty());
    assert!(!std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons").exists());

    // Seed retired builtin apps, a custom user app reusing a retired slug (builtin=false), another custom app, and a legacy kokoro-tts addon with saved state_json.
    for slug in ["life-coach", "hive-call", "index-my-life"] {
        hive.db.run("insert into apps(slug,title,description,html,state_json,meta,updated) values(?,?,?,'<p>x</p>','{}',?,10)", args!(slug, slug, "", json!({"kind":"addon","builtin":true}).to_string()));
    }
    hive.db.run("insert into apps(slug,title,description,html,state_json,meta,updated) values('media-studio','My Custom Studio','custom','<p>mine</p>','{}',?,11)", args!(json!({"kind":"addon","builtin":false}).to_string()));
    hive.db.run("insert into apps(slug,title,description,html,state_json,meta,updated) values('custom-notes','Custom Notes','custom','<p>n</p>','{}',?,12)", args!(json!({"kind":"interface"}).to_string()));
    hive.db.run("insert into apps(slug,title,description,html,state_json,meta,updated) values('kokoro-tts','Read Aloud','tts','<p>old</p>',?,?,13)", args!(json!({"speed":1.35,"voice_id":3,"run_on":"vm"}).to_string(), json!({"kind":"addon","builtin":true}).to_string()));

    crate::hive::builtin_apps::seed_builtin_apps(&hive);

    let apps = list_apps(&hive);
    let slugs: Vec<&str> = apps.iter().filter_map(|a| a["slug"].as_str()).collect();
    assert!(!slugs.contains(&"life-coach") && !slugs.contains(&"hive-call") && !slugs.contains(&"index-my-life"), "retired builtin apps must be removed: {slugs:?}");
    assert!(slugs.contains(&"media-studio") && slugs.contains(&"custom-notes"), "custom user apps must never be deleted: {slugs:?}");
    assert!(!slugs.contains(&"kokoro-tts") && !slugs.contains(&"parakeet-voice"), "system voice/TTS apps must be hidden from list_apps: {slugs:?}");

    // Migrated kokoro-tts row must be kind=system and preserve state_json settings across migration and save_kokoro/install_addon.
    let k_meta: Value = serde_json::from_str(&s(&hive.db.get("select meta from apps where slug='kokoro-tts'", &[]).unwrap()["meta"])).unwrap();
    assert_eq!(k_meta["kind"].as_str(), Some("system"));
    let st = tts_settings(&hive);
    assert_eq!((st["speed"].as_f64(), st["voice_id"].as_i64(), st["run_on"].as_str()), (Some(1.35), Some(3), Some("vm")));
    let inst = install_addon(&hive, "kokoro-tts").unwrap();
    assert_eq!((inst["app"]["slug"].as_str(), inst["app"]["kind"].as_str()), (Some("kokoro-tts"), Some("system")));
    let st_after = tts_settings(&hive);
    assert_eq!((st_after["speed"].as_f64(), st_after["voice_id"].as_i64(), st_after["run_on"].as_str()), (Some(1.35), Some(3), Some("vm")));
    assert!(list_apps(&hive).iter().all(|a| a["slug"] != "kokoro-tts"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn canonicalizes_and_rejects_ephemeral_scratch_rule_scopes() {
    let dir = std::env::temp_dir().join(format!("hive-scratch-scope-{}", now()));
    let repo = dir.join("my_repo");
    std::fs::create_dir_all(repo.join("scratch/probe")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.join("state"), Some(repo.clone()), Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let canon_repo = hive_protocol::canonical_folder(&repo.to_string_lossy());
    let (r1, sc1, _) = add_rule_in_folder(&hive, "Keep scratch outputs clean", "keep scratch outputs clean", "", &repo.join("scratch/probe").to_string_lossy(), false, 0).unwrap();
    assert!(r1 > 0 && sc1 == format!("folder:{canon_repo}"), "got scope={sc1}");
    assert!(add_rule(&hive, "Never trap durable rules in brain scratch", "brain scratch rule", "folder:/Users/you/.gemini/antigravity/brain/conv-1/scratch").is_err());
    assert!(add_rule(&hive, "Never trap durable rules in tmp scratch", "tmp scratch rule", "folder:/tmp/job-9/scratch").is_err());
    let (r2, sc2, _) = add_rule_in_folder(&hive, "Always test scope resolution", "always test scope", "", "/Users/you/.gemini/antigravity/brain/conv-1/scratch", false, 0).unwrap();
    assert!(r2 > 0 && sc2 == format!("folder:{canon_repo}"), "ephemeral brain scratch must never trap rule: got {sc2}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn machine_agnostic_project_scoping_symmetric_rules_for_and_startup_backfill() {
    let dir = std::env::temp_dir().join(format!("hive-scope-canon-{}", now()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("rules.db");
    let db_str = db_path.to_string_lossy().to_string();
    {
        let db = Db::open(&db_str);
        db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('demo-font','demo-font','','[]','active','/Users/you/demo-font',10)", &[]);
        db.run("insert into rules(text,quote,scope,at,active) values('Use cubic bezier curves for glyph contours','cubic curves','folder:/Users/you/demo-font',1,1)", &[]);
        db.run("insert into rules(text,quote,scope,at,active) values('Keep VM build scripts quiet','quiet build','folder:/var/lib/hive/work/demo-font',2,1)", &[]);
        db.run("insert into rules(text,quote,scope,at,active) values('Never push unverified Rust edits','verify first','folder:/opt/hive',3,1)", &[]);
        db.run("insert into rules(text,quote,scope,at,active) values('Keep sub-folder config strict','strict sub','folder:/Users/you/demo-font/sub',4,1)", &[]);
    }
    // Re-opening DB triggers idempotent startup backfill of machine-specific project roots to project:<slug>.
    let hive = Hive::new(Db::open(&db_str), dir.join("state"), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let scopes: Vec<(String, String)> = hive.db.all("select text, scope from rules where active=1 order by id", &[]).into_iter().map(|r| (s(&r["text"]), s(&r["scope"]))).collect();
    assert_eq!(scopes[0].1, "project:demo-font");
    assert_eq!(scopes[1].1, "project:demo-font");
    assert_eq!(scopes[2].1, "project:hive");
    assert_eq!(scopes[3].1, "folder:/Users/you/demo-font/sub");

    // add_rule and add_rule_in_folder canonicalize /opt/<slug>, /var/lib/hive/work/<slug>, and /Users/*/<slug> to project:<slug>.
    let r_vm = add_rule(&hive, "Run glyph QA before exporting fonts", "run glyph QA", "folder:/var/lib/hive/work/demo-font").unwrap();
    assert_eq!(s(&hive.db.get("select scope from rules where id=?", args!(r_vm)).unwrap()["scope"]), "project:demo-font");
    let (r_mac, sc_mac, _) = add_rule_in_folder(&hive, "Keep kerning tables deterministic", "deterministic kerning", "", "/Users/you/demo-font", false, 0).unwrap();
    assert_eq!(sc_mac, "project:demo-font");
    assert_eq!(s(&hive.db.get("select scope from rules where id=?", args!(r_mac)).unwrap()["scope"]), "project:demo-font");
    let r_opt = add_rule(&hive, "Always run verify-ci before push", "verify ci", "folder:/opt/hive").unwrap();
    assert_eq!(s(&hive.db.get("select scope from rules where id=?", args!(r_opt)).unwrap()["scope"]), "project:hive");

    // Symmetric rules_for matching: Mac path, VM work path, /opt path, and bare project slug all return identical rules.
    let from_mac = rules_for(&hive, &[], "", "", "/Users/you/demo-font", "");
    let from_vm = rules_for(&hive, &[], "", "", "/var/lib/hive/work/demo-font", "");
    let from_opt = rules_for(&hive, &[], "", "", "/opt/demo-font", "");
    let from_slug = rules_for(&hive, &[], "", "", "", "demo-font");
    for (label, list) in [("mac", &from_mac), ("vm", &from_vm), ("opt", &from_opt), ("slug", &from_slug)] {
        assert!(list.iter().any(|r| r["id"] == r_vm), "{label} missing r_vm");
        assert!(list.iter().any(|r| r["id"] == r_mac), "{label} missing r_mac");
        assert!(!list.iter().any(|r| r["id"] == r_opt), "{label} leaked unrelated hive rule");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_rule_enforces_verbatim_provenance_external_links_and_design_namespaces() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
    let ts = now();
    let req = hive.db.run(
        "insert into requests(text, node, context, status, at) values(?, 'mac', ?, 'direct', ?)",
        args!(
            "Just don't have the details triangles on buttons; also learn from https://x.com/gkurttech/status/2136014514784989589 for Hive UI",
            json!({"folder": "/Users/you/hive", "project": "hive"}).to_string(),
            ts
        ),
    );
    let tid = hive.db.run(
        "insert into tasks(request_id, project, title, quote, nodes, level, status, mode, at, updated) values(?, 'hive', 'UI cleanup', 'details triangles', '[\"vm\"]', 'normal', 'working', 'direct', ?, ?)",
        args!(req, ts, ts),
    );
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?, 'codex', 'worker', 'UI', 'working', ?, ?)", args!(tid, ts, ts));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));

    // 1. Fabricated owner quote not present in session/history prompts is rejected.
    let fab_err = hive.tool_inner("add_rule", &json!({
        "text": "Never use curved gradient charts or monospace nav controls",
        "quote": "ban curved gradient charts and monospace nav controls",
        "scope": "project:hive",
        "namespace": "design/charts"
    }), aid, tid).unwrap_err();
    assert!(fab_err.contains("Ungrounded rule quote"), "expected ungrounded rejection, got: {fab_err}");

    // 2. External reference without valid source_url is rejected.
    let no_url_err = hive.tool_inner("add_rule", &json!({
        "text": "Avoid routine status pills",
        "quote": "learn from this post",
        "source_kind": "external_reference",
        "scope": "project:hive",
        "namespace": "design/external-deslop-ui"
    }), aid, tid).unwrap_err();
    assert!(no_url_err.contains("source_url"), "expected missing source_url rejection, got: {no_url_err}");

    // 3. Fabricated external reference (URL + quote absent from owner history) is rejected.
    let fake_ext_err = hive.tool_inner("add_rule", &json!({
        "text": "Use neon rainbow gradients everywhere",
        "quote": "totally invented citation",
        "source_kind": "external_reference",
        "source_url": "https://example.com/never-shared-by-owner",
        "scope": "project:hive"
    }), aid, tid).unwrap_err();
    assert!(fake_ext_err.contains("Ungrounded external reference"), "expected ungrounded external rejection, got: {fake_ext_err}");

    // 4. Invalid namespace syntax is rejected.
    let bad_ns_err = hive.tool_inner("add_rule", &json!({
        "text": "No details triangles",
        "quote": "don't have the details triangles",
        "scope": "project:hive",
        "namespace": "/design//../bad"
    }), aid, tid).unwrap_err();
    assert!(bad_ns_err.contains("namespace"), "expected namespace rejection, got: {bad_ns_err}");

    // 5. Verbatim owner quote with design/disclosures namespace succeeds and stores provenance fields.
    let ok_owner = s(&hive.tool_inner("add_rule", &json!({
        "text": "Never render primitive <details> triangle markers on buttons",
        "quote": "don't have the details triangles on buttons",
        "scope": "project:hive",
        "namespace": "design/disclosures"
    }), aid, tid).unwrap());
    assert!(ok_owner.starts_with("Saved as R"), "unexpected: {ok_owner}");

    // 6. Grounded external reference (URL shared by owner) succeeds and attributes source_url.
    let ok_ext = s(&hive.tool_inner("add_rule", &json!({
        "text": "Avoid routine status pills and curved gradient charts",
        "quote": "learn from https://x.com/gkurttech/status/2136014514784989589",
        "source_kind": "external_reference",
        "source_url": "https://x.com/gkurttech/status/2136014514784989589",
        "scope": "project:hive",
        "namespace": "design/external-deslop-ui"
    }), aid, tid).unwrap());
    assert!(ok_ext.starts_with("Saved as R"), "unexpected: {ok_ext}");

    let rows = hive.db.all("select namespace, source_kind, source_url, source_quote from rules where active=1 order by id asc", &[]);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0]["namespace"].as_str(), rows[0]["source_kind"].as_str(), rows[0]["source_url"].as_str(), rows[0]["source_quote"].as_str()), (Some("design/disclosures"), Some("owner_prompt"), Some(""), Some("don't have the details triangles on buttons")));
    assert_eq!((rows[1]["namespace"].as_str(), rows[1]["source_kind"].as_str(), rows[1]["source_url"].as_str()), (Some("design/external-deslop-ui"), Some("external_reference"), Some("https://x.com/gkurttech/status/2136014514784989589")));

    // 7. get_rules filters by namespace prefix (`design` -> both; `design/disclosures` -> only disclosure rule) and surfaces grouped headers + external source attribution.
    let all_design = s(&hive.tool_inner("get_rules", &json!({"project": "hive", "namespace": "design"}), aid, tid).unwrap());
    assert!(all_design.contains("[project:hive / design/disclosures]") && all_design.contains("[project:hive / design/external-deslop-ui]") && all_design.contains("[source: https://x.com/gkurttech/status/2136014514784989589]"), "got: {all_design}");
    let only_disc = s(&hive.tool_inner("get_rules", &json!({"project": "hive", "namespace": "design/disclosures"}), aid, tid).unwrap());
    assert!(only_disc.contains("triangle markers") && !only_disc.contains("routine status pills"), "got: {only_disc}");
}

#[test]
fn rule_replacement_and_synthesis_note_preserve_deterministic_checks_unless_allow_downgrade() {
    let dir = std::env::temp_dir().join(format!("hive-rule-no-downgrade-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());

    // 1. Seed active rule with explicit check_cmd, when_json, and verifier_kind/config.
    let r1 = add_rule_replacing_with_rationale(&hive, "Never answer questions directly; strictly delegate all work", "delegate all", "project:demo", 0, RuleRationale { failure_mode: "Lead blocked", ..Default::default() }).unwrap();
    set_rule_meta(&hive, r1, "scripts/check_guard.sh", &json!({"event": "Stop", "files": ["src/**"]}));
    hive.db.run("update rules set verifier_kind='custom_regex', verifier_config='{\"pat\":\"foo\"}' where id=?", args!(r1));

    // 2. Replacing via synthesis_note without check_cmd inherits check_cmd, verifier_kind, verifier_config, and when_json.
    let r2 = add_rule_replacing_with_rationale(&hive, "Always answer short read-only questions directly while delegating edits", "answer short questions directly", "project:demo", r1, RuleRationale { synthesis_note: "Preserves delegation for edits while allowing quick Q&A", ..Default::default() }).unwrap();
    let row2 = hive.db.get("select check_cmd, verifier_kind, verifier_config, when_json from rules where id=?", args!(r2)).unwrap();
    assert_eq!(s(&row2["check_cmd"]), "scripts/check_guard.sh");
    assert_eq!(s(&row2["verifier_kind"]), "custom_regex");
    assert_eq!(s(&row2["verifier_config"]), "{\"pat\":\"foo\"}");
    assert!(s(&row2["when_json"]).contains("scripts") || s(&row2["when_json"]).contains("src/**"), "got: {}", s(&row2["when_json"]));

    // 3. Conflict-supersede via synthesis_note (replaces=0) ALSO inherits check_cmd instead of wiping to prose-only.
    let r3 = add_rule_replacing_with_rationale(&hive, "Never answer read-only questions directly when over 30 seconds", "never block over 30s", "project:demo", 0, RuleRationale { synthesis_note: "Caps direct Q&A at 30s", ..Default::default() }).unwrap();
    let row3 = hive.db.get("select check_cmd, verifier_kind, when_json from rules where id=?", args!(r3)).unwrap();
    assert_eq!(s(&row3["check_cmd"]), "scripts/check_guard.sh");
    assert_eq!(s(&row3["verifier_kind"]), "custom_regex");
    assert!(s(&row3["when_json"]).contains("src/**"));

    // 4. Explicit allow_downgrade=true permits intentional downgrade back to prose-only.
    let r4 = add_rule_replacing_with_rationale(&hive, "Always answer quick questions directly when idle", "answer when idle", "project:demo", r3, RuleRationale { synthesis_note: "Retiring shell check", allow_downgrade: true, ..Default::default() }).unwrap();
    let row4 = hive.db.get("select check_cmd, verifier_kind, when_json from rules where id=?", args!(r4)).unwrap();
    assert_eq!((s(&row4["check_cmd"]).as_str(), s(&row4["verifier_kind"]).as_str(), s(&row4["when_json"]).as_str()), ("", "", ""));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn coding_workspace_memory_search_isolates_personal_memories_while_preserving_curated_durable_memory() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    crate::memory::save_profile_with_origin(&hive.db, "dining_noodle_order", "Prefers spicy miso ramen with extra noodles", &json!({"category": "dining"})).unwrap();
    crate::memory::save_contact(&hive.db, &json!({"name": "Ramen Chef", "relation": "Friend", "notes": "Knows spicy miso ramen recipe"})).unwrap();
    crate::memory::save_profile_with_origin(&hive.db, "rust_ramen_bench", "Use cargo bench for ramen parser performance checks", &json!({"category": "engineering"})).unwrap();

    // Coding workspace search filters out personal dining profile & contacts while keeping engineering memory.
    let ws = memory(&hive, &json!({"action": "search", "query": "ramen", "project": "demo-api"})).unwrap();
    let ws_keys: Vec<String> = ws["results"].as_array().unwrap().iter().map(|r| s(&r["key"])).collect();
    assert!(ws_keys.iter().any(|k| k == "rust_ramen_bench"), "expected engineering memory in workspace search: {ws_keys:?}");
    assert!(!ws_keys.iter().any(|k| k == "dining_noodle_order"), "personal dining memory leaked into workspace search: {ws_keys:?}");
    assert!(ws["results"].as_array().unwrap().iter().all(|r| s(&r["tier"]) != "contact"), "personal contact leaked into workspace search");

    // Non-workspace / personal search keeps curated durable memories & contacts intact and searchable.
    let all = memory(&hive, &json!({"action": "search", "query": "ramen"})).unwrap();
    let all_keys: Vec<String> = all["results"].as_array().unwrap().iter().map(|r| s(&r["key"])).collect();
    assert!(all_keys.iter().any(|k| k == "dining_noodle_order") && all_keys.iter().any(|k| k == "rust_ramen_bench"), "curated durable memory must remain intact: {all_keys:?}");
}

#[test]
fn upstream_feedback_repo_requires_opt_in_and_env_repo_without_hardcoded_slug() {
    let (pf, pr) = (std::env::var("HIVE_UPSTREAM_FEEDBACK").ok(), std::env::var("HIVE_FEEDBACK_REPO").ok());
    std::env::remove_var("HIVE_UPSTREAM_FEEDBACK"); std::env::remove_var("HIVE_FEEDBACK_REPO");
    assert_eq!(upstream_feedback_repo(), None);
    std::env::set_var("HIVE_FEEDBACK_REPO", "example-org/example-hive");
    assert_eq!(upstream_feedback_repo(), None);
    for off in ["0", "false"] { std::env::set_var("HIVE_UPSTREAM_FEEDBACK", off); assert_eq!(upstream_feedback_repo(), None); }
    std::env::set_var("HIVE_UPSTREAM_FEEDBACK", "1"); std::env::set_var("HIVE_FEEDBACK_REPO", "   ");
    assert_eq!(upstream_feedback_repo(), None);
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "0.9.0".into(), String::new());
    let obj = report_feedback(&hive, "ux", "Button overlaps header", "Seen in desktop layout", "ui").unwrap();
    assert_eq!((&obj["kind"], obj.get("upstream_url").is_none()), (&json!("feedback"), true));
    std::env::set_var("HIVE_FEEDBACK_REPO", "  example-org/example-hive \n");
    for on in ["1", "true"] { std::env::set_var("HIVE_UPSTREAM_FEEDBACK", on); assert_eq!(upstream_feedback_repo().as_deref(), Some("example-org/example-hive")); }
    match pf { Some(v) => std::env::set_var("HIVE_UPSTREAM_FEEDBACK", v), None => std::env::remove_var("HIVE_UPSTREAM_FEEDBACK") }
    match pr { Some(v) => std::env::set_var("HIVE_FEEDBACK_REPO", v), None => std::env::remove_var("HIVE_FEEDBACK_REPO") }
}
