//! Generalized cross-session workflow-habit miner for Hive's Consolidation Manager.
//! Mines recurring positive owner preferences across sessions and projects into 1-click reversible
//! `manager_decision` proposals (never silently activates global rules).
use crate::{db::{manager, now}, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const THIRTY_DAYS_MS: i64 = 30 * 86_400_000;
const MAX_MINING_PROMPTS: usize = 600;
const ARCHETYPES: &[(&str, &str, &str, &[&str], &[&str], &[&str])] = &[
    ("visual_preview_before_build", "Visual mockups or previews before building",
     "Show visual mockups, preview frames, or screenshots for review before implementing major UI changes or rendering final media.",
     &["mockup before","mockups before","wireframe before","wireframes before","preview before","preview frame","preview frames","keyframe before","keyframes before","screenshot before","screenshots before","storyboard before","visual draft","render a sample","show me a preview","show a preview","show me mockups","show mockups","show me a mockup","show a mockup","show me wireframes","show wireframes","show keyframes","show me keyframes","visual preview first","preview first"],
     &["image","images","mockup","mockups","wireframe","wireframes","screenshot","screenshots","preview","previews","keyframe","keyframes","sample","samples","storyboard","visual"],
     &["before building","before implementing","before coding","before rendering","before editing","before making","before we build","before we render","first","review first","approve first","let me see","show me"]),
    ("plan_before_edit", "Plan or options before editing",
     "Present a concise plan and key tradeoffs for confirmation before starting multi-file refactors or architectural changes.",
     &["plan first","plan before","propose a plan","share a plan","outline a plan","outline the plan","architecture options","options before editing","proposal before","confirm the plan","review the plan","walk me through the plan","give me options first","present options","approach before coding","design before coding","options first"],
     &["plan","proposal","outline","options","approach","architecture","design","strategy"],
     &["before editing","before coding","before changing","before modifying","before refactoring","before implementing","before touching","before writing","before starting","let me approve","confirm before","first"]),
    ("draft_before_send", "Preview drafts before sending or publishing",
     "Share complete reviewable drafts before sending external messages, posts, or deployments.",
     &["draft first","draft before","show me the draft","show the draft","review the draft","review drafts","let me review the draft","approve before sending","approve before posting","approve before publishing","approve before deploying","preview before sending","preview before posting","preview before publishing","show me before sending","show me before posting","show me before publishing","let me review before sending","let me review before posting","let me review before publishing"],
     &["draft","drafts","message","email","post","reply","announcement","release","deploy","deployment"],
     &["before sending","before posting","before publishing","before emailing","before deploying","before pushing","before releasing","before submitting","review before","preview before","check with me before","confirm before","let me review","let me approve"]),
    ("concise_structured_output", "Concise, structured updates",
     "Lead updates and answers with concise, scannable bullet points and keep secondary details collapsed.",
     &["tl;dr","tldr","bullet points","bullet list","bullet summary","bullets first","short summary","brief summary","keep it brief","keep it short","keep it concise","keep updates short","keep answers short","keep replies brief","concise summary","scannable","no wall of text","no walls of text","without long prose","too much prose","short and crisp","lead with the summary","summary first","answer first","concise bullets","brief bullets"],
     &["bullets","summary","update","updates","response","responses","answer","answers","reply","replies"],
     &["brief","short","concise","crisp","scannable"]),
    ("verify_before_done", "Run verification before reporting done",
     "Run relevant build, test, or visual verification checks cleanly before reporting work done.",
     &["verify before","run tests before","run checks before","run lint before","typecheck before","test before closing","test before done","test before reporting","check before closing","check before done","verify visually","visual check before","always run tests","make sure tests pass","confirm tests pass","verify it builds","run the linter before","run clippy before","lint and test before"],
     &["run tests","run test","unit tests","tests pass","lint","linter","typecheck","type check","clippy","visual check","screenshot check","verify","verification","build check"],
     &["before closing","before done","before finishing","before marking","before reporting","before saying done","before completing","before you finish","before wrapping up","always"]),
    ("explain_tradeoffs", "Compare alternatives and tradeoffs",
     "Briefly compare alternatives and key tradeoffs when recommending technical or design choices.",
     &["pros and cons","tradeoffs","trade-offs","trade offs","compare options","compare approaches","compare alternatives","alternatives before","weigh the options","list the tradeoffs","walk through alternatives","explain why you chose","explain why you prefer","explain why that approach"],
     &["option","options","approach","approaches","alternative","alternatives","choice","recommendation","design","decision"],
     &["explain why","compare","why over","tradeoff","trade-off","pros"]),
];
const STOPWORDS: &[&str] = &["the","and","for","with","that","this","from","your","our","you","are","was","were","will","would","could","should","can","have","has","had","not","but","into","about","please","just","make","sure","want","need","like","then","than","when","what","who","how","all","any","some","one","two","also","very","really","always","first","before","over","instead","show","give","let","review","keep","include","prefer","use","them","they","their","there","here","its","don","dont","more","less","well","good","back","next","each","every","much","many","most","only","still","already","check","see","get","put","add","set","run"];
const BEFORE_VERBS: &[&str] = &["before building","before making","before editing","before rendering","before deploying","before publishing","before starting","before changing","before refactoring","before running","before writing","before sending"];
const KEEP_ADJS: &[&str] = &["short","clean","minimal","simple","concise","compact"];

fn has_word(hay: &str, needle: &str) -> bool {
    let (bytes, mut off) = (hay.as_bytes(), 0);
    while !needle.is_empty() {
        let Some(i) = hay[off..].find(needle) else { break };
        let (st, en) = (off + i, off + i + needle.len());
        if (st == 0 || !bytes[st - 1].is_ascii_alphanumeric()) && (en == bytes.len() || !bytes[en].is_ascii_alphanumeric()) { return true; }
        off = st + 1;
    }
    false
}
fn strip_prefix_ci<'a>(t: &'a str, p: &str) -> Option<&'a str> { (t.len() >= p.len() && t.is_char_boundary(p.len()) && t[..p.len()].eq_ignore_ascii_case(p)).then(|| &t[p.len()..]) }
fn strip_owner_boilerplate(raw: &str) -> String {
    let (mut no_code, mut rest) = (String::with_capacity(raw.len()), raw);
    while let Some(i) = rest.find("```") {
        no_code.push_str(&rest[..i]); no_code.push(' ');
        match rest[i + 3..].find("```") { Some(e) => rest = &rest[i + 6 + e..], None => { rest = ""; break; } }
    }
    no_code.push_str(rest);
    no_code.lines().filter_map(|line| {
        let mut t = line.trim();
        while let Some(s) = strip_prefix_ci(t, "message from owner:") { t = s.trim(); }
        let low = t.to_ascii_lowercase();
        if low.starts_with("> follow up on") || low.starts_with(">follow up on") { return None; }
        let (mut cleaned, mut r) = (String::with_capacity(t.len()), t);
        while let Some(o) = r.find('[') {
            cleaned.push_str(&r[..o]);
            let after = &r[o + 1..];
            if let Some(c) = after.find(']') {
                let inner = after[..c].trim().to_ascii_lowercase();
                if inner.starts_with("image") || inner.starts_with("attachment") { cleaned.push(' '); r = &after[c + 1..]; continue; }
            }
            cleaned.push('['); r = after;
        }
        cleaned.push_str(r);
        let out = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        (!out.is_empty()).then_some(out)
    }).collect::<Vec<_>>().join(" ")
}
fn is_noise_prompt(clean: &str) -> bool {
    let low = clean.to_ascii_lowercase();
    clean.len() < 12 || ["approved","auto-resolved approval","completed directly","denied","ignored","dismissed"].iter().any(|p| low == *p || low.starts_with(&format!("{p} ")) || low.starts_with(&format!("{p}:")) || low.starts_with(&format!("{p}.")))
}
fn is_pure_bug_question(low: &str) -> bool {
    if ["before ","first","always ","prefer ","instead of","let me review","show me","give me","keep ","without long","tl;dr","tldr"].iter().any(|m| low.contains(m)) { return false; }
    ["why is ","why did ","why does ","why are ","what broke","what caused","what's wrong","what is wrong","how do i fix"].iter().any(|p| low.starts_with(p))
        || ["broken","exception","stack trace","traceback","crashing","segfault","500 error","404 error","not working","stopped working"].iter().any(|k| low.contains(k))
}

