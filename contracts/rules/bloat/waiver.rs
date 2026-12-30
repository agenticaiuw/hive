//! Pure-Rust SHA-256 fingerprinting and explicit `bloat_waiver` approval verification.

use std::path::Path;
use std::process::Command;

pub const BLOAT_WAIVER_MAX_AGE_MS: u64 = 24 * 3600 * 1000;

pub fn is_valid_approval_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty() && t.len() <= 128 && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

pub fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
    let (mut h, mut m) = ([0x6a09e667u32,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19], input.to_vec());
    m.push(0x80); while m.len() % 64 != 56 { m.push(0); } m.extend_from_slice(&(input.len() as u64).wrapping_mul(8).to_be_bytes());
    for c in m.chunks_exact(64) {
        let mut w = [0u32; 64]; for i in 0..16 { w[i] = u32::from_be_bytes([c[i*4], c[i*4+1], c[i*4+2], c[i*4+3]]); }
        for i in 16..64 { w[i] = w[i-16].wrapping_add(w[i-15].rotate_right(7)^w[i-15].rotate_right(18)^(w[i-15]>>3)).wrapping_add(w[i-7]).wrapping_add(w[i-2].rotate_right(17)^w[i-2].rotate_right(19)^(w[i-2]>>10)); }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 { let (t1, t2) = (hh.wrapping_add(e.rotate_right(6)^e.rotate_right(11)^e.rotate_right(25)).wrapping_add((e&f)^((!e)&g)).wrapping_add(K[i]).wrapping_add(w[i]), (a.rotate_right(2)^a.rotate_right(13)^a.rotate_right(22)).wrapping_add((a&b)^(a&c)^(b&c))); hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2); }
        for (s, x) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) { *s = s.wrapping_add(x); }
    }
    h.iter().map(|w| format!("{w:08x}")).collect()
}

pub fn staged_diff_fingerprint(folder: &str) -> Option<String> {
    let f = folder.trim();
    (!f.is_empty()).then(|| Command::new("git").args(["-C", f, "diff", "--cached", "--raw", "--no-abbrev"]).output().ok().filter(|o| o.status.success() && !o.stdout.is_empty()).map(|o| sha256_hex(&o.stdout))).flatten()
}

fn same_or_subdir(cand: &str, root: &str) -> bool {
    let norm = |s: &str| s.trim().replace('\\', "/").trim_end_matches('/').to_string();
    let ok = |c: &str, r: &str| !c.is_empty() && !r.is_empty() && (c.eq_ignore_ascii_case(r) || (c.len() > r.len() && c.is_char_boundary(r.len()) && c[..r.len()].eq_ignore_ascii_case(r) && c.as_bytes()[r.len()] == b'/'));
    let (cr, rr, cc, rc) = (norm(cand), norm(root), norm(&hive_protocol::canonical_folder(cand)), norm(&hive_protocol::canonical_folder(root)));
    ok(&cr, &rr) || ok(&cc, &rc) || ok(&cc, &rr) || ok(&cr, &rc)
}

fn has_scoped_token(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.to_ascii_lowercase(), needle.trim().to_ascii_lowercase());
    let (hb, mut off, id) = (h.as_bytes(), 0usize, |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    while n.len() >= 2 {
        let Some(pos) = h[off..].find(&n) else { break };
        let (s, e) = (off + pos, off + pos + n.len());
        if (s == 0 || !id(hb[s - 1])) && (e == hb.len() || !id(hb[e])) { return true; }
        off = s + 1;
    }
    false
}

fn explicit_waiver_fingerprint(blob: &str) -> Option<String> {
    let low = blob.to_ascii_lowercase();
    for key in ["staged_fingerprint", "staged_sha256", "fingerprint"] {
        let mut off = 0;
        while let Some(pos) = low[off..].find(key) {
            let after = low[off + pos + key.len()..].trim_start();
            if let Some(rest) = after.strip_prefix(':').or_else(|| after.strip_prefix('=')) {
                let tok: String = rest.trim_start().trim_start_matches(['"', '\'', '`']).chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if tok.len() >= 12 { return Some(tok); }
            }
            off += pos + key.len();
        }
    }
    None
}

