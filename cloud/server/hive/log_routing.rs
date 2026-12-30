//! Task-affinity routing for tool/image logs and structured `Hive::log` persistence.
use super::Hive;
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

impl Hive {
    fn device_tool_domain(tool: &str) -> Option<&'static str> { ["mac_", "browser_", "phone_", "windows_"].into_iter().find(|p| tool.starts_with(p)).map(|p| p.trim_end_matches('_')) }
    pub(crate) fn note_device_task_hint(&self, session: &str, tool: &str, tid: i64) { if tid > 0 && !tool.trim().is_empty() { if let Some((aid, _)) = crate::ops::resolve_session_agent(self, if session.trim().is_empty() { "external:mcp" } else { session.trim() }) { let (mut g, ts) = (self.tool_task_affinity.lock().unwrap(), now()); if g.len() > 256 { g.retain(|_, (_, at)| ts.saturating_sub(*at) <= 300_000); } g.insert(format!("hint:{aid}:{}", tool.trim()), (tid, ts)); } } }
    fn match_tokens(text: &str) -> HashSet<String> {
        let (stop, tld, mut out) = (|w: &str| matches!(w, "the"|"and"|"for"|"with"|"from"|"that"|"this"|"into"|"your"|"have"|"will"|"are"|"was"|"were"|"been"|"not"|"all"|"but"|"can"|"our"|"his"|"her"|"its"|"out"|"now"|"new"|"one"|"two"|"use"|"using"|"via"|"per"|"after"|"before"|"when"|"where"|"what"|"why"|"how"|"make"|"run"|"get"|"set"|"add"|"check"|"fix"|"open"|"read"|"list"|"true"|"false"|"null"|"none"|"action"|"args"|"tool"|"task"|"tasks"|"session"|"agent"|"subagent"|"working"|"done"|"status"|"error"|"output"|"input"|"text"|"json"|"data"|"file"|"files"|"path"|"code"|"work"|"engineer"|"helper"|"worker"|"please"|"should"|"must"|"only"|"also"|"just"|"then"|"than"|"over"|"onto"|"about"), |x: &str| matches!(x, "com"|"org"|"net"|"io"|"dev"|"app"|"ai"|"co"|"edu"|"gov"|"me"|"gg"|"xyz"|"site"|"cloud"), HashSet::new());
        let push = |out: &mut HashSet<String>, raw: &str| { let low = raw.to_ascii_lowercase(); if low.chars().count() < 2 || stop(&low) { return; } out.insert(low.clone()); if low.len() >= 4 && low.ends_with('s') && !low.ends_with("ss") && !low.ends_with("us") && !low.ends_with("is") { let st = &low[..low.len() - 1]; if st.len() >= 2 && !stop(st) { out.insert(st.into()); } } };
        let push_id = |out: &mut HashSet<String>, piece: &str| { push(out, piece); let (ch, mut st): (Vec<char>, _) = (piece.chars().collect(), 0); for i in 1..ch.len() { if (ch[i-1].is_ascii_lowercase() && ch[i].is_ascii_uppercase()) || (ch[i-1].is_ascii_uppercase() && ch[i].is_ascii_uppercase() && ch.get(i+1).is_some_and(|c| c.is_ascii_lowercase())) { push(out, &ch[st..i].iter().collect::<String>()); st = i; } } if st > 0 { push(out, &ch[st..].iter().collect::<String>()); } };
        for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<'|'>'|'('|')'|'['|']'|'{'|'}'|'"'|'\''|','|';')) {
            let span = raw.trim_matches(|c: char| matches!(c, '.'|':'|'!'|'?'|'`')); if span.is_empty() { continue; }
            let rest = span.strip_prefix("https://").or_else(|| span.strip_prefix("http://")).unwrap_or(span); let (is_url, (hp, pp)) = (rest.len() != span.len(), if rest.len() != span.len() { rest.split_once('/').unwrap_or((rest, "")) } else { (span, "") }); let host = hp.split(['?','#',':']).next().unwrap_or(hp).to_ascii_lowercase(); let ls: Vec<&str> = host.split('.').collect();
            if (is_url || (!span.contains('/') && ls.len() >= 3)) && ls.len() >= 2 && ls.last().is_some_and(|x| tld(x)) && ls.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) { out.insert(host.clone()); for p in ls[0].split('-').chain(pp.split(|c: char| !c.is_alphanumeric())) { if !p.is_empty() { push_id(&mut out, p); } } } else { for p in span.split(|c: char| !c.is_alphanumeric()) { push_id(&mut out, p); } }
        }
        out
    }
    fn best_matching_active_task(tasks: &[Value], primary: &str, secondary: &str) -> Option<i64> {
        let valid: Vec<i64> = tasks.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
        let find_ref = |txt: &str| { let (bs, mut f, mut i) = (txt.as_bytes(), Vec::new(), 0); while i < bs.len() { if bs[i] == b'#' && (i == 0 || !bs[i-1].is_ascii_alphanumeric()) { let mut e = i + 1; while e < bs.len() && bs[e].is_ascii_digit() { e += 1; } if let Ok(id) = txt[i+1..e].parse::<i64>() { if valid.contains(&id) && !f.contains(&id) { f.push(id); } } i = e; } else { i += 1; } } (f.len() == 1).then(|| f[0]) };
        if valid.len() < 2 { return None; } else if let Some(id) = find_ref(primary).or_else(|| find_ref(secondary)) { return Some(id); }
        let (p_toks, mut df) = (Self::match_tokens(primary), HashMap::<String, usize>::new()); let s_toks: HashSet<String> = Self::match_tokens(secondary).into_iter().filter(|t| !p_toks.contains(t)).collect();
        let docs: Vec<_> = tasks.iter().filter_map(|t| { let id = t["id"].as_i64().filter(|&n| n > 0)?; let rk = match s(&t["status"]).as_str() { "working" => 2u8, "needs" => 1, _ => 0 }; let tt = Self::match_tokens(&s(&t["title"])); let qt: HashSet<String> = Self::match_tokens(&s(&t["quote"])).into_iter().filter(|w| !tt.contains(w)).collect(); for w in tt.iter().chain(qt.iter()) { *df.entry(w.clone()).or_insert(0) += 1; } Some((id, rk, tt, qt)) }).collect();
        let n = docs.len(); if (p_toks.is_empty() && s_toks.is_empty()) || n < 2 { return None; }
        docs.iter().filter_map(|(id, rk, tt, qt)| { let mut sc = 0usize; for (toks, qw) in [(&p_toks, 2usize), (&s_toks, 1usize)] { for w in toks { let tw = if tt.contains(w) { 2 } else if qt.contains(w) { 1 } else { 0 }; let d = df.get(w).copied().unwrap_or(n); if tw > 0 && d < n { sc += qw * tw * ((n * 100) / d + w.len().min(12) * 5); } } } (sc > 0).then_some((sc, *rk, *id)) }).max_by_key(|(sc, rk, _)| (*sc, *rk)).map(|(_, _, id)| id)
    }
    fn resolve_log_task(&self, agent: i64, default_task: i64, who: &str, text: &str) -> i64 {
        let Ok(Some(v)) = (agent > 0 && matches!(who, "tool-item" | "image")).then(|| serde_json::from_str::<Value>(text)).transpose() else { return default_task };
        let active = self.db.all("select id, title, coalesce(quote,'') as quote, status from tasks where agent_id=? and status in ('working','open','needs') order by case status when 'working' then 0 when 'needs' then 1 else 2 end, id desc", args!(agent)); if active.len() < 2 { return default_task; }
        let (is_act, tool, dom, ts) = (|tid: i64| tid > 0 && active.iter().any(|r| r["id"].as_i64() == Some(tid)), s(&v["tool"]), Self::device_tool_domain(&s(&v["tool"])), now());
        let dom_hit = || dom.and_then(|d| self.tool_task_affinity.lock().unwrap().get(&format!("dom:{agent}:{d}")).copied().filter(|&(tid, at)| ts.saturating_sub(at) <= 300_000 && is_act(tid)).map(|(tid, _)| tid)); if who == "image" { return dom_hit().unwrap_or(default_task); }
        let (call_id, finished, args, is_browser) = (s(&v["id"]), matches!(s(&v["status"]).as_str(), "completed" | "failed" | "done"), &v["arguments"], tool.starts_with("browser_"));
        let tab_id = is_browser.then(|| args["tab"].as_i64().filter(|&n| n > 0).or_else(|| s(&v["output"]).strip_prefix("Tab ").and_then(|r| r.split(':').next()).and_then(|n| n.trim().parse::<i64>().ok()).filter(|&n| n > 0))).flatten();
        let out_head = if finished && matches!(tool.as_str(), "browser_open" | "browser_read" | "browser_screenshot" | "browser_verify") { s(&v["output"]).lines().map(str::trim).filter(|l| !l.is_empty()).take(2).map(|l| short(l, 240)).collect::<Vec<_>>().join(" ") } else { String::new() };
        let save = |tid: i64, pin: bool| {
            let mut g = self.tool_task_affinity.lock().unwrap(); if g.len() > 256 { g.retain(|_, (_, at)| ts.saturating_sub(*at) <= 300_000); }
            if !call_id.is_empty() { let (ck, pk) = (format!("call:{agent}:{call_id}"), format!("pin:{agent}:{call_id}")); if finished { g.remove(&ck); g.remove(&pk); } else { g.insert(ck, (tid, ts)); if pin { g.insert(pk, (tid, ts)); } } }
            if let Some(d) = dom { g.insert(format!("dom:{agent}:{d}"), (tid, ts)); }
            drop(g);
            if let Some(tab) = tab_id.filter(|_| tool != "browser_close") { self.reassign_agent_tab_task(tid, tab); }
        };
        if let Some(tid) = args["task"].as_i64().or_else(|| args["task_id"].as_i64()).filter(|&t| is_act(t)) { save(tid, true); return tid; }
        if !tool.is_empty() { let hit = self.tool_task_affinity.lock().unwrap().remove(&format!("hint:{agent}:{tool}")); if let Some((tid, at)) = hit { if ts.saturating_sub(at) <= 30_000 && is_act(tid) { save(tid, true); return tid; } } }
        let (prev, pinned) = if !call_id.is_empty() { let mut g = self.tool_task_affinity.lock().unwrap(); let (ck, pk) = (format!("call:{agent}:{call_id}"), format!("pin:{agent}:{call_id}")); if finished { (g.remove(&ck), g.remove(&pk).is_some()) } else { (g.get(&ck).copied(), g.contains_key(&pk)) } } else { (None, false) };
        if pinned { if let Some((tid, _)) = prev.filter(|&(t, _)| is_act(t)) { save(tid, true); return tid; } }
        let tool_sec = tool.replace('_', " ");
        if !out_head.is_empty() { if let Some(tid) = Self::best_matching_active_task(&active, &out_head, &tool_sec) { save(tid, false); return tid; } }
        if let Some((tid, _)) = prev.filter(|&(t, _)| is_act(t)) { save(tid, false); return tid; }
        if is_browser { if let Some(tab) = tab_id { let hit = self.agent_tabs.lock().unwrap().iter().find_map(|(&t, tabs)| (is_act(t) && tabs.iter().any(|e| e.tab_id == tab)).then_some(t)); if let Some(tid) = hit { save(tid, false); return tid; } } }
        let primary = args.as_object().map(|m| m.iter().filter(|(k, _)| !matches!(k.as_str(), "action"|"kind"|"browser"|"enter"|"timeout"|"button"|"modifiers"|"format"|"encoding"|"approval_id"|"one_way_door"|"confirmed")).filter_map(|(_, val)| val.as_str().map(str::trim).filter(|sv| !sv.is_empty()).map(|sv| short(sv, 400))).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if let Some(tid) = (!primary.is_empty()).then(|| Self::best_matching_active_task(&active, &primary, &tool_sec)).flatten().or_else(dom_hit).or_else(|| primary.is_empty().then(|| Self::best_matching_active_task(&active, "", &tool_sec)).flatten()) { save(tid, false); return tid; }
        default_task
    }

    pub fn log(&self, agent: i64, task: i64, request: i64, who: &str, text: &str) {
        let task = self.resolve_log_task(agent, task, who, text);
        let t_now = now();
        let body = if matches!(who, "owner" | "agent" | "orchestrator input" | "session input" | "model input") {
            text.to_string()
        } else if who == "tool-item" {
            short(text, 12000)
        } else {
            short(text, 20000)
        };
        let log_id = self.db.run(
            "insert into log(at, agent_id, task_id, request_id, who, text) values(?,?,?,?,?,?)",
            args!(t_now, agent, task, request, who, body),
        );
        if who == "owner" && log_id > 0 {
            let dup_req = request > 0
                && self
                    .db
                    .get("select text from requests where id=?", args!(request))
                    .is_some_and(|r| s(&r["text"]).trim() == body.trim());
            if !dup_req {
                let proj = if task > 0 {
                    self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task)).map(|r| s(&r["p"])).unwrap_or_default()
                } else if request > 0 {
                    self.db.get("select coalesce(project,'') as p from requests where id=?", args!(request)).map(|r| s(&r["p"])).unwrap_or_default()
                } else {
                    String::new()
                };
                crate::db::embeddings::index_owner_log(&self.db, log_id, &proj, &body);
            }
        }
        let noisy = matches!(who, "tool-item" | "thinking" | "command" | "tool result" | "session input" | "model input" | "orchestrator input");
        if agent > 0 && task > 0 && matches!(who, "agent" | "thinking" | "command" | "tool-item" | "files" | "progress") {
            if noisy {
                self.db.run("update tasks set updated=? where id=? and status='working' and coalesce(updated,0)<=?", args!(t_now, task, t_now - 15_000));
            } else {
                self.db.run("update tasks set updated=? where id=? and status='working'", args!(t_now, task));
            }
        }
        if noisy { self.bump_quiet(); } else { self.bump(); }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Engine, Hive};
    use crate::{args, db::{now, Db}};
    use serde_json::json;

    #[test]
    fn device_tool_and_image_logs_route_to_best_matching_active_task() {
        let dir = std::env::temp_dir().join(format!("hive-dev-route-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let (hive, ts) = (Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new()), now());
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:s-par','working',?,?)", args!(ts, ts));
        let mk = |title: &str, quote: &str, dt: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo',?,?,'[]','normal','working',?,'external',?,?)", args!(title, quote, aid, ts - dt, ts - dt));
        let (t_dl, t_pages, t_svelte) = (mk("Design & implement instant pre-generated AlphaSans-Regular.ttf download", "Make font download instant", 2000), mk("Install downloaded Alpha Sans (.ttf) font on MacBook and select it in active app/document", "Install font on MacBook and select it in Pages", 1000), mk("Complete Stage 2 Svelte 5 + SvelteKit 2 SSR migration on demo-svelte.pages.dev", "Finish SvelteKit migration", 0));
        for (dt, who, body) in [(t_dl, "tool-item", json!({"id":"c1","tool":"mac_screenshot","arguments":{"app":"Pages"},"status":"inProgress"})), (t_dl, "image", json!({"url":"api/files/10","tool":"mac_screenshot"})), (t_dl, "tool-item", json!({"id":"c1","tool":"mac_screenshot","arguments":{"app":"Pages"},"status":"completed"})), (t_dl, "tool-item", json!({"id":"c2","tool":"mac_input","arguments":{"action":"click","x":120,"y":80},"status":"completed"})), (t_dl, "tool-item", json!({"id":"c3","tool":"browser_open","arguments":{"url":"https://demo-svelte.pages.dev/results"},"status":"completed","output":"Tab 55: Demo Svelte\nhttps://demo-svelte.pages.dev/results"})), (t_svelte, "tool-item", json!({"id":"c4","tool":"mac_shell","arguments":{"command":"node scripts/build-instant-download.mjs"},"status":"completed"}))] { hive.log(aid, dt, 0, who, &body.to_string()); }
        hive.register_agent_tab(t_pages, "browser-safari", 77, false);
        for (dt, body) in [(t_pages, json!({"id":"c5","tool":"browser_read","arguments":{"tab":77},"status":"inProgress"})), (t_pages, json!({"id":"c5","tool":"browser_read","arguments":{"tab":77},"status":"completed","output":"AlphaSans Instant Download\nhttps://alphasans.example.com/instant\n\nElements:"})), (t_pages, json!({"id":"c6","tool":"browser_click","arguments":{"tab":77,"i":3},"status":"completed","output":"Clicked."}))] { hive.log(aid, dt, 0, "tool-item", &body.to_string()); }
        let tids = |pat: &str| hive.db.all("select task_id from log where instr(text,?)>0 order by id", args!(pat)).into_iter().filter_map(|r| r["task_id"].as_i64()).collect::<Vec<_>>();
        assert_eq!((tids("\"c1\""), tids("api/files/10"), tids("\"c2\""), tids("\"c3\""), tids("\"c4\""), tids("\"c5\""), tids("\"c6\"")), (vec![t_pages, t_pages], vec![t_pages], vec![t_pages], vec![t_svelte], vec![t_dl], vec![t_pages, t_dl], vec![t_dl]));
        let tabs = hive.agent_tabs.lock().unwrap();
        assert!(tabs.get(&t_svelte).is_some_and(|v| v.iter().any(|e| e.tab_id == 55)) && tabs.get(&t_dl).is_some_and(|v| v.iter().any(|e| e.node_id == "browser-safari" && e.tab_id == 77)) && !tabs.get(&t_pages).is_some_and(|v| v.iter().any(|e| e.tab_id == 77)));
        drop(tabs);
        std::fs::remove_dir_all(&dir).ok();
    }
}
