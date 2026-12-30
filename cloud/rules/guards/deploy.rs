use super::shell_parse::{is_readonly_inspect_seg, join_shell_path, seg_head_with_vars, shell_segments, update_cwd};
use std::collections::{HashMap, HashSet};

fn cmd_base_name(tok: &str) -> String {
    let t = tok.trim_matches(&['(', ')'][..]).to_ascii_lowercase();
    let b = t.rsplit(&['/', '\\'][..]).next().unwrap_or(t.as_str());
    let b = b.strip_suffix(".exe").or_else(|| b.strip_suffix(".cmd")).or_else(|| b.strip_suffix(".bat")).unwrap_or(b);
    b.split_once('@').filter(|(p, v)| !p.is_empty() && !v.is_empty()).map_or(b, |(p, _)| p).to_string()
}

fn strip_shell_redirects(rest: &[String]) -> Vec<String> {
    let (mut out, mut skip) = (Vec::with_capacity(rest.len()), false);
    for tok in rest {
        if skip { skip = false; continue; }
        if matches!(tok.as_str(), ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>" | "<") { skip = true; continue; }
        if tok.starts_with("2>") || tok.starts_with("1>") || tok.starts_with("&>") || tok.starts_with(['>', '<']) { continue; }
        out.push(tok.clone());
    }
    if let Some(last) = out.last_mut() { *last = last.trim_end_matches(')').to_string(); }
    out
}

pub(in crate::rules) fn is_non_prod_name(val: &str) -> bool {
    let raw = val.trim().trim_matches(&['"', '\''][..]).to_ascii_lowercase();
    let v = raw.strip_suffix(".workers.dev").or_else(|| raw.strip_suffix(".pages.dev")).unwrap_or(&raw);
    !v.is_empty() && v.split(|c: char| !c.is_ascii_alphanumeric()).any(|p| matches!(p, "staging"|"stage"|"stg"|"preview"|"dev"|"development"|"canary"|"test"|"testing"|"local"|"sandbox"|"qa"))
}

pub(in crate::rules) fn flag_value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    let (mut found, mut i) = (None, 0usize);
    while i < args.len() && args[i] != "--" {
        let (a, low) = (args[i].as_str(), args[i].to_ascii_lowercase());
        for &n in names {
            if low == n { if let Some(v) = args.get(i + 1) { found = Some(v.as_str()); i += 1; } break; }
            if low.strip_prefix(n).is_some_and(|r| r.starts_with('=')) { found = Some(&a[n.len() + 1..]); break; }
        }
        i += 1;
    }
    found
}

pub(in crate::rules) fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().take_while(|a| a.as_str() != "--").any(|a| { let l = a.to_ascii_lowercase(); names.iter().any(|n| l == *n) })
}

fn is_dry_run_args(args: &[String]) -> bool { has_flag(args, &["--dry-run", "--dry-run=true", "--dry-run=1"]) }

fn next_pos_idx(args: &[String], mut i: usize, val_flags: &[&str], dd: &mut bool) -> Option<usize> {
    while i < args.len() {
        let a = args[i].as_str();
        if !*dd && a == "--" { *dd = true; i += 1; continue; }
        if !*dd && a.starts_with('-') { let l = a.to_ascii_lowercase(); i += if !l.contains('=') && val_flags.iter().any(|f| l == *f) { 2 } else { 1 }; continue; }
        return Some(i);
    }
    None
}

fn skip_flags_to_cmd(args: &[String], val_flags: &[&str]) -> Option<usize> { let mut dd = false; next_pos_idx(args, 0, val_flags, &mut dd) }

fn positional_args<'a>(args: &'a [String], val_flags: &[&str]) -> Vec<&'a str> {
    let (mut out, mut i, mut dd) = (Vec::new(), 0usize, false);
    while let Some(p) = next_pos_idx(args, i, val_flags, &mut dd) { out.push(args[p].as_str()); i = p + 1; }
    out
}

fn is_prod_deploy_script(script: &str) -> bool {
    let low = script.trim().to_ascii_lowercase();
    if low.is_empty() || low.contains(['/', '\\', '.']) { return false; }
    let parts: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect();
    parts.contains(&"deploy") && !is_non_prod_name(&low) && !parts.iter().any(|p| matches!(*p, "dry"|"check"|"status"|"list"|"verify"|"plan"|"build"))
}

fn script_args_exempt(args: &[String]) -> bool {
    let flat: Vec<String> = args.iter().filter(|a| a.as_str() != "--").cloned().collect();
    is_dry_run_args(&flat) || flag_value(&flat, &["--env", "-e", "--environment", "--branch", "-b"]).is_some_and(is_non_prod_name)
}