fn git_origin_repo_name(repo_root: &str) -> String {
    let r = repo_root.trim();
    if r.is_empty() { return String::new(); }
    let Ok(o) = Command::new("git").args(["-C", r, "remote", "get-url", "origin"]).output() else { return String::new(); };
    if !o.status.success() { return String::new(); }
    let url = String::from_utf8_lossy(&o.stdout).trim().trim_end_matches('/').to_string();
    let tail = url.rsplit(['/', ':']).next().unwrap_or("").trim();
    tail.strip_suffix(".git").unwrap_or(tail).trim().to_string()
}

pub fn verify_bloat_waiver_approval(approval: &serde_json::Value, expected_id: Option<&str>, folder: &str, staged_fingerprint: Option<&str>, now_ms: u64) -> Result<(), String> {
    if !approval.is_object() { return Err("approval record must be a JSON object".into()); }
    let s = |k: &str| approval[k].as_str().map(str::trim).unwrap_or("");
    let (aid, status, action) = (s("id"), s("status"), s("action"));
    if aid.is_empty() { return Err("approval record is missing an id".into()); }
    if let Some(exp) = expected_id.map(str::trim).filter(|v| !v.is_empty()) { if aid != exp { return Err(format!("approval id `{aid}` does not match requested `{exp}`")); } }
    if approval["always_allowed"] == true { return Err("bloat_waiver requires explicit owner approval (never auto-allowed)".into()); }
    if !status.eq_ignore_ascii_case("approved") { return Err(format!("approval status is `{status}` (must be `approved`)")); }
    if action != "bloat_waiver" { return Err(format!("approval action is `{action}` (must be `bloat_waiver`)")); }
    let ts_ms = ["decided_at", "resolved_at", "updated_at", "updated", "at"].iter().find_map(|k| approval.get(*k)?.as_u64().filter(|&n| n > 0).map(|v| if v < 100_000_000_000 { v.saturating_mul(1000) } else { v })).ok_or_else(|| "approval is missing a valid decision timestamp".to_string())?;
    if now_ms > 0 && ts_ms > now_ms.saturating_add(300_000) { return Err("approval timestamp is in the future".into()); }
    if now_ms > 0 && now_ms.saturating_sub(ts_ms) > BLOAT_WAIVER_MAX_AGE_MS { return Err("bloat_waiver approval expired (>24h old)".into()); }
    let f = folder.trim();
    let repo_root = (!f.is_empty()).then(|| Command::new("git").args(["-C", f, "rev-parse", "--show-toplevel"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())).flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| f.to_string());
    let base = |p: &str| Path::new(p.trim_end_matches(&['/', '\\'][..])).file_name().and_then(|n| n.to_str()).unwrap_or("").trim().to_string();
    let ((rn, fn_, on), (af, ap)) = ((base(&repo_root), base(f), git_origin_repo_name(&repo_root)), (s("folder"), s("project")));
    let f_ok = !af.is_empty() && (same_or_subdir(af, &repo_root) || same_or_subdir(af, f));
    if !af.is_empty() && !f_ok { return Err(format!("approval folder `{af}` does not match repository `{repo_root}`")); }
    let p_ok = !ap.is_empty() && ((!rn.is_empty() && ap.eq_ignore_ascii_case(&rn)) || (!fn_.is_empty() && ap.eq_ignore_ascii_case(&fn_)) || (!on.is_empty() && ap.eq_ignore_ascii_case(&on)));
    if !ap.is_empty() && !p_ok { return Err(format!("approval project `{ap}` does not match repository `{rn}`")); }
    let (blob, fp_norm) = (format!("{}\n{}", s("summary"), s("detail")), staged_fingerprint.map(str::trim).filter(|v| v.len() >= 12));
    let fp_eq = |c: &str| fp_norm.is_some_and(|fp| c.len() >= 12 && (fp.eq_ignore_ascii_case(c) || fp.to_ascii_lowercase().starts_with(&c.to_ascii_lowercase())));
    let explicit_fp = explicit_waiver_fingerprint(&blob);
    if explicit_fp.as_deref().is_some_and(|e| !fp_eq(e)) { return Err("approval staged diff fingerprint does not match current staged changes".into()); }
    let fp_bound = fp_norm.is_some_and(|fp| fp_eq(s("payload_hash")) || has_scoped_token(&blob, fp) || explicit_fp.as_deref().is_some_and(fp_eq));
    if !(fp_bound || f_ok || p_ok || [repo_root.as_str(), f, &rn, &fn_, &on].into_iter().any(|tok| !tok.is_empty() && has_scoped_token(&blob, tok))) { return Err("approval is not bound to this repository or staged diff scope".into()); }
    Ok(())
}
