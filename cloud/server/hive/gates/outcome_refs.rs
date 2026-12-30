//! Validation of `/api/files/...` references and duplicate/recycled outcome images.
use super::super::Hive;
use crate::args;
use hive_protocol::str_val as s;

impl Hive {
    /// Reject broken/fabricated `/api/files/...` links or un-uploaded local markdown images in a task outcome before closing Done.
    pub(crate) fn check_outcome_file_refs(&self, outcome: &str) -> Result<(), String> {
        if !(outcome.contains("/api/files/") || outcome.contains("api/files/") || outcome.contains("![")) { return Ok(()); }
        let stripped = hive_protocol::rules::verifiers::strip_markdown_code(outcome);
        let check_api_ref = |raw_url: &str, api_tail: &str| -> Result<(), String> {
            let clean = api_tail.split(['?', '#']).next().unwrap_or(api_tail).trim();
            let mut dec = Vec::with_capacity(clean.len());
            let bs = clean.as_bytes();
            let mut i = 0;
            while i < bs.len() {
                if bs[i] == b'%' && i + 2 < bs.len() {
                    if let Ok(v) = u8::from_str_radix(&clean[i + 1..i + 3], 16) { dec.push(v); i += 3; continue; }
                }
                dec.push(bs[i]); i += 1;
            }
            let fid = String::from_utf8_lossy(&dec).trim().to_string();
            let ok = if fid.is_empty() || fid.starts_with('.') || fid.contains(['/', '\\']) || fid.contains("..") {
                false
            } else if let Ok(id_num) = fid.parse::<i64>() {
                id_num > 0 && self.db.get("select name from files where id=?", args!(id_num))
                    .is_some_and(|f| self.state.join("files").join(format!("{id_num}-{}", s(&f["name"]))).is_file())
            } else {
                self.state.join("files").join(&fid).is_file()
            };
            if !ok {
                return Err(format!("Broken file reference `{raw_url}` in outcome: no such file exists on the Hive server. Pass the real local image path directly (e.g. `![caption](/absolute/path/to/shot.png)` — Hive auto-uploads existing local images on `end_tasks`) or upload via `POST /api/files` first."));
            }
            Ok(())
        };
        let b = stripped.as_bytes();
        let mut pos = 0;
        while let Some(rel) = stripped[pos..].find("](") {
            let close_br = pos + rel;
            let is_img = stripped[..close_br].rfind('[').is_some_and(|ob| ob > 0 && b[ob - 1] == b'!');
            let url_start = close_br + 2;
            let (mut j, mut depth, mut cp) = (url_start, 0usize, None);
            while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
            let Some(cp) = cp else { pos = url_start; continue; };
            let raw = stripped[url_start..cp].trim();
            let url = raw.strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(raw).trim();
            let low = url.to_ascii_lowercase();
            if let Some(tail) = url.strip_prefix("/api/files/").or_else(|| url.strip_prefix("api/files/")).or_else(|| url.find("/api/files/").map(|k| &url[k + "/api/files/".len()..])) {
                check_api_ref(url, tail)?;
            } else if is_img && !url.is_empty() && !low.starts_with("http://") && !low.starts_with("https://") && !low.starts_with("data:image/") && !low.starts_with("/app/") {
                let remote_resolvable = {
                    let clean = url.strip_prefix("file://localhost").or_else(|| url.strip_prefix("file://")).or_else(|| url.strip_prefix("hive://")).unwrap_or(url);
                    let is_mac_path = clean.starts_with("/Users/");
                    let is_win_path = clean.as_bytes().len() >= 3 && clean.as_bytes()[0].is_ascii_alphabetic() && clean.as_bytes()[1] == b':';
                    let target_kind = if is_win_path { Some("windows") } else if is_mac_path { Some("mac") } else { None };
                    target_kind.is_some_and(|k| self.db.all("select id, kind, seen from nodes where lower(kind)=?", args!(k)).iter().any(super::super::node_online))
                };
                if !remote_resolvable {
                    return Err(format!("Image `{url}` was not uploaded to Hive (`/api/files/...`). Verify the local file exists at that exact path (Hive auto-uploads existing local images on `end_tasks`) or upload it via `POST /api/files` first."));
                }
            }
            pos = cp + 1;
        }
        Ok(())
    }