fn extract_shell_c_arg(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        let t = args[i].as_str();
        if matches!(t, "-o" | "+o") { i += 2; continue; }
        if t.starts_with('-') && !t.starts_with("--") && t[1..].contains('c') { return args.get(i + 1).map(String::as_str); }
        if t.starts_with('-') { i += 1; continue; } else { break; }
    }
    None
}

fn extract_ssh_remote_cmd(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" { i += 1; break; }
        if t.starts_with('-') && t.len() == 2 && matches!(t.as_bytes()[1], b'b'|b'c'|b'D'|b'E'|b'e'|b'F'|b'I'|b'i'|b'J'|b'L'|b'l'|b'm'|b'O'|b'o'|b'p'|b'Q'|b'R'|b'S'|b'W'|b'w') { i += 2; continue; }
        if t.starts_with('-') { i += 1; continue; } else { break; }
    }
    (i + 1 < args.len()).then(|| args[i + 1..].join(" "))
}

fn refine_cwd(cur: Option<&str>, sub: Option<&str>) -> Option<String> {
    let s = sub.map(str::trim).filter(|v| !v.is_empty())?;
    if s.starts_with('/') || s.starts_with("~/") { Some(s.to_string()) } else { Some(cur.map_or_else(|| s.to_string(), |b| join_shell_path(b, s))) }
}

