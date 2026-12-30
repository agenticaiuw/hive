//! Deduplicated bug-class persistence, bounded cross-project sweep, and path/semantic matching.

use crate::{args, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

impl Hive {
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
            let etoks = Self::outcome_content_tokens(&format!("{et} {}", s(&ed["invariant"])));
            let d = new_toks.len().min(etoks.len());
            d >= 3 && new_toks.intersection(&etoks).count() * 100 >= d * 72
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
        if auto_sweep && oid > 0 && (out["scope"] == "global" || glob) {
            let sw = self.sweep_sibling_projects_for_bug_class(oid, ctx_proj, ctx_dir);
            if sw["scanned_projects"].as_u64().unwrap_or(0) > 0 { out["sweep"] = sw; }
        }
        Ok(out)
    }

    fn scan_workspace_for_bug_pattern(root: &std::path::Path, pat: &str, budget: &mut usize) -> Vec<String> {
        const SKIP_D: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".next", ".nuxt", ".cache", ".venv", "venv", "__pycache__", "vendor", "third_party", ".idea", ".vscode", "Pods", "DerivedData", ".build", "coverage", "out", ".turbo", ".gradle"];
        const SKIP_E: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "ico", "svg", "pdf", "zip", "tar", "gz", "bz2", "xz", "7z", "wasm", "dylib", "so", "dll", "exe", "bin", "o", "a", "rlib", "db", "sqlite", "sqlite3", "ttf", "otf", "woff", "woff2", "mp3", "mp4", "mov", "avi", "wav", "ogg", "flac", "lock", "dmg", "ipa", "apk"];
        let (mut hits, mut files, mut stack) = (Vec::new(), 0usize, vec![(root.to_path_buf(), 0usize)]);
        while let Some((dir, depth)) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if hits.len() >= 5 || files >= 400 || *budget == 0 { return hits; }
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() { continue; }
                let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path());
                if ft.is_dir() {
                    if depth < 8 && !SKIP_D.iter().any(|d| d.eq_ignore_ascii_case(&name)) { stack.push((path, depth + 1)); }
                    continue;
                }
                if !ft.is_file() || name.ends_with(".min.js") || name.ends_with(".min.css") || path.extension().and_then(|x| x.to_str()).is_some_and(|x| SKIP_E.iter().any(|k| k.eq_ignore_ascii_case(x))) || !e.metadata().is_ok_and(|m| m.len() > 0 && m.len() <= 262_144) {
                    continue;
                }
                files += 1;
                *budget = budget.saturating_sub(1);
                let Ok(bytes) = std::fs::read(&path) else { continue };
                if bytes.iter().take(1024).any(|&b| b == 0) { continue; }
                let Ok(txt) = std::str::from_utf8(&bytes) else { continue };
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                for (i, ln) in txt.lines().enumerate() {
                    if Self::line_matches_bug_pattern(ln, pat) {
                        hits.push(format!("{rel}:{}", i + 1));
                        if hits.len() >= 5 { break; }
                    }
                }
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
            scanned += 1;
            let hits = Self::scan_workspace_for_bug_pattern(&canon, &pat, &mut budget);
            if hits.is_empty() { continue; }
            affected.push(json!({"project":slug,"path":if !rp.is_empty(){rp}else{canon.to_string_lossy().into_owned()},"match_count":hits.len(),"matches":hits}));
            let adv = format!("Bug-class sweep alert ({}): pattern matched in `{slug}` ({}). Invariant: {}.{}", short(&title, 70), hits.iter().take(3).cloned().collect::<Vec<_>>().join(", "), short(&inv, 160), if guard.trim().is_empty() { String::new() } else { format!(" Guard: {}", short(guard.trim(), 120)) });
            let h = Self::norm_hash(&adv);
            for t in self.db.all("select id, coalesce(agent_id,0) as agent_id from tasks where lower(trim(coalesce(project,'')))=lower(?) and status in ('working','open','idle') order by updated desc limit 3", args!(&slug)) {
                let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
                if tid <= 0 || self.db.all("select text from messages where to_task=? and kind in ('inbox','advisory') and text like 'Bug-class sweep alert (%' order by id desc limit 20", args!(tid)).iter().any(|r| Self::norm_hash(&s(&r["text"])) == h) { continue; }
                let kind = if aid > 0 && self.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude") { "inbox" } else { "advisory" };
                self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,?,1,?,0)", args!(crate::db::now(), aid, tid, kind, adv));
                adv_n += 1;
            }
        }
        if let Some(m) = data.as_object_mut() {
            m.insert("affected_projects".into(), json!(affected));
            m.insert("last_swept_at".into(), json!(crate::db::now()));
        }
        let _ = ops::update_object(self, bc_id, &json!({"data": data}));
        json!({"scanned_projects":scanned,"affected_projects":affected,"advisories_sent":adv_n})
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
            for h in crate::db::embeddings::search_embeddings(&self.db, &all_ctx, &[hive_protocol::embeddings::ENTITY_BUG_CLASS], &pl, true, 30, min_sim) {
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
            let inv = s(&d["invariant"]);
            if inv.trim().is_empty() { return None; }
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
            for (k, cap) in [("category", 40), ("upstream_source", 160), ("population_audit_cmd", 160), ("detection_pattern", 120), ("prevention_guard", 180)] {
                if !s(&d[k]).trim().is_empty() { it[k] = json!(short(s(&d[k]).trim(), cap)); }
            }
            if let Some(cnt) = d["affected_count"].as_i64().filter(|&n| n >= 0) { it["affected_count"] = json!(cnt); }
            if !hits.is_empty() { it["matched_in_project"] = json!(hits); }
            if !path_hits.is_empty() { it["matched_paths"] = json!(path_hits); }
            if sem > 0.0 { it["semantic_score"] = json!(((sem as f64) * 1000.0).round() / 1000.0); }
            Some((score, upd, it))
        }).collect();
        scored.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
        scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect()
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
            used += n;
            kept.push(c);
        }
        kept
    }
}
