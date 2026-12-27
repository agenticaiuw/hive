//! Owner-prompt task quote grounding and server-side outcome image auto-upload helpers.
use super::Hive;
use crate::args;
use hive_protocol::str_val as s;
use std::collections::{HashMap, HashSet};

impl Hive {
    pub(crate) fn normalize_quote_key(raw: &str) -> String {
        raw.to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn quote_content_words(raw: &str) -> Vec<String> {
        const STOP: &[&str] = &[
            "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "by", "from", "as",
            "is", "are", "was", "were", "be", "been", "being", "it", "its", "this", "that", "these", "those", "i",
            "me", "my", "we", "our", "you", "your", "can", "could", "would", "should", "will", "do", "does", "did",
            "have", "has", "had", "just", "also", "so", "if", "then", "than", "into", "onto", "about", "up", "out",
            "please", "pls", "now", "all",
        ];
        let mut out = Vec::new();
        for tok in raw.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric()) {
            if tok.chars().count() < 2 || STOP.contains(&tok) { continue; }
            let stem = if tok.len() >= 4 && tok.ends_with('s') && !tok.ends_with("ss") && !tok.ends_with("us") && !tok.ends_with("is") {
                &tok[..tok.len() - 1]
            } else {
                tok
            };
            if stem.chars().count() >= 2 && !STOP.contains(&stem) && !out.iter().any(|w| w == stem) {
                out.push(stem.to_string());
            }
        }
        out
    }

