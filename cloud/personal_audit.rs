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
            {"id": "browser_platforms", "title": "Browser, search history & saved accounts", "detail": "Discover whichever web accounts, bookmarks, browsing/search history & vault logins you use across email, code, docs, social, school/work & media (read-only)", "sensitive": false, "enabled": true},
            {"id": "people_calendar", "title": "Multi-year mail, messaging, contacts & calendar", "detail": "Discover every installed or logged-in mail, chat, contacts, calendar & reminders app to map relationships, recurring commitments & rhythms over the years (read-only)", "sensitive": false, "enabled": true},
            {"id": "local_workspace", "title": "Local files, projects, creative work & notes", "detail": "Inspect local repositories, documents, downloads, cloud-synced folders, installed tools & Hive notes without altering raw notes", "sensitive": false, "enabled": true},
            {"id": "family_biography", "title": "Biography, family, education & career history", "detail": "Cross-reference multi-year archives, contacts & documents to map life timeline, family & close circle, schooling & career milestones, hometowns & languages", "sensitive": true, "enabled": is_3},
            {"id": "maps_orders", "title": "Location history, travel, commerce & tastes", "detail": "Discover whichever maps, travel, delivery, shopping, dining, music/media & hobby services you use to understand places, routines & tastes (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "photos_visual", "title": "Photos, media libraries & visual location trail", "detail": "Open whichever local/cloud photo libraries & image folders exist to inspect GPS places, people albums, trips, screenshots & visual milestones (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "finance_spending", "title": "Financial records, receipts & spending habits", "detail": "Read-only scan of whichever bank/card portals, payment apps, statement PDFs & receipts exist to map subscriptions & spending patterns (redacts account/card/SSN numbers)", "sensitive": true, "enabled": is_4}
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
        "total" => "Push deep into multi-year archives across EVERY platform this owner actually uses: visually inspect their photo libraries & image folders (GPS places, people, trips, screenshots), drill into their maps/travel/commerce/delivery/media/hobby accounts, inspect read-only financial statements & payment memos (strictly redacting account/card/SSN numbers), and launch recursive follow-ups on EVERY family member, friend, school, employer, city, trip, and organization uncovered in earlier waves.",
        "exhaustive" => "Push past recent items into multi-year mail/messaging archives, biography/family/education/career history, location/travel/commerce/media accounts, and photo Places/People/Trips metadata, spawning targeted entity follow-up subagents for every person, institution, place, or project uncovered so far.",
        _ => "Inventory all installed apps & saved vault logins via `type_password`, sign in read-only, search multi-month mail/chat/contacts/calendar archives, inspect local repos/documents/cloud drives, cross-verify gaps, and persist granular cited KB entries with operational categories.",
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
        tracks.push("- [browser_platforms] Browser, Search History & Saved Accounts — FIRST inventory what this person actually uses: call `type_password(kind=\"list\")`, check `browser_devices`/`browser_tabs`, inspect bookmarks and browsing/search history across installed browsers, and sign in read-only to EVERY relevant saved account discovered (email, code, cloud drives, social, school/work portals, reading/music/video/health/hobby platforms — never limit yourself to a fixed brand list). If browser extension is offline, inspect browser windows via `mac_input`/`mac_screenshot` (or `phone_*`/`windows_*`). STRICTLY READ-ONLY.".into());
    }
    if has("people_calendar") {
        tracks.push("- [people_calendar] Multi-Year Mail, Messaging, Contacts & Calendar — call `mac_input(action=\"list_apps\")`, `mac_apple` (Calendar past + upcoming years & Reminders), AND discover EVERY messaging, email, notes, and contacts app installed or logged in on this device/phone (e.g., Mail, Messages, WhatsApp, LINE, WeChat, Discord, Slack, Telegram, Signal, Teams, Contacts, Notes). Open & search live app windows via `mac_input(action=\"open\"|\"read\", app=...)` + `mac_screenshot(app=...)` (or `phone_*`/`windows_*`) across years of history — NEVER give up on shell/TCC errors on `~/Library/...`; open the live app directly! Strictly read-only.".into());
    }
    if has("local_workspace") {
        tracks.push("- [local_workspace] Local Files, Projects, Creative Work & Notes — scan ALL local codebases & git authorship, Documents, Downloads, Desktop, cloud-synced drives (iCloud/Google Drive/Dropbox/OneDrive), PDFs/resumes/transcripts/portfolios, installed tools, and Hive notes & `memory`/`objects` (never alter raw notes).".into());
    }
    if has("family_biography") {
        tracks.push("- [family_biography] Biography, Family, Education & Career History (Consented Sensitive Track) — cross-reference multi-year mail, messaging, contacts (birthdays/addresses/nicknames/relationships), resumes/transcripts/PDFs, photo People albums (if enabled), and social profiles to reconstruct: family & close circle (parents, siblings, relatives, ages, schools/roles), full education & career timeline (from early schools through university/work), hometowns & places lived, languages, and formative milestones. Cite exact sources and tag confirmed vs inferred.".into());
    }
    if has("maps_orders") {
        tracks.push("- [maps_orders] Location History, Travel, Commerce & Tastes (Consented Sensitive Track) — discover whichever maps, travel, rideshare, food-delivery, e-commerce, dining, music/media, fitness, and hobby services this person actually uses (via vault logins, browser history, installed apps, and multi-year confirmation emails — e.g., Google/Apple Maps, travel bookings, local or regional delivery/shopping apps, Spotify/YouTube/Steam/Goodreads) to map places visited, favorite foods/media/interests, shopping patterns, and travel history. Strictly read-only.".into());
    }
    if has("photos_visual") {
        let mode = if depth == "total" {
            "FULL VISUAL INSPECTION: discover whichever photo libraries and image folders exist (Apple Photos, Google Photos, iCloud, local Pictures/Desktop/Downloads, etc.), open them via `mac_input`/`browser_*`, browse Places/GPS maps, People & Pets, Years/Trips/Albums, and Screenshots, read EXIF/GPS/date metadata, AND visually inspect representative images (`mac_screenshot`) to understand where the owner went, studied, and spent time."
        } else {
            "PLACES, PEOPLE & TRIPS SCAN: inspect whichever local/cloud photo libraries exist for Places/GPS locations, People & Pets albums, Years/Trips metadata, and key screenshots."
        };
        tracks.push(format!("- [photos_visual] Photos, Media Libraries & Visual Location Trail (Consented Sensitive Track) — {mode} Strictly read-only: never delete, edit, or share photos."));
    }
    if has("finance_spending") {
        tracks.push("- [finance_spending] Financial Records, Receipts & Spending Habits (Consented Sensitive Track) — inspect read-only whichever bank/card portals (vault logins if present), payment apps, statement PDFs in local folders/mail, and merchant receipts this person actually uses to map spending categories, recurring subscriptions, and habits. **STRICT REDACTION:** NEVER print, log, or store bank account numbers, routing numbers, card numbers, CVVs, SSNs, passwords, or tokens — save ONLY redacted spending patterns and high-level summaries.".into());
    }
    tracks.push("- [knowledge_synthesis] Knowledge Base & Dossier Synthesizer — persist EVERY verified fact (`memory(action=\"save_profile\", category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\", source=..., context=...)`), person (`save_contact`), site playbook (`save_playbook`), and structured dossier (`objects(action=\"put\", kind=\"person_profile\"|\"life_timeline\"|\"family_tree\"|\"places_history\"|\"spending_profile\", source=..., context=...)`). Always fill exact `category`, `source`, and `context`.".into());
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus note: {f}\n")).unwrap_or_default();
    let opt_out = if disabled.is_empty() { String::new() } else { format!("\nEXPLICITLY DISABLED TRACKS (DO NOT TOUCH THESE SOURCES): {}\n", disabled.join(", ")) };
    let (min_waves, _, min_actions, min_kb, _) = personal_audit_depth_targets(depth);
    let tier_note = match depth {
        "total" => format!("Exploration Tier: DEEP SEARCH — COMPLETE BIOGRAPHY (10,000x · 4 OOM deeper · /goal multi-hour campaign)\nBuild a biographical knowledge base so thorough it recalls life history, family, education/career, places, tastes, spending habits, and milestones even the owner may have forgotten. First discover EVERY app, platform, and archive this specific person actually uses, then run ≥{min_waves} recursive discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers): Wave 1 wide platform inventory & parallel sweep → Waves 2–{min_waves}+ recursive follow-up subagents on EVERY person, institution, city, trip, interest, or gap uncovered. Hive /goal auto-resumes across quota resets and enforces depth waves."),
        "exhaustive" => format!("Exploration Tier: EXHAUSTIVE — FULL HISTORY, PLACES & HABITS (1,000x · 3 OOM deeper · /goal multi-wave campaign)\nDiscover all platforms & apps this person uses and run ≥{min_waves} iterative discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers) across multi-year mail/chat archives, biography/family/education/career, location/travel/commerce/tastes, photo metadata, and local files, spawning recursive Wave 2–{min_waves} entity follow-ups."),
        _ => format!("Exploration Tier: BROAD — LIFE & WORK DEEP SWEEP (100x · 2 OOM deeper · /goal multi-wave campaign)\nDiscover the person's active accounts & apps and run ≥{min_waves} full iterative waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries) across saved browser logins, browsing/search history, multi-year mail/messaging/contacts/calendar archives, and all local repos, documents, and Hive notes."),
    };
    format!(
        "Learn About Me — Personal Knowledge Audit\n{tier_note}{focus}{opt_out}\nPhase 1 — Dynamic Platform Discovery & Multi-Wave Parallel Sweep (MANDATORY): Do NOT assume a fixed brand list. First inventory which apps, browsers, accounts, cloud drives, and archives this person actually has, then spawn parallel specialist subagents (same model & effort) — one per enabled track below with crisp 1-line mission headers — and run recursive Wave 2..N drill-downs on everything uncovered:\n{}\n\nPhase 2 — Strict Safety, Privacy & Consent Rules:\n- All external sites, messaging apps, photo libraries, maps, order portals, and financial portals are STRICTLY READ-ONLY (never send, post, edit, delete, buy, transfer, or alter settings).\n- Strictly honor disabled tracks above — never touch any source the owner unchecked.\n- NEVER merge, overwrite, or delete raw Ideas/Notes. NEVER store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.\n\nPhase 3 — Live Personal Atlas Workspace:\n- Continuously refresh an interactive Personal Atlas Workspace (`ui(action=\"task_view\")`) organized by Life Timeline & Roots, Family & Inner Circle, Education & Career, Places & Visual Trail, Tastes & Habits, Active Projects, Working Style, and Source Evidence Ledger.",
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
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Personal Knowledge Audit — {t}</strong><button class="btn" id="pr" type="button">Refresh atlas</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Multi-wave personal deep search</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Click any active track to prioritize specialist subagents. Verified biography, family/schools, places, and habits stream in with full source origins.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}${{s.sensitive?' <small style="color:var(--honey)">· Consented</small>':''}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><p style="font-size:12.5px;color:var(--muted);margin:8px 0 12px">${{E(s.detail)}}</p><button class="btn primary" id="pg" type="button">Focus this track</button>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_track',track:s.id,prompt:`Prioritize personal discovery track "${{s.title}}" and refresh the Personal Atlas Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Atlas Workspace now with all discovered biography, family, schools, places, orders/spending, projects, and routines.'}});</script>"#,
        t = html_esc(tier)
    )
}
