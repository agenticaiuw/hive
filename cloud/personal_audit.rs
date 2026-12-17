//! "Index My Life" Operational Discovery Engine:
//! Builds a deep, structured, just-in-time Knowledge Base so future agents can execute
//! 1-sentence owner delegations with zero clarifying questions (action defaults + executable
//! playbooks + lean profile + continuous delta sync), read-only and background-first.
use serde_json::{json, Value};

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

pub fn personal_audit_depth_id(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "delta" | "incremental" | "sync" => "delta",
        "total" | "deep" | "4oom" | "10000x" | "extreme" => "total",
        "exhaustive" | "3oom" | "1000x" => "exhaustive",
        _ => "thorough",
    }
}

/// Deterministic multi-wave targets: (min_waves, max_forced_waves, min_actions, goal_nudge_cap).
/// Intentionally has NO raw KB row-count target to prevent Goodharting into fragmented micro-rows.
pub fn personal_audit_depth_targets(depth: &str) -> (usize, usize, usize, usize) {
    match personal_audit_depth_id(depth) {
        "delta" => (1, 1, 15, 8),
        "total" => (8, 12, 320, 48),
        "exhaustive" => (4, 6, 140, 28),
        _ => (2, 3, 50, 16),
    }
}

pub fn personal_audit_depth_label(depth: &str) -> &'static str {
    match personal_audit_depth_id(depth) {
        "delta" => "Delta (~5 min)",
        "total" => "Deep (~3–6 hr)",
        "exhaustive" => "Thorough (~1–2 hr)",
        _ => "Broad (~20 min)",
    }
}

pub fn personal_audit_depth_summary(depth: &str) -> &'static str {
    match personal_audit_depth_id(depth) {
        "delta" => "Incremental background sync of recent changes, recurring defaults, and execution gaps since the last sweep.",
        "total" => "Recursive multi-hop indexing of recurring defaults, executable playbooks, habits, and 1-sentence delegation simulation across your full history.",
        "exhaustive" => "Multi-year cross-source indexing of recurring choices, workflows, contacts, and operational defaults across devices and accounts.",
        _ => "Active apps, accounts, recent work, commitments, and top recurring defaults right now.",
    }
}

