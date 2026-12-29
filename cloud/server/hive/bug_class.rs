//! Systemic bug-class enforcement gate, deduplicated persistence, cross-project sweep,
//! file-path/scope surfacing for `start_tasks`/`spawn_subagent`, and pre-edit file rationale.

use super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

impl Hive {
    pub(crate) fn augment_bug_class_schemas(tools: &mut [Value]) {
        hive_protocol::rules::augment_bug_class_schemas(tools);
    }
    pub(crate) fn validate_bug_class_pattern(raw: &str) -> Option<String> {
        let t = raw.trim();
        let body = t.strip_prefix("(?i)").unwrap_or(t).trim();
        if !(5..=240).contains(&t.len()) || body.len() < 5 || (body.chars().filter(|&c| c == ' ').count() >= 10 && !body.contains('|')) { return None; }
        let branches: Vec<&str> = body.split('|').filter(|b| !b.trim().is_empty()).collect();
        if branches.is_empty() || branches.len() > 12 { return None; }
        branches.iter().all(|b| {
            let st: String = b.chars().filter(|&x| !matches!(x, '*' | '?' | '^' | '$')).collect();
            st.trim().len() >= 4 && st.split(|x: char| !x.is_alphanumeric() && x != '_').any(|w| w.len() >= 4 && !matches!(w.to_ascii_lowercase().as_str(), "error"|"errors"|"warning"|"todo"|"fixme"|"return"|"const"|"function"|"import"|"export"|"struct"|"class"|"async"|"await"|"true"|"false"|"null"|"none"|"self"|"this"|"string"))
        }).then(|| t.into())
    }
    pub(crate) fn line_matches_bug_pattern(line: &str, pat: &str) -> bool {
        let (ci, body) = pat.strip_prefix("(?i)").map_or((false, pat), |r| (true, r));
        let hay = if ci { std::borrow::Cow::Owned(line.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(line) };
        body.split('|').filter(|b| !b.is_empty()).any(|rb| {
            let b = if ci { std::borrow::Cow::Owned(rb.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(rb) };
            if !b.contains('*') { return hay.contains(b.as_ref()); }
            let mut rest = hay.as_ref();
            b.split('*').filter(|p| !p.is_empty()).all(|p| rest.find(p).is_some_and(|i| { rest = &rest[i + p.len()..]; true }))
        })
    }
    pub(crate) fn is_bug_fix_task_text(title: &str, quote: &str, outcome: &str) -> bool {
        if hive_protocol::rules::verifiers::detect_single_instance_defect(title, quote).is_some() { return true; }
        let spec = format!("{title} {quote}").to_ascii_lowercase();
        let has_defect = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "bug"|"bugs"|"bugfix"|"hotfix"|"regression"|"crash"|"crashes"|"crashing"|"broken"|"flicker"|"flickering"|"bleed"|"bleeding"|"leak"|"leaking"|"race"|"deadlock"|"glitch"|"mismatch"|"desync"|"corrupt"|"corrupted"|"stuck"|"panic"|"panics"|"overflow"|"defect"|"defects"));
        let has_fix = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "fix"|"fixed"|"fixing"|"fixes"));
        if has_defect(&spec) || has_fix(title) || has_fix(quote) { return true; }
        let out_low = short(outcome, 240).to_ascii_lowercase();
        has_defect(&out_low) && has_fix(&out_low)
    }
    pub(crate) fn is_bug_fix_task_classification(title: &str, quote: &str, outcome: &str, item: &Value) -> bool {
        if matches!(s(&item["kind"]).trim().to_ascii_lowercase().as_str(), "bug_fix" | "bugfix" | "fix") || item["is_bug_fix"] == true { return true; }
        let tl = title.trim().to_ascii_lowercase();
        if (tl.starts_with("summarize ") || tl.starts_with("rename ") || tl.starts_with("explain ") || tl.starts_with("document ")) && hive_protocol::rules::verifiers::detect_single_instance_defect(title, quote).is_none() && !tl.contains("fix ") { return false; }
        Self::is_bug_fix_task_text(title, quote, outcome)
    }
    pub(crate) fn validate_not_a_bug_class_reason(raw: &str) -> Result<String, String> {
        let (t, low) = (raw.trim(), raw.trim().to_ascii_lowercase());
        let wc = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2).count();
        if t.len() < 12 || wc < 3 || matches!(low.as_str(), "one-off"|"one off"|"n/a"|"na"|"none"|"not a bug"|"not a bug class"|"not applicable"|"no bug class") {
            return Err("`not_a_bug_class_reason` must give a concrete reason (>= 12 chars, >= 3 words) explaining why this edit is genuinely one-off or environmental (not a reusable bug class).".into());
        }
        Ok(short(t, 280))
    }
    pub(crate) fn validate_bug_class_completeness(data: &Value, check_cmd: &str) -> Result<(), String> {
        let inv = s(&data["invariant"]);
        if inv.trim().len() < 16 || inv.split_whitespace().count() < 3 { return Err("`bug_class.invariant` must state a concrete general invariant preventing recurrence (>= 16 chars, >= 3 words).".into()); }
        let (cat, pat_raw) = (s(&data["category"]), s(&data["detection_pattern"]));
        let pat_ok = !pat_raw.trim().is_empty() && Self::validate_bug_class_pattern(&pat_raw).is_some();
        let audit_ok = !s(&data["population_audit_cmd"]).trim().is_empty() || !s(&data["upstream_source"]).trim().is_empty();
        let guard_ok = !s(&data["prevention_guard"]).trim().is_empty() || !check_cmd.trim().is_empty();
        if !pat_raw.trim().is_empty() && !pat_ok { return Err("`bug_class.detection_pattern` is too generic or malformed; provide a concrete identifier/wildcard pattern (`*`, `|`, optional `(?i)`) or use `population_audit_cmd`.".into()); }
        if cat.trim().is_empty() { return Err("`bug_class` requires `category` (`code_pattern`, `upstream_generator`, `shared_ui_surface`, `algorithmic_rule`, or `data_or_model_eval`).".into()); }
        if !pat_ok && !audit_ok { return Err("`bug_class` requires either a concrete `detection_pattern` or `population_audit_cmd` / `upstream_source` so siblings can be audited.".into()); }
        if !guard_ok && s(&data["population_audit_cmd"]).trim().is_empty() { return Err("`bug_class` requires a concrete `prevention_guard` (or `check_cmd`) naming the regression test, static guard, or check preventing recurrence.".into()); }
        Ok(())
    }
    fn merge_str_lists(vals: &[&Value], max: usize, cap: usize, lower: bool) -> Vec<String> {
        let mut out = Vec::new();
        for v in vals {
            let mut push = |raw: &str| { let t = if lower { short(raw.trim(), cap).to_ascii_lowercase() } else { short(raw.trim(), cap) }; if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&t)) && out.len() < max { out.push(t); } };
            if let Some(a) = v.as_array() { for x in a { if let Some(r) = x.as_str() { push(r); } } } else if let Some(r) = v.as_str() { for p in r.split([',', '\n']) { push(p); } }
        }
        out
    }
    pub(crate) fn task_project_and_folder(&self, tid: i64) -> (String, String) {
        if tid <= 0 { return (String::new(), String::new()); }
        (self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(tid)).map(|r| s(&r["p"])).unwrap_or_default(), self.task_folder(tid))
    }
    /// Upserts a deduplicated `objects(kind='bug_class')` record and optionally runs a bounded cross-project sweep.
    pub(crate) fn upsert_bug_class(&self, spec: &Value, ctx_proj: &str, ctx_dir: &str, origin_tid: i64, source: &str, auto_sweep: bool) -> Result<Value, String> {
        let (title, inv) = (short(s(&spec["title"]).trim(), 160), short(s(&spec["invariant"]).trim(), 400));
        if title.is_empty() || inv.is_empty() { return Err("`bug_class` requires non-empty `title` and `invariant`.".into()); }
        let (raw_sc, pat, guard, cmd) = (s(&spec["scope"]).trim().to_string(), short(s(&spec["detection_pattern"]).trim(), 200), short(s(&spec["prevention_guard"]).trim(), 300), short(s(&spec["check_cmd"]).trim(), 240));
        let glob = spec["applies_globally"] == true || raw_sc.eq_ignore_ascii_case("global");
        let scope = if glob { "global".into() } else if !raw_sc.is_empty() { raw_sc } else if !ctx_proj.trim().is_empty() { format!("project:{}", ctx_proj.trim().to_ascii_lowercase()) } else if !ctx_dir.trim().is_empty() { format!("folder:{}", crate::db::canonical_folder(ctx_dir)) } else { "global".into() };
        let (nt, new_toks, np) = (Self::normalize_quote_key(&title), Self::outcome_content_tokens(&format!("{title} {inv}")), pat.to_ascii_lowercase());
        let existing = self.db.all("select id, scope, title, check_cmd, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc, id desc limit 200", &[]).into_iter().find(|r| {
            let (esc, et, ed) = (s(&r["scope"]), s(&r["title"]), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
            if !(esc.eq_ignore_ascii_case(&scope) || esc.eq_ignore_ascii_case("global") || scope == "global") { return false; }
            if (!nt.is_empty() && Self::normalize_quote_key(&et) == nt) || (np.len() >= 8 && s(&ed["detection_pattern"]).trim().eq_ignore_ascii_case(&np)) { return true; }
            let etoks = Self::outcome_content_tokens(&format!("{et} {}", s(&ed["invariant"]))); let d = new_toks.len().min(etoks.len()); d >= 3 && new_toks.intersection(&etoks).count() * 100 >= d * 72
        });
        let (eid, esc, ex_title, ex_cmd, prev) = existing.map(|ex| (ex["id"].as_i64(), s(&ex["scope"]), s(&ex["title"]), s(&ex["check_cmd"]), serde_json::from_str::<Value>(&s(&ex["data_json"])).unwrap_or_else(|_| json!({})))).unwrap_or((None, String::new(), String::new(), String::new(), json!({})));
        let mut tids: Vec<i64> = spec["source_task_ids"].as_array().into_iter().flatten().chain(prev["source_task_ids"].as_array().into_iter().flatten()).filter_map(Value::as_i64).filter(|&i| i > 0).fold(Vec::new(), |mut acc, id| { if !acc.contains(&id) && acc.len() < 24 { acc.push(id); } acc });
        if origin_tid > 0 && !tids.contains(&origin_tid) { tids.push(origin_tid); }
        let eff_sc = if esc.eq_ignore_ascii_case("global") || scope == "global" { "global".into() } else if !esc.is_empty() { esc } else { scope };
        let pick = |a: String, b: String| if !a.is_empty() { a } else { b };
        let ncat = |r: &str| { let l = r.trim().to_ascii_lowercase(); matches!(l.as_str(), "code_pattern" | "upstream_generator" | "shared_ui_surface" | "algorithmic_rule" | "data_or_model_eval").then_some(l).unwrap_or_default() };
        let raw_cat = pick(ncat(&s(&spec["category"])), ncat(&s(&prev["category"])));
        let (up_src, pop_cmd, aff_cnt) = (pick(short(s(&spec["upstream_source"]).trim(), 240), short(s(&prev["upstream_source"]).trim(), 240)), pick(short(s(&spec["population_audit_cmd"]).trim(), 240), short(s(&prev["population_audit_cmd"]).trim(), 240)), spec["affected_count"].as_i64().filter(|&n| n >= 0).or_else(|| prev["affected_count"].as_i64().filter(|&n| n >= 0)));
        let eff_pat = pick(pat, s(&prev["detection_pattern"]));
        let cat = if !raw_cat.is_empty() { raw_cat } else if !up_src.is_empty() { "upstream_generator".into() } else if !eff_pat.is_empty() { "code_pattern".into() } else { String::new() };
        let mut data = json!({"invariant":if inv.len()>=s(&prev["invariant"]).len(){inv}else{s(&prev["invariant"])},"detection_pattern":eff_pat,"stack_layers":Self::merge_str_lists(&[&prev["stack_layers"],&spec["stack_layers"]],12,48,true),"sibling_sweep":Self::merge_str_lists(&[&prev["sibling_sweep"],&spec["sibling_sweep"]],24,180,false),"prevention_guard":pick(guard,s(&prev["prevention_guard"])),"applies_globally":eff_sc=="global"||prev["applies_globally"]==true||glob,"occurrences":if eid.is_some(){prev["occurrences"].as_i64().unwrap_or(1)+1}else{1},"source_task_ids":tids,"origin_project":pick(s(&prev["origin_project"]),ctx_proj.trim().into()),"affected_projects":if prev["affected_projects"].is_array(){prev["affected_projects"].clone()}else{json!([])}});
        for (k, v) in [("category", cat), ("upstream_source", up_src), ("population_audit_cmd", pop_cmd)] { if !v.is_empty() { data[k] = json!(v); } }
        if let Some(cnt) = aff_cnt { data["affected_count"] = json!(cnt); }
        if !prev["last_swept_at"].is_null() { data["last_swept_at"] = prev["last_swept_at"].clone(); }
        let eff_cmd = pick(cmd, ex_cmd);
        if source == "end_tasks.bug_class" { Self::validate_bug_class_completeness(&data, &eff_cmd)?; }
        let mut pay = json!({"kind":"bug_class","scope":eff_sc,"status":"open","title":pick(ex_title,title),"check_cmd":eff_cmd,"source":source,"context":short(&s(&data["invariant"]),200),"data":data});
        if origin_tid > 0 { pay["_origin_task_id"] = json!(origin_tid); }
        let saved = match eid { Some(id) => ops::update_object(self, id, &pay)?, None => ops::put_object(self, &pay)? };
        let mut out = json!({"id":saved["id"],"scope":saved["scope"],"title":saved["title"],"deduplicated":eid.is_some(),"object":saved});
        let oid = out["id"].as_i64().unwrap_or(0);
        if auto_sweep && oid > 0 && (out["scope"] == "global" || glob) { let sw = self.sweep_sibling_projects_for_bug_class(oid, ctx_proj, ctx_dir); if sw["scanned_projects"].as_u64().unwrap_or(0) > 0 { out["sweep"] = sw; } }
        Ok(out)
    }
    fn scan_workspace_for_bug_pattern(root: &std::path::Path, pat: &str, budget: &mut usize) -> Vec<String> {
        const SKIP_D: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".next", ".nuxt", ".cache", ".venv", "venv", "__pycache__", "vendor", "third_party", ".idea", ".vscode", "Pods", "DerivedData", ".build", "coverage", "out", ".turbo", ".gradle"];
        const SKIP_E: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "ico", "svg", "pdf", "zip", "tar", "gz", "bz2", "xz", "7z", "wasm", "dylib", "so", "dll", "exe", "bin", "o", "a", "rlib", "db", "sqlite", "sqlite3", "ttf", "otf", "woff", "woff2", "mp3", "mp4", "mov", "avi", "wav", "ogg", "flac", "lock", "dmg", "ipa", "apk"];
        let (mut hits, mut files, mut stack) = (Vec::new(), 0usize, vec![(root.to_path_buf(), 0usize)]);
        while let Some((dir, depth)) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if hits.len() >= 5 || files >= 400 || *budget == 0 { return hits; }
                let Ok(ft) = e.file_type() else { continue }; if ft.is_symlink() { continue; }
                let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path());
                if ft.is_dir() { if depth < 8 && !SKIP_D.iter().any(|d| d.eq_ignore_ascii_case(&name)) { stack.push((path, depth + 1)); } continue; }
                if !ft.is_file() || name.ends_with(".min.js") || name.ends_with(".min.css") || path.extension().and_then(|x| x.to_str()).is_some_and(|x| SKIP_E.iter().any(|k| k.eq_ignore_ascii_case(x))) || !e.metadata().is_ok_and(|m| m.len() > 0 && m.len() <= 262_144) { continue; }
                files += 1; *budget = budget.saturating_sub(1);
                let Ok(bytes) = std::fs::read(&path) else { continue };
                if bytes.iter().take(1024).any(|&b| b == 0) { continue; }
                let Ok(txt) = std::str::from_utf8(&bytes) else { continue };
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                for (i, ln) in txt.lines().enumerate() { if Self::line_matches_bug_pattern(ln, pat) { hits.push(format!("{rel}:{}", i + 1)); if hits.len() >= 5 { break; } } }
            }
        }
        hits
    }
    pub(crate) fn sweep_sibling_projects_for_bug_class(&self, bc_id: i64, excl_proj: &str, excl_dir: &str) -> Value {
        let empty = || json!({"scanned_projects":0,"affected_projects":[],"advisories_sent":0});
        let Some(row) = self.db.get("select id, title, data_json from objects where id=? and kind='bug_class' and status not in ('deleted','archived')", args!(bc_id)) else { return empty(); };
        let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        let Some(pat) = Self::validate_bug_class_pattern(&s(&data["detection_pattern"])) else { return empty(); };
        let (title, inv, guard, mut seen, mut budget, mut scanned, mut affected, mut adv_n) = (s(&row["title"]), s(&data["invariant"]), s(&data["prevention_guard"]), HashSet::new(), 2000usize, 0usize, Vec::new(), 0usize);
        if let Some(ec) = (!excl_dir.trim().is_empty()).then(|| std::fs::canonicalize(excl_dir.trim()).ok()).flatten() { seen.insert(ec); }
        for p in self.db.all("select slug, coalesce(path,'') as path from projects where coalesce(status,'active')!='archived' order by updated desc limit 30", &[]) {
            if budget == 0 { break; }
            let (slug, rp) = (s(&p["slug"]).trim().to_string(), s(&p["path"]).trim().to_string());
            if slug.is_empty() || (!excl_proj.trim().is_empty() && slug.eq_ignore_ascii_case(excl_proj.trim())) { continue; }
            let dir = if !rp.is_empty() && std::path::Path::new(&rp).is_dir() { Some(std::path::PathBuf::from(&rp)) } else if let Ok(pd) = self.project_dir(&slug) { pd.is_dir().then_some(pd) } else if slug.eq_ignore_ascii_case("hive") { self.repo.clone().filter(|d| d.is_dir()) } else { None };
            let Some(canon) = dir.map(|d| std::fs::canonicalize(&d).unwrap_or(d)) else { continue };
            if !seen.insert(canon.clone()) { continue; }
            scanned += 1; let hits = Self::scan_workspace_for_bug_pattern(&canon, &pat, &mut budget); if hits.is_empty() { continue; }
            affected.push(json!({"project":slug,"path":if !rp.is_empty(){rp}else{canon.to_string_lossy().into_owned()},"match_count":hits.len(),"matches":hits}));
            let adv = format!("Bug-class sweep alert ({}): pattern matched in `{slug}` ({}). Invariant: {}.{}", short(&title, 70), hits.iter().take(3).cloned().collect::<Vec<_>>().join(", "), short(&inv, 160), if guard.trim().is_empty() { String::new() } else { format!(" Guard: {}", short(guard.trim(), 120)) });
            let h = Self::norm_hash(&adv);
            for t in self.db.all("select id, coalesce(agent_id,0) as agent_id from tasks where lower(trim(coalesce(project,'')))=lower(?) and status in ('working','open','idle') order by updated desc limit 3", args!(&slug)) {
                let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
                if tid <= 0 || self.db.all("select text from messages where to_task=? and kind in ('inbox','advisory') and text like 'Bug-class sweep alert (%' order by id desc limit 20", args!(tid)).iter().any(|r| Self::norm_hash(&s(&r["text"])) == h) { continue; }
                let kind = if aid > 0 && self.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude") { "inbox" } else { "advisory" };
                self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,?,1,?,0)", args!(crate::db::now(), aid, tid, kind, adv)); adv_n += 1;
            }
        }
        if let Some(m) = data.as_object_mut() { m.insert("affected_projects".into(), json!(affected)); m.insert("last_swept_at".into(), json!(crate::db::now())); }
        let _ = ops::update_object(self, bc_id, &json!({"data": data})); json!({"scanned_projects":scanned,"affected_projects":affected,"advisories_sent":adv_n})
    }
    pub(crate) fn matching_bug_classes_for_project(&self, proj: &str, folder: &str, ctx: &[String], limit: usize) -> Vec<Value> {
        self.matching_bug_classes_for_paths(proj, folder, &[], ctx, limit)
    }
    pub(crate) fn matching_bug_classes_for_paths(&self, proj: &str, folder: &str, paths: &[String], ctx: &[String], limit: usize) -> Vec<Value> {
        let (pl, fc) = (proj.trim().to_ascii_lowercase(), crate::db::canonical_folder(folder));
        let norm_paths: Vec<String> = paths.iter().map(|p| hive_protocol::normalize_rel_path(p).to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
        let all_ctx = ctx.iter().cloned().chain(paths.iter().cloned()).collect::<Vec<_>>().join(" ");
        let ctoks = Self::outcome_content_tokens(&all_ctx);
        let mut sem_scores: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
        if !all_ctx.trim().is_empty() {
            let min_sim = crate::db::embeddings::default_min_sim(&self.db);
            for h in crate::db::embeddings::search_embeddings(
                &self.db,
                &all_ctx,
                &[hive_protocol::embeddings::ENTITY_BUG_CLASS],
                &pl,
                true,
                30,
                min_sim,
            ) {
                if let Some(id_s) = h.entity_id.strip_prefix("obj:") {
                    if let Ok(oid) = id_s.parse::<i64>() {
                        sem_scores.entry(oid).and_modify(|s| *s = s.max(h.score)).or_insert(h.score);
                    }
                }
            }
        }
        let mut rows = self.db.all("select id, scope, title, data_json, updated from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc, id desc limit 80", &[]);
        let seen_ids: HashSet<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).collect();
        for &oid in sem_scores.keys() {
            if !seen_ids.contains(&oid) {
                if let Some(extra) = self.db.get("select id, scope, title, data_json, updated from objects where id=? and kind='bug_class' and status not in ('deleted','archived')", args!(oid)) {
                    rows.push(extra);
                }
            }
        }
        let mut scored: Vec<(i64, i64, Value)> = rows.into_iter().filter_map(|r| {
            let (id, sc, title, upd, d) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]), s(&r["title"]), r["updated"].as_i64().unwrap_or(0), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
            let inv = s(&d["invariant"]); if inv.trim().is_empty() { return None; }
            let hits: Vec<String> = d["affected_projects"].as_array().into_iter().flatten().find_map(|ap| ((!pl.is_empty() && s(&ap["project"]).trim().eq_ignore_ascii_case(&pl)) || (!fc.is_empty() && !s(&ap["path"]).trim().is_empty() && crate::db::folder_matches(&fc, &crate::db::canonical_folder(&s(&ap["path"]))))).then(|| ap["matches"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).take(5).collect())).unwrap_or_default();
            let (glob, sm) = (sc.eq_ignore_ascii_case("global") || sc.trim().is_empty() || d["applies_globally"] == true, (!pl.is_empty() && sc.eq_ignore_ascii_case(&format!("project:{pl}"))) || (!fc.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| crate::db::folder_matches(&fc, v) || (!pl.is_empty() && hive_protocol::infer_project(v).eq_ignore_ascii_case(&pl)))));
            if hits.is_empty() && !sm && !glob { return None; }
            let sibs = Self::merge_str_lists(&[&d["sibling_sweep"]], 24, 180, true);
            let up = s(&d["upstream_source"]).trim().replace('\\', "/").to_ascii_lowercase();
            let path_hits: Vec<String> = norm_paths.iter().filter(|np| {
                let base = np.rsplit('/').next().unwrap_or(np.as_str());
                hits.iter().any(|h| { let hl = h.to_ascii_lowercase(); hl.starts_with(np.as_str()) || (base.len() >= 5 && hl.contains(base)) })
                    || sibs.iter().any(|sb| sb.contains(np.as_str()) || np.ends_with(sb.as_str()) || (base.len() >= 5 && sb.contains(base)))
                    || (!up.is_empty() && (up.as_str() == np.as_str() || up.ends_with(np.as_str()) || np.ends_with(&up) || (base.len() >= 5 && up.contains(base))))
            }).cloned().collect();
            let mut score = if !path_hits.is_empty() { 130 } else if !hits.is_empty() { 100 } else if sm { 80 } else { 40 } + i64::from(!s(&d["prevention_guard"]).trim().is_empty()) * 5;
            if !ctoks.is_empty() { score += (ctoks.intersection(&Self::outcome_content_tokens(&format!("{title} {inv} {} {}", up, Self::merge_str_lists(&[&d["stack_layers"]], 12, 48, true).join(" ")))).count().min(4) as i64) * 10; }
            let sem = sem_scores.get(&id).copied().unwrap_or(0.0);
            if sem > 0.0 { score += (sem * 60.0).round() as i64; }
            let mut it = json!({"id":id,"title":short(&title,100),"scope":sc,"invariant":short(&inv,220)});
            for (k, cap) in [("category", 40), ("upstream_source", 160), ("population_audit_cmd", 160), ("detection_pattern", 120), ("prevention_guard", 180)] { if !s(&d[k]).trim().is_empty() { it[k] = json!(short(s(&d[k]).trim(), cap)); } }
            if let Some(cnt) = d["affected_count"].as_i64().filter(|&n| n >= 0) { it["affected_count"] = json!(cnt); }
            if !hits.is_empty() { it["matched_in_project"] = json!(hits); }
            if !path_hits.is_empty() { it["matched_paths"] = json!(path_hits); }
            if sem > 0.0 { it["semantic_score"] = json!(((sem as f64) * 1000.0).round() / 1000.0); }
            Some((score, upd, it))
        }).collect();
        scored.sort_by_key(|a| std::cmp::Reverse((a.0, a.1))); scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect()
    }
    pub(crate) fn build_generalization_protocol(cat: &str) -> Value {
        json!({"category":cat,"steps":["1. Trace upstream to the generator, template, algorithm, or pipeline that produced this instance — never hardcode a single-item patch.","2. Run a read-only population + sibling audit first to measure blast radius across all matching items and sibling surfaces.","3. Auto-generalize cheap deterministic structural fixes across the population; when generalizing is visual, subjective, destructive, or expensive, pause via `ask_owner` with a 1-click Scope Confirmation Card."],"scope_card_template":{"include":["affected_count","2-3 before/after samples"],"options":[{"label":"Fix generator + apply to full population (Recommended)","recommended":true,"preference_key":format!("generalize_scope:{cat}"),"preference_value":"full_population"},{"label":"Also sweep sibling surfaces/entities","preference_key":format!("generalize_scope:{cat}"),"preference_value":"population_and_siblings"},{"label":"Patch just this one item","preference_key":format!("generalize_scope:{cat}"),"preference_value":"single_item"}]}})
    }
    pub(crate) fn matching_project_lineage(&self, proj: &str, folder: &str, ctx: &[String], limit: usize) -> Vec<Value> {
        let (pl, fc, ctoks) = (proj.trim().to_ascii_lowercase(), crate::db::canonical_folder(folder), Self::outcome_content_tokens(&ctx.join(" ")));
        let mut scored: Vec<(i64, i64, Value)> = self.db.all("select id, scope, title, data_json, updated from objects where kind='project_lineage' and status not in ('deleted','archived') order by updated desc, id desc limit 60", &[]).into_iter().filter_map(|r| {
            let (id, sc, title, upd, d) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]), s(&r["title"]), r["updated"].as_i64().unwrap_or(0), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
            let sm = (!pl.is_empty() && sc.eq_ignore_ascii_case(&format!("project:{pl}"))) || (!fc.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| crate::db::folder_matches(&fc, v)));
            if !sm { return None; }
            let sibs = Self::merge_str_lists(&[&d["sibling_surfaces"]], 16, 120, false);
            let mut score = 80i64;
            if !ctoks.is_empty() { score += (ctoks.intersection(&Self::outcome_content_tokens(&format!("{title} {} {} {}", s(&d["surface"]), s(&d["upstream_generator"]), sibs.join(" ")))).count().min(4) as i64) * 10; }
            let mut it = json!({"id":id,"title":short(&title,100),"scope":sc});
            for (k, cap) in [("surface", 160), ("upstream_generator", 200), ("audit_cmd", 180)] { if !s(&d[k]).trim().is_empty() { it[k] = json!(short(s(&d[k]).trim(), cap)); } }
            if !sibs.is_empty() { it["sibling_surfaces"] = json!(sibs); }
            Some((score, upd, it))
        }).collect();
        scored.sort_by_key(|a| std::cmp::Reverse((a.0, a.1))); scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect()
    }
    pub(crate) fn attach_generalization_context(&self, proj: &str, folder: &str, pairs: &[(String, String)], resp: &mut Value) {
        let ctx: Vec<String> = pairs.iter().flat_map(|(t, q)| [t.clone(), q.clone()]).filter(|x| !x.trim().is_empty()).collect();
        if let Some(cat) = pairs.iter().find_map(|(t, q)| hive_protocol::rules::verifiers::detect_single_instance_defect(t, q)) { resp["generalization_protocol"] = Self::build_generalization_protocol(cat); }
        let lin = self.matching_project_lineage(proj, folder, &ctx, 5);
        if !lin.is_empty() { resp["project_lineage"] = json!(lin); }
    }
    pub(crate) fn handle_project_lineage_object_tool(&self, a: &Value) -> Result<String, String> {
        let mut pay = a.clone();
        if s(&pay["scope"]).trim().is_empty() {
            let (proj, folder) = self.task_project_and_folder(pay["_origin_task_id"].as_i64().unwrap_or(0));
            let sc = if !proj.trim().is_empty() { format!("project:{}", proj.trim().to_ascii_lowercase()) } else if !folder.trim().is_empty() { format!("folder:{}", crate::db::canonical_folder(&folder)) } else { String::new() };
            if !sc.is_empty() && pay.is_object() { pay["scope"] = json!(sc); }
        }
        ops::put_object(self, &pay).map(|v| v.to_string())
    }
    fn diff_has_regression_guard(diff: &str) -> bool {
        let mut in_test = false;
        for line in diff.lines() {
            if let Some(p) = line.strip_prefix("+++ b/") { in_test = p.trim().to_ascii_lowercase().split(['/','_','.','-']).any(|seg| matches!(seg, "test"|"tests"|"spec"|"__tests__")); continue; }
            if let Some(a) = (!line.starts_with("+++")).then(|| line.strip_prefix('+').map(str::trim)).flatten() {
                if !a.is_empty() && !a.starts_with("//") && !a.starts_with('#') && (in_test || a.starts_with("#[test]") || a.starts_with("fn test_") || a.starts_with("def test_") || a.starts_with("mod tests") || a.starts_with("it(") || a.starts_with("test(")) { return true; }
            }
        }
        false
    }
    fn resolve_task_diff_for_hardcode_check(&self, agent: i64, caller_agent: i64, tid: i64, item: &Value) -> String {
        let direct = s(&item["outcome_diff"]);
        if !direct.trim().is_empty() { return direct; }
        let folder = self.task_folder(tid);
        let Some(cwd) = (!folder.trim().is_empty() && std::path::Path::new(folder.trim()).join(".git").exists()).then(|| std::path::PathBuf::from(folder.trim())) else { return String::new() };
        let base_ref = self.current_evidence(agent).base_head.or_else(|| (caller_agent > 0 && caller_agent != agent).then(|| self.current_evidence(caller_agent).base_head).flatten()).unwrap_or_else(|| "HEAD".into());
        std::process::Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", "--unified=0", &base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }
    pub(crate) fn maybe_log_hardcode_hint(&self, agent: i64, task: i64, task_row: &Value, cwd: &std::path::Path, base_ref: &str) {
        if hive_protocol::rules::verifiers::detect_single_instance_defect(&s(&task_row["title"]), &s(&task_row["quote"])).is_none() { return; }
        let ev = self.current_evidence(agent);
        if self.db.all("select updated, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc limit 20", &[]).into_iter().any(|r| (ev.turn_started_at > 0 && r["updated"].as_i64().unwrap_or(0) >= ev.turn_started_at) || serde_json::from_str::<Value>(&s(&r["data_json"])).ok().and_then(|d| d["_origin"]["task_id"].as_i64()) == Some(task)) { return; }
        let diff = std::process::Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", "--unified=0", base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if let Some(hint) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&diff) { self.log(agent, task, 0, if Self::diff_has_regression_guard(&diff) { "hint" } else { "warning" }, &hint); }
    }
    pub(crate) fn collect_writes_rationale(&self, agent: i64, root_task: i64, proj: &str, folder: &str, paths: &[String]) -> Vec<String> {
        let dir = if !folder.trim().is_empty() && std::path::Path::new(folder.trim()).is_dir() { std::path::PathBuf::from(folder.trim()) }
            else if let Some(trow) = self.db.get("select id, project, nodes from tasks where id=?", args!(root_task)) { self.cwd(&trow) }
            else if let Some(r) = &self.repo { r.clone() } else { return vec![]; };
        if !dir.is_dir() || paths.is_empty() { return vec![]; }
        let (bcs, mut out) = (self.matching_bug_classes_for_project(proj, folder, paths, 20), Vec::new());
        for raw in paths {
            let rel = hive_protocol::rules::rationale::normalize_repo_rel(&dir, raw);
            if !rel.is_empty() && (agent <= 0 || self.with_evidence_mut(agent, |ev| ev.seen_rationale_paths.insert(rel.clone()))) {
                if let Some(rat) = hive_protocol::rules::rationale::build_file_rationale(&dir, &rel, &bcs) { out.push(rat); if out.len() >= 3 { break; } }
            }
        }
        out
    }
    pub(crate) fn spawn_subagent_rationale(&self, agent: i64, root_task: i64, target_tasks: &[i64], prompt: &str) -> Vec<String> {
        let (proj, folder) = self.task_project_and_folder(root_task);
        let dir = if !folder.trim().is_empty() && std::path::Path::new(folder.trim()).is_dir() { std::path::PathBuf::from(folder.trim()) } else if let Some(trow) = self.db.get("select id, project, nodes from tasks where id=?", args!(root_task)) { self.cwd(&trow) } else { return vec![]; };
        let mut paths = hive_protocol::rules::rationale::extract_repo_paths_from_text(&dir, prompt);
        for &ttid in target_tasks {
            if let Some(v) = self.db.get("select data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{ttid}"))).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
                for w in v["writes"].as_array().into_iter().flatten().filter_map(Value::as_str) { if !paths.iter().any(|p| p == w) { paths.push(w.into()); } }
            }
        }
        self.collect_writes_rationale(agent, root_task, &proj, &folder, &paths)
    }
    fn scope_explicitly_matches_project(sc: &str, proj: &str, folder: &str) -> bool {
        let (pl, fc) = (proj.trim().to_ascii_lowercase(), crate::db::canonical_folder(folder));
        (!pl.is_empty() && sc.eq_ignore_ascii_case(&format!("project:{pl}"))) || (!fc.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| crate::db::folder_matches(&fc, v) || (!pl.is_empty() && hive_protocol::infer_project(v).eq_ignore_ascii_case(&pl))))
    }
    pub(crate) fn strict_domain_bug_classes(&self, proj: &str, folder: &str, paths: &[String], ctx: &[String], max_items: usize, max_bytes: usize) -> Vec<Value> {
        let (mut kept, mut used) = (Vec::new(), 0usize);
        for bc in self.matching_bug_classes_for_paths(proj, folder, paths, ctx, 8) {
            if kept.len() >= max_items { break; }
            let (sc, has_p, has_h) = (s(&bc["scope"]), bc["matched_paths"].as_array().is_some_and(|a| !a.is_empty()), bc["matched_in_project"].as_array().is_some_and(|a| !a.is_empty()));
            if !has_p && !has_h && !Self::scope_explicitly_matches_project(&sc, proj, folder) { continue; }
            let mut c = json!({"id":bc["id"],"title":short(&s(&bc["title"]),80),"scope":sc,"invariant":short(&s(&bc["invariant"]),160)});
            if !s(&bc["prevention_guard"]).trim().is_empty() { c["prevention_guard"] = json!(short(&s(&bc["prevention_guard"]), 120)); }
            if has_h { c["matched_in_project"] = json!(bc["matched_in_project"].as_array().unwrap().iter().take(3).cloned().collect::<Vec<_>>()); }
            if has_p { c["matched_paths"] = json!(bc["matched_paths"].as_array().unwrap().iter().take(3).cloned().collect::<Vec<_>>()); }
            let n = c.to_string().len();
            if used + n > max_bytes { if !kept.is_empty() { break; } continue; }
            used += n; kept.push(c);
        }
        kept
    }
    pub(crate) fn attach_bug_classes_to_start_tasks(&self, agent: i64, root_task: i64, resp: &mut Value) {
        let Some(arr) = resp["started"].as_array() else { return };
        let ids: Vec<i64> = arr.iter().filter_map(|x| x["id"].as_i64()).filter(|&i| i > 0).collect();
        let (proj, folder) = self.task_project_and_folder(ids.first().copied().unwrap_or(root_task));
        let pairs: Vec<(String, String)> = arr.iter().filter_map(|x| { let t = s(&x["title"]); let q = x["id"].as_i64().filter(|&i| i > 0).and_then(|id| self.db.get("select coalesce(quote,'') as q from tasks where id=?", args!(id))).map(|r| s(&r["q"])).unwrap_or_default(); (!t.trim().is_empty() || !q.trim().is_empty()).then_some((t, q)) }).collect();
        let ctx: Vec<String> = pairs.iter().map(|(t, _)| t.clone()).filter(|t| !t.trim().is_empty()).collect();
        let (mut writes, mut all_paths) = (Vec::new(), Vec::new());
        for tid in ids {
            if let Some(v) = self.db.get("select data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}"))).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
                for w in v["writes"].as_array().into_iter().flatten().filter_map(Value::as_str) { if !writes.iter().any(|p| p == w) { writes.push(w.into()); } if !all_paths.iter().any(|p| p == w) { all_paths.push(w.into()); } }
                for r in v["reads"].as_array().into_iter().flatten().filter_map(Value::as_str) { if !all_paths.iter().any(|p| p == r) { all_paths.push(r.into()); } }
            }
        }
        let bc = self.strict_domain_bug_classes(&proj, &folder, &all_paths, &ctx, 2, 1200);
        if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
        let rats = self.collect_writes_rationale(agent, root_task, &proj, &folder, &writes);
        if !rats.is_empty() { resp["file_rationale"] = json!(rats); }
        self.attach_generalization_context(&proj, &folder, &pairs, resp);
    }
    pub(crate) const CURRENT_END_TASKS_SCHEMA_VER: u64 = 2;
    pub(crate) fn stamp_http_end_mcp_schema(payload: &mut Value, headers: &std::collections::HashMap<String, String>) {
        let Some(m) = payload.as_object_mut() else { return };
        m.insert("_http_end_api".into(), json!(true));
        let Some(hdr) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-hive-mcp-schema")).map(|(_, v)| v.trim()).filter(|v| !v.is_empty()) else { return };
        if let Ok(v) = hdr.parse::<u64>() { m.entry("_mcp_schema_ver").or_insert_with(|| json!(v)); return; }
        for part in hdr.split(';') {
            let Some((k, val)) = part.split_once('=') else { continue };
            match k.trim().to_ascii_lowercase().as_str() {
                "ver" | "v" | "version" => { if let Ok(v) = val.trim().parse::<u64>() { m.entry("_mcp_schema_ver").or_insert_with(|| json!(v)); } }
                "fields" => {
                    let fs: Vec<Value> = val.split(',').map(str::trim).filter(|f| !f.is_empty()).map(|f| json!(f)).collect();
                    if !fs.is_empty() { m.entry("_mcp_end_fields").or_insert(Value::Array(fs)); }
                }
                _ => {}
            }
        }
    }
    pub(crate) fn end_task_client_supports_field(item: &Value, field: &str, min_ver: u64) -> bool {
        if item["_http_end_api"] != true { return true; }
        if item["_mcp_schema_stale"] == true { return !item[field].is_null(); }
        if let Some(arr) = item["_mcp_end_fields"].as_array() { return arr.iter().any(|v| v.as_str().is_some_and(|f| f.eq_ignore_ascii_case(field))); }
        if let Some(ver) = item["_mcp_schema_ver"].as_u64() { return ver >= min_ver; }
        !item[field].is_null()
    }
    fn bug_class_gate_state(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value) -> (bool, String, bool) {
        let (ev, out_diff) = (self.current_evidence(agent), s(&item["outcome_diff"]));
        let caller_ev = (caller_agent > 0 && caller_agent != agent).then(|| self.current_evidence(caller_agent));
        let touched = ev.ever_edited || ev.edited || caller_ev.as_ref().is_some_and(|ce| ce.ever_edited || ce.edited) || !out_diff.trim().is_empty();
        let quote = { let q = s(&row["quote"]); if !q.is_empty() { q } else { self.db.get("select coalesce(quote,'') as q from tasks where id=?", args!(tid)).map(|r| s(&r["q"])).unwrap_or_default() } };
        let turn_start = caller_ev.as_ref().map(|ce| ce.turn_started_at).filter(|&t| t > 0).unwrap_or(ev.turn_started_at);
        let already = self.db.all("select updated, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc limit 40", &[]).into_iter().any(|r| {
            (turn_start > 0 && r["updated"].as_i64().unwrap_or(0) >= turn_start) || {
                let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
                d["_origin"]["task_id"].as_i64() == Some(tid) || d["source_task_ids"].as_array().into_iter().flatten().any(|v| v.as_i64() == Some(tid))
            }
        });
        (touched, quote, already)
    }
    fn missing_bug_class_err(title: &str) -> String {
        format!("Bug-fix generalization gate: closing bug-fix task \"{}\" with code edits requires a non-trivial `bug_class` payload (`title`, `invariant`, `category`, `detection_pattern` or `population_audit_cmd`, and `prevention_guard`) so Hive sweeps siblings and guards future agents — or pass a concrete `not_a_bug_class_reason` (>= 12 chars, >= 3 words) if genuinely one-off/environmental.", short(title, 72))
    }
    fn legacy_schema_skew_msg(tid: i64) -> String {
        format!("Legacy MCP client schema skew: degraded required `bug_class` gate on task #{tid} to a non-blocking warning because the local MCP binary does not advertise `bug_class` (schema v{}); update your local `hive` binary to enable strict bug-class enforcement.", Self::CURRENT_END_TASKS_SCHEMA_VER)
    }
    pub(crate) fn legacy_mcp_schema_skew_warning_for_task(&self, tid: i64, item: &Value) -> Option<String> {
        let done_req = item["done"] == true || s(&item["status"]).trim().eq_ignore_ascii_case("done");
        if !done_req || item["manual"] == true || item["keep_outcome"] == true || item["bug_class"].is_object() || !s(&item["not_a_bug_class_reason"]).trim().is_empty() || Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) { return None; }
        let row = self.db.get("select id, title, coalesce(quote,'') as quote, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid))?;
        let aid = row["agent_id"].as_i64().unwrap_or(0);
        let (touched, quote, already) = self.bug_class_gate_state(aid, aid, tid, &row, item);
        (touched && !already && Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, &s(&item["outcome"]), item)).then(|| Self::legacy_schema_skew_msg(tid))
    }
    // @synthesis: preserves 069c66f7 bug_class & rules.json gates while consolidating shared gate state and degrading legacy pre-Wave-5 MCP binaries on schema skew
    pub(crate) fn precheck_bug_class_for_task_done(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value, out: &str, preserve_existing: bool) -> Result<(), String> {
        let (has_bc, raw_no_bc) = (item["bug_class"].is_object(), s(&item["not_a_bug_class_reason"]));
        let (touched, quote, already_recorded) = self.bug_class_gate_state(agent, caller_agent, tid, row, item);
        if has_bc {
            let spec = &item["bug_class"];
            let (title, inv) = (s(&spec["title"]).trim().to_string(), s(&spec["invariant"]).trim().to_string());
            if title.is_empty() || inv.is_empty() { return Err("`bug_class` requires non-empty `title` and `invariant`.".into()); }
            let (nt, new_toks, np) = (Self::normalize_quote_key(&title), Self::outcome_content_tokens(&format!("{title} {inv}")), s(&spec["detection_pattern"]).trim().to_ascii_lowercase());
            let (prev_cmd, prev_data) = self.db.all("select title, check_cmd, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc, id desc limit 200", &[]).into_iter().find_map(|r| {
                let (et, ed) = (s(&r["title"]), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
                let hit = (!nt.is_empty() && Self::normalize_quote_key(&et) == nt) || (np.len() >= 8 && s(&ed["detection_pattern"]).trim().eq_ignore_ascii_case(&np)) || { let etoks = Self::outcome_content_tokens(&format!("{et} {}", s(&ed["invariant"]))); let d = new_toks.len().min(etoks.len()); d >= 3 && new_toks.intersection(&etoks).count() * 100 >= d * 72 };
                hit.then_some((s(&r["check_cmd"]), ed))
            }).unwrap_or_else(|| (String::new(), json!({})));
            let pick = |a: String, b: String| if !a.is_empty() { a } else { b };
            let (eff_pat, eff_up, eff_pop, eff_guard, eff_cmd) = (pick(s(&spec["detection_pattern"]).trim().into(), s(&prev_data["detection_pattern"]).trim().into()), pick(s(&spec["upstream_source"]).trim().into(), s(&prev_data["upstream_source"]).trim().into()), pick(s(&spec["population_audit_cmd"]).trim().into(), s(&prev_data["population_audit_cmd"]).trim().into()), pick(s(&spec["prevention_guard"]).trim().into(), s(&prev_data["prevention_guard"]).trim().into()), pick(s(&spec["check_cmd"]).trim().into(), prev_cmd));
            let ncat = |r: &str| { let l = r.trim().to_ascii_lowercase(); matches!(l.as_str(), "code_pattern" | "upstream_generator" | "shared_ui_surface" | "algorithmic_rule" | "data_or_model_eval").then_some(l).unwrap_or_default() };
            let raw_cat = pick(ncat(&s(&spec["category"])), ncat(&s(&prev_data["category"])));
            let eff_cat = if !raw_cat.is_empty() { raw_cat } else if !eff_up.is_empty() { "upstream_generator".into() } else if !eff_pat.is_empty() { "code_pattern".into() } else { String::new() };
            Self::validate_bug_class_completeness(&json!({"invariant": if inv.len() >= s(&prev_data["invariant"]).len() { inv } else { s(&prev_data["invariant"]) }, "category": eff_cat, "detection_pattern": eff_pat, "upstream_source": eff_up, "population_audit_cmd": eff_pop, "prevention_guard": eff_guard}), &eff_cmd)?;
            if touched && !preserve_existing {
                let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
                if let Some(hc_msg) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) {
                    let has_sweep = !Self::merge_str_lists(&[&prev_data["sibling_sweep"], &spec["sibling_sweep"]], 24, 180, false).is_empty() && (!eff_guard.is_empty() || !eff_cmd.is_empty());
                    if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) && !has_sweep && !Self::diff_has_regression_guard(&eff_diff) {
                        return Err(format!("Single-item hardcode gate: {hc_msg} Sweep sibling occurrences (record non-empty `bug_class.sibling_sweep` + `prevention_guard`) and/or add a regression test in the diff — or explain why a one-off override is genuinely required via `not_a_bug_class_reason`."));
                    }
                }
            }
            return Ok(());
        }
        if !raw_no_bc.trim().is_empty() { Self::validate_not_a_bug_class_reason(&raw_no_bc)?; return Ok(()); }
        if !touched || preserve_existing || !Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) { return Ok(()); }
        let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
        if let Some(hc_msg) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) {
            if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) && !Self::diff_has_regression_guard(&eff_diff) {
                return Err(format!("Bug-fix generalization gate (Single-item hardcode gate): {hc_msg} Sweep sibling occurrences (provide `bug_class` with `sibling_sweep` + `prevention_guard`) and/or add a regression test in the diff — or pass a concrete `not_a_bug_class_reason` if genuinely one-off."));
            }
        }
        if !already_recorded && Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) { return Err(Self::missing_bug_class_err(&s(&row["title"]))); }
        Ok(())
    }
    pub(crate) fn apply_bug_class_on_task_done(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value, out: &str, entry: &mut Value) -> Result<(), String> {
        let (has_bc, raw_no_bc) = (item["bug_class"].is_object(), s(&item["not_a_bug_class_reason"]));
        let (touched, quote, already_recorded) = self.bug_class_gate_state(agent, caller_agent, tid, row, item);
        if !has_bc && raw_no_bc.trim().is_empty() && !touched { return Ok(()); }
        let (proj, folder) = self.task_project_and_folder(tid);
        if touched && entry["kept_outcome"] != true {
            let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
            if let Some(h) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) { entry["generalization_warning"] = json!(h); entry["generalization_hint"] = json!(h); self.log(agent, tid, 0, "warning", &h); }
        }
        if has_bc {
            let saved = self.upsert_bug_class(&item["bug_class"], &proj, &folder, tid, "end_tasks.bug_class", true)?;
            let mut bc = json!({"id":saved["id"],"scope":saved["scope"],"deduplicated":saved["deduplicated"]});
            if saved["sweep"].is_object() { bc["scanned_projects"] = saved["sweep"]["scanned_projects"].clone(); bc["affected_projects"] = saved["sweep"]["affected_projects"].clone(); }
            if let Some(pr) = crate::db::rule_proposals::maybe_stage_from_bug_class(self, &item["bug_class"], &s(&saved["scope"]), tid) {
                entry["proposed_rule"] = json!({"id": pr["id"], "status": "proposed", "dry_run_summary": pr["dry_run"]["summary"]});
            }
            entry["bug_class"] = bc;
            return Ok(());
        }
        if !raw_no_bc.trim().is_empty() { entry["not_a_bug_class_reason"] = json!(Self::validate_not_a_bug_class_reason(&raw_no_bc)?); return Ok(()); }
        if touched && entry["kept_outcome"] != true && !already_recorded {
            if let Some(h) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&s(&item["outcome_diff"])) { entry["generalization_hint"] = json!(h); }
            if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) {
                if !Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) {
                    let warn = Self::legacy_schema_skew_msg(tid);
                    self.log(agent, tid, 0, "warning", &warn);
                    entry["warning"] = json!(warn);
                    entry["schema_skew_degraded"] = json!(true);
                    return Ok(());
                }
                return Err(Self::missing_bug_class_err(&s(&row["title"])));
            }
        }
        Ok(())
    }
    pub(crate) fn handle_bug_class_object_tool(&self, a: &Value) -> Result<String, String> {
        let (act, tid) = (s(&a["action"]).trim().to_string(), a["_origin_task_id"].as_i64().unwrap_or(0));
        let (proj, folder) = self.task_project_and_folder(tid);
        if act == "put" && a["data"].is_object() && !s(&a["data"]["invariant"]).trim().is_empty() && !s(&a["title"]).trim().is_empty() {
            let mut spec = a["data"].clone();
            if let Some(m) = spec.as_object_mut() { m.insert("title".into(), json!(s(&a["title"]))); for k in ["scope", "check_cmd"] { if !s(&a[k]).trim().is_empty() { m.insert(k.into(), json!(s(&a[k]))); } } }
            let src = s(&a["source"]);
            let saved = self.upsert_bug_class(&spec, &proj, &folder, tid, if src.trim().is_empty() { "objects(kind='bug_class')" } else { src.trim() }, true)?;
            let mut obj = saved["object"].clone(); obj["deduplicated"] = saved["deduplicated"].clone(); if saved["sweep"].is_object() { obj["sweep"] = saved["sweep"].clone(); }
            return Ok(obj.to_string());
        }
        let mut obj = if act == "update" { ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a)? } else { ops::put_object(self, a)? };
        let oid = obj["id"].as_i64().unwrap_or(0);
        if oid > 0 && (s(&obj["scope"]).eq_ignore_ascii_case("global") || obj["data"]["applies_globally"] == true) { let sw = self.sweep_sibling_projects_for_bug_class(oid, &proj, &folder); if sw["scanned_projects"].as_u64().unwrap_or(0) > 0 { obj["sweep"] = sw; } }
        Ok(obj.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::{now, Engine}};
    use std::sync::Arc;

    #[test]
    fn guardrails_bug_class_gate_clean_copy_follow_up_and_subagent_backed_unfinished() {
        let base = std::env::temp_dir().join(format!("hive-guardrails-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/poll.rs"), "pub fn poll() {}\n").unwrap();
        let hive = Arc::new(Hive::new(Db::open(":memory:"), base.join("state"), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new()));
        let ts = now();
        let prompt = "Fix polling race in src/poll.rs, audit layout options, and check deploy progress";
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','',?,?,'direct','')", args!(ts, prompt, json!({"project":"demo","folder":base.to_string_lossy()}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Lead',?,'[\"vm\"]','working',?,'direct',?,?)", args!(req, prompt, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
        // 1. Raw internal IDs blocked on add_tasks.title, ask_owner.question, end_tasks.outcome, and end_turn.
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Fix #1234 race","quote":"Fix polling race in src/poll.rs","estimated_mins":5}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
        let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Fix polling race in src/poll.rs","quote":"Fix polling race in src/poll.rs","estimated_mins":8,"writes":["src/poll.rs"]},{"title":"Audit layout options","quote":"audit layout options","estimated_mins":5},{"title":"Check deploy progress","quote":"check deploy progress","estimated_mins":4,"after":0}]}), aid, root).unwrap())).unwrap();
        let (t_fix, t_lay, t_dep) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap(), added["tasks"][2]["id"].as_i64().unwrap());
        let dep_prog = s(&hive.db.get("select progress from tasks where id=?", args!(t_dep)).unwrap()["progress"]);
        assert!(dep_prog.contains("Fix polling race") && !dep_prog.contains(&format!("#{t_fix}")), "progress leaked raw id: {dep_prog}");
        assert!(hive.tool_inner("ask_owner", &json!({"task":t_lay,"question":"Should we apply R42 globally?","grounded_in":"checked rules","options":[{"label":"Yes","recommended":true}]}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
        // 2. Mechanical bug-class gate rejects trivial/incomplete bug_class, accepts complete one, and surfaces on spawn_subagent + start_tasks.
        hive.with_evidence_mut(aid, |ev| { ev.edited = true; ev.ever_edited = true; });
        assert!(hive.tool_inner("end_tasks", &json!({"task":t_fix,"done":true,"outcome":"Root cause: stale polling response race overwrote state; guarded with monotonic seq.","bug_class":{"title":"Stale poll","invariant":"short"}}), aid, root).unwrap_err().contains("invariant"));
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_fix)).unwrap()["status"]), "open", "rejected end_tasks must not flip status to done");
        let ok_bc: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_fix,"done":true,"outcome":"Root cause: stale poll response overwrote state because sequence checks were skipped; added monotonic sequence guard and linked [Audit layout options](hive://task/2).","bug_class":{"title":"Monotonic poll sequence invariant","invariant":"Background poll responses must never overwrite newer local mutation sequence numbers.","category":"code_pattern","upstream_source":"src/poll.rs","detection_pattern":"stalePollSeq(*","prevention_guard":"Unit test rejecting out-of-order poll responses.","applies_globally":false}}), aid, root).unwrap())).unwrap();
        assert!(ok_bc["updated"][0]["bug_class"]["id"].as_i64().unwrap() > 0);
        let st_bc: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task":t_dep}), aid, root).unwrap())).unwrap();
        assert!(st_bc["bug_classes"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["title"]).contains("Monotonic poll"))));
        let sub_res: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Fix poll edge","prompt":"Inspect src/poll.rs for stale sequence races","provider":"codex","model":"gpt-5.3-codex","effort":"low","writes":["src/poll.rs"]}), aid, root).unwrap())).unwrap();
        assert!(sub_res["bug_classes"].as_array().is_some_and(|a| !a.is_empty() && a[0]["matched_paths"].as_array().is_some_and(|p| p.iter().any(|x| x == "src/poll.rs"))));
        let sub_tid = sub_res["task_id"].as_i64().unwrap();
        let sub_req_txt = s(&hive.db.get("select r.text from tasks t join requests r on r.id=t.request_id where t.id=?", args!(sub_tid)).unwrap()["text"]);
        assert!(sub_req_txt.contains("Inherited bug-class invariants") && sub_req_txt.contains("Monotonic poll sequence invariant"));
        // 3. Structured non-blocking follow_up on end_tasks(done=true), buried decision prose gate, and widened ask_owner schema.
        assert!(hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited both layouts. Which layout do you prefer?\n- Option A: Compact\n- Option B: Detailed"}), aid, root).unwrap_err().contains("Buried prose decision fork"));
        assert!(hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited both layouts; see #1234 and M35."}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
        let fu_res: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited compact vs detailed task headers across desktop and web; compact reduces vertical overflow by 40%, no further action needed until you pick a preference.","follow_up":{"question":"Which layout density should be default?","options":[{"label":"Compact (Recommended)","recommended":true},{"label":"Detailed"}]}}), aid, root).unwrap())).unwrap();
        assert_eq!((s(&fu_res["updated"][0]["status"]).as_str(), fu_res["updated"][0]["follow_up"]["non_blocking"].as_bool()), ("done", Some(true)));
        let cl = ops::open_clarify_for(&hive, t_lay);
        assert_eq!((cl["non_blocking"].as_bool(), cl["options"].as_array().map(Vec::len)), (Some(true), Some(2)));
        let ask_desc = s(&hive.tools_for(&["vm".into()]).into_iter().find(|t| t["name"] == "ask_owner").unwrap()["description"]);
        assert!(ask_desc.contains("rule scope") && ask_desc.contains("UX/design forks") && ask_desc.contains("high-impact tradeoffs"));
        // 4. Subagent-backed working checklist task is excluded from Lead's unfinished session tasks gate.
        hive.db.run("update tasks set status='working' where id=?", args!(t_dep));
        let sub2_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Deploy sub','working',?,?)", args!(ts, ts));
        let sub2_r = hive.db.run("insert into requests(text,node,context,status,at) values('Deploy','vm',?,'direct',?)", args!(json!({"parent_task_id":root,"target_tasks":[t_dep]}).to_string(), ts));
        let sub2_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Deploy sub','Deploy','[\"vm\"]','working',?,'subagent',?,?)", args!(sub2_r, sub2_a, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(sub2_t, sub2_a));
        hive.with_evidence_mut(aid, |ev| { ev.edited = false; ev.ever_edited = false; });
        assert!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Delegated deploy check cleanly.","reply":""})).is_ok());
        assert_eq!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Delegated deploy check cleanly.","reply":"Waiting on #1234"})).unwrap_err().0, "raw internal id");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_schema_skew_degrades_legacy_clients_while_blocking_modern_and_native() {
        let hive = Arc::new(Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), "http://127.0.0.1:8790".into()));
        let ts = now();
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok"), "t", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:skew','working',?,?)", args!(ts, ts));
        let mk = |title: &str| {
            let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','antigravity:skew',?,?,'external','')", args!(ts, title, json!({"project":"demo"}).to_string()));
            hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo',?,?,'[\"mac\"]','working',?,'external',?,?)", args!(req, title, title, aid, ts, ts))
        };
        let diff = "diff --git a/src/p.rs b/src/p.rs\n+++ b/src/p.rs\n@@ -1,0 +1,1 @@\n+pub fn ok() {}\n";
        let post = |tid: i64, body: Value, hdr: Option<&str>| -> (u16, Value) {
            let mut hs: std::collections::HashMap<String, String> = [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into();
            if let Some(h) = hdr { hs.insert("x-hive-mcp-schema".into(), h.into()); }
            let r = crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: format!("/api/tasks/{tid}/end"), query: Default::default(), headers: hs, body: body.to_string().into_bytes(), peer: "127.0.0.1:1".into() });
            (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        };
        // 1. Modern MCP client (advertises _mcp_schema_ver=2 / _mcp_end_fields) is strictly blocked when omitting bug_class.
        let t_mod = mk("Fix parser crash on empty header");
        let (st_m, b_m) = post(t_mod, json!({"done":true,"outcome":"Root cause: empty header panicked; added guard.","outcome_diff":diff,"_mcp_schema_ver":2,"_mcp_end_fields":["task","status","done","outcome","outcome_diff","bug_class","not_a_bug_class_reason"]}), None);
        assert_eq!(st_m, 400);
        assert!(s(&b_m["error"]).contains("Bug-fix generalization gate") && s(&hive.db.get("select status from tasks where id=?", args!(t_mod)).unwrap()["status"]) == "working");
        // 2. Modern client via X-Hive-MCP-Schema header is also strictly blocked.
        let (st_h, _) = post(t_mod, json!({"done":true,"outcome":"Root cause: empty header panicked; added guard.","outcome_diff":diff}), Some("2"));
        assert_eq!(st_h, 400);
        // 3. Legacy pre-Wave-5 local MCP binary (no schema version/fields/header) degrades cleanly with non-blocking warning.
        let t_leg = mk("Fix timeout crash in stream reader");
        let (st_l, b_l) = post(t_leg, json!({"done":true,"outcome":"Root cause: nil timeout crashed reader; defaulted to 15s.","outcome_diff":diff}), None);
        assert_eq!((st_l, b_l["ok"].as_bool(), b_l["schema_skew"]["min_schema_ver"].as_u64()), (200, Some(true), Some(2)));
        assert!(s(&b_l["warning"]).contains("Legacy MCP client schema skew") && s(&hive.db.get("select status from tasks where id=?", args!(t_leg)).unwrap()["status"]) == "done");
        assert!(hive.db.get("select text from log where task_id=? and who='warning' order by id desc limit 1", args!(t_leg)).is_some_and(|r| s(&r["text"]).contains("schema skew")));
        // 4. Generalized future-field check: v2 client degrades cleanly on a hypothetical v3 required field, while v3 header enforces it.
        let mut p2 = json!({"_mcp_schema_ver":2,"_mcp_end_fields":["task","bug_class"]});
        Hive::stamp_http_end_mcp_schema(&mut p2, &Default::default());
        assert!(Hive::end_task_client_supports_field(&p2, "bug_class", 2) && !Hive::end_task_client_supports_field(&p2, "future_guard", 3));
        let mut p3 = json!({});
        Hive::stamp_http_end_mcp_schema(&mut p3, &[("X-Hive-MCP-Schema".into(), "ver=3;fields=bug_class,future_guard".into())].into());
        assert!(Hive::end_task_client_supports_field(&p3, "future_guard", 3) && Hive::end_task_client_supports_field(&json!({}), "future_guard", 3));
        // 5. Post-restart stale cached MCP schema (_mcp_schema_stale=true) degrades gracefully even on a rebuilt daemon.
        let t_stale = mk("Fix stale cache crash on reconnect");
        let (st_s, b_s) = post(t_stale, json!({"done":true,"outcome":"Root cause: stale cache panicked on reconnect; guarded fallback.","outcome_diff":diff,"_mcp_schema_stale":true}), None);
        assert_eq!((st_s, b_s["ok"].as_bool(), s(&hive.db.get("select status from tasks where id=?", args!(t_stale)).unwrap()["status"]).as_str()), (200, Some(true), "done"));
        assert!(s(&b_s["warning"]).contains("Legacy MCP client schema skew"));
    }
}
