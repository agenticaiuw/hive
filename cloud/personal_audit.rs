//! "Learn About Me" Personal Knowledge Audit: 3-tier deep discovery (2/3/4 OOM),
//! recursive multi-wave prompts, deterministic depth waves, and immediate Personal Atlas HTML.
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

/// Canonicalize Learn About Me depth into the 3 deeper tiers (2 OOM / 3 OOM / 4 OOM).
/// Legacy shallow labels ("quick", "standard") upgrade to `thorough` (100x); "deep" upgrades to `total` (10,000x).
pub fn personal_audit_depth_id(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "total" | "deep" | "4oom" | "10000x" | "extreme" => "total",
        "exhaustive" | "3oom" | "1000x" => "exhaustive",
        _ => "thorough",
    }
}

/// Deterministic multi-wave targets: (min_waves, max_forced_waves, min_actions, min_kb_entries, goal_nudge_cap).
pub fn personal_audit_depth_targets(depth: &str) -> (usize, usize, usize, usize, usize) {
    match personal_audit_depth_id(depth) {
        "total" => (8, 12, 400, 220, 48),
        "exhaustive" => (4, 6, 180, 100, 28),
        _ => (2, 3, 60, 35, 16),
    }
}

pub fn personal_audit_plan_for(depth: &str) -> Value {
    let d = personal_audit_depth_id(depth);
    let (is_3, is_4) = (matches!(d, "exhaustive" | "total"), d == "total");
    json!({
        "title": "Learn About Me — Personal Knowledge Audit",
        "depth": d,
        "steps": [
            {"id": "browser_platforms", "title": "Browser, search history & saved accounts", "detail": "Discover whichever web accounts, bookmarks, search history & logins you use across work, craft, reading, media, social, health & hobbies (read-only)", "sensitive": false, "enabled": true},
            {"id": "people_calendar", "title": "Multi-year mail, messaging, contacts & calendar", "detail": "Discover every installed or logged-in email, chat, contacts, calendar & reminders app to map relationships, commitments & life rhythms (read-only)", "sensitive": false, "enabled": true},
            {"id": "local_workspace", "title": "Local files, creative work, projects & notes", "detail": "Discover and inspect local folders, cloud drives, documents, creative/professional projects, installed apps & Hive notes without altering raw notes", "sensitive": false, "enabled": true},
            {"id": "family_biography", "title": "Biography, family, roots & life history", "detail": "Cross-reference multi-year archives, contacts & documents for family & close circle, career/craft, learning milestones, hometowns & languages", "sensitive": true, "enabled": is_3},
            {"id": "maps_orders", "title": "Places, travel, commerce, media & interests", "detail": "Discover whichever maps, travel, dining, commerce, reading, podcasts, music, health & hobby services you use to understand places, routines & tastes (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "photos_visual", "title": "Photos, media libraries & visual trail", "detail": "Discover whichever local or cloud photo libraries & image folders exist to inspect GPS places, people, trips, screenshots & visual milestones (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "finance_spending", "title": "Financial records, receipts & spending habits", "detail": "Read-only scan of whichever bank/card portals, payment apps, statements & receipts exist for subscriptions & spending patterns (redacts account/card/SSN numbers)", "sensitive": true, "enabled": is_4}
        ]
    })
}

pub fn personal_audit_plan() -> Value { personal_audit_plan_for("thorough") }

pub fn eval_personal_audit_depth_gap(depth: &str, waves_done: usize, actions: usize, kb_saved: usize, tracks: &[String]) -> Option<(usize, usize, String)> {
    let d = personal_audit_depth_id(depth);
    let (min_waves, max_forced, min_actions, min_kb, _) = personal_audit_depth_targets(d);
    let cur = waves_done + 1;
    if cur >= max_forced || (cur >= min_waves && (actions >= min_actions || kb_saved >= min_kb)) { return None; }
    let next = cur + 1;
    let label = match d { "total" => "Deep Search (10,000x · 4 OOM)", "exhaustive" => "Exhaustive (1,000x · 3 OOM)", _ => "Broad (100x · 2 OOM)" };
    let tl = if tracks.is_empty() { "all enabled tracks".to_string() } else { tracks.join(", ") };
    let drill = match d {
        "total" => "Push deep into multi-year archives across EVERY platform this person actually uses: visually inspect their photo libraries & image folders (GPS places, people, trips, screenshots), drill into their maps/travel/commerce/reading/media/music/health/hobby accounts, inspect read-only financial statements & payment memos (strictly redacting account/card/SSN numbers), and launch recursive follow-ups on EVERY family member, friend, workplace, school, community, city, trip, creative interest, and organization uncovered in earlier waves.",
        "exhaustive" => "Push past recent items into multi-year mail/messaging archives, biography/family/career/craft/learning history, location/travel/commerce/reading/media/health/hobby accounts, and photo Places/People/Trips metadata, spawning targeted entity follow-up subagents for every person, community, place, interest, or project uncovered so far.",
        _ => "Inventory all installed apps, cloud drives & saved vault logins via `type_password`, sign in read-only, search multi-month mail/chat/contacts/calendar archives, inspect local files/documents/creative & professional projects, cross-verify gaps, and persist granular cited KB entries with operational categories.",
    };
    Some((next, min_waves, format!(
        "Learn About Me depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} actions and {kb_saved}/{min_kb} saved KB entries — NOT deep enough yet.\nEnabled tracks: {tl} (strictly respect disabled tracks).\nLaunch Wave {next} parallel specialist subagents now: {drill}\nSave granular cited facts (`memory` with explicit `category`, `source`, `context`) + structured dossiers (`objects`: person_profile/life_timeline/family_tree/places_history/spending_profile) and refresh the Personal Atlas Workspace (`ui(action=\"task_view\")`)."
    )))
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let def = personal_audit_plan_for(depth);
    let src = plan["steps"].as_array().filter(|a| !a.is_empty()).or_else(|| def["steps"].as_array());
    let enabled: Vec<&str> = src.into_iter().flatten().filter(|s| s["enabled"].as_bool().unwrap_or(true)).filter_map(|s| s["id"].as_str()).collect();
    let disabled: Vec<&str> = src.into_iter().flatten().filter(|s| !s["enabled"].as_bool().unwrap_or(true)).filter_map(|s| s["id"].as_str()).collect();
    let has = |id: &str| enabled.contains(&id);
    let mut tracks: Vec<String> = Vec::new();
    if has("browser_platforms") {
        tracks.push("- [browser_platforms] Browser, Search History & Saved Accounts — FIRST inventory whichever browsers, bookmarks, search histories, and saved accounts this person actually uses: call `type_password(kind=\"list\")`, check `browser_devices`/`browser_tabs`, and sign in read-only to EVERY relevant account discovered across communication, profession/craft, creative work, cloud drives/docs, reading/news/podcasts/music/video, social/community, health/fitness, and hobbies (never limit yourself to a fixed brand, student, or developer list). If browser extension is offline, inspect browser windows via `mac_input`/`mac_screenshot` (or `phone_*`/`windows_*`). STRICTLY READ-ONLY.".into());
    }
    if has("people_calendar") {
        tracks.push("- [people_calendar] Multi-Year Mail, Messaging, Contacts & Calendar — FIRST call `mac_input(action=\"list_apps\")`, `mac_apple` (Calendar past + upcoming years & Reminders), AND discover EVERY installed or logged-in email, chat, voice/video, contacts, calendar, and notes app on this device/phone (never assume specific brands). Open & search live app windows via `mac_input(action=\"open\"|\"read\", app=...)` + `mac_screenshot(app=...)` (or `phone_*`/`windows_*`) across years of history to map relationships, communities, recurring commitments, and life rhythms — NEVER give up on shell/TCC errors on `~/Library/...`; open the live app directly! Strictly read-only.".into());
    }
    if has("local_workspace") {
        tracks.push("- [local_workspace] Local Files, Creative Work, Projects & Notes — FIRST discover which local folders, cloud-synced drives, and professional or creative tools this person actually uses: scan Documents, Downloads, Desktop, synced cloud drives, writing/design/media/research/code projects (plus git authorship if any exist), portfolios/resumes/archives, installed apps, and Hive notes & `memory`/`objects` (never alter raw notes).".into());
    }
    if has("family_biography") {
        tracks.push("- [family_biography] Biography, Family, Roots & Life History (Consented Sensitive Track) — cross-reference multi-year archives, contacts (birthdays/addresses/nicknames/relationships), personal documents/resumes/portfolios, photo People albums (if enabled), and social/community profiles to reconstruct: family & close circle (parents, partner, siblings, relatives, close friends), full life timeline across education, profession/craft, creative work, and community roles, hometowns & places lived, languages, and formative milestones. Cite exact sources and tag confirmed vs inferred.".into());
    }
    if has("maps_orders") {
        tracks.push("- [maps_orders] Places, Travel, Commerce, Media & Interests (Consented Sensitive Track) — FIRST discover whichever maps, travel, transit, dining, commerce, reading/books, podcasts, music/video, health/fitness, and hobby services this person actually uses (via vault logins, browser history, installed apps, and multi-year confirmation emails — never assume specific brands) to map places visited, travel history, reading/media/music tastes, health/hobby routines, and commerce patterns. Strictly read-only.".into());
    }
    if has("photos_visual") {
        let mode = if depth == "total" {
            "FULL VISUAL INSPECTION: FIRST discover whichever local or cloud photo libraries and image folders exist on this device or browser, open them via `mac_input`/`browser_*`, browse Places/GPS maps, People & Pets, Years/Trips/Albums, and Screenshots, read EXIF/GPS/date metadata, AND visually inspect representative images (`mac_screenshot`) to understand where the owner lived, traveled, worked, created, and spent time."
        } else {
            "PLACES, PEOPLE & TRIPS SCAN: FIRST discover whichever local or cloud photo libraries and image folders exist to inspect Places/GPS locations, People & Pets albums, Years/Trips metadata, and key screenshots."
        };
        tracks.push(format!("- [photos_visual] Photos, Media Libraries & Visual Trail (Consented Sensitive Track) — {mode} Strictly read-only: never delete, edit, or share photos."));
    }
    if has("finance_spending") {
        tracks.push("- [finance_spending] Financial Records, Receipts & Spending Habits (Consented Sensitive Track) — FIRST discover whichever bank/card portals (vault logins if present), payment apps, statement PDFs in local folders/mail, invoices, and merchant receipts this person actually uses to map spending categories, recurring subscriptions, and habits. **STRICT REDACTION:** NEVER print, log, or store bank account numbers, routing numbers, card numbers, CVVs, SSNs, passwords, or tokens — save ONLY redacted spending patterns and high-level summaries.".into());
    }
    tracks.push("- [knowledge_synthesis] Knowledge Base & Dossier Synthesizer — persist EVERY verified fact (`memory(action=\"save_profile\", category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\", source=..., context=...)`), person (`save_contact`), site playbook (`save_playbook`), and structured dossier (`objects(action=\"put\", kind=\"person_profile\"|\"life_timeline\"|\"family_tree\"|\"places_history\"|\"spending_profile\", source=..., context=...)`). Always fill exact `category`, `source`, and `context`.".into());
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus note: {f}\n")).unwrap_or_default();
    let opt_out = if disabled.is_empty() { String::new() } else { format!("\nEXPLICITLY DISABLED TRACKS (DO NOT TOUCH THESE SOURCES): {}\n", disabled.join(", ")) };
    let (min_waves, _, min_actions, min_kb, _) = personal_audit_depth_targets(depth);
    let tier_note = match depth {
        "total" => format!("Exploration Tier: DEEP SEARCH — COMPLETE BIOGRAPHY (10,000x · 4 OOM deeper · /goal multi-hour campaign)\nBuild a biographical knowledge base so thorough it recalls life history, family, career/craft, creative work, reading/media/interests, health/hobbies, places, spending habits, and milestones even the owner may have forgotten. First discover EVERY app, platform, cloud drive, media library, and archive this specific person actually uses, then run ≥{min_waves} recursive discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers): Wave 1 wide platform inventory & parallel sweep → Waves 2–{min_waves}+ recursive follow-up subagents on EVERY person, community, city, trip, interest, project, or gap uncovered. Hive /goal auto-resumes across quota resets and enforces depth waves."),
        "exhaustive" => format!("Exploration Tier: EXHAUSTIVE — FULL HISTORY, PLACES & HABITS (1,000x · 3 OOM deeper · /goal multi-wave campaign)\nDiscover all platforms, apps, cloud drives & archives this person actually uses and run ≥{min_waves} iterative discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers) across multi-year mail/chat archives, biography/family/career/craft, places/travel/commerce/reading/media/health/hobbies, photo metadata, and local files, spawning recursive Wave 2–{min_waves} entity follow-ups."),
        _ => format!("Exploration Tier: BROAD — LIFE & WORK DEEP SWEEP (100x · 2 OOM deeper · /goal multi-wave campaign)\nDiscover the person's active accounts, apps & archives and run ≥{min_waves} full iterative waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries) across saved browser logins, browsing/search history, multi-year mail/messaging/contacts/calendar archives, and local files, creative/professional projects, cloud drives, and Hive notes."),
    };
    format!(
        "Learn About Me — Personal Knowledge Audit\n{tier_note}{focus}{opt_out}\nPhase 1 — Dynamic Platform Discovery & Multi-Wave Parallel Sweep (MANDATORY): Do NOT assume a fixed brand list or profession. First inventory which apps, browsers, accounts, cloud drives, media, and archives this person actually uses, then spawn parallel specialist subagents (same model & effort) — one per enabled track below with crisp 1-line mission headers — and run recursive Wave 2..N drill-downs on everything uncovered:\n{}\n\nPhase 2 — Strict Safety, Privacy & Consent Rules:\n- All external sites, messaging apps, photo libraries, maps, order portals, and financial portals are STRICTLY READ-ONLY (never send, post, edit, delete, buy, transfer, or alter settings).\n- Strictly honor disabled tracks above — never touch any source the owner unchecked.\n- NEVER merge, overwrite, or delete raw Ideas/Notes. NEVER store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.\n\nPhase 3 — Live Personal Atlas Workspace:\n- Continuously refresh an interactive Personal Atlas Workspace (`ui(action=\"task_view\")`) organized by Life Timeline & Roots, Family & Inner Circle, Career, Craft & Learning, Places & Visual Trail, Media, Interests & Habits, Active Work & Creative Projects, Working Style, and Source Evidence Ledger.",
        tracks.join("\n")
    )
}

pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let (min_waves, _, _, min_kb, _) = personal_audit_depth_targets(depth);
    let tier = match depth { "total" => "Deep Search · 10,000×", "exhaustive" => "Exhaustive · 1,000×", _ => "Broad · 100×" };
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_else(|| personal_audit_plan_for(depth)["steps"].as_array().cloned().unwrap_or_default())
        .into_iter().filter(|st| st["enabled"].as_bool().unwrap_or(true)).collect();
    let count = steps.len();
    let init = serde_json::to_string(&json!({"steps": steps, "tier": tier, "min_waves": min_waves, "min_kb": min_kb})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Audit depth (/goal)</small></div><div class="hive-kpi"><b>{count} tracks</b><small>≥{min_waves} recursive waves</small></div><div class="hive-kpi"><b>{min_kb}+</b><small>Target KB entries</small></div><div class="hive-kpi"><b>Read-only</b><small>Secrets redacted</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Personal Knowledge Audit — {t}</strong><button class="btn" id="pr" type="button">Refresh atlas</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Multi-wave personal deep search</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Click any active track to prioritize specialist subagents. Verified biography, family, work, interests, places, and habits stream in with full source origins.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}${{s.sensitive?' <small style="color:var(--honey)">· Consented</small>':''}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><p style="font-size:12.5px;color:var(--muted);margin:8px 0 12px">${{E(s.detail)}}</p><button class="btn primary" id="pg" type="button">Focus this track</button>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_track',track:s.id,prompt:`Prioritize personal discovery track "${{s.title}}" and refresh the Personal Atlas Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Atlas Workspace now with all discovered biography, family, career/craft, creative work, places, media/interests, spending, and routines.'}});</script>"#,
        t = html_esc(tier)
    )
}