pub fn personal_audit_plan_for(depth: &str) -> Value {
    json!({
        "title": "Index My Life",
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
        ("total", 2) => "Wave 2 — Granular Raw-Record & Generalized Signal Lenses (background-first): mine line-item receipts/purchases/subscriptions (`life_signal` scope=`money_spend` + `action_default`), saved/liked/bookmarked feeds & reading/media lists (`life_signal` scope=`attention_taste`), Calendar + Screen Time/usage logs + sleep/focus patterns (`life_signal` scope=`time_energy`), and Mail/Messages/team-chat deadlines & promises (`life_signal` scope=`obligations`) — discovering whatever platforms THIS owner uses with zero preset assumptions.",
        ("total", 3) => "Wave 3 — Multi-Horizon Goal Graph, Knowledge Tree & Executable Playbooks: synthesize discovered domains into `objects(kind=\"life_goal\")` (short/medium/long-term horizons, commitments, KPIs), infer a prerequisite-linked Concept DAG in `objects(kind=\"knowledge_node\")` (mastery estimate + interactive concept probes), and extract per-contact channel/tone norms + executable `save_playbook` workflows.",
        ("total", 4) => "Wave 4 — Revealed Preferences, Proactive Opportunity Scout & Action-Native Drafts: rank recurring defaults by frequency/recency; compare actual time/spend signals against `life_goal` horizons; surface concrete ranked `objects(kind=\"opportunity\")` (outreach/follow-ups, reminders, schedule blocks, funding/resources, content/learning ideas aligned strictly to THIS owner's goals) with pre-filled editable drafts (`email`|`outreach`|`reminder`|`calendar`|`study`|`content`).",
        ("total", w) if w % 2 == 1 => "Adversarial Blind-Spot & 1-Sentence Delegation Critic Wave: use `spawn_subagent` to launch a Critic subagent that generates realistic 1-sentence owner commands across EVERY domain uncovered so far, attempts to resolve 100% of execution parameters strictly from Knowledge Base (`memory` + `action_default` + `life_goal` + `knowledge_node` + `playbook`s) with ZERO clarifying questions, dispatches deep raw-record mining for every missing/vague parameter, AND consolidates fragmented prose (NEVER delete granular `action_default`/`life_goal`/`knowledge_node`/`opportunity` records).",
        ("total", _) => "Recursive 3rd-Hop Cross-Verification & Consolidation Wave: cross-verify high-frequency `action_default` entries, refine `life_goal`/`knowledge_node`/`opportunity` records from independent sources, write executable `save_playbook` workflows, and consolidate canonical dossiers (`person_profile`, `life_timeline`, `relationships`, `behavioral_model`).",
        ("exhaustive", 2) => "Wave 2 — Multi-Year Archives, Signal Lenses & Goal/Knowledge Graph (background-first): mine allowed receipts/spend, saved feeds/taste, time/calendar, obligations, courses/repos/notes into `action_default`, `life_goal`, `life_signal`, `knowledge_node`, and executable playbooks.",
        ("exhaustive", _) => "1-Sentence Delegation Critic, Opportunity Scout & Consolidation Wave: test 1-sentence commands, upsert ranked `opportunity` drafts aligned to discovered goals, resolve contradictions, and consolidate prose cleanly.",
        _ => "Verification, Goal/Signal & Action-Default Wave (background-first): check installed apps, synced drives, vault logins (`type_password(kind=\"list\")`), top recurring defaults (`action_default`), active `life_goal` horizons, key `life_signal` obligations, and consolidate durable profile keys.",
    };
    Some((next, min_waves, format!(
        "Index My Life depth gate ({label} — Wave {next} of min {min_waves}): progress is {actions}/{min_actions} investigation actions — push deeper via `spawn_subagent` (background-first: prefer silent channels, ask via `mac_take_over` only when an app genuinely needs screen access, never call `osascript`).\nExclusions: {excl}.\n{wave_mission}\nCONSOLIDATE IN PLACE: keep prose `save_profile` keys crisp (no wave-numbered spam), store scalable concrete recurring defaults as `objects(kind=\"action_default\")` + executable `save_playbook` workflows (NEVER invent ad-hoc `atlas_*` object kinds — use only `action_default`/`life_goal`/`life_signal`/`knowledge_node`/`opportunity`/`person_profile`/`life_timeline`/`relationships`/`behavioral_model`), and refresh the Life Index Workspace (`ui(action=\"task_view\")`)."
    )))
}

pub fn personal_audit_prompt(plan: &Value) -> String {
    let depth = personal_audit_depth_id(plan["depth"].as_str().unwrap_or("thorough"));
    let excluded = personal_audit_exclusions(plan);
    let (min_waves, _, min_actions, _) = personal_audit_depth_targets(depth);
    let label = personal_audit_depth_label(depth);
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|f| format!("\nOwner focus / extra constraints: {f}\n")).unwrap_or_default();
    let since_note = plan["since_ms"].as_i64().filter(|&x| x > 0).map(|ms| format!("\nIncremental window: focus strictly on new/changed activity since epoch {ms}ms plus any gap named above — do NOT re-crawl unchanged multi-year archives.\n")).unwrap_or_default();
    let opt_out = if excluded.is_empty() {
        String::new()
    } else {
        format!("\nEXPLICIT OWNER EXCLUSIONS (STRICTLY OFF-LIMITS — DO NOT TOUCH): {}\n", excluded.join(", "))
    };
    let pub_web_ok = !excluded.iter().any(|x| x == "public_web");
    let lenses: Vec<&str> = match depth {
        "delta" => vec![
            "- [delta_scan] Incremental Background Delta Sync: inspect ONLY recent changes since the last sweep (new receipts/orders/bookings, recent calendar/messages/browser/app/project activity, vault changes, and any specific execution gap flagged by the Ambient Manager). Upsert changed `action_default` objects, contacts, profile keys, and executable playbooks in place.",
        ],
        "total" => vec![
            "- [wave1_footprint] Open-Ended Device, App & Account Discovery: inventory installed & open apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs (`browser_devices`/`browser_tabs`/`browser_open` with `tab=0`, always closing finished tabs via `browser_close`), Calendar/Reminders (`mac_apple`), native desktop app trees/screens (`mac_input(action=\"read\", app=...)`/`mac_screenshot(app=...)`, asking via `mac_take_over` if foreground access is genuinely required and closing any app you open), and local files/SQLite/cloud drives (`mac_shell`). Do NOT assume any fixed app list, merchant, profession, or life template.",
            "- [wave2_artifacts] Granular Raw-Record & Uncurated Cognitive Artifacts Mining: go FAR beyond biography to concrete operational history across BOTH signed-in browser portals AND desktop apps — line-item order/purchase/booking/subscription histories, recurring service configurations, browser history & hoarded bookmarks, mail/messaging/notes apps, voice transcripts, screenshots & Downloads, unfinished drafts & raw Hive notes (never alter raw notes), shell/command & search histories, media/reading trails, and allowed financial/receipt/photo trails. Extract concrete frequency-ranked recurring defaults into `objects(kind=\"action_default\")`.",
            "- [wave3_graph] Recursive Multi-Hop Entities, Contact Norms & Executable Playbooks: every recurring vendor/platform, person, collaborator, family member, organization, route, community, project, or routine uncovered in Waves 1–2 spawns targeted 2nd- and 3rd-hop specialist subagents across all allowed background sources — plus open-web search of public profiles/repos/communities (unless `public_web` is excluded). Capture exact per-contact channel/tone/language norms and verified executable `save_playbook` workflows (not just read-only audit steps).",
            "- [wave4_behavioral] Revealed Preferences, Context Triggers & Longitudinal Patterns: rank recurring defaults by frequency and recency; map context-conditional triggers (time, weekday/weekend, location, mood/occasion); infer circadian/energy rhythms from timestamps; contrast revealed vs. stated preferences; synthesize communication/critique style, recurring bottlenecks, and unfinished threads.",
            "- [wave5_critic] Adversarial Blind-Spot & 1-Sentence Delegation Critic (Mandatory Recurring Loop): after every major wave, spawn a dedicated Critic subagent to generate realistic 1-sentence owner commands across EVERY life domain uncovered so far (commerce/reorders, travel/transit, messaging people, scheduling/routines, media/taste, finance/admin, coding/tooling — whatever exists for this person). Attempt to resolve 100% of execution parameters strictly from Knowledge Base (`memory` + `action_default` + `playbook`s) with ZERO clarifying questions. For every missing or vague parameter, dispatch targeted raw-record mining waves AND consolidate fragmented prose without deleting granular `action_default` entries.",
        ],
        "exhaustive" => vec![
            "- [wave1_footprint] Open-Ended Background Discovery: inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs, `mac_apple`, and local/cloud drives without assuming fixed brands or professions.",
            "- [wave2_artifacts] Multi-Year Archives & Granular Default Mining: mine multi-year allowed receipts, order/booking/tool histories, bookmarks, drafts, transcripts, screenshots, Downloads, and public web footprint (unless excluded) into structured `action_default` objects and executable playbooks.",
            "- [wave3_triangulation] 1-Sentence Delegation Critic, Triangulation & Consolidation: simulate realistic 1-sentence owner commands across uncovered domains, mine missing execution parameters, resolve contradictions, and consolidate prose without collapsing `action_default` entries.",
        ],
        _ => vec![
            "- [wave1_footprint] Active Background Footprint: inventory installed apps (`mac_input(action=\"list_apps\")`), saved vault logins (`type_password(kind=\"list\")`), background browser tabs, `mac_apple`, and current local projects/drives without assuming fixed brands.",
            "- [wave2_synthesis] Top Action Defaults & Operational Profile: extract the owner's highest-frequency recurring defaults (`objects(kind=\"action_default\")`), active commitments, key contacts, executable playbooks, and clean durable profile keys.",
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
        "- **Background-First, Ask Before Screen Takeover:** Prefer silent background channels first: background `browser_*` tabs (`tab=0`), `mac_apple`, read-only `mac_shell` file/SQLite reads, `mac_input(action=\"list_apps\")`, and open-web search. NEVER steal window focus unprompted and NEVER run `osascript -e 'tell application ...'` (which pops up macOS Automation dialogs). When an app genuinely requires native UI/keyboard/mouse inspection that background channels cannot reach, DO call `mac_take_over(why, minutes)` to ask the owner first (it auto-dismisses after 45s if they are away — continue background lenses without stalling, and call `mac_input(action=\"hand_back\")` immediately when done)."
    };
    format!(
        "Index My Life — Operational Discovery ({label})\nNorth Star: Enable future agents to execute realistic 1-sentence owner delegations across ANY domain with ZERO clarifying questions — NOT merely write a biography.\nAlgorithm: {} (≥{min_waves} waves · target ≥{min_actions} investigation actions — judged on zero-clarification execution readiness & insight depth, NEVER raw row count)\n{pub_note}{since_note}{focus}{opt_out}\nInvestigation Architecture (use `spawn_subagent(title, prompt)` to launch parallel specialist subagents at the same model, effort & devices so they run concurrently and appear live in Hive's Subagents sidebar — NEVER limit yourself to a preset checklist or fixed brand list; actively invent new creative angles from what you uncover):\n{}\n\nStructured Knowledge Architecture (MANDATORY — separates lean always-on context from scalable JIT execution defaults):\n- **Layer 1 — Lean Profile (`memory(action=\"save_profile\")`):** high-level durable identity, operating style, constraints, commitments, environment, and relationships (`category=\"operating_style\"|\"commitments\"|\"environment\"|\"people_orgs\"|\"biography\"|\"habits_prefs\"`, with `source` & `context`). Keep crisp and consolidated (NO wave-numbered spam).\n- **Layer 2 — Scalable Action Defaults (`objects(action=\"put\", kind=\"action_default\", scope=<domain>, title=..., source=..., data=...)`):** NO artificial row cap — indexed in SQLite FTS5 and loaded ONLY just-in-time on matching prompts across Hive & external harnesses! Store EVERY concrete recurring choice with structured fields: `{{\"domain\":...,\"entity\":...,\"platform\":...,\"frequency_rank\":1,\"items_or_params\":...,\"modifiers\":...,\"triggers\":[...],\"account_hint\":...,\"last_observed\":...,\"evidence_count\":N}}` (exact items/customizations, seats/routes, reorder specs, per-contact channel/tone norms, routine parameters — whatever domains exist for this owner). Upsert in place when updating an entity.\n- **Layer 3 — Personal-OS Graph (100% owner-agnostic — NEVER assume any fixed social network, profession, or hobby; derive everything from THIS owner's real data):** `objects(kind=\"life_goal\", scope=<domain>, data={{horizon:\"short|medium|long\", commitments:[...], kpis:[...]}})` for multi-horizon goals; `objects(kind=\"life_signal\", scope=\"attention_taste|time_energy|money_spend|obligations\", data={{summary, items:[...]}})` for saved/liked feeds, Calendar+Screen Time vs goals, read-only spend/subscriptions, and inbox obligations; `objects(kind=\"knowledge_node\", scope=<subject>, data={{concept_id, prerequisites:[...], mastery:0..1, stability_days:2, probes:[{{q, answer_hint}}]}})` for interactive Knowledge Tree quizzes; `objects(kind=\"opportunity\", scope=<domain>, data={{action_kind:\"email|outreach|reminder|calendar|study|content|generic\", priority:1..100, rationale, why_now, draft:{{to,subject,body,due,start,end,list,calendar,notes}}}})` for actionable proposals editable & executable inside Hive's Life OS Workspace.\n- **Layer 4 — Executable Playbooks & Contacts:** save people via `save_contact` and verified end-to-end execution workflows via `save_playbook` (stable URLs/selectors/steps up to one-way-door confirmation — NOT just read-only audit checklists).\n- **Canonical Kinds Only:** NEVER invent ad-hoc object kinds (like `atlas_uw`, `atlas_roots`, `atlas_files`). Use ONLY `action_default`, `life_goal`, `life_signal`, `knowledge_node`, `opportunity`, `person_profile`, `life_timeline`, `relationships`, `behavioral_model`.\n- Continuously update the Life Index Workspace (`ui(action=\"task_view\")`) showing execution readiness across domains, concrete action defaults, blind-spot gaps, and source links.\n\nStrict Safety & Privacy Rules (NON-NEGOTIABLE):\n{screen_rule}\n- STRICTLY READ-ONLY across every app, website, device, library, and account (never send, post, edit, delete, buy, transfer, or change settings).\n- Honor every exclusion above unconditionally. NEVER merge, alter, or delete raw Ideas/Notes.\n- **STRICT REDACTION:** NEVER print, log, or store passwords, tokens, SSNs, bank account numbers, routing numbers, or card numbers.",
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
        "delta" => vec![json!({"id": "delta", "title": "Incremental delta & execution gap sync"})],
        "total" => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "artifacts", "title": "Raw records & recurring action defaults"}),
            json!({"id": "graph", "title": "Multi-hop entities, contacts & playbooks"}),
            json!({"id": "behavioral", "title": "Revealed preferences & context triggers"}),
            json!({"id": "critic", "title": "Adversarial blind-spot & 1-sentence critic"}),
        ],
        "exhaustive" => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "artifacts", "title": "Multi-year archives & action defaults"}),
            json!({"id": "triangulation", "title": "1-sentence delegation critic & playbooks"}),
        ],
        _ => vec![
            json!({"id": "footprint", "title": "Active footprint & accounts"}),
            json!({"id": "synthesis", "title": "Top action defaults & operational profile"}),
        ],
    };
    let count = lenses.len();
    let excl_lbl = if excluded.is_empty() { "None".to_string() } else { excluded.join(", ") };
    let init = serde_json::to_string(&json!({"lenses": lenses, "tier": tier, "min_waves": min_waves, "excluded": excluded})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{t}</b><small>Index depth</small></div><div class="hive-kpi"><b>{count} lenses</b><small>≥{min_waves} waves</small></div><div class="hive-kpi"><b>Background-first</b><small>Asks before takeover</small></div><div class="hive-kpi"><b>{ex}</b><small>Exclusions</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Index My Life — {t}</strong><button class="btn" id="pr" type="button">Refresh index</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Life Index</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Select any lens to steer subagents or run a 1-sentence delegation gap check.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.lenses.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.lenses[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><div style="margin-top:12px"><button class="btn primary" id="pg" type="button">Prioritize this lens</button></div>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_lens',lens:s.id,prompt:`Prioritize the "${{s.title}}" lens and refresh the Life Index Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Life Index Workspace now with domain execution readiness, structured action defaults, blind-spot gaps, and source links.'}});</script>"#,
        t = html_esc(tier),
        ex = html_esc(&excl_lbl)
    )
}
