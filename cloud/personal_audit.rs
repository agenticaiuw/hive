//! "Index My Life" Operational Discovery Engine:
//! Builds a structured Knowledge Base so future agents can execute 1-sentence owner delegations
//! with zero unnecessary factual lookups (still clarify genuinely ambiguous intent, scope, or tradeoffs; profile facts, recurring action defaults, signals/knowledge,
//! contacts, and executable playbooks — never auto-generating human-only long-term goals), read-only and background-first.
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

pub fn personal_audit_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "sync" | "delta" | "incremental" => "sync",
        _ => "full",
    }
}

pub fn personal_audit_label(mode: &str) -> &'static str {
    if personal_audit_mode(mode) == "sync" { "Incremental sync" } else { "Full index" }
}

pub fn personal_audit_plan_for(mode: &str) -> Value {
    json!({
        "title": "Index My Life",
        "mode": personal_audit_mode(mode),
        "exclude": []
    })
}

pub fn personal_audit_plan() -> Value { personal_audit_plan_for("full") }

/// Collect explicit opt-out exclusions from both `exclude: [...]` and legacy disabled `steps`.
pub fn personal_audit_exclusions(plan: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        let s = raw.trim().to_ascii_lowercase();
        let norm = match s.as_str() {
            "photos" | "photos_media" | "photos_visual" => "photos",
            "finances" | "finance_spending" => "finances",
            "messages" | "private_messages" | "communications_calendar" | "people_calendar" => "messages",
            "public_web" | "web" | "osint" => "public_web",
            "" => return,
            other => other,
        };
        if !out.iter().any(|x| x == norm) { out.push(norm.to_string()); }
    };
    for v in plan["exclude"].as_array().into_iter().flatten() {
        if let Some(s) = v.as_str() { push(s); }
    }
    for st in plan["steps"].as_array().into_iter().flatten() {
        if st["enabled"].as_bool() == Some(false) {
            if let Some(id) = st["id"].as_str() { push(id); }
        }
    }
    out
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let mode = personal_audit_mode(plan["mode"].as_str().or_else(|| plan["depth"].as_str()).unwrap_or("full"));
    let excluded = personal_audit_exclusions(plan);
    let label = personal_audit_label(mode);
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus / extra constraints: {f}\n")).unwrap_or_default();
    let since_note = plan["since_ms"].as_i64().filter(|&x| x > 0).map(|ms| format!("\nIncremental window: focus strictly on new/changed activity since epoch {ms}ms plus any gap named above — do NOT re-crawl unchanged history.\n")).unwrap_or_default();
    let known_gaps: Vec<String> = plan["known_gaps"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)).collect();
    let gaps_note = if known_gaps.is_empty() {
        String::new()
    } else {
        format!("\nAlready-surfaced one-time connector gaps (check silently if resolved; NEVER emit duplicate gap notices while still absent): {}\n", known_gaps.join("; "))
    };
    let opt_out = if excluded.is_empty() {
        String::new()
    } else {
        format!("\nEXPLICIT OWNER EXCLUSIONS (STRICTLY OFF-LIMITS — DO NOT TOUCH): {}\n", excluded.join(", "))
    };
    let pub_web_ok = !excluded.iter().any(|x| x == "public_web");
    let pub_note = if pub_web_ok {
        "Open-web search of public profiles, writing, repos, and collaborators is allowed to contextualize the owner's world."
    } else {
        "Owner excluded `public_web` — stay strictly within local/authenticated personal sources and do NOT run open-web OSINT."
    };
    let mission = if mode == "sync" {
        "Inspect ONLY real personal-world changes since the last sweep (new emails, receipts, orders, bills, bookings, calendar/reminders, messages, contacts, health/fitness, travel/housing/auto, vault/account changes, and any open execution gap). Persist EVERY durable contact, commitment, and preference change straight into `memory` (`save_contact` / `save_profile` with `category`, `source`, `context`) in addition to upserting `life_signal` / `action_default` objects and executable playbooks so Project Leads automatically reuse them via compiled briefs and `memory(search)`. When a read-only web portal hits an expired logout/sign-in redirect (e.g. an enterprise portal or SSO), autonomously refresh the session in a background browser tab (`?login_hint=<email>`, `type_password`, or `mac_input(action=\"authenticate\", enter=true)`) and only surface an auth gap if blocked by physical-only 2FA/CAPTCHA (respecting quiet hours). For recurring missing exports (e.g. a recurring local data export archive), emit ONE deduplicated calm notice with `dedup_key: \"connector_gap:<source>:<kind>\"` and `one_time_notice: true` — NEVER spam repeated absent-export signals across runs. STRICT EXCLUSION: NEVER list active coding sessions, git commits, or in-progress Hive agent sessions as life Deltas or Blind Spots (those already live on the Agents board) — if no real personal-life changes happened since the last sweep, report 0 new deltas honestly instead of padding with coding/agent activity."
    } else {
        "Discover whatever apps, signed-in browser portals, files, calendars, receipts, reading/media lists, projects, and accounts THIS owner actually uses — NEVER limit yourself to a preset checklist or fixed brand list. Use `spawn_subagent(title, prompt)` to run parallel background specialists across uncovered domains. Before finishing, run a 1-Sentence Delegation check: simulate realistic 1-sentence owner commands across each uncovered domain, verify every execution parameter is resolvable from the Knowledge Base with zero unnecessary factual lookups (still clarify genuinely ambiguous intent, scope, or tradeoffs), fill any real gaps, and consolidate duplicates in place."
    };
    let screen_rule = if plan["allow_screen"].as_bool() == Some(true) {
        "- **OWNER AUTHORIZED NATIVE DRIVER (AWAY MODE):** The owner explicitly authorized direct native keyboard/mouse/UI inspection (`mac_input`, `mac_screenshot`) across desktop apps while away. Still NEVER run `osascript -e 'tell application ...'` (which pops up macOS Automation dialogs); prefer background `browser_*` tabs, `mac_apple`, read-only `mac_shell` reads, and native Accessibility `mac_input`/`mac_screenshot`."
    } else {
        "- **Background-First, Ask Before Screen Takeover:** Prefer silent background channels first: background `browser_*` tabs (`tab=0`, always closing finished tabs via `browser_close`), `mac_apple`, read-only `mac_shell` file/SQLite reads, `mac_input(action=\"list_apps\")`, `type_password(kind=\"list\")`, and open-web search. NEVER steal window focus unprompted and NEVER run `osascript -e 'tell application ...'` (which pops up macOS Automation dialogs). When an app genuinely requires native UI/keyboard/mouse inspection that background channels cannot reach, call `mac_take_over(why, minutes)` to ask the owner first (auto-dismisses after 45s if away — continue background discovery without stalling, and call `mac_input(action=\"hand_back\")` immediately when done)."
    };
    format!(
        "Index My Life — Operational Discovery ({label})\nNorth Star: Enable future agents to execute realistic 1-sentence owner delegations across ANY domain with zero unnecessary factual lookups (still clarify genuinely ambiguous intent, scope, or tradeoffs) — NOT merely write a biography.\n{pub_note}{since_note}{gaps_note}{focus}{opt_out}\nApproach:\n{mission}\n\nWhere to store each kind of knowledge (upsert in place; keep prose crisp):\n- **Durable Memory (`memory(action=\"save_profile\"|\"save_contact\")` — REQUIRED alongside `life_signal`):** persist every durable contact, commitment (`category=\"commitments\"`), preference (`category=\"preferences\"`), identity, operating style, constraint, and environment change directly into `memory` with `source` & `context` provenance (never secrets, no micro-row spam; structured `contacts`/`commitments`/`preferences` arrays attached to `life_signal` objects also auto-sync into `memory`).\n- **Recurring Action Defaults (`objects(action=\"put\", kind=\"action_default\", scope=<domain>, title=..., source=..., data=...)`):** store concrete recurring choices with structured fields: `{{\"domain\":...,\"entity\":...,\"platform\":...,\"frequency_rank\":1,\"items_or_params\":...,\"modifiers\":...,\"triggers\":[...],\"account_hint\":...,\"last_observed\":...,\"evidence_count\":N}}`.\n- **Signals, Knowledge & Opportunities (100% owner-agnostic; NEVER Long-Term Goals):** `objects(kind=\"life_signal\", scope=\"attention_taste|time_energy|money_spend|obligations\")` for concrete signals (include `dedup_key` & `one_time_notice:true` on connector/export gaps so they alert once cleanly), `objects(kind=\"knowledge_node\")` for prerequisite concepts & probes, and `objects(kind=\"opportunity\")` for genuine net-new actionable drafts.\n- **STRICT HUMAN-ONLY LONG-TERM GOALS:** NEVER create, infer, edit, or delete `objects(kind=\"life_goal\")` during background indexing or auditing. Long-Term Goals are strictly human-authored by the owner directly.\n- **Contacts & Executable Playbooks:** save people via `save_contact` and verified end-to-end execution workflows via `save_playbook` (stable URLs/selectors/steps up to one-way-door confirmation).\n- **Canonical Kinds Only:** NEVER invent ad-hoc object kinds (like `atlas_scratch`, `atlas_roots`, `atlas_files`) and NEVER write `life_goal`. Use ONLY `action_default`, `life_signal`, `knowledge_node`, `opportunity`, `person_profile`, `life_timeline`, `relationships`, `behavioral_model`.\n- Continuously update the Life Index knowledge objects showing domain readiness, action defaults, blind-spot gaps, and source links. Keep every Blind Spot strictly atomic (ONE single missing data source, credential, or standalone obligation per row — NEVER bundle two unrelated bills, errands, or tasks into one combined row), and NEVER populate Deltas or Blind Spots with active coding/Hive agent sessions.\n\nStrict Safety & Privacy Rules (NON-NEGOTIABLE):\n{screen_rule}\n- STRICTLY READ-ONLY across every app, website, device, library, and account (never send, post, edit, delete, buy, transfer, or change settings).\n- Honor every exclusion above unconditionally. NEVER merge, alter, or delete raw Ideas/Notes.\n- **STRICT REDACTION:** NEVER print, log, or store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers."
    )
}

pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let mode = personal_audit_mode(plan["mode"].as_str().or_else(|| plan["depth"].as_str()).unwrap_or("full"));
    let label = personal_audit_label(mode);
    let excluded = personal_audit_exclusions(plan);
    let tracks: Vec<Value> = if mode == "sync" {
        vec![json!({"id": "sync", "title": "Recent changes & execution gap sync"})]
    } else {
        vec![
            json!({"id": "footprint", "title": "Apps, accounts & recurring action defaults"}),
            json!({"id": "people", "title": "Contacts, commitments & executable playbooks"}),
            json!({"id": "signals", "title": "Signals, knowledge & 1-sentence delegation checks"}),
        ]
    };
    let excl_lbl = if excluded.is_empty() { "None".to_string() } else { excluded.join(", ") };
    let init = serde_json::to_string(&json!({"tracks": tracks, "mode": label, "excluded": excluded})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Mode</small></div><div class="hive-kpi"><b>Background-first</b><small>Asks before takeover</small></div><div class="hive-kpi"><b>{ex}</b><small>Exclusions</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Index My Life — {t}</strong><button class="btn" id="pr" type="button">Refresh index</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Life Index</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Select any area to steer subagents or run a 1-sentence delegation gap check.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.tracks.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.tracks[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><div style="margin-top:12px"><button class="btn primary" id="pg" type="button">Prioritize this area</button></div>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_track',track:s.id,prompt:`Prioritize "${{s.title}}" and refresh the Life Index Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Life Index Workspace now with domain execution readiness, structured action defaults, blind-spot gaps, and source links.'}});</script>"#,
        t = html_esc(label),
        ex = html_esc(&excl_lbl)
    )
}