    /// Reject `/api/files/<id>` image URLs recycled across distinct `done` tasks in the same project.
    pub(crate) fn check_recycled_outcome_images(&self, tid: i64, title: &str, outcome: &str) -> Result<(), String> {
        if !(outcome.contains("/api/files/") || outcome.contains("api/files/")) { return Ok(()); }
        let is_img_ext = |name: &str| name.rsplit('.').next().is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg"));
        let extract_refs = |txt: &str, check_kind: bool| -> Vec<(String, String, String, String)> {
            let st = hive_protocol::rules::verifiers::strip_markdown_code(txt);
            let (b, mut refs, mut pos) = (st.as_bytes(), Vec::new(), 0usize);
            let mut push_url = |alt: String, raw: String, is_img: bool| {
                let u = raw.trim().strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(raw.trim()).trim().to_string();
                let Some(tail) = u.strip_prefix("/api/files/").or_else(|| u.strip_prefix("api/files/")).or_else(|| u.find("/api/files/").map(|k| &u[k + "/api/files/".len()..])) else { return; };
                let clean = tail.split(['?', '#']).next().unwrap_or(tail).trim().trim_start_matches('/');
                if clean.is_empty() || clean.contains("..") || clean.contains(['/', '\\']) { return; }
                let (key, fname) = if let Some(fid) = clean.parse::<i64>().ok().filter(|&n| n > 0) {
                    let fnm = if check_kind { self.db.get("select name from files where id=?", args!(fid)).map(|r| s(&r["name"])).unwrap_or_default() } else { String::new() };
                    if check_kind && !is_img && !is_img_ext(&fnm) { return; }
                    (format!("id:{fid}"), fnm)
                } else { if check_kind && !is_img && !is_img_ext(clean) { return; } (format!("name:{}", clean.to_ascii_lowercase()), clean.to_string()) };
                refs.push((key, alt, u, fname));
            };
            while let Some(rel) = st[pos..].find("](") {
                let (cb, ob) = (pos + rel, st[..pos + rel].rfind('[').unwrap_or(pos + rel));
                let is_img = ob > 0 && b[ob - 1] == b'!';
                let (us, mut j, mut depth, mut cp) = (cb + 2, cb + 2, 0usize, None);
                while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
                let Some(cp) = cp else { pos = us; continue; };
                push_url(if ob < cb { st[ob + 1..cb].trim().to_string() } else { String::new() }, st[us..cp].to_string(), is_img);
                pos = cp + 1;
            }
            let (low, mut p) = (st.to_ascii_lowercase(), 0usize);
            while let Some(rel) = low[p..].find("<img") {
                let (s0, a0) = (p + rel, p + rel + 4);
                if low.as_bytes().get(a0).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
                    if let Some(er) = st[a0..].find('>') {
                        let tag = &st[s0..a0 + er + 1];
                        if let Some(sp) = tag.to_ascii_lowercase().find("src=") {
                            let val = tag[sp + 4..].trim_start();
                            let src = if let Some(q) = val.chars().next().filter(|&c| c == '"' || c == '\'') { val[1..].find(q).map(|e| &val[1..1 + e]).unwrap_or("") } else { val.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("") };
                            push_url(String::new(), src.to_string(), true);
                        }
                        p = a0 + er + 1; continue;
                    }
                }
                p = a0;
            }
            refs
        };
        let cur_refs = extract_refs(outcome, true);
        if cur_refs.is_empty() { return Ok(()); }
        let cur_proj = self.db.get("select coalesce(project,'') as project from tasks where id=?", args!(tid)).map(|r| s(&r["project"]).trim().to_string()).unwrap_or_default();
        let used_keys: std::collections::HashSet<String> = self.db.all("select outcome from tasks where id!=?1 and status='done' and lower(trim(coalesce(project,'')))=lower(?2) and outcome like '%api/files/%'", args!(tid, cur_proj))
            .into_iter().flat_map(|r| extract_refs(&s(&r["outcome"]), false).into_iter().map(|x| x.0)).collect();
        if !cur_refs.iter().any(|(k, _, _, _)| used_keys.contains(k)) { return Ok(()); }
        let owner_logs = self.db.all("select text from log where (who='owner' or who like 'owner %') and text like '%api/files/%' order by id desc limit 200", &[]);
        let mut owner_keys: std::collections::HashSet<String> = owner_logs.iter().flat_map(|r| extract_refs(&s(&r["text"]), false).into_iter().map(|x| x.0)).collect();
        for r in &owner_logs {
            let txt = s(&r["text"]); let mut from = 0usize;
            while let Some(rel) = txt[from..].find("api/files/") {
                let tok = txt[from + rel + "api/files/".len()..].split(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\'' | ',' | '?' | '#')).next().unwrap_or("").trim_start_matches('/');
                if let Some(fid) = tok.parse::<i64>().ok().filter(|&n| n > 0) { owner_keys.insert(format!("id:{fid}")); }
                else if !tok.is_empty() && !tok.contains("..") { owner_keys.insert(format!("name:{}", tok.to_ascii_lowercase())); }
                from += rel + "api/files/".len();
            }
        }
        let ba_text = format!("{title}\n{}", hive_protocol::rules::verifiers::strip_markdown_code(outcome)).to_ascii_lowercase();
        let has_ba = { let (mut wb, mut wa) = (false, false); for w in ba_text.split(|c: char| !c.is_ascii_alphanumeric()) { if w == "before" { wb = true; } else if w == "after" { wa = true; } } wb && wa };
        for (idx, (key, alt, raw, fname)) in cur_refs.iter().enumerate() {
            if !used_keys.contains(key) || owner_keys.contains(key) { continue; }
            let labeled_before = format!("{alt} {raw} {fname}").to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "before" || (w.starts_with("before") && w[6..].chars().all(|c| c.is_ascii_digit())));
            let has_fresh_other = cur_refs.iter().enumerate().any(|(j, (ok, _, _, _))| j != idx && ok != key && !used_keys.contains(ok));
            if has_ba && labeled_before && has_fresh_other { continue; }
            return Err(format!("Duplicate visual proof / Recycled screenshot blocked: image {raw} was already used in another task's outcome. Capture a fresh screenshot specifically showing this task's changed UI state, or omit the screenshot and rely on the code diff + test output if this task has no unique visual change."));
        }
        Ok(())
    }
}
