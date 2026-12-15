//! "Learn About Me" Personal Discovery Engine:
//! Decouples investigation depth (1-hop snapshot -> multi-year cross-source triangulation ->
//! recursive multi-hop, longitudinal, behavioral/cognitive, public-web & adversarial blind-spot waves)
//! from optional opt-out exclusions, running strictly in the background with anti-Goodharting
//! topical consolidation (never row-count spam or ad-hoc atlas_* object kinds).
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

pub fn personal_audit_depth_id(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "total" | "deep" | "4oom" | "10000x" | "extreme" => "total",
        "exhaustive" | "3oom" | "1000x" => "exhaustive",
        _ => "thorough",
    }
}

/// Deterministic multi-wave targets: (min_waves, max_forced_waves, min_actions, goal_nudge_cap).
/// Intentionally has NO raw KB row-count target to prevent Goodharting into fragmented micro-rows.
pub fn personal_audit_depth_targets(depth: &str) -> (usize, usize, usize, usize) {
    match personal_audit_depth_id(depth) {
        "total" => (8, 12, 320, 48),
        "exhaustive" => (4, 6, 140, 28),
        _ => (2, 3, 50, 16),
    }
}

pub fn personal_audit_depth_label(depth: &str) -> &'static str {
    match personal_audit_depth_id(depth) {
        "total" => "Deep (~3–6 hr)",
        "exhaustive" => "Thorough (~1–2 hr)",
        _ => "Broad (~20 min)",
    }
}

pub fn personal_audit_depth_summary(depth: &str) -> &'static str {
    match personal_audit_depth_id(depth) {
        "total" => "Recursive multi-hop discovery across your full history, behavioral & cognitive patterns, public ecosystem, and adversarial blind-spot waves.",
        "exhaustive" => "Multi-year cross-source triangulation across devices, accounts, uncurated artifacts, and public footprint.",
        _ => "Active apps, accounts, recent work, and commitments right now.",
    }
}

pub fn personal_audit_plan_for(depth: &str) -> Value {
    json!({
        "title": "Learn About Me",
        "depth": personal_audit_depth_id(depth),
        "exclude": []
    })
}

pub fn personal_audit_plan() -> Value { personal_audit_plan_for("thorough") }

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

