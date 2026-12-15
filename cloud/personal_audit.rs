//! "Learn About Me" Personal Discovery Engine:
//! Decouples investigation depth (1-hop snapshot -> multi-year cross-source triangulation ->
//! recursive multi-hop, longitudinal, behavioral/cognitive, public-web & adversarial blind-spot waves)
//! from optional opt-out exclusions, with zero preset topic ceilings.
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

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

/// Collect explicit opt-out exclusions from both the new `exclude: [...]` schema and legacy disabled `steps`.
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

pub fn eval_personal_audit_depth_gap(depth: &str, waves_done: usize, actions: usize, kb_saved: usize, excluded: &[String]) -> Option<(usize, usize, String)> {
    let d = personal_audit_depth_id(depth);
    let (min_waves, max_forced, min_actions, min_kb, _) = personal_audit_depth_targets(d);
    let cur = waves_done + 1;
    if cur >= max_forced || (cur >= min_waves && (actions >= min_actions || kb_saved >= min_kb)) { return None; }
    let next = cur + 1;
    let label = personal_audit_depth_label(d);
    let excl = if excluded.is_empty() { "none".to_string() } else { format!("DO NOT TOUCH: {}", excluded.join(", ")) };
    let wave_mission = match (d, next) {
        ("total", 2) => "Wave 2 — Uncurated Cognitive Artifacts & Long-Tail Signals: move beyond obvious inbox/top-level files into open browser tabs & bookmark hoards, voice memos/transcripts, screenshots & Downloads detritus, unfinished drafts/notes, shell/command & search histories, reading/listening/watching trails, and installed app databases.",
        ("total", 3) => "Wave 3 — Recursive 2nd-Hop Entity & Public Ecosystem Expansion: for EVERY key person, collaborator, family member, institution, community, project, city, or theme uncovered so far, spawn specialist subagents to cross-reference across all allowed local/cloud apps AND (unless excluded) search the open web for public talks, writing, repos, organizations, and collaborator context.",
        ("total", 4) => "Wave 4 — Longitudinal Evolution & Behavioral/Cognitive Synthesis: trace how the owner's ambitions, craft, taste, writing voice, and inner circle evolved year-by-year; infer circadian/energy rhythms from commit/message/note timestamps; contrast revealed preferences (where time, attention, and resources actually go) against stated goals; capture communication fingerprint, pet peeves, recurring bottlenecks, and unfinished threads.",
        ("total", w) if w % 2 == 1 => "Adversarial Blind-Spot Critic Wave: spawn a Critic subagent whose sole mandate is to ignore every preset checklist, audit what a lifelong close friend or co-founder would know about this person that our Knowledge Base STILL misses, flag contradictions across sources, invent unconventional signal trails we have NOT thought to check yet, and dispatch follow-up subagents to close those exact gaps.",
        ("total", _) => "Recursive 3rd-Hop Cross-Verification & Deep Dossier Synthesis: chase every newly uncovered person, place, turning point, creative/intellectual thread, and behavioral contradiction until cited from multiple independent sources, updating structured dossiers and the Personal Atlas Workspace.",
        ("exhaustive", 2) => "Wave 2 — Uncurated Artifacts & Multi-Year Archives: push years back across allowed communications, local/cloud drives, open tabs/bookmarks, voice memos, drafts, screenshots, search/media trails, and public web footprint.",
        ("exhaustive", _) => "Cross-Source Triangulation & Blind-Spot Wave: spawn entity follow-ups on newly discovered people, communities, projects, and recurring patterns; flag what is still missing or contradictory and close those gaps with cited KB entries.",
        _ => "Verification & Gap-Closing Wave: inventory all installed apps, cloud drives, and vault logins (`type_password(kind=\"list\")`), cross-check active commitments, key relationships, and current work across allowed sources, and save granular cited KB entries.",
    };
    Some((next, min_waves, format!(
        "Learn About Me depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} actions and {kb_saved}/{min_kb} saved entries — push deeper.\nExclusions: {excl}.\n{wave_mission}\nPersist granular cited facts (`memory` with explicit `category`, `source`, `context`) + structured dossiers (`objects`: person_profile/life_timeline/relationships/behavioral_model/cognitive_fingerprint/blind_spots) and refresh the Personal Atlas Workspace (`ui(action=\"task_view\")`)."
    )))
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let excluded = personal_audit_exclusions(plan);
    let (min_waves, _, min_actions, min_kb, _) = personal_audit_depth_targets(depth);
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
            "- [wave1_footprint] Open-Ended Device, App & Account Discovery: FIRST call `mac_input(action=\"list_apps\")`, `type_password(kind=\"list\")`, `browser_devices`/`browser_tabs`, and `mac_apple` (plus phone/windows tools if paired). Do NOT assume any fixed app list, profession, or life template — discover EVERY live app, browser, synced drive, account, and database this person actually uses (if shell/TCC denies `~/Library/...`, open the live app via `mac_input`/`mac_screenshot`).",
            "- [wave2_artifacts] Uncurated Cognitive Artifacts & Long-Tail Signals: look BEYOND obvious emails and top-level folders to the uncurated mirror of how their mind works — open tabs & hoarded bookmarks, voice memos & transcripts, screenshots & Downloads detritus, unfinished drafts & raw Hive notes (never alter raw notes), shell/command & search histories, reading/music/video/podcast trails, media libraries (unless excluded), and financial/receipt trails (unless excluded).",
            "- [wave3_graph] Recursive Multi-Hop Entity & Public Ecosystem Expansion: every person, collaborator, family member, mentor, organization, school, city, trip, project, paper, or recurring obsession uncovered in Waves 1–2 MUST spawn targeted 2nd- and 3rd-hop specialist subagents across all allowed sources — plus open-web search of their public writing, talks, repos, communities, and collaborators (unless `public_web` is excluded).",
            "- [wave4_behavioral] Longitudinal Evolution, Revealed Preferences & Cognitive Fingerprint: build what even the owner may never have articulated — how their ambitions, craft, taste, writing voice, and circle evolved year-by-year; empirical circadian/energy rhythms from commit/message/note timestamps; revealed vs. stated preferences (where attention, hours, and money actually flow vs. stated priorities); exact communication/critique style, pet peeves, what energizes vs. stalls them, recurring bottlenecks, and unfinished threads.",
            "- [wave5_critic] Adversarial Blind-Spot Critic (Mandatory Recurring Loop): after every major wave, spawn a dedicated Critic subagent to ask: \"Ignore every preset category. What would a lifelong close friend, co-founder, or chief of staff know about this person that our Knowledge Base still misses? What contradictions exist across sources? What creative or unconventional signal trails on these devices, accounts, or the public web have we NOT even thought to inspect yet?\" Dispatch fresh specialist subagents to hunt those exact blind spots.",
        ],
        "exhaustive" => vec![
            "- [wave1_footprint] Open-Ended Device, App & Account Discovery: inventory every installed app (`mac_input(action=\"list_apps\")`), saved vault login (`type_password(kind=\"list\")`), browser, synced drive, calendar/contacts, and paired device without assuming fixed brands or professions.",
            "- [wave2_artifacts] Multi-Year Archives & Uncurated Artifacts: search years back across allowed communications, projects, and drives PLUS uncurated signals (open tabs/bookmarks, voice memos/transcripts, screenshots, Downloads, drafts, raw notes, search/media trails, and public web footprint unless excluded).",
            "- [wave3_triangulation] Cross-Source Triangulation & Behavioral Synthesis: cross-reference entities across independent sources, reconstruct full timeline, relationships, and revealed vs. stated habits, and run a Critic pass to hunt conspicuous blind spots and contradictions.",
        ],
        _ => vec![
            "- [wave1_footprint] Active Footprint & Accounts: inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), browsers, calendar/contacts, recent communications, and current projects/drives without assuming fixed brands.",
            "- [wave2_synthesis] Operational Profile & Gap Check: verify active commitments, key collaborators, working style, tools/environment, and immediate blind spots across allowed sources.",
        ],
    };
    let pub_note = if pub_web_ok {
        "Open-web search of public profiles, writing, repos, and collaborators is allowed to contextualize the owner's world."
    } else {
        "Owner excluded `public_web` — stay strictly within local/authenticated personal sources and do NOT run open-web OSINT."
    };
    format!(
        "Learn About Me — Personal Discovery ({label})\nAlgorithm: {} (≥{min_waves} waves · target ≥{min_actions} actions & ≥{min_kb} cited KB entries/dossiers)\n{pub_note}{focus}{opt_out}\nInvestigation Architecture (spawn parallel specialist subagents at the same model & effort — NEVER limit yourself to a preset checklist or fixed brand list; actively invent new creative investigation angles from what you uncover):\n{}\n\nPersistence & Synthesis (continuous across waves):\n- Save granular, independently cited facts via `memory(action=\"save_profile\", category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\", source=..., context=...)`, people via `save_contact`, site recipes via `save_playbook`, and rich dossiers via `objects(action=\"put\", kind=\"person_profile\"|\"life_timeline\"|\"relationships\"|\"behavioral_model\"|\"cognitive_fingerprint\"|\"blind_spots\", source=..., context=...)`.\n- Continuously update the Personal Atlas Workspace (`ui(action=\"task_view\")`) organized around the real patterns, timeline, relationships, behavioral insights, and blind spots discovered for this person — with source links for every claim.\n\nStrict Safety & Privacy Rules:\n- STRICTLY READ-ONLY across every app, website, device, library, and account (never send, post, edit, delete, buy, transfer, or change settings).\n- Honor every exclusion above unconditionally. NEVER merge, alter, or delete raw Ideas/Notes.\n- **STRICT REDACTION:** NEVER print, log, or store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.",
        personal_audit_depth_summary(depth),
        lenses.join("\n")
    )
}

pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let (min_waves, _, _, min_kb, _) = personal_audit_depth_targets(depth);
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
            json!({"id": "synthesis", "title": "Operational profile & gap check"}),
        ],
    };
    let count = lenses.len();
    let excl_lbl = if excluded.is_empty() { "None".to_string() } else { excluded.join(", ") };
    let init = serde_json::to_string(&json!({"lenses": lenses, "tier": tier, "min_waves": min_waves, "min_kb": min_kb, "excluded": excluded})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Discovery depth</small></div><div class="hive-kpi"><b>{count} lenses</b><small>≥{min_waves} waves</small></div><div class="hive-kpi"><b>{min_kb}+</b><small>Target entries</small></div><div class="hive-kpi"><b>{ex}</b><small>Exclusions</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Personal Discovery — {t}</strong><button class="btn" id="pr" type="button">Refresh atlas</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Personal Knowledge Atlas</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Select any discovery lens to steer subagents or trigger a blind-spot critic wave.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.lenses.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.lenses[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><div style="margin-top:12px"><button class="btn primary" id="pg" type="button">Prioritize this lens</button></div>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_lens',lens:s.id,prompt:`Prioritize the "${{s.title}}" discovery lens and refresh the Personal Atlas Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Atlas Workspace now with all discovered facts, behavioral insights, blind spots, and source links.'}});</script>"#,
        t = html_esc(tier),
        ex = html_esc(&excl_lbl)
    )
}