/// Collects clean, deduplicated owner prompts across both `log` and `requests`.
pub fn collect_owner_workflow_prompts(hive: &Hive, since_ms: i64, limit: usize) -> Vec<Value> {
    if limit == 0 { return Vec::new(); }
    let (fetch, cutoff, mut raw) = (limit.clamp(1, MAX_MINING_PROMPTS) as i64, since_ms.max(0), Vec::<(i64, String, String, i64, String)>::new());
    let sess_key = |aid: i64, tid: i64, rid: i64, lid: i64| if aid > 0 { format!("a:{aid}") } else if tid > 0 { format!("t:{tid}") } else if rid > 0 { format!("r:{rid}") } else { format!("l:{lid}") };
    for r in hive.db.all("select l.id, l.at, l.task_id, coalesce(l.agent_id,0) as l_aid, coalesce(l.request_id,0) as req_id, substr(coalesce(l.text,''),1,1200) as text, coalesce(t.agent_id,0) as t_aid, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.who='owner' and l.at>=? order by l.at desc, l.id desc limit ?", args!(cutoff, fetch)) {
        let clean = strip_owner_boilerplate(&s(&r["text"]));
        if is_noise_prompt(&clean) { continue; }
        let (tid, aid) = (r["task_id"].as_i64().unwrap_or(0), r["t_aid"].as_i64().filter(|&x| x > 0).or_else(|| r["l_aid"].as_i64().filter(|&x| x > 0)).unwrap_or(0));
        raw.push((r["at"].as_i64().unwrap_or(0), s(&r["project"]).trim().to_string(), sess_key(aid, tid, r["req_id"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)), tid, short(&clean, 400)));
    }
    for r in hive.db.all("select r.id, coalesce(r.at,0) as at, substr(coalesce(r.text,''),1,1200) as text, coalesce(json_extract(r.context,'$.project'),'') as ctx_proj, coalesce(t.id,0) as tid, coalesce(t.agent_id,0) as t_aid, coalesce(t.project,'') as t_proj from requests r left join (select request_id, min(id) as id, max(agent_id) as agent_id, max(project) as project from tasks where coalesce(request_id,0)>0 group by request_id) t on t.request_id=r.id where coalesce(r.at,0)>=? and coalesce(r.node,'') not like 'monitor:#%' and trim(coalesce(r.text,''))!='' order by r.at desc, r.id desc limit ?", args!(cutoff, fetch)) {
        let clean = strip_owner_boilerplate(&s(&r["text"]));
        if is_noise_prompt(&clean) { continue; }
        let (tid, tp) = (r["tid"].as_i64().unwrap_or(0), s(&r["t_proj"]));
        let proj = if !tp.trim().is_empty() { tp.trim().to_string() } else { s(&r["ctx_proj"]).trim().to_string() };
        raw.push((r["at"].as_i64().unwrap_or(0), proj, sess_key(r["t_aid"].as_i64().unwrap_or(0), tid, r["id"].as_i64().unwrap_or(0), 0), tid, short(&clean, 400)));
    }
    raw.sort_by_key(|a| std::cmp::Reverse(a.0));
    let (mut seen, mut out) = (BTreeSet::<(String, String)>::new(), Vec::new());
    for (at, project, session_key, task_id, text) in raw {
        if seen.insert((session_key.clone(), Hive::norm_hash(&text))) {
            out.push(json!({"text": text, "project": project, "session_key": session_key, "task_id": task_id, "at": at}));
            if out.len() >= limit { break; }
        }
    }
    out
}

