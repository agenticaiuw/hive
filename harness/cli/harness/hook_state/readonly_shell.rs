//! Pure read-only shell command classifier for PreToolUse gating exemptions.

fn split_ro_shell_segments(cmd: &str) -> Option<Vec<Vec<String>>> {
    let (mut segs, mut cur, mut tok, mut q) = (Vec::new(), Vec::new(), String::new(), None::<char>);
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut cs = joined.chars().peekable();
    while let Some(c) = cs.next() {
        if let Some(qc) = q {
            if qc == '"' && (c == '`' || (c == '$' && cs.peek() == Some(&'('))) { return None; }
            if c == '\\' && qc == '"' { if let Some(n) = cs.next() { tok.push(n); } } else if c == qc { q = None; } else { tok.push(c); }
            continue;
        }
        match c {
            '\'' | '"' => q = Some(c),
            '`' => return None,
            '$' if cs.peek() == Some(&'(') => return None,
            '<' if cs.peek() == Some(&'<') => { cs.next(); if cs.peek() != Some(&'<') { return None; } tok.push_str("<<<"); }
            '\\' => if let Some(n) = cs.next() { tok.push(n); },
            '#' if tok.is_empty() => while cs.next().is_some_and(|n| n != '\n') {},
            ';' | '\n' | '&' | '|' => {
                if !tok.is_empty() { cur.push(std::mem::take(&mut tok)); }
                if matches!(c, '&' | '|') && cs.peek() == Some(&c) { cs.next(); } else if c == '&' { return None; }
                if !cur.is_empty() { segs.push(std::mem::take(&mut cur)); }
            }
            x if x.is_whitespace() => if !tok.is_empty() { cur.push(std::mem::take(&mut tok)); },
            _ => tok.push(c),
        }
    }
    if q.is_some() { return None; }
    if !tok.is_empty() { cur.push(tok); }
    if !cur.is_empty() { segs.push(cur); }
    Some(segs)
}

fn is_ro_python_snippet(code: &str) -> bool {
    let low = code.to_ascii_lowercase();
    if low.trim().is_empty() || [".write(", ".writelines(", ".unlink(", ".rmdir(", ".mkdir(", ".makedirs(", ".rename(", ".replace(", ".symlink_to(", ".chmod(", ".chown(", ".touch(", ".truncate(", ".dump(", ".to_csv(", ".to_parquet(", "shutil.", "os.remove", "os.unlink", "os.rmdir", "os.rename", "os.replace", "os.system", "os.popen", "os.exec", "os.spawn", "os.mkdir", "os.makedirs", "subprocess.", "pty.", "requests.post", "requests.put", "requests.delete", "requests.patch", "write_text(", "write_bytes(", "namedtemporaryfile", "mkstemp"].iter().any(|m| low.contains(m)) { return false; }
    if low.contains("sqlite3") && ["insert ", "update ", "delete ", "drop ", "alter ", "create ", "replace "].iter().any(|k| low.contains(k)) { return false; }
    let mut pos = 0;
    while let Some(rel) = low[pos..].find("open(") {
        let call = low[pos + rel + 5..].split(')').next().unwrap_or("");
        if ["'w", "\"w", "'a", "\"a", "'x", "\"x", "+'", "+\"", "mode='w", "mode=\"w", "mode='a", "mode=\"a", "mode='x", "mode=\"x"].iter().any(|m| call.contains(m)) { return false; }
        pos += rel + 5;
    }
    true
}

