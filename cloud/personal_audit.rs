//! "Learn About Me" Personal Knowledge Audit: generalized multi-wave discovery across
//! real device/data boundaries, with honest time estimates and immediate Personal Atlas HTML.
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

/// Canonicalize Learn About Me depth into 3 deep multi-wave levels (`thorough`, `exhaustive`, `total`).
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

pub fn personal_audit_depth_label(depth: &str) -> &'static str {
    match personal_audit_depth_id(depth) {
        "total" => "Deep (~3–6 hr)",
        "exhaustive" => "Thorough (~1–2 hr)",
        _ => "Broad (~20 min)",
    }
}

fn canonical_step_id(id: &str) -> &'static str {
    match id.trim().to_ascii_lowercase().as_str() {
        "browser_accounts" | "browser_platforms" | "maps_orders" => "browser_accounts",
        "communications_calendar" | "people_calendar" | "family_biography" => "communications_calendar",
        "files_apps" | "local_workspace" => "files_apps",
        "photos_media" | "photos_visual" => "photos_media",
        "finances" | "finance_spending" => "finances",
        _ => "",
    }
}

pub fn personal_audit_plan_for(depth: &str) -> Value {
    let d = personal_audit_depth_id(depth);
    let (with_media, with_fin) = (matches!(d, "exhaustive" | "total"), d == "total");
    json!({
        "title": "Learn About Me",
        "depth": d,
        "steps": [
            {"id": "browser_accounts", "title": "Browser & online accounts", "enabled": true},
            {"id": "communications_calendar", "title": "Mail, messages, contacts & calendar", "enabled": true},
            {"id": "files_apps", "title": "Files, projects & local apps", "enabled": true},
            {"id": "photos_media", "title": "Photos & media libraries", "enabled": with_media},
            {"id": "finances", "title": "Finances & receipts", "enabled": with_fin}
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
    let label = personal_audit_depth_label(d);
    let tl = if tracks.is_empty() { "all enabled sources".to_string() } else { tracks.join(", ") };
    let drill = match d {
        "total" => "Push deep into multi-year archives across EVERY enabled source: inspect all discovered online accounts, mail/messaging/contact histories, local files/apps, photo/media libraries (places, people, trips, screenshots), and read-only financial records/receipts (strictly redacting account/card/SSN numbers). Launch recursive follow-ups on every person, organization, place, craft, interest, project, and life milestone uncovered in earlier waves.",
        "exhaustive" => "Push past recent items into multi-year archives across every enabled source, cross-referencing relationships, background/roots, places, routines, interests, and photo/media metadata, and spawning recursive follow-up subagents for newly discovered people, projects, and themes.",
        _ => "Inventory all installed apps, synced drives, and saved vault logins (`type_password(kind=\"list\")`), sign in read-only, scan enabled browser, communication/calendar, and local file sources, cross-verify gaps, and save granular cited KB entries.",
    };
    Some((next, min_waves, format!(
        "Learn About Me depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} actions and {kb_saved}/{min_kb} saved KB entries — keep digging deeper.\nEnabled sources: {tl} (strictly respect disabled sources).\nLaunch Wave {next} parallel specialist subagents now: {drill}\nSave granular cited facts (`memory` with explicit `category`, `source`, `context`) + structured dossiers (`objects`: person_profile/life_timeline/relationships/places_history/spending_profile) and refresh the Personal Atlas Workspace (`ui(action=\"task_view\")`)."
    )))
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let def = personal_audit_plan_for(depth);
    let src = plan["steps"].as_array().filter(|a| !a.is_empty()).or_else(|| def["steps"].as_array());
    let mut enabled: Vec<&'static str> = Vec::new();
    let mut disabled: Vec<&'static str> = Vec::new();
    for st in src.into_iter().flatten() {
        let id = canonical_step_id(st["id"].as_str().unwrap_or(""));
        if id.is_empty() { continue; }
        if st["enabled"].as_bool().unwrap_or(true) {
            if !enabled.contains(&id) { enabled.push(id); }
        } else if !disabled.contains(&id) {
            disabled.push(id);
        }
    }
    disabled.retain(|id| !enabled.contains(id));
    let has = |id: &str| enabled.contains(&id);
    let mut tracks: Vec<String> = Vec::new();
    if has("browser_accounts") {
        tracks.push("- [browser_accounts] Browser & Online Accounts — FIRST inventory whichever browsers, bookmarks, search histories, and saved accounts this person actually uses: call `type_password(kind=\"list\")`, inspect `browser_devices`/`browser_tabs`, and sign in read-only to EVERY relevant account discovered across their life (work, craft, creative tools, cloud drives, reading/media/music, social/communities, maps/travel, commerce, health, hobbies — never limit yourself to a fixed brand or profession list). If the browser extension is offline, inspect browser windows via `mac_input`/`mac_screenshot` (or `phone_*`/`windows_*`). Strictly read-only.".into());
    }
    if has("communications_calendar") {
        tracks.push("- [communications_calendar] Mail, Messages, Contacts & Calendar — FIRST call `mac_input(action=\"list_apps\")`, `mac_apple` (Calendar past + upcoming years & Reminders), AND discover EVERY installed or logged-in email, chat, voice/video, contacts, and calendar app on this device/phone (never assume specific brands). Open & search live app windows via `mac_input(action=\"open\"|\"read\", app=...)` + `mac_screenshot(app=...)` (or `phone_*`/`windows_*`) across multi-year history to reconstruct relationships, family/inner circle, life timeline, commitments, and routines — NEVER stop on shell/TCC permission errors on `~/Library/...`; open the live app directly! Strictly read-only.".into());
    }
    if has("files_apps") {
        tracks.push("- [files_apps] Files, Projects & Local Apps — Discover whichever local folders, cloud-synced drives, documents, creative/professional projects, resumes/portfolios, installed apps, and Hive notes/memory this person uses (never alter raw notes) to understand their work, background, tools, and ongoing priorities.".into());
    }
    if has("photos_media") {
        let mode = if depth == "total" {
            "FULL VISUAL INSPECTION: discover whichever local or cloud photo libraries and image folders exist, open them via `mac_input`/`browser_*`, browse Places/GPS maps, People & Pets, Years/Trips/Albums, and Screenshots, inspect metadata, AND visually review representative images (`mac_screenshot`) to understand places lived/visited, people, events, and milestones."
        } else {
            "PLACES, PEOPLE & TRIPS SCAN: discover whichever local or cloud photo libraries and image folders exist and inspect Places/GPS locations, People & Pets albums, Years/Trips metadata, and key screenshots."
        };
        tracks.push(format!("- [photos_media] Photos & Media Libraries — {mode} Strictly read-only: never edit, delete, or share media."));
    }
    if has("finances") {
        tracks.push("- [finances] Finances & Receipts — Discover whichever bank/card portals (via vault logins if present), payment apps, statement PDFs, invoices, and receipts exist to map recurring subscriptions and spending habits. **STRICT REDACTION:** NEVER print, log, or store account numbers, routing numbers, card numbers, CVVs, SSNs, passwords, or tokens — save ONLY redacted high-level spending patterns.".into());
    }
    tracks.push("- [knowledge_synthesis] Knowledge Base & Dossier Synthesizer — persist EVERY verified fact (`memory(action=\"save_profile\", category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\", source=..., context=...)`), person (`save_contact`), site playbook (`save_playbook`), and structured dossier (`objects(action=\"put\", kind=\"person_profile\"|\"life_timeline\"|\"relationships\"|\"places_history\"|\"spending_profile\", source=..., context=...)`). Always fill exact `category`, `source`, and `context`.".into());
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus: {f}\n")).unwrap_or_default();
    let opt_out = if disabled.is_empty() { String::new() } else { format!("\nEXPLICITLY DISABLED SOURCES (DO NOT TOUCH): {}\n", disabled.join(", ")) };
    let (min_waves, _, min_actions, min_kb, _) = personal_audit_depth_targets(depth);
    let label = personal_audit_depth_label(depth);
    let depth_note = match depth {
        "total" => format!("Depth: {label} — Deep multi-hour /goal discovery\nBuild a comprehensive, cited personal knowledge base covering biography/roots, family & inner circle, work/craft, projects, places, interests, routines, and patterns uncovered across all enabled sources. First discover EVERY app, account, drive, library, and archive this person actually uses, then run ≥{min_waves} recursive waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers): Wave 1 wide inventory & parallel sweep → Waves 2–{min_waves}+ recursive follow-up subagents on every person, organization, place, project, or gap uncovered."),
        "exhaustive" => format!("Depth: {label} — Multi-wave /goal discovery\nDiscover all apps, accounts, drives, and archives across enabled sources and run ≥{min_waves} iterative discovery waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries/dossiers), spawning recursive Wave 2–{min_waves} entity follow-ups on newly discovered people, work, places, and themes."),
        _ => format!("Depth: {label} — Focused multi-wave /goal discovery\nDiscover active accounts, apps, and archives across enabled sources and run ≥{min_waves} full iterative waves (target ≥{min_actions} actions & ≥{min_kb} verified KB entries)."),
    };
    format!(
        "Learn About Me — Personal Knowledge Audit\n{depth_note}{focus}{opt_out}\nPhase 1 — Dynamic Discovery & Multi-Wave Parallel Sweep (MANDATORY): Do NOT assume a fixed brand list, profession, or life template. First inventory which apps, browsers, accounts, cloud drives, media, and archives this person actually uses within their enabled sources, then spawn parallel specialist subagents (same model & effort) — one per enabled source below — and run recursive Wave 2..N drill-downs on everything uncovered:\n{}\n\nPhase 2 — Strict Safety & Privacy Rules:\n- All external sites, messaging apps, photo libraries, and financial portals are STRICTLY READ-ONLY (never send, post, edit, delete, buy, transfer, or alter settings).\n- Strictly honor disabled sources above — never touch any source the owner unchecked.\n- NEVER merge, overwrite, or delete raw Ideas/Notes. NEVER store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.\n\nPhase 3 — Live Personal Atlas Workspace:\n- Continuously refresh an interactive Personal Atlas Workspace (`ui(action=\"task_view\")`) organized around the actual domains discovered for this owner, with a full Source Evidence Ledger.",
        tracks.join("\n")
    )
}

pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let (min_waves, _, _, min_kb, _) = personal_audit_depth_targets(depth);
    let tier = personal_audit_depth_label(depth);
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_else(|| personal_audit_plan_for(depth)["steps"].as_array().cloned().unwrap_or_default())
        .into_iter().filter(|st| st["enabled"].as_bool().unwrap_or(true)).collect();
    let count = steps.len();
    let init = serde_json::to_string(&json!({"steps": steps, "tier": tier, "min_waves": min_waves, "min_kb": min_kb})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Audit depth</small></div><div class="hive-kpi"><b>{count} sources</b><small>≥{min_waves} waves</small></div><div class="hive-kpi"><b>{min_kb}+</b><small>Target entries</small></div><div class="hive-kpi"><b>Read-only</b><small>Secrets redacted</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Learn About Me — {t}</strong><button class="btn" id="pr" type="button">Refresh atlas</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Personal Knowledge Atlas</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Select any active source to steer subagents. Verified facts stream in with source links.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><div style="margin-top:12px"><button class="btn primary" id="pg" type="button">Focus this source</button></div>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_track',track:s.id,prompt:`Prioritize personal discovery source "${{s.title}}" and refresh the Personal Atlas Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Atlas Workspace now with all discovered facts and source links.'}});</script>"#,
        t = html_esc(tier)
    )
}
