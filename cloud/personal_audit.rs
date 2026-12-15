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
            {"id": "browser_platforms", "title": "Browser, search history & saved accounts", "detail": "Open tabs, bookmarks, browsing/search history & vault logins (Gmail/Outlook, GitHub, Drive, LinkedIn, Canvas, X, Discord, Instagram — read-only)", "sensitive": false, "enabled": true},
            {"id": "people_calendar", "title": "Multi-year mail, messages, contacts & calendar", "detail": "Search years of Mail, Messages, LINE, Discord, Slack, Contacts, Calendar & Reminders for relationships, history & routines (read-only)", "sensitive": false, "enabled": true},
            {"id": "local_workspace", "title": "Local repos, documents, downloads & notes", "detail": "Inspect every codebase, git history, Documents, Downloads, Desktop, iCloud Drive PDFs, and Hive notes", "sensitive": false, "enabled": true},
            {"id": "family_biography", "title": "Family tree, schools & life history", "detail": "Cross-reference mail/chat/contact/doc archives for parents' names, siblings (names, ages, schools), elementary/middle/high school, college & hometowns", "sensitive": true, "enabled": is_3},
            {"id": "maps_orders", "title": "Google Maps, travel, DoorDash & order history", "detail": "Read Google Maps search history, Timeline & saved places, DoorDash/Uber Eats/Amazon orders, rideshares & flight/hotel receipts (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "photos_visual", "title": "Photos, screenshots & GPS location trail", "detail": "Open Apple Photos / Google Photos & image folders to inspect Places/GPS locations, People albums, trips, screenshots & visual milestones (read-only)", "sensitive": true, "enabled": is_3},
            {"id": "finance_spending", "title": "Bank statements, payment notes & spending habits", "detail": "Read bank/card statements, Venmo/Zelle/PayPal memos & receipts for spending categories & subscriptions (read-only; redacts account/card/SSN numbers)", "sensitive": true, "enabled": is_4}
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
        "total" => "Push deep into multi-year archives (2012–2026), visually inspect Photos (`mac_input(action=\"open\"|\"read\", app=\"Photos\")` + `mac_screenshot(app=\"Photos\")` + Google Photos Places/People/Trips), drill into Google Maps search history/Timeline/Saved Places, DoorDash/Uber Eats/Amazon/travel orders, bank statements & Venmo/Zelle/PayPal notes (redacting all account/card numbers), and follow up recursively on EVERY parent, sibling (ages/schools), elementary/middle/high school, city, trip, friend, and org found in earlier waves.",
        "exhaustive" => "Push past recent items into multi-year Mail/Messages/LINE/Discord archives, family/schooling history, Google Maps & DoorDash/Amazon/travel receipts, and Photos Places/People/Trips metadata, spawning targeted entity follow-up subagents for every person, school, city, or project uncovered so far.",
        _ => "Sign into EVERY saved login via `type_password`, search multi-month Mail/Messages/LINE/Contacts/Calendar archives, inspect all local repos & Documents/Downloads PDFs, cross-verify gaps, and persist granular cited KB entries.",
    };
    Some((next, min_waves, format!(
        "Learn About Me depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} actions and {kb_saved}/{min_kb} saved KB entries — NOT deep enough yet.\nEnabled tracks: {tl} (strictly respect disabled tracks).\nLaunch Wave {next} parallel specialist subagents now: {drill}\nSave granular cited facts (`memory`) + structured dossiers (`objects`: person_profile/life_timeline/family_tree/places_history/spending_profile) and refresh the Personal Atlas Workspace (`ui(action=\"task_view\")`)."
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
        tracks.push("- [browser_platforms] Browser, Search History & Saved Accounts — call `type_password(kind=\"list\")`, check `browser_devices`/`browser_tabs`, inspect bookmarks and Safari/Chrome browsing & search history (read-only), and sign into EVERY relevant saved website (Gmail/Outlook, GitHub, Drive/Docs, LinkedIn, Notion, Canvas/school, X/Instagram/Facebook/Discord/YouTube/Spotify web). If browser extension is offline, inspect browser windows via `mac_input`/`mac_screenshot` (or `phone_*`). STRICTLY READ-ONLY.".into());
    }
    if has("people_calendar") {
        tracks.push("- [people_calendar] Multi-Year Mail, Messages, Contacts & Calendar — call `mac_input(action=\"list_apps\")`, `mac_apple` (Calendar past + upcoming years & Reminders), AND open/search live desktop apps via `mac_input(action=\"open\"|\"read\", app=...)` + `mac_screenshot(app=...)` across **Mail**, **Messages**, **LINE**, **Contacts**, **Notes**, **Discord**, **Slack**, **Telegram** (plus `phone_*`). Search years back by sender frequency, family, schools, receipts, travel, and milestones — NEVER give up on shell/TCC errors on `~/Library/...`; open the live app window directly! Strictly read-only.".into());
    }
    if has("local_workspace") {
        tracks.push("- [local_workspace] Local Repos, Documents, Downloads & Notes — scan ALL local repos, git commit authorship, `~/Documents`, `~/Downloads`, `~/Desktop`, iCloud Drive PDFs/resumes/transcripts/essays, installed tools, and Hive notes & `memory`/`objects` (never alter raw notes).".into());
    }
    if has("family_biography") {
        tracks.push("- [family_biography] Family Tree, Schools & Life History (Consented Sensitive Track) — cross-reference multi-year Mail archives, Messages, LINE, Contacts (birthdays/addresses/nicknames/relationships), transcripts/PDFs, Photos People albums (if enabled), and social profiles to reconstruct: **father's & mother's names/backgrounds**, **siblings (names, ages/birth years, schools, cities)**, **extended family**, **elementary school, middle school, high school, university/major**, **cities & addresses lived**, languages, and formative milestones. Cite exact sources and tag confirmed vs inferred.".into());
    }
    if has("maps_orders") {
        tracks.push("- [maps_orders] Google Maps, Travel, DoorDash & Shopping History (Consented Sensitive Track) — inspect **Google Maps** (`maps.google.com` Search History, Timeline/Your Places, Saved/Starred lists, reviews) & Apple Maps, plus **DoorDash**, **Uber Eats**, **Amazon**, **Uber/Lyft**, **Instacart**, and airline/hotel/order-confirmation emails across years to map places visited, favorite restaurants/cuisines, delivery/shopping habits, and travel history. Strictly read-only.".into());
    }
    if has("photos_visual") {
        let mode = if depth == "total" {
            "FULL VISUAL INSPECTION: open **Apple Photos** (`mac_input(action=\"open\"|\"read\", app=\"Photos\")` + `mac_screenshot(app=\"Photos\")`), **Google Photos** (`photos.google.com`), and `~/Pictures`/`~/Desktop`/`~/Downloads`. Browse **Places** (GPS map & cities/countries), **People & Pets**, **Years/Trips/Albums**, and **Screenshots**, read EXIF/GPS/date metadata (`mdls`/`sips`/Photos UI), AND visually inspect representative images (`mac_screenshot`) to learn where the owner went, studied, and spent time."
        } else {
            "PLACES, PEOPLE & TRIPS SCAN: open **Apple Photos** (`mac_input(action=\"open\"|\"read\", app=\"Photos\")` + `mac_screenshot(app=\"Photos\")`) and **Google Photos** to inspect Places/GPS locations, People & Pets albums, Years/Trips metadata, and key screenshots."
        };
        tracks.push(format!("- [photos_visual] Photos, Screenshots & Location Trail (Consented Sensitive Track) — {mode} Strictly read-only: never delete, edit, or share photos."));
    }
    if has("finance_spending") {
        tracks.push("- [finance_spending] Bank Statements, Payment Notes & Spending Patterns (Consented Sensitive Track) — inspect read-only bank/card portals (vault logins if present), statement PDFs in `~/Downloads`/`~/Documents`/Mail, **Venmo / Zelle / PayPal** payment memos, and merchant receipts to map spending categories, favorite merchants, subscriptions, and habits. **STRICT REDACTION:** NEVER print, log, or store bank account numbers, routing numbers, card numbers, CVVs, SSNs, passwords, or tokens — save ONLY redacted spending patterns and high-level summaries.".into());
    }
    tracks.push("- [knowledge_synthesis] Knowledge Base & Dossier Synthesizer — persist EVERY verified fact (`memory(action=\"save_profile\", source=..., context=...)`), person (`save_contact`), site playbook (`save_playbook`), and structured dossier (`objects(action=\"put\", kind=\"person_profile\"|\"life_timeline\"|\"family_tree\"|\"places_history\"|\"spending_profile\", source=..., context=...)`). Always fill exact `source` and `context`.".into());
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus note: {f}\n")).unwrap_or_default();
    let opt_out = if disabled.is_empty() { String::new() } else { format!("\nEXPLICITLY DISABLED TRACKS (DO NOT TOUCH THESE SOURCES): {}\n", disabled.join(", ")) };
    let (min_waves, _, min_actions, min_kb, _) = personal_audit_depth_targets(depth);
    let tier_note = match depth {
        "total" => format!("Exploration Tier: DEEP SEARCH — COMPLETE BIOGRAPHY (10,000x · 4 OOM deeper · /goal multi-hour campaign)\nBuild a biographical knowledge base so thorough it recalls schools, family details, places, trips, spending habits, and life milestones even the owner may have forgotten. Run ≥{min_waves} recursive discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers): Wave 1 wide parallel sweep → Waves 2–{min_waves}+ recursive follow-up subagents on EVERY person, school, city, trip, merchant, or gap discovered across Photos, Maps, 2012–2026 Mail/Messages/LINE archives, Contacts, Docs, and Browser history. Hive /goal auto-resumes across quota resets and enforces depth waves."),
        "exhaustive" => format!("Exploration Tier: EXHAUSTIVE — FULL HISTORY, PLACES & SPENDING (1,000x · 3 OOM deeper · /goal multi-wave campaign)\nRun ≥{min_waves} iterative discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers) across multi-year mail/chat archives, family & schooling history, Google Maps & DoorDash/shopping orders, Photos Places/People/Trips, and all local repos & saved platforms, spawning recursive Wave 2–{min_waves} entity follow-ups."),
        _ => format!("Exploration Tier: BROAD — LIFE & WORK DEEP SWEEP (100x · 2 OOM deeper · /goal multi-wave campaign)\nRun ≥{min_waves} full iterative waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries) across every saved login, browsing/search history, multi-year Mail/Messages/LINE/Discord/Contacts/Calendar archives, and all local repos, Documents/Downloads PDFs, and Hive notes."),
    };
    format!(
        "Learn About Me — Personal Knowledge Audit\n{tier_note}{focus}{opt_out}\nPhase 1 — Multi-Wave Parallel Discovery (MANDATORY): Immediately spawn parallel specialist subagents (same model & effort) — one per enabled track below with crisp 1-line mission headers — then run recursive Wave 2..N drill-downs on everything uncovered:\n{}\n\nPhase 2 — Strict Safety, Privacy & Consent Rules:\n- All external sites, messaging apps, Photos, Maps, order portals, and bank portals are STRICTLY READ-ONLY (never send, post, edit, delete, buy, transfer, or alter settings).\n- Strictly honor disabled tracks above — never touch any source the owner unchecked.\n- NEVER merge, overwrite, or delete raw Ideas/Notes. NEVER store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.\n\nPhase 3 — Live Personal Atlas Workspace:\n- Continuously refresh an interactive Personal Atlas Workspace (`ui(action=\"task_view\")`) organized by Life Timeline & Roots, Family & Inner Circle, Education & Career, Places & Photo Trail, Spending & Tastes, Active Projects, Mind Model, and Source Evidence Ledger.",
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