fn extract_directive_clause(text: &str) -> Option<String> {
    for raw in text.split(['\n', '.', ';', '!', '?']) {
        let c = raw.trim();
        let low = c.to_ascii_lowercase();
        let hit = c.len() >= 14 && ((low.contains("show me ") && low.contains("first")) || (low.contains("give me ") && low.contains("first"))
            || ((low.contains("let me review ") || low.contains("let me check ")) && low.contains("before")) || (low.contains("let me see ") && low.contains("first"))
            || BEFORE_VERBS.iter().any(|p| low.contains(p)) || (low.contains("prefer ") && low.contains(" over "))
            || (low.contains("use ") && low.contains(" instead of ")) || (low.contains("keep ") && KEEP_ADJS.iter().any(|a| has_word(&low, a)))
            || low.contains("always include "));
        if hit { return Some(short(strip_prefix_ci(c, "please ").unwrap_or(c).trim(), 140)); }
    }
    None
}
fn directive_tokens(clause: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in clause.split_whitespace().filter(|w| !w.contains('/') && !w.contains('\\') && !w.contains("://")) {
        for part in raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            let mut norm = part.to_ascii_lowercase();
            if part.len() < 3 || part.chars().all(|c| c.is_ascii_digit()) || STOPWORDS.contains(&norm.as_str()) { continue; }
            if norm.len() > 4 && norm.ends_with('s') && !norm.ends_with("ss") && !norm.ends_with("us") && !norm.ends_with("is") { norm.pop(); }
            if norm.len() >= 3 && !STOPWORDS.contains(&norm.as_str()) { out.insert(norm); if out.len() >= 6 { return out; } }
        }
    }
    out
}
fn sentence_case(t: &str, period: bool) -> String {
    let clean = t.trim().trim_end_matches(['.', '!', '?', ',', ';', ':']);
    let mut ch = clean.chars();
    let Some(first) = ch.next() else { return String::new() };
    format!("{}{}{}", first.to_ascii_uppercase(), ch.as_str(), if period { "." } else { "" })
}

