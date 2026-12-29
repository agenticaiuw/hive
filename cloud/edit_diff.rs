//! Shared edit-step unified diff & +added/-removed line count extraction.
use crate::short;
use serde_json::{json, Map, Value};

const MAX_DIFF: usize = 16 * 1024;
const OLD_K: &[&str] = &["Target", "old_string", "TargetContent", "old_content", "old_source", "target"];
const NEW_K: &[&str] = &["Replacement", "new_string", "ReplacementContent", "Content", "content", "CodeContent", "code_content", "new_source", "new_content", "replacement"];
const PATH_K: &[&str] = &["Path", "path", "file_path", "TargetFile", "AbsolutePath", "notebook_path", "file"];
const MULTI_K: &[&str] = &["Edits", "edits", "ReplacementChunks", "replacement_chunks", "chunks"];

pub fn is_edit_tool(raw: &str) -> bool {
    let t = raw.trim().to_ascii_lowercase(); let leaf = t.rsplit([':', '/', '.']).next().unwrap_or(&t);
    matches!(leaf.rsplit("__").next().unwrap_or(leaf), "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "mac_put_file" | "windows_put_file" | "vm_put_file" | "patch_file" | "create_file" | "update_file" | "file_change")
}
pub fn decode_json_args(raw: &Value) -> Value {
    let dec = |v: &Value| v.as_str().and_then(|s| { let t = s.trim(); ((t.len() >= 2 && t.starts_with('"') && t.ends_with('"')) || (t.starts_with('[') && t.ends_with(']')) || (t.starts_with('{') && t.ends_with('}'))).then(|| serde_json::from_str::<Value>(t).ok()).flatten() }).unwrap_or_else(|| v.clone());
    match raw { Value::String(_) => dec(raw), Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), dec(v))).collect()), _ => raw.clone() }
}
fn cap_diff(mut d: String) -> String { if d.len() <= MAX_DIFF { return d; } let mut e = MAX_DIFF; while e > 0 && !d.is_char_boundary(e) { e -= 1; } d.truncate(e); d.push_str("\n... (diff truncated)"); d }
pub fn count_diff_lines(raw: &str) -> (usize, usize) { raw.lines().fold((0, 0), |(a, r), l| if ["+++", "---", "*** ", "diff --git ", "index ", "@@", "\\ No newline"].iter().any(|p| l.starts_with(p)) { (a, r) } else { (a + usize::from(l.starts_with('+')), r + usize::from(l.starts_with('-'))) }) }
fn is_patch(s: &str) -> bool { ["*** Begin Patch", "\n@@ ", "\n+++ ", "diff --git "].iter().any(|p| s.contains(p)) || s.starts_with("@@ ") || s.starts_with("--- ") }
fn uint_pref(s: &str) -> Option<(usize, &str)> { let n = s.bytes().take_while(u8::is_ascii_digit).count(); (n > 0).then(|| s[..n].parse().ok().map(|v| (v, &s[n..]))).flatten() }
pub fn parse_output_counts(text: &str) -> (usize, usize) {
    let tr = text.trim(); if tr.is_empty() { return (0, 0); }
    if is_patch(tr) { let dc = count_diff_lines(tr); if dc.0 > 0 || dc.1 > 0 { return dc; } }
    let bs = tr.as_bytes();
    for i in 0..bs.len() {
        if bs[i] == b'+' && (i == 0 || matches!(bs[i - 1], b'(' | b' ' | b'\t' | b',')) {
            if let Some((a, rest)) = uint_pref(&tr[i + 1..]) {
                if let Some((r, end)) = rest.trim_start_matches([' ', '/', ',']).strip_prefix('-').and_then(uint_pref) { if ["", ")", "line", ","].iter().any(|p| end.trim_start().starts_with(p) || (p.is_empty() && end.trim_start().is_empty())) { return (a, r); } }
                if i > 0 && bs[i - 1] == b'(' && (rest.trim_start().starts_with(')') || rest.trim_start().starts_with("line")) { return (a, 0); }
            }
        }
    }
    let low = tr.to_ascii_lowercase(); let st = |kw: &str| low.find(kw).and_then(|p| low[..p].trim_end().chars().rev().take_while(|c| c.is_ascii_digit()).collect::<String>().chars().rev().collect::<String>().parse::<usize>().ok()).unwrap_or(0);
    (st(" insertion"), st(" deletion"))
}
fn format_hunk(old_s: &str, new_s: &str, out: &mut String) -> (usize, usize) {
    let (ol, nl): (Vec<&str>, Vec<&str>) = (old_s.lines().collect(), new_s.lines().collect());
    let (mut pre, mut suf) = (0, 0); while pre < ol.len() && pre < nl.len() && ol[pre] == nl[pre] { pre += 1; } while pre + suf < ol.len() && pre + suf < nl.len() && ol[ol.len() - 1 - suf] == nl[nl.len() - 1 - suf] { suf += 1; }
    let (rem, add) = (ol.len().saturating_sub(pre + suf), nl.len().saturating_sub(pre + suf)); if rem == 0 && add == 0 { return (0, 0); }
    let (cp, oe, ne, cs) = (pre.saturating_sub(3), ol.len() - suf, nl.len() - suf, suf.min(3));
    out.push_str(&format!("@@ -{},{} +{},{} @@\n", cp + 1, (oe - cp) + cs, cp + 1, (ne - cp) + cs));
    for (p, sl) in [(' ', &ol[cp..pre]), ('-', &ol[pre..oe]), ('+', &nl[pre..ne]), (' ', &ol[oe..oe + cs])] { for l in sl { out.push(p); out.push_str(l); out.push('\n'); } }
    (add, rem)
}
fn pick_s<'a>(v: &'a Value, ks: &[&str]) -> &'a str { ks.iter().filter_map(|k| v[*k].as_str()).find(|x| !x.is_empty()).unwrap_or("") }
fn pick_n(v: &Value, ks: &[&str]) -> usize { ks.iter().filter_map(|k| v[*k].as_u64()).find(|n| *n > 0).map_or(0, |n| n as usize) }
fn patch_path(raw: &str) -> Option<String> { raw.lines().find_map(|l| ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "+++ b/", "+++ "].iter().find_map(|p| l.strip_prefix(p).map(str::trim).filter(|x| !x.is_empty() && *x != "/dev/null").map(String::from))) }
pub fn extract_edit_path(v: &Value) -> String {
    let direct = pick_s(v, PATH_K).trim(); if !direct.is_empty() { return direct.into(); }
    for nk in ["arguments", "args", "parameters"] { if let Some(sub) = v.get(nk).filter(|x| !x.is_null()) { let dec = decode_json_args(sub); let p = pick_s(&dec, PATH_K).trim(); if !p.is_empty() { return p.into(); } else if let Some(s) = ["diff", "patch", "unified_diff", "input"].iter().filter_map(|k| dec[*k].as_str()).find_map(patch_path) { return s; } } }
    v["changes"].as_array().and_then(|a| a.first()).and_then(|c| c["path"].as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from).or_else(|| ["diff", "patch", "unified_diff", "input"].iter().filter_map(|k| v[*k].as_str()).find_map(patch_path)).unwrap_or_default()
}
fn extract_one(path: &str, raw: &Value, is_create: bool) -> (String, usize, usize) {
    let v = decode_json_args(raw); let (ea, er) = (pick_n(&v, &["added", "lines_added", "additions"]), pick_n(&v, &["removed", "lines_removed", "deletions"]));
    let pick_c = |a, r| if ea > 0 || er > 0 { (ea, er) } else { (a, r) };
    if let Some(d) = ["diff", "patch", "unified_diff"].iter().filter_map(|k| v[*k].as_str()).find(|s| !s.trim().is_empty()).or_else(|| v["input"].as_str().filter(|s| is_patch(s))) { let (da, dr) = count_diff_lines(d); let (a, r) = pick_c(da, dr); return (cap_diff(d.into()), a, r); }
    if let Some(arr) = v["changes"].as_array().filter(|a| !a.is_empty()) { let (mut ps, mut ta, mut tr) = (Vec::new(), 0, 0); for ch in arr { let cp = pick_s(ch, PATH_K); let (d, a, r) = extract_one(if cp.is_empty() { path } else { cp }, ch, matches!(ch["kind"].as_str().unwrap_or("").to_ascii_lowercase().as_str(), "add" | "create" | "created")); if !d.is_empty() { ps.push(d); } ta += a; tr += r; } if !ps.is_empty() || ta > 0 || tr > 0 { let (a, r) = pick_c(ta, tr); return (if ps.is_empty() { String::new() } else { cap_diff(ps.join("\n")) }, a, r); } }
    let hp = { let p = path.trim().trim_start_matches("./"); if p.is_empty() { "file" } else { p } };
    for mk in MULTI_K {
        let items: Option<Vec<Value>> = match &v[*mk] { Value::Array(a) => Some(a.clone()), Value::String(s) if s.trim_start().starts_with('[') => serde_json::from_str(s.trim()).ok(), _ => None };
        if let Some(arr) = items.filter(|a| !a.is_empty()) { let (mut hs, mut ta, mut tr) = (String::new(), 0, 0); for e in &arr { let (da, dr) = format_hunk(pick_s(e, OLD_K), pick_s(e, NEW_K), &mut hs); ta += da; tr += dr; } if !hs.is_empty() || ea > 0 || er > 0 { let (a, r) = pick_c(ta, tr); return (if hs.is_empty() { String::new() } else { cap_diff(format!("--- a/{hp}\n+++ b/{hp}\n{hs}")) }, a, r); } }
    }
    let (old_s, new_s, mut hs) = (pick_s(&v, OLD_K), pick_s(&v, NEW_K), String::new()); let (da, dr) = format_hunk(old_s, new_s, &mut hs);
    if !hs.is_empty() { let (a, r) = pick_c(da, dr); return (cap_diff(format!("--- {}\n+++ b/{hp}\n{hs}", if is_create && old_s.is_empty() { "/dev/null".into() } else { format!("a/{hp}") })), a, r); }
    (String::new(), ea, er)
}
pub fn extract_edit_diff_and_counts(path: &str, v: &Value, is_create: bool, output_hint: &str) -> (String, usize, usize) {
    let (mut diff, mut add, mut rem) = extract_one(path, v, is_create);
    for nk in ["arguments", "args", "parameters", "result", "tool_info"] {
        if !diff.is_empty() && (add > 0 || rem > 0) { break; }
        if let Some(sub) = v.get(nk).filter(|x| !x.is_null()) {
            let (sd, sa, sr) = extract_one(path, sub, is_create);
            if diff.is_empty() && !sd.is_empty() { diff = sd; }
            if add == 0 && rem == 0 && (sa > 0 || sr > 0) { add = sa; rem = sr; }
        }
    }
    if add == 0 && rem == 0 { for h in [output_hint, v["output"].as_str().unwrap_or(""), v["summary"].as_str().unwrap_or("")] { let (oa, or) = parse_output_counts(h); if oa > 0 || or > 0 { add = oa; rem = or; break; } } }
    (diff, add, rem)
}
pub fn compact_edit_tool_json(name: &str, raw_args: &Value) -> String {
    let (dec, low) = (decode_json_args(raw_args), name.to_ascii_lowercase()); let path = extract_edit_path(&dec);
    let (diff, add, rem) = extract_edit_diff_and_counts(&path, &dec, low.starts_with("write") || low.ends_with("_put_file") || low == "create_file", "");
    let (mut sm, mut ob) = (Map::new(), Map::new());
    if !path.is_empty() { let p = short(&path, 260); sm.insert("Path".into(), json!(&p)); ob.insert("path".into(), json!(p)); }
    if add > 0 || rem > 0 { sm.insert("added".into(), json!(add)); sm.insert("removed".into(), json!(rem)); ob.insert("added".into(), json!(add)); ob.insert("removed".into(), json!(rem)); }
    if !diff.is_empty() { sm.insert("diff".into(), json!(&diff)); ob.insert("diff".into(), json!(diff)); }
    ob.insert("tool".into(), json!(name)); ob.insert("arguments".into(), Value::Object(sm)); Value::Object(ob).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_counts_across_all_edit_formats() {
        let (d1, a1, r1) = extract_edit_diff_and_counts("output/build_demo.py", &json!({"Path": "output/build_demo.py", "Target": "ctx\nold1\nold2\nend", "Replacement": "ctx\nnew1\nnew2\nnew3\nend"}), false, "");
        assert_eq!((a1, r1, d1.contains("+new3") && d1.contains("-old2")), (3, 2, true));
        assert_eq!(extract_edit_diff_and_counts("output/build_demo.py", &json!({"Edits": [{"Target": "a", "Replacement": "b\nc"}, {"Target": "x\ny", "Replacement": "z"}]}), false, "").1, 3);
        assert_eq!(extract_edit_diff_and_counts("output/build_demo.py", &json!({"Path": "output/build_demo.py", "Content": "l1\nl2\nl3\nl4\n"}), true, "").1, 4);
        assert_eq!(extract_edit_diff_and_counts("output/build_demo.py", &json!({"TargetFile": "output/build_demo.py", "ReplacementChunks": [{"TargetContent": "old_a", "ReplacementContent": "new_a\nnew_b"}]}), false, "").1, 2);
        let pv = json!({"input": "*** Begin Patch\n*** Update File: output/build_demo.py\n@@\n ctx\n-old\n+new1\n+new2\n*** End Patch"});
        assert_eq!((extract_edit_path(&pv), extract_edit_diff_and_counts("output/build_demo.py", &pv, false, "").1, extract_edit_diff_and_counts("output/build_demo.py", &pv, false, "").2), ("output/build_demo.py".into(), 2, 1));
        assert_eq!(extract_edit_diff_and_counts("output/build_demo.py", &json!({"changes": [{"path": "output/build_demo.py", "diff": "@@ -1 +1,2 @@\n-old\n+new1\n+new2\n"}]}), false, "").1, 2);
        assert_eq!(extract_edit_diff_and_counts("output/build_demo.py", &json!({}), false, "Made 1 replacement in output/build_demo.py (+14/-3 lines)."), (String::new(), 14, 3));
        let parsed: Value = serde_json::from_str(&compact_edit_tool_json("edit_file", &json!({"Path": "\"output/build_demo.py\"", "Edits": "[{\"Target\":\"old\",\"Replacement\":\"n1\\nn2\\nn3\"}]"}))).unwrap();
        assert_eq!((parsed["path"].as_str(), parsed["added"].as_u64(), parsed["removed"].as_u64()), (Some("output/build_demo.py"), Some(3), Some(1)));
    }
}