    pub(crate) fn collect_session_owner_prompts(&self, agent: i64, task: i64, req_id: i64) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |raw: String| {
            let t = raw.trim();
            if !t.is_empty() && t != "Imported session" && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        };
        if req_id > 0 {
            if let Some(r) = self.db.get("select text from requests where id=?", args!(req_id)) {
                push(s(&r["text"]));
            }
        }
        if task > 0 {
            if let Some(r) = self.db.get("select quote from tasks where id=?", args!(task)) {
                push(s(&r["quote"]));
            }
        }
        if agent > 0 {
            for r in self.db.all(
                "select distinct r.text from tasks t join requests r on r.id=t.request_id where t.agent_id=? and t.request_id>0 order by r.id desc limit 16",
                args!(agent),
            ) {
                push(s(&r["text"]));
            }
            for r in self.db.all(
                "select quote from tasks where agent_id=? and coalesce(mode,'worker')!='checklist' and status!='dropped' order by id desc limit 12",
                args!(agent),
            ) {
                push(s(&r["quote"]));
            }
            for r in self.db.all(
                "select text from log where (agent_id=?1 or (?2>0 and task_id=?2)) and who='owner' order by id desc limit 40",
                args!(agent, task),
            ) {
                push(s(&r["text"]));
            }
            if let Some(preview) = self.current_evidence(agent).needs_add_task {
                push(preview);
            }
        }
        out
    }

    pub(crate) fn is_quote_grounded_in_prompts(quote: &str, owner_prompts: &[String]) -> bool {
        if owner_prompts.is_empty() { return true; }
        let q_norm = Self::normalize_quote_key(quote);
        if q_norm.is_empty() { return false; }
        let q_all: Vec<&str> = q_norm.split_whitespace().collect();
        let mut union_words: HashSet<String> = HashSet::new();
        let mut union_all: HashSet<String> = HashSet::new();
        for p in owner_prompts {
            let p_norm = Self::normalize_quote_key(p);
            if p_norm.is_empty() { continue; }
            if (q_all.len() >= 2 || q_norm.chars().count() >= 4) && p_norm.contains(&q_norm) {
                return true;
            }
            let p_all_cnt = p_norm.split_whitespace().count();
            if p_all_cnt >= 2 && q_norm.contains(&p_norm) {
                return true;
            }
            for w in Self::quote_content_words(p) { union_words.insert(w); }
            for w in p_norm.split_whitespace() { union_all.insert(w.to_string()); }
        }
        let q_content = Self::quote_content_words(quote);
        if !q_content.is_empty() {
            let matched = q_content.iter().filter(|w| union_words.contains(w.as_str())).count();
            if q_content.len() == 1 {
                return matched == 1;
            }
            return matched > 0 && matched * 100 >= q_content.len() * 45;
        }
        let matched_all = q_all.iter().filter(|&&w| union_all.contains(w)).count();
        matched_all > 0 && matched_all * 100 >= q_all.len() * 45
    }

    fn percent_decode_path(raw: &str) -> String {
        let (b, mut out, mut i) = (raw.as_bytes(), Vec::with_capacity(raw.len()), 0);
        let hex = |c: u8| match c { b'0'..=b'9' => Some(c - b'0'), b'a'..=b'f' => Some(c - b'a' + 10), b'A'..=b'F' => Some(c - b'A' + 10), _ => None };
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_sensitive_image_path(path: &std::path::Path) -> bool {
        let low = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if low.starts_with("/proc/") || low.starts_with("/sys/") || low.starts_with("/dev/")
            || low.contains("/.ssh/") || low.contains("hive-github")
            || low.starts_with("/var/lib/hive/tokens/")
        {
            return true;
        }
        let fname = low.rsplit('/').next().unwrap_or("");
        matches!(fname, "hive.db" | "hive.db-wal" | "hive.db-shm" | "creds.json" | "phone-token" | "pair-code.json" | ".env" | ".env.local")
            || (fname.starts_with(".env.") && !matches!(fname, ".env.example" | ".env.sample" | ".env.template"))
    }

    fn resolve_server_outcome_image(&self, raw_url: &str, folder: &str) -> Option<std::path::PathBuf> {
        let raw = raw_url.trim().strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw_url.trim()).trim();
        let low = raw.to_ascii_lowercase();
        if raw.is_empty()
            || low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with("data:")
            || low.starts_with("/api/files/")
            || low.starts_with("api/files/")
            || low.starts_with("/app/")
            || low.starts_with("/api/file-preview")
        {
            return None;
        }
        fn strip_q_frag(s: &str) -> &str { s.split(['?', '#']).next().unwrap_or(s) }
        let expand_tilde = |s: &str| -> String {
            if let Some(rest) = s.strip_prefix("~/") {
                if let Ok(home) = std::env::var("HOME") {
                    if !home.is_empty() { return format!("{}/{rest}", home.trim_end_matches('/')); }
                }
            }
            s.to_string()
        };
        let path_str = if let Some(q) = raw.strip_prefix("hive://file?") {
            let val = q.split('#').next().unwrap_or(q).split('&').find_map(|kv| kv.strip_prefix("path="))?;
            expand_tilde(strip_q_frag(&Self::percent_decode_path(val)))
        } else if let Some(rest) = raw.strip_prefix("hive:///") {
            expand_tilde(&format!("/{}", strip_q_frag(&Self::percent_decode_path(rest))))
        } else if let Some(rest) = raw.strip_prefix("file://").or_else(|| raw.strip_prefix("FILE://")) {
            let r = rest.strip_prefix("localhost").filter(|x| x.starts_with('/')).unwrap_or(rest);
            expand_tilde(strip_q_frag(&Self::percent_decode_path(r)))
        } else if raw.starts_with('/') || raw.starts_with("~/") {
            expand_tilde(strip_q_frag(&Self::percent_decode_path(raw)))
        } else if !raw.contains("://") && !folder.trim().is_empty() {
            let rel = strip_q_frag(&Self::percent_decode_path(raw)).trim_start_matches("./").to_string();
            if rel.is_empty() || rel.contains("..") || rel.starts_with('/') { return None; }
            std::path::PathBuf::from(folder.trim()).join(rel).to_string_lossy().into_owned()
        } else {
            return None;
        };
        let pb = std::path::PathBuf::from(&path_str);
        let is_img_ext = pb.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" | "bmp")
        });
        if !is_img_ext || !pb.is_file() || Self::is_sensitive_image_path(&pb) {
            return None;
        }
        if let Ok(canon) = std::fs::canonicalize(&pb) {
            if Self::is_sensitive_image_path(&canon) { return None; }
        }
        Some(pb)
    }

    /// Auto-uploads Markdown image references (`![...](/abs/path.png)`, `![...](file:///abs/path.png)`)
    /// that exist locally on this Hive server into `/api/files/<id>`, preserving any non-local paths
    /// untouched so Mac/Web can resolve them via `/api/file-preview?path=...&raw=1`.
    pub(crate) fn auto_upload_outcome_images(&self, outcome: &str, folder: &str) -> String {
        if !outcome.contains("![") { return outcome.to_string(); }
        let b = outcome.as_bytes();
        let mut out = String::with_capacity(outcome.len());
        let mut uploaded: HashMap<std::path::PathBuf, Option<String>> = HashMap::new();
        let mut pos = 0usize;
        let mut in_fence = false;
        let mut in_inline = false;
        while pos < b.len() {
            if !in_inline && outcome[pos..].starts_with("```") {
                in_fence = !in_fence;
                out.push_str("```");
                pos += 3;
                continue;
            }
            if !in_fence && b[pos] == b'`' {
                in_inline = !in_inline;
                out.push('`');
                pos += 1;
                continue;
            }
            if !in_fence && !in_inline && b[pos] == b'!' && pos + 1 < b.len() && b[pos + 1] == b'[' {
                let open_br = pos + 1;
                let mut cb = None;
                let mut i = open_br + 1;
                while i < b.len() {
                    match b[i] {
                        b'\n' | b'[' => break,
                        b']' => { cb = Some(i); break; }
                        _ => i += 1,
                    }
                }
                if let Some(cb) = cb {
                    if cb + 1 < b.len() && b[cb + 1] == b'(' {
                        let url_start = cb + 2;
                        let (mut j, mut depth, mut cp) = (url_start, 0usize, None);
                        while j < b.len() {
                            match b[j] {
                                b'\n' => break,
                                b'(' => depth += 1,
                                b')' if depth == 0 => { cp = Some(j); break; }
                                b')' => depth -= 1,
                                _ => {}
                            }
                            j += 1;
                        }
                        if let Some(cp) = cp {
                            let rewritten = self.resolve_server_outcome_image(&outcome[url_start..cp], folder).and_then(|lp| {
                                let key = std::fs::canonicalize(&lp).unwrap_or_else(|_| lp.clone());
                                uploaded.entry(key).or_insert_with(|| {
                                    let data = std::fs::read(&lp).ok().filter(|d| !d.is_empty() && d.len() <= 15 * 1024 * 1024)?;
                                    let fname = lp.file_name().and_then(|n| n.to_str()).unwrap_or("image.png");
                                    let saved = self.save_file(fname, &data, "outcome");
                                    saved.file_name()
                                        .and_then(|n| n.to_str())
                                        .and_then(|n| n.split_once('-'))
                                        .and_then(|(id, _)| id.parse::<i64>().ok())
                                        .filter(|&id| id > 0)
                                        .map(|id| format!("/api/files/{id}"))
                                }).clone()
                            });
                            if let Some(api_url) = rewritten {
                                out.push_str(&outcome[pos..url_start]);
                                out.push_str(&api_url);
                                out.push(')');
                            } else {
                                out.push_str(&outcome[pos..=cp]);
                            }
                            pos = cp + 1;
                            continue;
                        }
                    }
                }
            }
            let ch = outcome[pos..].chars().next().unwrap();
            out.push(ch);
            pos += ch.len_utf8();
        }
        out
    }
}