fn check_production_deploy_cmd(mut base: String, mut args: Vec<String>, cwd: Option<&str>, allow_local_cfg: bool, depth: usize) -> Option<&'static str> {
    let mut eff_cwd = cwd.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    for _ in 0..6 {
        match base.as_str() {
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" => return extract_shell_c_arg(&args).and_then(|c| is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1)),
            "ssh" => return extract_ssh_remote_cmd(&args).and_then(|c| is_production_deploy_shell_inner(&c, None, false, depth + 1)),
            "npx" | "pnpx" | "bunx" => {
                if let Some(d) = refine_cwd(eff_cwd.as_deref(), flag_value(&args, &["--prefix"])) { eff_cwd = Some(d); }
                if let Some(c) = flag_value(&args, &["-c", "--call"]) { if let Some(w) = is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1) { return Some(w); } }
                let i = skip_flags_to_cmd(&args, &["-p", "--package", "-c", "--call", "--prefix", "--userconfig", "--registry", "--cache", "--node-options"])?;
                base = cmd_base_name(&args[i]); args = args[i + 1..].to_vec();
            }
            "npm" | "pnpm" | "yarn" | "bun" => {
                if let Some(d) = refine_cwd(eff_cwd.as_deref(), flag_value(&args, &["--prefix", "--dir", "--cwd"])) { eff_cwd = Some(d); }
                let mut i = skip_flags_to_cmd(&args, &["--prefix", "-c", "--dir", "--cwd", "-w", "--workspace", "-f", "--filter", "--filter-prod", "--userconfig", "--registry", "--env-file", "--config", "--workspace-concurrency", "--reporter"])?;
                if base == "yarn" && args[i].eq_ignore_ascii_case("workspace") && i + 2 < args.len() { i += 2; }
                let (sub, rem) = (args[i].to_ascii_lowercase(), &args[i + 1..]);
                match sub.as_str() {
                    "dlx" | "exec" | "x" if !(base == "npm" && sub != "exec" || base == "bun" && sub != "x") => {
                        if let Some(c) = flag_value(rem, &["-c", "--call"]) { if let Some(w) = is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1) { return Some(w); } }
                        let ni = skip_flags_to_cmd(rem, &["-p", "--package", "-c", "--call", "-w", "--workspace"])?;
                        base = cmd_base_name(&rem[ni]); args = rem[ni + 1..].to_vec();
                    }
                    "run" | "run-script" => {
                        let si = skip_flags_to_cmd(rem, &["-w", "--workspace", "--prefix", "-c", "--dir", "-f", "--filter", "--cwd", "--env-file"])?;
                        return (is_prod_deploy_script(&rem[si]) && !script_args_exempt(&rem[si + 1..])).then_some("production deploy script");
                    }
                    "publish" => return (!is_dry_run_args(rem)).then_some("npm package publish"),
                    "npm" if base == "yarn" && rem.first().is_some_and(|t| t.eq_ignore_ascii_case("publish")) => return (!is_dry_run_args(&rem[1..])).then_some("npm package publish"),
                    _ if base != "npm" && is_prod_deploy_script(&sub) => return (!script_args_exempt(rem)).then_some("production deploy script"),
                    _ if matches!(base.as_str(), "pnpm" | "yarn") => { base = cmd_base_name(&args[i]); args = rem.to_vec(); }
                    _ => return None,
                }
            }
            "uvx" => { let i = skip_flags_to_cmd(&args, &["--from", "--with", "--python", "-p"])?; base = cmd_base_name(&args[i]); args = args[i + 1..].to_vec(); }
            "uv" | "pipx" => {
                let i = skip_flags_to_cmd(&args, &["--directory", "--project", "--python", "-p"])?;
                if !args[i].eq_ignore_ascii_case("run") { return None; }
                let rem = &args[i + 1..]; let ni = skip_flags_to_cmd(rem, &["--with", "--python", "-p", "--directory"])?;
                base = cmd_base_name(&rem[ni]); args = rem[ni + 1..].to_vec();
            }
            "timeout" => { let i = skip_flags_to_cmd(&args, &["-s", "--signal", "-k", "--kill-after"])?; if i + 1 >= args.len() { return None; } base = cmd_base_name(&args[i + 1]); args = args[i + 2..].to_vec(); }
            b if b == "python" || b == "python3" || b.starts_with("python3.") => {
                let mut i = 0; let mut found = None;
                while i < args.len() { if args[i] == "-m" { found = args.get(i + 1).map(|m| (cmd_base_name(m), args[i + 2..].to_vec())); break; } else if args[i] == "-c" || !args[i].starts_with('-') { break; } i += 1; }
                let (m, rem) = found?; base = m; args = rem;
            }
            _ => break,
        }
    }
    match base.as_str() {
        "wrangler" => {
            let pos = positional_args(&args, &["-c", "--config", "-e", "--env", "--cwd", "--project-name", "--branch", "-b", "--name", "--outdir", "--var", "--compatibility-date", "--compatibility-flags", "--commit-hash", "--commit-message", "--commit-dirty", "--tag", "--message", "--percentage", "--file", "--command", "--route", "--routes"]);
            let (p0, p1, p2) = (pos.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default(), pos.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_default(), pos.get(2).map(|s| s.to_ascii_lowercase()).unwrap_or_default());
            let non_prod_target = crate::rules::wrangler::is_non_prod_wrangler_target(&args, eff_cwd.as_deref(), allow_local_cfg);
            if matches!(p0.as_str(), "deploy" | "publish") || (p0 == "versions" && p1 == "deploy") { (!is_dry_run_args(&args) && !non_prod_target).then_some("Cloudflare Workers production deploy") }
            else if p0 == "pages" && matches!(p1.as_str(), "deploy" | "publish") { (!is_dry_run_args(&args) && !flag_value(&args, &["--env", "-e"]).is_some_and(is_non_prod_name) && !flag_value(&args, &["--branch", "-b"]).is_some_and(is_non_prod_name)).then_some("Cloudflare Pages production deploy") }
            else if p0 == "d1" && p1 == "migrations" && p2 == "apply" { (has_flag(&args, &["--remote"]) && !is_dry_run_args(&args)).then_some("Cloudflare D1 remote schema migration") }
            else if p0 == "secret" && matches!(p1.as_str(), "put" | "delete" | "bulk") { (!is_dry_run_args(&args) && !non_prod_target).then_some("Cloudflare Workers production secret mutation") }
            else { None }
        }
        "cf" => (positional_args(&args, &["-c", "--config", "-e", "--env", "--cwd"]).first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--env", "-e"]).is_some_and(is_non_prod_name)).then_some("Cloudflare Workers production deploy"),
        "vercel" => {
            let pos = positional_args(&args, &["--scope", "-s", "--token", "-t", "--cwd", "--local-config", "-a", "--global-config", "-q", "--target", "--env", "-e", "--build-env", "-b", "--name", "-n", "--regions", "--meta", "-m", "--archive"]);
            let prod = has_flag(&args, &["--prod", "--prod=true"]) || flag_value(&args, &["--target"]).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "production" | "prod"));
            let non_deploy = pos.first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "ls"|"list"|"inspect"|"logs"|"env"|"domains"|"dns"|"certs"|"secrets"|"whoami"|"login"|"logout"|"link"|"pull"|"dev"|"build"|"init"|"project"|"teams"|"alias"|"bisect"|"curl"|"git"|"help"));
            (prod && !non_deploy && !is_dry_run_args(&args)).then_some("Vercel production deploy")
        }
        "netlify" | "ntl" => (positional_args(&args, &["--dir", "-d", "--site", "-s", "--auth", "-a", "--filter", "--context", "--message", "-m", "--alias", "--functions", "-f", "--timeout"]).first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && has_flag(&args, &["--prod", "--prod=true", "--prod-if-unlocked"]) && !is_dry_run_args(&args)).then_some("Netlify production deploy"),
        "fly" | "flyctl" => {
            let pos = positional_args(&args, &["-a", "--app", "-c", "--config", "-i", "--image", "-r", "--region", "--strategy", "--dockerfile", "--org", "-o", "-t", "--access-token", "-e", "--env"]);
            let exempt = is_dry_run_args(&args) || has_flag(&args, &["--build-only", "--local-only"]) || flag_value(&args, &["--app", "-a"]).is_some_and(is_non_prod_name) || flag_value(&args, &["--config", "-c"]).is_some_and(is_non_prod_name);
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !exempt).then_some("Fly.io production deploy")
        }
        "firebase" => {
            let pos = positional_args(&args, &["-p", "--project", "--only", "--except", "-m", "--message", "-c", "--config", "--token", "--account"]);
            let only_non_prod = flag_value(&args, &["--only"]).is_some_and(|v| { let ps: Vec<&str> = v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(); !ps.is_empty() && ps.iter().all(|p| is_non_prod_name(p)) });
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--project", "-p"]).is_some_and(is_non_prod_name) && !only_non_prod).then_some("Firebase production deploy")
        }
        "railway" => (positional_args(&args, &["-e", "--environment", "-s", "--service", "-p", "--project", "--path-as-root"]).first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "up" | "deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--environment", "-e"]).is_some_and(is_non_prod_name)).then_some("Railway production deploy"),
        "terraform" | "tofu" => positional_args(&args, &["-chdir"]).first().is_some_and(|s| s.eq_ignore_ascii_case("apply")).then_some("Terraform infrastructure apply"),
        "gh" => {
            let pos = positional_args(&args, &["-r", "--repo", "-t", "--title", "-n", "--notes", "-f", "--notes-file", "--target", "--discussion-category"]);
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("release")) && pos.get(1).is_some_and(|s| s.eq_ignore_ascii_case("create")) && !has_flag(&args, &["--draft", "-d"]) && !is_dry_run_args(&args)).then_some("GitHub release publish")
        }
        "cargo" => {
            let rest: Vec<String> = if args.first().is_some_and(|a| a.starts_with('+')) { args[1..].to_vec() } else { args };
            (positional_args(&rest, &["--manifest-path", "-p", "--package", "--target", "--target-dir", "--registry", "--index", "--token", "--config", "-c"]).first().is_some_and(|s| s.eq_ignore_ascii_case("publish")) && !is_dry_run_args(&rest) && !has_flag(&rest, &["-n"])).then_some("Cargo crate publish")
        }
        "twine" => {
            let test_repo = flag_value(&args, &["--repository", "-r", "--repository-url"]).is_some_and(|v| v.to_ascii_lowercase().contains("testpypi") || is_non_prod_name(v));
            (positional_args(&args, &["-r", "--repository", "--repository-url", "-u", "--username", "-p", "--password", "--config-file", "--cert", "--client-cert"]).first().is_some_and(|s| s.eq_ignore_ascii_case("upload")) && !is_dry_run_args(&args) && !test_repo).then_some("PyPI package upload")
        }
        "huggingface-cli" | "hf" => (positional_args(&args, &["--repo-type", "--revision", "--commit-message", "--commit-description", "--token"]).first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "upload" | "upload-large-folder")) && !is_dry_run_args(&args)).then_some("Hugging Face Hub upload"),
        _ => None,
    }
}