#[derive(Default)]
struct ClusterAcc { tokens: BTreeSet<String>, clause: String, prompt_count: usize, sessions: BTreeSet<String>, projects: BTreeSet<String>, latest_proj: (i64, String), task_ids: BTreeSet<i64>, samples: Vec<String>, latest_at: i64 }
impl ClusterAcc {
    fn record(&mut self, sess: &str, proj: &str, tid: i64, at: i64, sample: &str) {
        self.prompt_count += 1; self.sessions.insert(sess.to_string()); self.latest_at = self.latest_at.max(at);
        if !proj.is_empty() { self.projects.insert(proj.to_string()); if at >= self.latest_proj.0 { self.latest_proj = (at, proj.to_string()); } }
        if tid > 0 { self.task_ids.insert(tid); }
        let sm = short(sample, 120);
        if self.samples.len() < 3 && !self.samples.contains(&sm) { self.samples.push(sm); }
    }
    fn into_ranked(self, theme: String, label: String, suggested: String, tier: u8) -> (bool, usize, usize, i64, String, Value) {
        let (projs, sess_n, p_n, la) = (self.projects.into_iter().collect::<Vec<_>>(), self.sessions.len(), self.prompt_count, self.latest_at);
        let cross = projs.len() >= 2;
        let val = json!({"theme":theme,"label":label,"tier":tier,"prompt_count":p_n,"session_count":sess_n,"projects":projs,"latest_project":self.latest_proj.1,"cross_project":cross,"task_ids":self.task_ids.into_iter().take(8).collect::<Vec<_>>(),"samples":self.samples,"latest_at":la,"suggested_rule":suggested});
        (cross, sess_n, p_n, la, theme, val)
    }
}

