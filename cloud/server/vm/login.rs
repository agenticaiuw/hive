use super::accounts::{accounts_status, cache, label, logins, probe_account, PendingLogin};
use super::cli_fetch::{engine_env, find_bin, no_window, normalize_engine};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) fn lines(child: &mut std::process::Child) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    for out in [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                tx.send(plain(&l)).ok();
            }
        });
    }
    rx
}

fn plain(line: &str) -> String {
    let (mut out, mut chars) = (String::new(), line.chars());
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

pub(super) fn is_code(l: &str) -> bool {
    l.len() <= 12 && l.contains('-') && l.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
}

pub(super) fn extract_url(line: &str) -> Option<String> {
    let s = &line[line.find("https://")?..];
    let e = s.find(|c: char| c.is_whitespace() || matches!(c, '\x07' | '\x1b' | '"' | '\'')).unwrap_or(s.len());
    let u = s[..e].trim_end_matches([')', '.', ',']);
    (u.len() > 12).then(|| u.into())
}

pub(super) fn spawn_login(state: &Path, id: &str, bin: &Path) -> Result<std::process::Child, String> {
    for (_, h) in engine_env(state, id) {
        std::fs::create_dir_all(h).ok();
    }
    let mut c = match id {
        "codex" => {
            let mut c = Command::new(bin);
            c.args(["login", "--device-auth"]).envs(engine_env(state, "codex")).stdin(Stdio::null());
            c
        }
        "claude" => {
            let mut c = Command::new(bin);
            c.args(["auth", "login"]).envs(engine_env(state, "claude")).stdin(Stdio::piped());
            c
        }
        _ => {
            let py = "import os,pty,re,select,sys,time\npid,fd=pty.fork()\nif pid==0: os.environ['TERM']='xterm'; os.execv(sys.argv[1],[sys.argv[1]])\nbuf=''; sent=url=False; t0=time.time(); sfd=sys.stdin.fileno()\nwhile time.time()-t0<300:\n r,_,_=select.select([fd,sfd],[],[],0.25)\n if fd in r:\n  try: ch=os.read(fd,4096)\n  except OSError: break\n  if not ch: break\n  buf+=ch.decode('utf-8','ignore')\n  if not sent and 'Google OAuth' in buf: time.sleep(0.25); os.write(fd,b'\\r'); sent=True\n  if not url:\n   m=re.search(r'https://accounts\\.google\\.com/[^\\s\\x07\\x1b\"\\x27]+',buf)\n   if m: print('HIVE_OAUTH_URL '+m.group(0),flush=True); url=True\n if sfd in r:\n  ln=sys.stdin.readline()\n  if not ln: break\n  os.write(fd,(ln.strip()+'\\r').encode())\n try:\n  if os.waitpid(pid,os.WNOHANG)[0]==pid: break\n except ChildProcessError: break\n";
            let mut c = Command::new("python3");
            c.args(["-u", "-c", py, &bin.to_string_lossy()]).stdin(Stdio::piped());
            c
        }
    };
    no_window(&mut c)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start {} login: {e}", label(id)))
}

pub fn start_account_login(state: &Path, raw: &str) -> Result<Value, String> {
    let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
    let bin = find_bin(state, id).ok_or_else(|| format!("{} is not installed on this Hive Server.", label(id)))?;
    cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
    if probe_account(state, id).1 {
        return Ok(accounts_status(state));
    }
    let mut child = spawn_login(state, id, &bin)?;
    let info =
        Arc::new(Mutex::new(json!({"state":"pending","url":"","code":"","needs_code":id!="codex","error":""})));
    let stdin = Arc::new(Mutex::new(child.stdin.take()));
    let rx = lines(&mut child);
    logins().lock().unwrap().insert(id.into(), PendingLogin { info: info.clone(), stdin: stdin.clone() });
    let (st_c, id_c, info_c, in_c) = (state.to_path_buf(), id.to_string(), info.clone(), stdin);
    std::thread::spawn(move || {
        while let Ok(l) = rx.recv() {
            let mut g = info_c.lock().unwrap();
            if g["url"].as_str().unwrap_or("").is_empty() {
                if let Some(u) =
                    l.strip_prefix("HIVE_OAUTH_URL ").map(str::trim).map(String::from).or_else(|| extract_url(&l))
                {
                    g["url"] = json!(u);
                }
            }
            if is_code(&l) && g["code"].as_str().unwrap_or("").is_empty() {
                g["code"] = json!(l);
            }
        }
        let _ = child.wait();
        in_c.lock().unwrap().take();
        cache().lock().unwrap().remove(&(st_c.clone(), id_c.clone()));
        let ok = probe_account(&st_c, &id_c).1;
        let mut g = info_c.lock().unwrap();
        g["state"] = json!(if ok { "signed_in" } else { "failed" });
        if !ok {
            g["error"] = json!("Sign-in did not complete.");
        }
    });
    let end = Instant::now() + Duration::from_secs(7);
    while Instant::now() < end
        && info.lock().unwrap()["url"].as_str().unwrap_or("").is_empty()
        && info.lock().unwrap()["state"] == "pending"
    {
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(accounts_status(state))
}

pub fn submit_account_code(state: &Path, raw: &str, code: &str) -> Result<Value, String> {
    let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
    let code = code.trim();
    if code.is_empty() {
        return Err("Paste the sign-in code or callback URL.".into());
    }
    let stdin = logins()
        .lock()
        .unwrap()
        .get(id)
        .map(|s| s.stdin.clone())
        .ok_or_else(|| format!("Start {} sign-in first.", label(id)))?;
    if let Some(ref mut w) = *stdin.lock().unwrap() {
        writeln!(w, "{code}").map_err(|e| e.to_string())?;
        w.flush().ok();
    } else {
        return Err("Sign-in session ended; click Sign in again.".into());
    }
    std::thread::sleep(Duration::from_secs(2));
    cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
    Ok(accounts_status(state))
}
