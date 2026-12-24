//! Hook-driven read-set hashing, advisory diff injection, peer invalidation, and compact contract blackboard.
use hive_protocol::{canonical_folder, write_private_atomic};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_DIFF: (usize, usize) = (35, 1_800);
#[cfg(not(test))] pub fn default_path() -> PathBuf { hive_protocol::conf_path("read-sets") }
#[cfg(test)] pub fn default_path() -> PathBuf { std::env::temp_dir().join(format!("hive-rs-{}-{}.json", std::process::id(), format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_alphanumeric).collect::<String>())) }
pub fn path_for(seen_file: Option<&Path>) -> PathBuf { seen_file.map(|p| p.with_file_name("read-sets.json")).unwrap_or_else(default_path) }
fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn cap_chars(s: &str, max: usize) -> String { if max == 0 { String::new() } else if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" } }
fn cap_bytes(s: &str, max: usize) -> String { if s.len() <= max { return s.into(); } let mut e = max; while e > 0 && !s.is_char_boundary(e) { e -= 1; } s[..e].into() }
fn is_abs(p: &str) -> bool { p.starts_with('/') || Path::new(p).is_absolute() || (p.len() >= 3 && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1] == b':' && matches!(p.as_bytes()[2], b'\\' | b'/')) || p.starts_with("\\\\") }
fn resolve_path(raw: &str, folder: &str) -> String { let r = raw.trim(); if r.is_empty() { String::new() } else if is_abs(r) || folder.trim().is_empty() { canonical_folder(r) } else { canonical_folder(&format!("{}/{r}", folder.trim_end_matches(&['/', '\\'][..]))) } }
fn rel_display(canon: &str, folder: &str) -> String { let f = canonical_folder(folder); if !f.is_empty() { if let Some(r) = canon.strip_prefix(&f).and_then(|r| r.strip_prefix('/').or_else(|| r.strip_prefix('\\'))) { return r.into(); } } Path::new(canon).file_name().and_then(|n| n.to_str()).unwrap_or(canon).into() }
const K: [u32; 64] = [0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
fn sha256_hex(input: &[u8]) -> String {
    let (mut h, mut m, bits) = ([0x6a09e667u32,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19], input.to_vec(), (input.len() as u64).wrapping_mul(8));
    m.push(0x80); while m.len() % 64 != 56 { m.push(0); } m.extend_from_slice(&bits.to_be_bytes());
    for c in m.chunks_exact(64) {
        let mut w = [0u32; 64]; for i in 0..16 { w[i] = u32::from_be_bytes([c[i*4], c[i*4+1], c[i*4+2], c[i*4+3]]); }
        for i in 16..64 { w[i] = w[i-16].wrapping_add(w[i-15].rotate_right(7)^w[i-15].rotate_right(18)^(w[i-15]>>3)).wrapping_add(w[i-7]).wrapping_add(w[i-2].rotate_right(17)^w[i-2].rotate_right(19)^(w[i-2]>>10)); }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 { let (t1, t2) = (hh.wrapping_add(e.rotate_right(6)^e.rotate_right(11)^e.rotate_right(25)).wrapping_add((e&f)^((!e)&g)).wrapping_add(K[i]).wrapping_add(w[i]), (a.rotate_right(2)^a.rotate_right(13)^a.rotate_right(22)).wrapping_add((a&b)^(a&c)^(b&c))); hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2); }
        for (s, x) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) { *s = s.wrapping_add(x); }
    }
    h.iter().map(|w| format!("{w:08x}")).collect()
}
fn read_hashed(canon: &str) -> Option<(String, String)> {
    std::fs::metadata(canon).ok().filter(|m| m.is_file() && m.len() <= MAX_FILE_BYTES)?;
    let bytes = std::fs::read(canon).ok().filter(|b| b.len() as u64 <= MAX_FILE_BYTES)?;
    Some((sha256_hex(&bytes), if bytes.iter().take(8192).any(|&b| b == 0) { String::new() } else { cap_bytes(&String::from_utf8_lossy(&bytes), 24 * 1024) }))
}
#[derive(Clone, Copy)] enum Op { Eq(usize, usize), Del(usize), Ins(usize) }
fn compact_diff(old: &str, new: &str, max_lines: usize, max_chars: usize) -> String {
    if old == new { return "(changed beyond 24 KB snapshot prefix)".into(); }
    let (ol, nl): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect()); let (mut pre, mut suf) = (0usize, 0usize);
    while pre < ol.len() && pre < nl.len() && ol[pre] == nl[pre] { pre += 1; }
    while pre + suf < ol.len() && pre + suf < nl.len() && ol[ol.len() - 1 - suf] == nl[nl.len() - 1 - suf] { suf += 1; }
    let (om, nm, mut ops) = (&ol[pre..ol.len() - suf], &nl[pre..nl.len() - suf], Vec::new());
    if pre > 0 { ops.push(Op::Eq(pre - 1, pre - 1)); }
    if om.len().saturating_mul(nm.len()) <= 200_000 {
        let (m, n, st) = (om.len(), nm.len(), nm.len() + 1); let mut dp = vec![0u32; (m + 1) * st];
        for i in (0..m).rev() { for j in (0..n).rev() { dp[i * st + j] = if om[i] == nm[j] { dp[(i + 1) * st + j + 1] + 1 } else { dp[(i + 1) * st + j].max(dp[i * st + j + 1]) }; } }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n { if om[i] == nm[j] { ops.push(Op::Eq(pre + i, pre + j)); i += 1; j += 1; } else if dp[(i + 1) * st + j] >= dp[i * st + j + 1] { ops.push(Op::Del(pre + i)); i += 1; } else { ops.push(Op::Ins(pre + j)); j += 1; } }
        ops.extend((i..m).map(|k| Op::Del(pre + k)).chain((j..n).map(|k| Op::Ins(pre + k))));
    } else { ops.extend((0..om.len()).map(|i| Op::Del(pre + i)).chain((0..nm.len()).map(|j| Op::Ins(pre + j)))); }
    if suf > 0 { ops.push(Op::Eq(ol.len() - suf, nl.len() - suf)); }
    let (mut raw, mut idx) = (Vec::new(), 0usize);
    while idx < ops.len() {
        while idx < ops.len() && matches!(ops[idx], Op::Eq(_, _)) { idx += 1; }
        if idx >= ops.len() { break; }
        let (start, mut end) = (idx.saturating_sub(1), idx);
        while end < ops.len() { let eq = matches!(ops[end], Op::Eq(_, _)); end += 1; if eq && !ops.get(end).is_some_and(|o| !matches!(o, Op::Eq(_, _))) && !ops.get(end + 1).is_some_and(|o| !matches!(o, Op::Eq(_, _))) { break; } }
        let (mut oc, mut nc, mut os, mut ns) = (0usize, 0usize, None, None);
        for &op in &ops[start..end] { match op { Op::Eq(o, n) => { os.get_or_insert(o + 1); ns.get_or_insert(n + 1); oc += 1; nc += 1; } Op::Del(o) => { os.get_or_insert(o + 1); oc += 1; } Op::Ins(n) => { ns.get_or_insert(n + 1); nc += 1; } } }
        raw.push(format!("@@ -{},{} +{},{} @@", os.unwrap_or(0), oc, ns.unwrap_or(0), nc));
        raw.extend(ops[start..end].iter().map(|&op| match op { Op::Eq(o, _) => format!(" {}", ol[o]), Op::Del(o) => format!("-{}", ol[o]), Op::Ins(n) => format!("+{}", nl[n]) }));
        idx = end;
    }
    let (marker, mut out, mut used, mut trunc) = ("... (diff truncated)", Vec::new(), 0usize, false);
    for (i, line) in raw.iter().enumerate() {
        let more = i + 1 < raw.len(); let (ll, res, add) = (if more { max_lines.saturating_sub(1) } else { max_lines }, if more { marker.len() + 1 } else { 0 }, line.chars().count() + usize::from(!out.is_empty()));
        if out.len() >= ll || used + add + res > max_chars { if out.is_empty() && max_chars > 0 { out.push(cap_chars(line, max_chars.saturating_sub(res).max(1))); } trunc = true; break; }
        used += add; out.push(line.clone());
    }
    if trunc && out.len() < max_lines && used + marker.len() + usize::from(!out.is_empty()) <= max_chars { out.push(marker.into()); }
    cap_chars(&out.join("\n"), max_chars)
}
fn read_doc(p: &Path) -> Value { std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({})) }
fn evict(map: &mut Map<String, Value>, max: usize, ts: impl Fn(&Value) -> u64) { if map.len() > max { let mut ks: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), ts(v))).collect(); ks.sort_by_key(|(_, t)| *t); for (k, _) in ks.into_iter().take(map.len() - max) { map.remove(&k); } } }
fn obj_mut<'a>(parent: &'a mut Value, key: &str) -> &'a mut Map<String, Value> { if !parent[key].is_object() { parent[key] = json!({}); } parent[key].as_object_mut().unwrap() }
fn map_obj<'a>(m: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> { if !m.get(key).is_some_and(Value::is_object) { m.insert(key.into(), json!({})); } m.get_mut(key).unwrap().as_object_mut().unwrap() }
fn sess_mut<'a>(doc: &'a mut Value, sid: &str, now: u64) -> &'a mut Map<String, Value> { let e = obj_mut(doc, "sessions").entry(sid).or_insert_with(|| json!({})); if !e.is_object() { *e = json!({}); } let m = e.as_object_mut().unwrap(); m.insert("at".into(), json!(now)); m }
fn prune_doc(doc: &mut Value, now: u64) {
    let at = |v: &Value| v["at"].as_u64().unwrap_or(0);
    if let Some(ss) = doc.get_mut("sessions").and_then(Value::as_object_mut) {
        ss.retain(|_, v| now.saturating_sub(at(v)) <= 7200);
        for s in ss.values_mut() {
            if let Some(fs) = s.get_mut("files").and_then(Value::as_object_mut) { fs.retain(|_, f| now.saturating_sub(at(f)) <= 7200); evict(fs, 64, at); }
            if let Some(ns) = s.get_mut("notices").and_then(Value::as_array_mut) { ns.retain(|n| now.saturating_sub(at(n)) <= 7200); if ns.len() > 16 { ns.drain(0..ns.len() - 16); } }
        }
        evict(ss, 32, at);
    }
    if let Some(ws) = doc.get_mut("writers").and_then(Value::as_object_mut) { ws.retain(|_, v| now.saturating_sub(at(v)) <= 7200); evict(ws, 128, at); }
    if let Some(cs) = doc.get_mut("contracts").and_then(Value::as_object_mut) {
        for arr in cs.values_mut().filter_map(Value::as_array_mut) { arr.retain(|e| now.saturating_sub(at(e)) <= 14_400); if arr.len() > 8 { arr.drain(0..arr.len() - 8); } }
        cs.retain(|_, v| v.as_array().is_some_and(|a| !a.is_empty())); evict(cs, 32, |v| v.as_array().and_then(|a| a.iter().map(at).max()).unwrap_or(0));
    }
}
fn save_doc(p: &Path, doc: &mut Value, now: u64) { prune_doc(doc, now); if let Ok(b) = serde_json::to_vec(doc) { let _ = write_private_atomic(p, &b); } }
pub fn record_read(state_path: &Path, session: &str, folder: &str, raw_path: &str) {
    let (sid, canon) = (session.trim(), resolve_path(raw_path, folder));
    let Some((sha, snap)) = (!sid.is_empty() && !canon.is_empty()).then(|| read_hashed(&canon)).flatten() else { return };
    let (mut doc, now) = (read_doc(state_path), now_secs());
    map_obj(sess_mut(&mut doc, sid, now), "files").insert(canon, json!({"sha256": sha, "snapshot": snap, "at": now})); save_doc(state_path, &mut doc, now);
}
pub fn check_before_write(state_path: &Path, session: &str, folder: &str, raw_path: &str) -> Option<String> {
    let ((sid, canon), (mut doc, now)) = ((session.trim(), resolve_path(raw_path, folder)), (read_doc(state_path), now_secs()));
    let entry = (!sid.is_empty() && !canon.is_empty()).then(|| doc.get("sessions")?.get(sid)?.get("files")?.get(&canon)).flatten()?;
    if now.saturating_sub(entry["at"].as_u64().unwrap_or(0)) > 7200 { return None; }
    let (old_sha, old_snap) = (entry["sha256"].as_str()?.to_string(), entry["snapshot"].as_str().unwrap_or("").to_string());
    let (cur_sha, cur_snap) = read_hashed(&canon)?; if cur_sha == old_sha { return None; }
    let self_wrote = doc.get("writers").and_then(|w| w.get(&canon)).is_some_and(|w| w["session"].as_str() == Some(sid) && w["sha256"].as_str() == Some(cur_sha.as_str()));
    let s = sess_mut(&mut doc, sid, now); map_obj(s, "files").insert(canon.clone(), json!({"sha256": cur_sha, "snapshot": cur_snap, "at": now}));
    if let Some(ns) = s.get_mut("notices").and_then(Value::as_array_mut) { ns.retain(|n| !(n["path"].as_str() == Some(canon.as_str()) && n["new_sha256"].as_str() == Some(cur_sha.as_str()))); }
    map_obj(s, "delivered").insert(canon.clone(), json!(cur_sha)); save_doc(state_path, &mut doc, now);
    (!self_wrote).then(|| format!("[Hive read-set notice] {} changed since you read it (updated by peer session). Re-check before editing:\n{}", rel_display(&canon, folder), compact_diff(&old_snap, &cur_snap, MAX_DIFF.0, MAX_DIFF.1)))
}
pub fn record_after_write(state_path: &Path, writer_session: &str, folder: &str, raw_path: &str) {
    let (writer, canon) = (writer_session.trim(), resolve_path(raw_path, folder));
    let Some((new_sha, new_snap)) = (!writer.is_empty() && !canon.is_empty()).then(|| read_hashed(&canon)).flatten() else { return };
    let (mut doc, now) = (read_doc(state_path), now_secs()); prune_doc(&mut doc, now);
    let prev = |v: &Value| (v["sha256"].as_str() != Some(new_sha.as_str())).then(|| v["snapshot"].as_str()).flatten().map(String::from);
    let fallback = doc.get("sessions").and_then(|s| s.get(writer)).and_then(|s| s.get("files")).and_then(|f| f.get(&canon)).and_then(prev)
        .or_else(|| doc.get("writers").and_then(|w| w.get(&canon)).and_then(prev))
        .or_else(|| doc.get("sessions").and_then(Value::as_object).into_iter().flatten().filter_map(|(_, s)| s.get("files")?.get(&canon)).filter(|e| e["sha256"].as_str() != Some(new_sha.as_str())).max_by_key(|e| e["at"].as_u64().unwrap_or(0)).and_then(|e| e["snapshot"].as_str()).map(String::from)).unwrap_or_default();
    let rel = rel_display(&canon, folder);
    if let Some(ss) = doc.get_mut("sessions").and_then(Value::as_object_mut) {
        for (sid, sv) in ss.iter_mut() {
            if sid == writer || now.saturating_sub(sv["at"].as_u64().unwrap_or(0)) > 7200 { continue; }
            let Some(fe) = sv.get("files").and_then(|f| f.get(&canon)) else { continue };
            if fe["sha256"].as_str() == Some(new_sha.as_str()) || sv.get("delivered").and_then(|d| d.get(&canon)).and_then(Value::as_str) == Some(new_sha.as_str()) { continue; }
            let diff = compact_diff(fe["snapshot"].as_str().filter(|x| !x.is_empty()).unwrap_or(&fallback), &new_snap, MAX_DIFF.0, 1_000);
            let sm = sv.as_object_mut().unwrap(); if !sm.get("notices").is_some_and(Value::is_array) { sm.insert("notices".into(), json!([])); }
            let arr = sm.get_mut("notices").unwrap().as_array_mut().unwrap();
            if arr.iter().any(|n| n["path"].as_str() == Some(canon.as_str()) && n["new_sha256"].as_str() == Some(new_sha.as_str())) { continue; }
            arr.retain(|n| n["path"].as_str() != Some(canon.as_str())); arr.push(json!({"path": canon, "rel_path": rel, "new_sha256": new_sha, "writer_session": writer, "diff": diff, "at": now}));
        }
    }
    map_obj(sess_mut(&mut doc, writer, now), "files").insert(canon.clone(), json!({"sha256": new_sha, "snapshot": new_snap, "at": now}));
    obj_mut(&mut doc, "writers").insert(canon, json!({"session": writer, "sha256": new_sha, "snapshot": new_snap, "at": now})); save_doc(state_path, &mut doc, now);
}
pub fn drain_peer_notices(state_path: &Path, session: &str) -> Vec<String> {
    let sid = session.trim(); let (mut doc, now) = (read_doc(state_path), now_secs());
    if sid.is_empty() || doc.get("sessions").and_then(|s| s.get(sid)).and_then(|s| s.get("notices")).and_then(Value::as_array).is_none_or(|a| a.is_empty()) { return Vec::new(); }
    let s = doc["sessions"][sid].as_object_mut().unwrap(); let arr = s.get_mut("notices").and_then(Value::as_array_mut).unwrap();
    arr.retain(|n| now.saturating_sub(n["at"].as_u64().unwrap_or(0)) <= 7200);
    let popped: Vec<Value> = arr.drain(0..arr.len().min(3)).collect(); let deliv = map_obj(s, "delivered");
    let out: Vec<String> = popped.into_iter().map(|n| {
        let (path, sha) = (n["path"].as_str().unwrap_or(""), n["new_sha256"].as_str().unwrap_or(""));
        if !path.is_empty() && !sha.is_empty() { deliv.insert(path.into(), json!(sha)); }
        cap_chars(&format!("[Hive peer edit] {} updated by peer session `{}`:\n{}", n["rel_path"].as_str().filter(|x| !x.is_empty()).unwrap_or(path), n["writer_session"].as_str().unwrap_or("peer"), n["diff"].as_str().unwrap_or("")), 1_200)
    }).collect();
    if deliv.len() > 64 { for k in deliv.keys().take(deliv.len() - 64).cloned().collect::<Vec<_>>() { deliv.remove(&k); } }
    save_doc(state_path, &mut doc, now); out
}
pub fn record_contract(state_path: &Path, folder: &str, key: &str, summary: &str) {
    let (f, k, sum) = (canonical_folder(folder), key.trim(), summary.split_whitespace().collect::<Vec<_>>().join(" "));
    if f.is_empty() || k.is_empty() || sum.is_empty() { return; }
    let (mut doc, now) = (read_doc(state_path), now_secs());
    let arr = obj_mut(&mut doc, "contracts").entry(f).or_insert_with(|| json!([])).as_array_mut().unwrap();
    arr.retain(|e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= 14_400 && !e["key"].as_str().is_some_and(|ek| ek.eq_ignore_ascii_case(k)));
    arr.push(json!({"key": cap_chars(k, 80), "summary": cap_chars(&sum, 240), "at": now})); if arr.len() > 8 { arr.drain(0..arr.len() - 8); }
    save_doc(state_path, &mut doc, now);
}
pub fn format_contracts(state_path: &Path, folder: &str, max_chars: usize) -> String {
    let f = canonical_folder(folder); let (doc, now) = (read_doc(state_path), now_secs());
    let Some(arr) = (!f.is_empty() && max_chars > 0).then(|| doc.get("contracts")?.get(&f)?.as_array()).flatten() else { return String::new() };
    let (mut out, mut added) = (String::from("[Hive contracts]"), 0usize);
    for (k, s) in arr.iter().filter(|e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= 14_400).filter_map(|e| Some((e["key"].as_str()?.trim(), e["summary"].as_str()?.trim()))).filter(|(k, s)| !k.is_empty() && !s.is_empty()) {
        let line = format!("\n- {k}: {s}");
        if out.chars().count() + line.chars().count() <= max_chars { out.push_str(&line); added += 1; }
        else if added == 0 { let rem = max_chars.saturating_sub(out.chars().count() + 1); if rem > 3 { out.push('\n'); out.push_str(&cap_chars(&format!("- {k}: {s}"), rem)); added += 1; } break; } else { break; }
    }
    if added == 0 { String::new() } else { out }
}
fn tool_roots(e: &Value) -> [&Value; 5] { [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] }
fn tool_base(e: &Value) -> String {
    let t = e["tool_name"].as_str().or(e["toolName"].as_str()).or(e["toolCall"]["name"].as_str()).or(e["name"].as_str()).unwrap_or("");
    let raw = if t.to_ascii_lowercase().contains("mcp_tool") { tool_roots(e).into_iter().find_map(|o| o["ToolName"].as_str().or(o["tool_name"].as_str())).unwrap_or(t) } else { t };
    let low = raw.trim().to_ascii_lowercase(); let b = low.rsplit("__").next().unwrap_or(&low); b.rsplit(':').next().unwrap_or(b).rsplit('/').next().unwrap_or(b).into()
}
fn is_read_tool(b: &str) -> bool { matches!(b, "read_file" | "read" | "view_file" | "view_file_outline" | "view_code_item") }
fn is_write_tool(b: &str) -> bool { matches!(b, "edit_file" | "write_file" | "edit" | "write" | "multiedit" | "replace_file_content" | "multi_replace_file_content" | "apply_patch") }
fn extract_paths(e: &Value, base: &str, folder: &str) -> Vec<String> {
    if base == "apply_patch" { return e["tool_input"]["command"].as_str().unwrap_or("").lines().filter_map(|l| l.split_once(": ").filter(|(op, _)| matches!(*op, "*** Add File" | "*** Update File" | "*** Move to")).map(|(_, p)| resolve_path(p, folder))).filter(|p| !p.is_empty()).collect(); }
    let p = resolve_path(tool_roots(e).into_iter().filter_map(|o| ["Path", "path", "file_path", "AbsolutePath", "TargetFile", "target_file"].iter().find_map(|k| o[*k].as_str())).find(|s| !s.trim().is_empty()).unwrap_or(""), folder);
    if p.is_empty() { vec![] } else { vec![p] }
}
fn capture_contract(state_path: &Path, folder: &str, base: &str, e: &Value) {
    if folder.trim().is_empty() || !matches!(base, "objects" | "memory") { return; }
    for r in tool_roots(e) { for o in [r, &r["Arguments"], &r["arguments"]] {
        if base == "objects" && matches!(o["action"].as_str(), Some("put" | "update")) && o["kind"].as_str() == Some("contract") { let s = o["data"]["summary"].as_str().or(o["context"].as_str()).map(String::from).unwrap_or_else(|| if o["data"].is_object() { o["data"].to_string() } else { String::new() }); record_contract(state_path, folder, o["title"].as_str().or(o["data"]["key"].as_str()).unwrap_or(""), &s); return; }
        if base == "memory" && o["action"].as_str() == Some("save_profile") { if let Some(k) = o["key"].as_str().and_then(|k| k.strip_prefix("contract:")) { record_contract(state_path, folder, k, o["value"].as_str().unwrap_or("")); return; } }
    } }
}
pub fn on_pre_tool(state_path: &Path, session: &str, folder: &str, e: &Value, can_inject: bool) -> Vec<String> {
    if session.trim().is_empty() { return Vec::new(); }
    let (base, mut out) = (tool_base(e), Vec::new()); capture_contract(state_path, folder, &base, e);
    for p in extract_paths(e, &base, folder) { if is_read_tool(&base) { record_read(state_path, session, folder, &p); } else if can_inject && is_write_tool(&base) { if let Some(msg) = check_before_write(state_path, session, folder, &p) { out.push(msg); } } }
    if can_inject { out.extend(drain_peer_notices(state_path, session)); } out
}
pub fn on_post_tool(state_path: &Path, session: &str, folder: &str, e: &Value) -> Vec<String> {
    if session.trim().is_empty() { return Vec::new(); }
    let base = tool_base(e); capture_contract(state_path, folder, &base, e);
    for p in extract_paths(e, &base, folder) { if is_read_tool(&base) { record_read(state_path, session, folder, &p); } else if is_write_tool(&base) { record_after_write(state_path, session, folder, &p); } }
    drain_peer_notices(state_path, session)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_set_hashing_peer_invalidation_stale_write_and_contracts() {
        assert_eq!((sha256_hex(b"").as_str(), sha256_hex(b"abc").as_str()), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        let dir = std::env::temp_dir().join(format!("hive-rs-all-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (st, ds, f1, f2) = (dir.join("read-sets.json"), dir.to_string_lossy().to_string(), dir.join("api.rs"), dir.join("big.rs"));
        std::fs::write(&f1, "pub fn a() -> i32 {\n    1\n}\n").unwrap(); let (f1s, f2s) = (f1.to_string_lossy().to_string(), f2.to_string_lossy().to_string());
        assert!(on_pre_tool(&st, "sess-a", &ds, &json!({"tool_name":"Read","tool_input":{"file_path":&f1s}}), true).is_empty() && on_pre_tool(&st, "sess-b", &ds, &json!({"tool_name":"read_file","tool_input":{"Path":&f1s}}), true).is_empty());
        std::fs::write(&f1, "pub fn a() -> i32 {\n    42\n}\n").unwrap(); assert!(on_post_tool(&st, "sess-b", &ds, &json!({"tool_name":"Edit","tool_input":{"file_path":&f1s}})).is_empty());
        let n1 = drain_peer_notices(&st, "sess-a");
        assert!(n1.len() == 1 && n1[0].contains("api.rs") && n1[0].contains("-    1") && n1[0].contains("+    42") && n1[0].chars().count() <= 1_200 && drain_peer_notices(&st, "sess-a").is_empty());
        record_after_write(&st, "sess-b", &ds, &f1s); assert!(drain_peer_notices(&st, "sess-a").is_empty());
        std::fs::write(&f2, (0..80).map(|i| format!("let line_{i} = {i};\n")).collect::<String>()).unwrap(); record_read(&st, "sess-a", &ds, &f2s); assert!(check_before_write(&st, "sess-a", &ds, &f2s).is_none());
        std::fs::write(&f2, (0..80).map(|i| format!("let line_{i} = {};\n", if i < 60 { i + 100 } else { i })).collect::<String>()).unwrap(); record_after_write(&st, "sess-b", &ds, &f2s);
        assert!(on_pre_tool(&st, "sess-a", &ds, &json!({"tool_name":"edit_file","tool_input":{"Path":&f2s}}), false).is_empty()); let pre = on_pre_tool(&st, "sess-a", &ds, &json!({"tool_name":"edit_file","tool_input":{"Path":&f2s}}), true); let dp = pre[0].split_once('\n').unwrap().1;
        assert!(pre.len() == 1 && pre[0].starts_with("[Hive read-set notice] big.rs changed since you read it (updated by peer session). Re-check before editing:\n") && dp.lines().count() <= MAX_DIFF.0 && dp.chars().count() <= MAX_DIFF.1);
        assert!(on_pre_tool(&st, "sess-a", &ds, &json!({"tool_name":"edit_file","tool_input":{"Path":&f2s}}), true).is_empty() && check_before_write(&st, "sess-b", &ds, &f2s).is_none());
        std::fs::write(&f1, "pub fn a() -> i32 {\n    99\n}\n").unwrap(); assert!(check_before_write(&st, "sess-b", &ds, &f1s).is_some_and(|m| m.contains("+    99")) && check_before_write(&st, "sess-b", &ds, &f1s).is_none());
        let huge = dir.join("huge.txt"); std::fs::write(&huge, vec![b'a'; (MAX_FILE_BYTES + 10) as usize]).unwrap(); record_read(&st, "sess-a", &ds, &huge.to_string_lossy());
        assert!(read_doc(&st)["sessions"]["sess-a"]["files"].get(canonical_folder(&huge.to_string_lossy())).is_none());
        for i in 0..5 { let p = dir.join(format!("m{i}.rs")); let ps = p.to_string_lossy().to_string(); std::fs::write(&p, format!("v1 {i}\n")).unwrap(); record_read(&st, "r-cap", &ds, &ps); std::fs::write(&p, format!("v2 {i}\n")).unwrap(); record_after_write(&st, "w-cap", &ds, &ps); }
        assert_eq!((drain_peer_notices(&st, "r-cap").len(), drain_peer_notices(&st, "r-cap").len(), drain_peer_notices(&st, "r-cap").len()), (3, 2, 0));
        assert!(format_contracts(&st, &ds, 900).is_empty()); on_post_tool(&st, "sess-a", &ds, &json!({"tool_name":"objects","tool_input":{"action":"put","kind":"contract","title":"auth_v1","context":"Bearer token header"}})); assert!(format_contracts(&st, &ds, 900).contains("auth_v1: Bearer token header")); for i in 0..12 { record_contract(&st, &ds, &format!("api_{i}"), &format!("Endpoint /v1/{i} {}", "x".repeat(120))); }
        assert_eq!(read_doc(&st)["contracts"][canonical_folder(&ds)].as_array().unwrap().len(), 8);
        let (fc, tight) = (format_contracts(&st, &ds, 900), format_contracts(&st, &ds, 120));
        assert!(fc.starts_with("[Hive contracts]") && fc.chars().count() <= 900 && fc.contains("api_4") && tight.chars().count() <= 120 && tight.starts_with("[Hive contracts]"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
