//! Server-side auto-upload for local Markdown outcome image references.
use super::super::Hive;
use std::collections::HashMap;

impl Hive {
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
        if raw.is_empty() || low.starts_with("http://") || low.starts_with("https://") || low.starts_with("data:")
            || low.starts_with("/api/files/") || low.starts_with("api/files/") || low.starts_with("/app/")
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
        if !is_img_ext || !pb.is_file() || Self::is_sensitive_image_path(&pb) { return None; }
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
        let (mut pos, mut in_fence, mut in_inline) = (0usize, false, false);
        while pos < b.len() {
            if !in_inline && outcome[pos..].starts_with("```") {
                in_fence = !in_fence; out.push_str("```"); pos += 3; continue;
            }
            if !in_fence && b[pos] == b'`' {
                in_inline = !in_inline; out.push('`'); pos += 1; continue;
            }
            if !in_fence && !in_inline && b[pos] == b'!' && pos + 1 < b.len() && b[pos + 1] == b'[' {
                let (mut cb, mut i) = (None, pos + 2);
                while i < b.len() {
                    match b[i] { b'\n' | b'[' => break, b']' => { cb = Some(i); break; } _ => i += 1 }
                }
                if let Some(cb) = cb {
                    if cb + 1 < b.len() && b[cb + 1] == b'(' {
                        let url_start = cb + 2;
                        let (mut j, mut depth, mut cp) = (url_start, 0usize, None);
                        while j < b.len() {
                            match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} }
                            j += 1;
                        }
                        if let Some(cp) = cp {
                            let rewritten = self.resolve_server_outcome_image(&outcome[url_start..cp], folder).and_then(|lp| {
                                let key = std::fs::canonicalize(&lp).unwrap_or_else(|_| lp.clone());
                                uploaded.entry(key).or_insert_with(|| {
                                    let data = std::fs::read(&lp).ok().filter(|d| !d.is_empty() && d.len() <= 15 * 1024 * 1024)?;
                                    let fname = lp.file_name().and_then(|n| n.to_str()).unwrap_or("image.png");
                                    let saved = self.save_file(fname, &data, "outcome");
                                    saved.file_name().and_then(|n| n.to_str()).and_then(|n| n.split_once('-'))
                                        .and_then(|(id, _)| id.parse::<i64>().ok()).filter(|&id| id > 0)
                                        .map(|id| format!("/api/files/{id}"))
                                }).clone()
                            });
                            if let Some(api_url) = rewritten {
                                out.push_str(&outcome[pos..url_start]); out.push_str(&api_url); out.push(')');
                            } else {
                                out.push_str(&outcome[pos..=cp]);
                            }
                            pos = cp + 1; continue;
                        }
                    }
                }
            }
            let ch = outcome[pos..].chars().next().unwrap();
            out.push(ch); pos += ch.len_utf8();
        }
        out
    }
}