/// Returns true when every chained/piped segment in `cmd` is a pure read-only inspection command.
pub fn is_read_only_shell_cmd(cmd: &str) -> bool {
    let Some(segs) = split_ro_shell_segments(cmd).filter(|s| !s.is_empty()) else { return false };
    for seg in segs {
        let (mut clean, mut i) = (Vec::new(), 0usize);
        while i < seg.len() {
            let t = seg[i].as_str();
            if matches!(t, "2>&1" | "1>&2" | ">&2" | ">/dev/null" | "1>/dev/null" | "2>/dev/null" | "&>/dev/null" | ">>/dev/null" | "2>>/dev/null") { i += 1; continue; }
            if matches!(t, ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>") { if seg.get(i + 1).map(String::as_str) == Some("/dev/null") { i += 2; continue; } return false; }
            if t.starts_with('>') || t.starts_with("1>") || t.starts_with("2>") || t.starts_with("&>") { return false; }
            clean.push(seg[i].clone()); i += 1;
        }
        let mut idx = 0usize;
        while idx < clean.len() {
            let tok = clean[idx].as_str();
            if tok.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) { idx += 1; continue; }
            if matches!(tok.to_ascii_lowercase().as_str(), "env" | "command" | "time" | "nice" | "nohup") { idx += 1; while idx < clean.len() && clean[idx].starts_with('-') { idx += 1; } continue; }
            break;
        }
        let Some(head) = clean.get(idx) else { continue };
        let (base, rest) = (head.rsplit('/').next().unwrap_or(head).to_ascii_lowercase(), &clean[idx + 1..]);
        let ok = match base.as_str() {
            "echo"|"printf"|"true"|"false"|"pwd"|"cd"|"ls"|"ll"|"la"|"dir"|"tree"|"stat"|"file"|"readlink"|"realpath"|"basename"|"dirname"|"which"|"whereis"|"type"|"whoami"|"id"|"uname"|"hostname"|"date"|"env"|"printenv"|"cat"|"head"|"tail"|"less"|"more"|"bat"|"nl"|"tac"|"rev"|"grep"|"egrep"|"fgrep"|"rg"|"ag"|"ack"|"wc"|"uniq"|"cut"|"tr"|"diff"|"cmp"|"comm"|"du"|"df"|"ps"|"pgrep"|"lsof"|"uptime"|"free"|"vm_stat"|"sw_vers"|"shasum"|"sha256sum"|"md5"|"md5sum"|"cksum"|"jq" => true,
            "sort" => !rest.iter().any(|a| a == "-o" || a.starts_with("--output")),
            "sysctl" => !rest.iter().any(|a| a.starts_with("-w")),
            "sed" => !rest.iter().any(|a| a.starts_with("-i") || a.starts_with("--in-place")),
            "awk" => !rest.iter().any(|a| { let l = a.to_ascii_lowercase(); l.contains("system(") || l.contains('>') }),
            "find" => !rest.iter().any(|a| matches!(a.to_ascii_lowercase().as_str(), "-delete"|"-exec"|"-execdir"|"-ok"|"-okdir"|"-fls"|"-fprint"|"-fprintf")),
            "codesign" => rest.iter().any(|a| matches!(a.as_str(), "-d"|"-dv"|"-v"|"--verify"|"--display")) && !rest.iter().any(|a| matches!(a.as_str(), "-s"|"--sign"|"--remove-signature")),
            "sqlite3" => rest.iter().any(|a| a == "-readonly") || rest.iter().filter(|a| !a.starts_with('-')).nth(1).is_some_and(|q| ["select","pragma","explain",".schema",".tables",".dump"].iter().any(|p| q.trim_start().to_ascii_lowercase().starts_with(p))),
            "git" => {
                let mut j = 0;
                while j < rest.len() { if matches!(rest[j].as_str(), "-C"|"-c"|"--git-dir"|"--work-tree"|"--namespace"|"--super-prefix"|"--config-env") { j += 2; } else if rest[j].starts_with('-') { j += 1; } else { break; } }
                let (sub, args) = (rest.get(j).map(|s| s.to_ascii_lowercase()).unwrap_or_default(), rest.get(j + 1..).unwrap_or(&[]));
                match sub.as_str() {
                    "status"|"diff"|"log"|"show"|"rev-parse"|"ls-files"|"ls-tree"|"cat-file"|"blame"|"annotate"|"describe"|"shortlog"|"grep"|"fetch"|"for-each-ref"|"show-ref"|"name-rev"|"merge-base"|"check-ignore"|"count-objects"|"verify-commit"|"verify-tag" => true,
                    "branch" => !args.iter().any(|a| matches!(a.as_str(), "-d"|"-D"|"-m"|"-M"|"-c"|"-C"|"--delete"|"--move"|"--copy"|"--set-upstream-to"|"--unset-upstream"|"--edit-description") || !a.starts_with('-')),
                    "tag" => args.is_empty() || args.iter().any(|a| matches!(a.as_str(), "-l"|"--list")),
                    "remote" => args.first().is_none_or(|a| matches!(a.as_str(), "-v"|"--verbose"|"show")),
                    "stash" => args.first().is_some_and(|a| matches!(a.as_str(), "list"|"show")),
                    "config" => args.iter().any(|a| matches!(a.as_str(), "-l"|"--list"|"--get"|"--get-all")),
                    "reflog" => args.first().is_none_or(|a| a == "show" || a.starts_with('-')),
                    _ => false,
                }
            }
            "gh" => {
                let subs: Vec<&str> = rest.iter().map(String::as_str).filter(|a| !a.starts_with('-')).take(2).collect();
                match (subs.first().copied().unwrap_or(""), subs.get(1).copied().unwrap_or("")) {
                    ("run","list"|"view"|"watch")|("pr","list"|"view"|"status"|"diff"|"checks")|("issue","list"|"view"|"status")|("repo","view"|"list")|("release","list"|"view")|("workflow","list"|"view")|("auth","status")|("status"|"search",_) => true,
                    ("api",_) => !rest.iter().enumerate().any(|(k, a)| matches!(a.as_str(), "-f"|"-F"|"--field"|"--raw-field"|"--input") || (matches!(a.as_str(), "-X"|"--method") && rest.get(k + 1).is_some_and(|m| !m.eq_ignore_ascii_case("GET"))) || a.strip_prefix("--method=").is_some_and(|m| !m.eq_ignore_ascii_case("GET"))),
                    _ => false,
                }
            }
            "python"|"python3" => rest == ["--version"] || rest == ["-V"] || (rest.len() >= 2 && rest[0] == "-m" && rest[1] == "json.tool") || rest.iter().position(|a| a == "-c").is_some_and(|ci| rest[..ci].iter().all(|a| a.starts_with('-')) && rest.get(ci + 1).is_some_and(|c| is_ro_python_snippet(c))),
            _ => false,
        };
        if !ok { return false; }
    }
    true
}