/// Mines recurring positive workflow preferences across the last 30 days using
/// universal archetypes (Tier 1) and domain-agnostic directive clustering (Tier 2).
pub fn mine_recurring_workflow_preferences(hive: &Hive, now_ms: i64) -> Vec<Value> {
    let prompts = collect_owner_workflow_prompts(hive, now_ms.saturating_sub(THIRTY_DAYS_MS), MAX_MINING_PROMPTS);
    let (mut t1, mut t1_seen, mut t2, mut t2_seen) = (BTreeMap::<usize, ClusterAcc>::new(), BTreeSet::<(usize, String, String)>::new(), Vec::<ClusterAcc>::new(), BTreeSet::<(usize, String, String)>::new());
    for p in &prompts {
        let (text, proj, sess, tid, at) = (s(&p["text"]), s(&p["project"]), s(&p["session_key"]), p["task_id"].as_i64().unwrap_or(0), p["at"].as_i64().unwrap_or(0));
        let (low, h) = (text.to_ascii_lowercase(), Hive::norm_hash(&text));
        if is_pure_bug_question(&low) { continue; }
        let mut matched = false;
        for (i, &(id, _, _, direct, nouns, cues)) in ARCHETYPES.iter().enumerate() {
            let err_why = id == "explain_tradeoffs" && has_word(&low, "explain why") && ["failed","error","broken","crash","broke","timeout","404","500"].iter().any(|k| low.contains(k));
            if direct.iter().any(|p| has_word(&low, p)) || (!err_why && nouns.iter().any(|n| has_word(&low, n)) && cues.iter().any(|c| has_word(&low, c))) {
                matched = true;
                if t1_seen.insert((i, sess.clone(), h.clone())) { t1.entry(i).or_default().record(&sess, &proj, tid, at, &text); }
            }
        }
        if matched { continue; }
        let Some(clause) = extract_directive_clause(&text) else { continue };
        let toks = directive_tokens(&clause);
        if toks.len() < 2 { continue; }
        let jac = |a: &BTreeSet<String>, b: &BTreeSet<String>| a.intersection(b).count() as f64 / a.union(b).count().max(1) as f64;
        if let Some((ci, cl)) = t2.iter_mut().enumerate().find(|(_, c)| jac(&c.tokens, &toks) >= 0.60) {
            if t2_seen.insert((ci, sess.clone(), h)) { cl.record(&sess, &proj, tid, at, &text); }
        } else {
            let mut cl = ClusterAcc { tokens: toks, clause, ..Default::default() };
            cl.record(&sess, &proj, tid, at, &text);
            t2_seen.insert((t2.len(), sess, h)); t2.push(cl);
        }
    }
    let mut ranked: Vec<_> = t1.into_iter().filter(|(_, a)| a.sessions.len() >= 2 || a.prompt_count >= 3).map(|(i, a)| {
        let (id, lbl, rule, _, _, _) = ARCHETYPES[i];
        a.into_ranked(id.to_string(), lbl.to_string(), rule.to_string(), 1)
    }).chain(t2.into_iter().filter(|a| a.sessions.len() >= 2).map(|a| {
        let theme = format!("custom:{}", a.tokens.iter().take(5).cloned().collect::<Vec<_>>().join("_"));
        let (lbl, sug) = (short(&sentence_case(&a.clause, false), 60), sentence_case(&a.clause, true));
        a.into_ranked(theme, lbl, sug, 2)
    })).collect();
    ranked.sort_by(|a, b| (b.0, b.1, b.2, b.3).cmp(&(a.0, a.1, a.2, a.3)).then_with(|| a.4.cmp(&b.4)));
    ranked.into_iter().map(|x| x.5).collect()
}