pub fn eval_personal_audit_depth_gap(depth: &str, waves_done: usize, actions: usize, excluded: &[String]) -> Option<(usize, usize, String)> {
    let d = personal_audit_depth_id(depth);
    let (min_waves, max_forced, min_actions, _) = personal_audit_depth_targets(d);
    let cur = waves_done + 1;
    if cur >= max_forced || (cur >= min_waves && actions >= min_actions) { return None; }
    let next = cur + 1;
    let label = personal_audit_depth_label(d);
    let excl = if excluded.is_empty() { "none".to_string() } else { format!("DO NOT TOUCH: {}", excluded.join(", ")) };
    let wave_mission = match (d, next) {
        ("total", 2) => "Wave 2 — Uncurated Cognitive Artifacts & Long-Tail Signals (background-only): inspect open background browser tabs & bookmarks, voice transcripts, screenshots & Downloads detritus, drafts/notes, shell/search histories, and media/reading trails without opening foreground apps.",
        ("total", 3) => "Wave 3 — Recursive 2nd-Hop Entity & Public Ecosystem Expansion: for key people, collaborators, family, institutions, communities, projects, cities, and themes uncovered so far, cross-reference across allowed local/cloud/background-browser sources AND (unless excluded) open-web search.",
        ("total", 4) => "Wave 4 — Longitudinal Evolution & Behavioral/Cognitive Synthesis: trace how ambitions, craft, taste, writing voice, and circle evolved year-by-year; infer circadian/energy rhythms from timestamps; contrast revealed preferences against stated goals; synthesize communication fingerprint, recurring bottlenecks, and unfinished threads.",
        ("total", w) if w % 2 == 1 => "Adversarial Blind-Spot Critic & Consolidation Wave: spawn a Critic subagent to (a) identify what a lifelong close friend or co-founder would know that our Knowledge Base still misses, (b) invent creative background signal angles we haven't checked yet, AND (c) CONSOLIDATE fragmented entries into clean canonical topical keys.",
        ("total", _) => "Recursive 3rd-Hop Cross-Verification & Synthesis: verify high-impact insights from independent sources and consolidate into durable topical profile keys + canonical dossiers (`person_profile`, `life_timeline`, `relationships`, `behavioral_model`).",
        ("exhaustive", 2) => "Wave 2 — Multi-Year Archives & Uncurated Artifacts (background-only): push years back across allowed local/cloud/background-browser archives, bookmarks, drafts, transcripts, and public web footprint.",
        ("exhaustive", _) => "Cross-Source Triangulation, Blind-Spot & Consolidation Wave: follow up newly uncovered entities, resolve contradictions, and consolidate findings into clean topical profile keys.",
        _ => "Verification & Consolidation Wave (background-only): check installed apps, synced drives, vault logins (`type_password(kind=\"list\")`), active commitments, and consolidate into clean durable profile keys.",
    };
    Some((next, min_waves, format!(
        "Learn About Me depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} investigation actions — push deeper (100% background-only: NEVER open foreground apps, steal focus, or call `osascript`).\nExclusions: {excl}.\n{wave_mission}\nCONSOLIDATE IN PLACE: update durable topical profile keys (NEVER create wave-numbered keys or save one-off trivia; NEVER invent ad-hoc `atlas_*` object kinds — use only `person_profile`/`life_timeline`/`relationships`/`behavioral_model`) and refresh the Personal Atlas Workspace (`ui(action=\"task_view\")`)."
    )))
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let excluded = personal_audit_exclusions(plan);
    let (min_waves, _, min_actions, _) = personal_audit_depth_targets(depth);
    let label = personal_audit_depth_label(depth);
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus / extra constraints: {f}\n")).unwrap_or_default();
    let opt_out = if excluded.is_empty() {
        String::new()
    } else {
        format!("\nEXPLICIT OWNER EXCLUSIONS (STRICTLY OFF-LIMITS — DO NOT TOUCH): {}\n", excluded.join(", "))
    };
    let pub_web_ok = !excluded.iter().any(|x| x == "public_web");
    let lenses: Vec<&str> = match depth {
        "total" => vec![
            "- [wave1_footprint] Open-Ended Device, App & Account Discovery (Background-Only): inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs (`browser_devices`/`browser_tabs`/`browser_open` with `tab=0`), Calendar/Reminders (`mac_apple`), and local files/SQLite/cloud drives (`mac_shell`). Do NOT assume any fixed app list, profession, or life template.",
            "- [wave2_artifacts] Uncurated Cognitive Artifacts & Long-Tail Signals: look BEYOND obvious emails and top-level folders to the uncurated mirror of how their mind works — background browser history & hoarded bookmarks, voice memos & transcripts, screenshots & Downloads detritus, unfinished drafts & raw Hive notes (never alter raw notes), shell/command & search histories, reading/music/video/podcast trails, media libraries (unless excluded), and financial/receipt trails (unless excluded).",
            "- [wave3_graph] Recursive Multi-Hop Entity & Public Ecosystem Expansion: every key person, collaborator, family member, mentor, organization, school, city, trip, project, paper, or recurring theme uncovered in Waves 1–2 spawns targeted 2nd- and 3rd-hop specialist subagents across all allowed background sources — plus open-web search of public writing, talks, repos, communities, and collaborators (unless `public_web` is excluded).",
            "- [wave4_behavioral] Longitudinal Evolution, Revealed Preferences & Cognitive Fingerprint: build what even the owner may never have articulated — how ambitions, craft, taste, writing voice, and circle evolved year-by-year; empirical circadian/energy rhythms from commit/message/note timestamps; revealed vs. stated preferences (where attention, hours, and resources actually flow vs. stated priorities); exact communication/critique style, pet peeves, what energizes vs. stalls them, recurring bottlenecks, and unfinished threads.",
            "- [wave5_critic] Adversarial Blind-Spot Critic & Synthesis Pass (Mandatory Recurring Loop): after every major wave, spawn a dedicated Critic subagent to ask: \"Ignore every preset category. What would a lifelong close friend, co-founder, or chief of staff know about this person that our Knowledge Base still misses? What contradictions exist across sources? What creative background signal trails haven't we checked yet?\" Dispatch follow-ups AND consolidate fragmented facts into crisp canonical profile keys.",
        ],
        "exhaustive" => vec![
            "- [wave1_footprint] Open-Ended Background Discovery: inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs, `mac_apple`, and local/cloud drives without assuming fixed brands or professions.",
            "- [wave2_artifacts] Multi-Year Archives & Uncurated Artifacts: inspect multi-year allowed files/databases/background-browser history, bookmarks, drafts, transcripts, screenshots, Downloads, and public web footprint (unless excluded).",
            "- [wave3_triangulation] Cross-Source Triangulation, Blind-Spot Critic & Consolidation: cross-reference entities across independent sources, reconstruct timeline/relationships/revealed habits, hunt blind spots, and consolidate into clean durable profile keys.",
        ],
        _ => vec![
            "- [wave1_footprint] Active Background Footprint: inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs, `mac_apple`, and current local projects/drives without assuming fixed brands.",
            "- [wave2_synthesis] Operational Profile & Consolidation: verify active commitments, key collaborators, working style, and environment, consolidating into clean durable topical keys.",
        ],
    };
    let pub_note = if pub_web_ok {
        "Open-web search of public profiles, writing, repos, and collaborators is allowed to contextualize the owner's world."
    } else {
        "Owner excluded `public_web` — stay strictly within local/authenticated personal sources and do NOT run open-web OSINT."
    };
    let screen_rule = if plan["allow_screen"].as_bool() == Some(true) {
        "- **OWNER AUTHORIZED NATIVE DRIVER (AWAY MODE):** The owner explicitly authorized direct native keyboard/mouse/UI inspection (`mac_input`, `mac_screenshot`) across desktop apps while away. Still NEVER run `osascript -e 'tell application ...'` (which pops up macOS Automation dialogs); prefer background `browser_*` tabs, `mac_apple`, read-only `mac_shell` reads, and native Accessibility `mac_input`/`mac_screenshot`."
    } else {
        "- **ZERO SCREEN TAKEOVER:** NEVER open or activate foreground GUI apps, NEVER steal window focus, NEVER call `mac_input(action=\"open\"|\"click\"|\"type\"|\"key\")`, NEVER call `mac_take_over`, and NEVER run `osascript -e 'tell application ...'` (which pops up macOS Automation dialogs). Use ONLY silent background channels: background `browser_*` tabs (`tab=0`), `mac_apple`, read-only `mac_shell` file/SQLite reads, and open-web search. If a macOS TCC folder is unreadable, skip it quietly and note that Full Disk Access unlocks it."
    };
    format!(
        "Learn About Me — Personal Discovery ({label})\nAlgorithm: {} (≥{min_waves} waves · target ≥{min_actions} investigation actions — judged on depth & insight quality, NEVER raw row count)\n{pub_note}{focus}{opt_out}\nInvestigation Architecture (spawn parallel specialist subagents at the same model & effort — NEVER limit yourself to a preset checklist or fixed brand list; actively invent new creative background angles from what you uncover):\n{}\n\nStrict Consolidation & High-Signal Memory Rules (MANDATORY):\n- NEVER spam micro-rows, wave-numbered keys (`*_wave1_*`, `requests_dec26_*`), or one-off ephemeral trivia (e.g., a single meeting agenda or single syntax question). ALWAYS synthesize and upsert clean, durable topical keys in `memory(action=\"save_profile\", key=..., category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\", source=..., context=...)` (aim for ~30–80 rich, updated topical entries — NOT hundreds of fragments!).\n- Save people via `save_contact` and verified workflows via `save_playbook`.\n- NEVER invent ad-hoc object kinds (like `atlas_uw`, `atlas_roots`, `atlas_files`, `atlas_people`, `atlas_media`). Store structured dossiers ONLY under canonical kinds: `person_profile`, `life_timeline`, `relationships`, `behavioral_model`.\n- Continuously update the Personal Atlas Workspace (`ui(action=\"task_view\")`) organized around the real patterns, timeline, relationships, behavioral insights, and blind spots discovered for this person — with source links.\n\nStrict Safety & Privacy Rules (NON-NEGOTIABLE):\n{screen_rule}\n- STRICTLY READ-ONLY across every app, website, device, library, and account (never send, post, edit, delete, buy, transfer, or change settings).\n- Honor every exclusion above unconditionally. NEVER merge, alter, or delete raw Ideas/Notes.\n- **STRICT REDACTION:** NEVER print, log, or store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.",
        personal_audit_depth_summary(depth),
        lenses.join("\n")
    )
}

pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let (min_waves, _, _, _) = personal_audit_depth_targets(depth);
    let tier = personal_audit_depth_label(depth);
    let excluded = personal_audit_exclusions(plan);
    let lenses: Vec<Value> = match depth {
        "total" => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "artifacts", "title": "Uncurated artifacts & long-tail signals"}),
            json!({"id": "graph", "title": "Multi-hop entity & public ecosystem"}),
            json!({"id": "evolution", "title": "Longitudinal evolution"}),
            json!({"id": "behavioral", "title": "Revealed preferences, circadian & cognitive model"}),
            json!({"id": "critic", "title": "Adversarial blind-spot critic"}),
        ],
        "exhaustive" => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "artifacts", "title": "Multi-year archives & uncurated artifacts"}),
            json!({"id": "triangulation", "title": "Cross-source triangulation & blind spots"}),
        ],
        _ => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "synthesis", "title": "Operational profile & consolidation"}),
        ],
    };
    let count = lenses.len();
    let excl_lbl = if excluded.is_empty() { "None".to_string() } else { excluded.join(", ") };
    let init = serde_json::to_string(&json!({"lenses": lenses, "tier": tier, "min_waves": min_waves, "excluded": excluded})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Discovery depth</small></div><div class="hive-kpi"><b>{count} lenses</b><small>≥{min_waves} waves</small></div><div class="hive-kpi"><b>Background-only</b><small>No focus steal</small></div><div class="hive-kpi"><b>{ex}</b><small>Exclusions</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Personal Discovery — {t}</strong><button class="btn" id="pr" type="button">Refresh atlas</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Personal Knowledge Atlas</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Select any discovery lens to steer subagents or trigger a blind-spot critic wave.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.lenses.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.lenses[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><div style="margin-top:12px"><button class="btn primary" id="pg" type="button">Prioritize this lens</button></div>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_lens',lens:s.id,prompt:`Prioritize the "${{s.title}}" discovery lens and refresh the Personal Atlas Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Atlas Workspace now with all consolidated facts, behavioral insights, blind spots, and source links.'}});</script>"#,
        t = html_esc(tier),
        ex = html_esc(&excl_lbl)
    )
}