fn is_production_deploy_shell_inner(cmd: &str, cwd: Option<&str>, allow_local_cfg: bool, depth: usize) -> Option<&'static str> {
    if depth >= 4 { return None; }
    let init_cwd = cwd.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (mut temp_vars, mut vars, mut cur_cwd) = (HashSet::new(), HashMap::new(), init_cwd.clone());
    for seg in shell_segments(cmd) {
        let ends_subshell = seg.last().is_some_and(|t| t.ends_with(')'));
        let Some((head_low, rest)) = seg_head_with_vars(&seg, &mut temp_vars, &mut vars) else { continue };
        let base = cmd_base_name(&head_low);
        if base == "cd" { update_cwd(&mut cur_cwd, rest, &vars, &temp_vars); if ends_subshell { cur_cwd = init_cwd.clone(); } continue; }
        if !is_readonly_inspect_seg(&base, rest) {
            if let Some(why) = check_production_deploy_cmd(base, strip_shell_redirects(rest), cur_cwd.as_deref(), allow_local_cfg, depth) { return Some(why); }
        }
        if ends_subshell { cur_cwd = init_cwd.clone(); }
    }
    None
}

// Deterministic production-deploy / public-publish shell gate across major deploy CLIs and scripts.
pub fn is_production_deploy_shell_in(cmd: &str, cwd: Option<&str>) -> Option<&'static str> { is_production_deploy_shell_inner(cmd, cwd, true, 0) }
pub fn is_production_deploy_shell(cmd: &str) -> Option<&'static str> { is_production_deploy_shell_in(cmd, None) }