/// Queues recurring workflow-preference candidates as 1-click reversible `manager_decision` cards.
pub fn queue_workflow_preference_decisions(hive: &Hive) -> usize {
    let (ts, projects_map, mut queued) = (now(), crate::db::project_paths(&hive.db), 0usize);
    for c in mine_recurring_workflow_preferences(hive, ts) {
        let (theme, label, rule) = (s(&c["theme"]), s(&c["label"]), s(&c["suggested_rule"]));
        if rule.trim().is_empty() { continue; }
        let projs: Vec<String> = c["projects"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let latest_proj = { let lp = s(&c["latest_project"]); if !lp.is_empty() { lp } else { projs.last().cloned().unwrap_or_default() } };
        let (prompt_n, sess_n) = (c["prompt_count"].as_u64().unwrap_or(0), c["session_count"].as_u64().unwrap_or(0));
        let (proposed_scope, fallback_scope, title, summary, options) = if projs.len() == 1 {
            let sc = manager::resolve_project_scope(&projs[0], &projects_map);
            (sc.clone(), sc, format!("Workflow habit ({}): {label}", projs[0]),
             format!("{prompt_n} prompts across {sess_n} sessions in {} favored {}. Add reversible rule: \"{rule}\"", projs[0], label.to_ascii_lowercase()),
             manager::workflow_pref_options(Some(&projs[0]), ""))
        } else {
            let fb = if !latest_proj.is_empty() { manager::resolve_project_scope(&latest_proj, &projects_map) } else { String::new() };
            let where_txt = if projs.len() >= 2 { format!(" across {} projects", projs.len()) } else { String::new() };
            (String::new(), fb.clone(), format!("Workflow habit: {label}"),
             format!("{prompt_n} prompts across {sess_n} sessions{where_txt} favored {}. Add reversible rule: \"{rule}\"", label.to_ascii_lowercase()),
             manager::workflow_pref_options(None, if !fb.is_empty() { &latest_proj } else { "" }))
        };
        if manager::has_active_rule(hive, &proposed_scope, &rule) { continue; }
        if manager::upsert_decision(hive, &json!({"decision_kind":"proposed_rule","habit_kind":"workflow_preference","preference_theme":theme,"scope":proposed_scope,"proposed_scope":proposed_scope,"fallback_project_scope":fallback_scope,"allow_global":true,"title":title,"summary":summary,"item_type":"rule","item_a_id":0,"item_b_id":0,"proposed_text":rule,"rationale":format!("Cross-session workflow habit ({label}, 30d)"),"source_task_ids":c["task_ids"],"sample_titles":c["samples"],"recommendation":"approve","options":options,"urgent":false})) { queued += 1; }
    }
    queued
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> std::sync::Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
    fn seed_sess(hive: &Hive, name: &str, proj: &str, ts: i64) -> (i64, i64) {
        let a = hive.db.run("insert into agents(kind,name,status,at,updated) values('codex',?,'working',?,?)", args!(name, ts, ts));
        let t = hive.db.run("insert into tasks(project,title,status,agent_id,at,updated) values(?,'Task','done',?,?,?)", args!(proj, a, ts, ts));
        (a, t)
    }
    fn seed_log(hive: &Hive, a: i64, t: i64, rid: i64, at: i64, text: &str) { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner',?)", args!(at, a, t, rid, text)); }

    #[test]
    fn collects_clean_deduped_prompts_from_log_and_requests() {
        let (hive, ts) = (test_hive(), now());
        let (a1, t1) = seed_sess(&hive, "s1", "web-app", ts);
        let r1 = hive.db.run("insert into requests(at,node,text,context,status) values(?,'desktop','Message from owner: > Follow up on layout\n[Image attached] Show me a mockup before building the header.\n```rust\nfn main() {}\n```','{\"project\":\"web-app\"}','new')", args!(ts - 2000));
        hive.db.run("update tasks set request_id=? where id=?", args!(r1, t1));
        seed_log(&hive, a1, t1, r1, ts - 1000, "Show me a mockup before building the header.");
        hive.db.run("insert into requests(at,node,text,context,status) values(?,'monitor:#9','System monitor ping check','{}','new')", args!(ts));
        seed_log(&hive, a1, t1, 0, ts, "approved");
        hive.db.run("insert into requests(at,node,text,context,status) values(?,'desktop','[Attachment: notes.txt] Keep updates brief with bullet points.','{\"project\":\"api-service\"}','new')", args!(ts - 500));
        let prompts = collect_owner_workflow_prompts(&hive, ts - 10_000, 40);
        assert_eq!(prompts.len(), 2, "got {prompts:?}");
        assert!(prompts.iter().any(|p| s(&p["text"]) == "Keep updates brief with bullet points." && s(&p["project"]) == "api-service"));
        assert!(prompts.iter().any(|p| s(&p["text"]) == "Show me a mockup before building the header." && s(&p["project"]) == "web-app"));
    }

    #[test]
    fn tier1_cross_project_queues_global_decision_skips_single_and_active_rules() {
        let (hive, ts, d) = (test_hive(), now(), 86_400_000i64);
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('web-app','Web','','[]','active','/workspace/web-app',1),('media-studio','Media','','[]','active','/workspace/media-studio',1)", &[]);
        let ((a1, t1), (a2, t2)) = (seed_sess(&hive, "s1", "web-app", ts - 2 * d), seed_sess(&hive, "s2", "media-studio", ts - d));
        seed_log(&hive, a1, t1, 0, ts - 2 * d, "Show me a mockup before building the settings page.");
        assert!(mine_recurring_workflow_preferences(&hive, ts).is_empty());
        seed_log(&hive, a2, t2, 0, ts - d, "Render preview frames before making the final export.");
        seed_log(&hive, a2, t2, 0, ts - d, "Why is the preview broken after the update?");
        let cands = mine_recurring_workflow_preferences(&hive, ts);
        assert_eq!((cands.len(), s(&cands[0]["theme"]), cands[0]["cross_project"].as_bool()), (1, "visual_preview_before_build".into(), Some(true)));
        assert_eq!((manager::run_hygiene(&hive)["workflow_preferences_queued"].as_u64(), manager::run_hygiene(&hive)["workflow_preferences_queued"].as_u64()), (Some(1), Some(0)));
        let dec = manager::open_decisions(&hive, "").into_iter().find(|x| x["data"]["preference_theme"] == "visual_preview_before_build").unwrap();
        assert_eq!((&dec["data"]["allow_global"], &dec["data"]["proposed_scope"], &dec["data"]["fallback_project_scope"], dec["data"]["options"].as_array().unwrap().len()), (&json!(true), &json!(""), &json!("folder:/workspace/media-studio"), 3));
        let res = manager::resolve_decision(&hive, dec["id"].as_i64().unwrap(), "approve").unwrap();
        assert_eq!((res["scope"].clone(), res["rule_id"].as_i64().unwrap_or(0) > 0, queue_workflow_preference_decisions(&hive)), (json!(""), true, 0));
    }

    #[test]
    fn tier2_clusters_novel_directives_and_resolve_supports_scoped_global_and_dismiss() {
        let (hive, ts, d) = (test_hive(), now(), 86_400_000i64);
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('api-service','API','','[]','active','/workspace/api-service',1),('docs-site','Docs','','[]','active','/workspace/docs-site',1)", &[]);
        let ((a1, t1), (a2, t2), (a3, t3)) = (seed_sess(&hive, "s1", "api-service", ts - 2 * d), seed_sess(&hive, "s2", "docs-site", ts - d), seed_sess(&hive, "s3", "api-service", ts - d));
        seed_log(&hive, a1, t1, 0, ts - 2 * d, "Always include a rollback checklist in release summaries.");
        seed_log(&hive, a2, t2, 0, ts - d, "Please always include rollback checklists for release summaries.");
        seed_log(&hive, a1, t1, 0, ts - 2 * d, "Prefer explicit migration timestamps over numeric counters.");
        seed_log(&hive, a3, t3, 0, ts - d, "Always prefer explicit migration timestamps over numeric counters.");
        seed_log(&hive, a1, t1, 0, ts - 2 * d, "Use concise table formatting instead of prose lists.");
        seed_log(&hive, a3, t3, 0, ts - d, "Please use concise table formatting instead of prose lists.");
        assert_eq!(queue_workflow_preference_decisions(&hive), 3);
        let decs = manager::open_decisions(&hive, "");
        let find = |k: &str| decs.iter().find(|x| s(&x["data"]["proposed_text"]).to_ascii_lowercase().contains(k)).unwrap()["id"].as_i64().unwrap();
        assert_eq!(manager::resolve_decision(&hive, find("rollback"), "approve_scoped").unwrap()["scope"], json!("folder:/workspace/docs-site"));
        assert_eq!(manager::resolve_decision(&hive, find("migration"), "approve_global").unwrap()["scope"], json!(""));
        assert!(manager::resolve_decision(&hive, find("table"), "dismiss").unwrap()["rule_id"].is_null());
        assert_eq!(queue_workflow_preference_decisions(&hive), 0);
    }

    #[test]
    fn retrospective_plan_and_manager_input_wire_workflow_preferences_safely() {
        let (hive, ts, d) = (test_hive(), now(), 86_400_000i64);
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('web-app','Web','','[]','active','/workspace/web-app',1),('api-service','API','','[]','active','/workspace/api-service',1)", &[]);
        let ((a1, t1), (a2, t2)) = (seed_sess(&hive, "s1", "web-app", ts - d), seed_sess(&hive, "s2", "api-service", ts - d));
        seed_log(&hive, a1, t1, 0, ts - d, "Keep updates concise with bullet points first.");
        seed_log(&hive, a2, t2, 0, ts - d, "Give me a short bullet summary before details.");
        let inp = manager::build_manager_input(&hive, ts - 2 * d);
        assert!(inp["recent_owner_prompts"].as_array().unwrap().len() >= 2 && inp["recurring_workflow_preferences"][0]["theme"] == json!("concise_structured_output"));
        let res = manager::apply_retrospective_adaptations(&hive, &json!({"scoped_rules":[{"scope":"","text":"Never deploy unreviewed drafts","rationale":"not cross project","source_task_ids":[],"cross_project":false,"confidence":0.95},{"scope":"","text":"Present bullet summaries before long prose","rationale":"recurring habit across projects","source_task_ids":[t1, t2],"cross_project":true,"confidence":0.93}]}));
        assert_eq!((res["scoped_rules_proposed"].as_u64(), hive.db.get("select count(*) as n from rules where active=1", &[]).unwrap()["n"].as_i64()), (Some(1), Some(0)));
        let dec = manager::open_decisions(&hive, "").into_iter().find(|x| x["data"]["habit_kind"] == "workflow_preference").unwrap();
        assert_eq!((&dec["data"]["allow_global"], &dec["data"]["proposed_scope"]), (&json!(true), &json!("")));
    }
}
