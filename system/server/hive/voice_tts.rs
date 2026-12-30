//! Built-in on-device & server voice dictation (NVIDIA Parakeet) and read-aloud TTS (Kokoro-82M).
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

use super::ops::{save_app, update_app_state};

fn parakeet_html() -> &'static str {
    concat!(
        r#"<!doctype html><meta charset=utf-8><style>body{margin:0;padding:24px;background:#0e0f12;color:#f3f4f6;font:14px/1.55 Inter,system-ui,sans-serif;max-width:640px}.card{background:#17191e;border:1px solid #252830;border-radius:14px;padding:16px;margin-bottom:12px}label.opt{display:flex;gap:10px;padding:8px;border-radius:8px;cursor:pointer}input{accent-color:#5b9bf8}button{background:#5b9bf8;color:#07101e;border:0;border-radius:999px;padding:8px 16px;font:600 13px Inter,sans-serif;cursor:pointer}.badge{padding:3px 10px;border-radius:999px;font-size:12px;background:#1f2229;color:#9ca3af}.ok{background:#17251b;color:#8fc79a}</style>"#,
        r#"<h2>Voice Dictation — NVIDIA Parakeet</h2><div class=card><b>Where should voice run?</b><label class=opt><input type=radio name=run_on value=auto><b>Automatic</b></label><label class=opt><input type=radio name=run_on value=vm><b>Hive Server</b></label><label class=opt><input type=radio name=run_on value=local><b>This Computer</b></label><label class=opt><input type=radio name=run_on value=mobile><b>Phone First</b></label></div><div class=card><label class=opt><input type=checkbox id=auto_paste><b>Paste automatically</b></label><label class=opt><input type=checkbox id=copy_clipboard><b>Keep copy on clipboard</b></label></div><div class=card><span id=vm-badge class=badge>Checking…</span> <button id=install-vm>Turn on Server Voice</button><div id=msg style=margin-top:8px;color:#5b9bf8></div></div>"#,
        r#"<script>const $=s=>document.querySelector(s),msg=t=>$('#msg').textContent=t;async function load(){const r=await fetch('/api/voice/status').then(x=>x.json()),st=r.settings||{},rad=$(`input[name=run_on][value="${st.run_on||'auto'}"]`);if(rad)rad.checked=true;$('#auto_paste').checked=st.auto_paste!==false;$('#copy_clipboard').checked=st.copy_clipboard!==false;$('#vm-badge').textContent=r.vm_installed?'Ready':'Not set up yet';$('#vm-badge').className='badge'+(r.vm_installed?' ok':'');$('#install-vm').textContent=r.vm_installed?'Reinstall Server Voice':'Turn on Server Voice';}async function save(){await fetch('/api/voice/settings',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({run_on:$('input[name=run_on]:checked')?.value||'auto',auto_paste:$('#auto_paste').checked,copy_clipboard:$('#copy_clipboard').checked,model:'parakeet-tdt-0.6b-v3-int8'})});msg('Saved.');}document.querySelectorAll('input').forEach(el=>el.onchange=save);$('#install-vm').onclick=async e=>{e.target.disabled=true;msg('Installing…');try{const r=await fetch('/api/voice/install',{method:'POST',headers:{'content-type':'application/json'},body:'{}'}).then(async x=>({ok:x.ok,j:await x.json().catch(()=>({}))}));msg(r.ok?'Ready!':(r.j.error||'Failed.'));await load();}finally{e.target.disabled=false;}};load();</script>"#
    )
}

pub(crate) fn save_parakeet(hive: &Hive) -> Result<Value, String> {
    save_app(hive, &json!({"slug": "parakeet-voice", "kind": "system", "title": "NVIDIA Parakeet TDT 0.6B v3 (Local Voice)", "description": "On-device INT8 ONNX speech-to-text (~640 MB) for composer, fn+Shift bar, mobile & fn-key dictation.", "html": parakeet_html()}))
}

pub fn voice_settings(hive: &Hive) -> Value {
    let mut st = hive.db.get("select state_json from apps where slug='parakeet-voice'", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["state_json"])).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let o = st.as_object_mut().unwrap();
    for (k, v) in [("run_on", json!("auto")), ("model", json!(hive_protocol::addon::PARAKEET_DIR)), ("auto_paste", json!(true)), ("copy_clipboard", json!(true))] { o.entry(k).or_insert(v); }
    st
}

pub fn save_voice_settings(hive: &Hive, patch: &Value) -> Result<Value, String> {
    if hive.db.get("select slug from apps where slug='parakeet-voice'", &[]).is_none() { save_parakeet(hive)?; }
    let mut cur = voice_settings(hive);
    if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
        if let Some(v) = src.get("run_on").and_then(Value::as_str).filter(|x| matches!(*x, "auto" | "local" | "vm" | "mobile")) { dst.insert("run_on".into(), json!(v)); }
        if let Some(v) = src.get("model").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) { dst.insert("model".into(), json!(v.trim())); }
        for k in ["auto_paste", "copy_clipboard"] { if let Some(b) = src.get(k).and_then(Value::as_bool) { dst.insert(k.into(), json!(b)); } }
    }
    let _ = update_app_state(hive, "parakeet-voice", &cur)?;
    Ok(voice_status(hive))
}

fn parakeet_addon_status() -> Value { serde_json::from_str(&hive_protocol::addon::status_json("parakeet-voice")).unwrap_or_else(|_| json!({})) }

fn vm_stt_cmd(hive: &Hive) -> Option<std::path::PathBuf> {
    let st = parakeet_addon_status();
    if st["installed"].as_bool().unwrap_or(false) { return Some(std::path::PathBuf::from(s(&st["cmd"]))); }
    let legacy = hive.state.join("addons/parakeet-voice/stt-cmd");
    legacy.exists().then_some(legacy)
}

pub fn voice_status(hive: &Hive) -> Value {
    let st = parakeet_addon_status();
    json!({"slug": "parakeet-voice", "model": st["model"], "size_mb": st["size_mb"], "vm_installed": st["installed"].as_bool().unwrap_or(false) || hive.state.join("addons/parakeet-voice/stt-cmd").exists(), "settings": voice_settings(hive)})
}

pub fn install_vm_parakeet(hive: &Hive) -> Result<Value, String> {
    let message = hive_protocol::addon::install("parakeet-voice")?;
    let _ = save_parakeet(hive);
    Ok(json!({"ok": true, "message": message, "status": voice_status(hive)}))
}

pub fn transcribe_voice(hive: &Hive, wav: &[u8]) -> Result<Value, String> {
    if wav.len() < 44 || wav.len() > 25 * 1024 * 1024 { return Err("Send a 16 kHz WAV recording under 25 MB.".into()); }
    let cmd = vm_stt_cmd(hive).ok_or("Voice isn't set up on your Hive server yet — tap Turn on Voice to set it up automatically.")?;
    let tmp = std::env::temp_dir().join(format!("hive-voice-{}-{}.wav", std::process::id(), now()));
    std::fs::write(&tmp, wav).map_err(|e| format!("write temp wav: {e}"))?;
    let out = std::process::Command::new(&cmd).arg(&tmp).output();
    let _ = std::fs::remove_file(&tmp);
    let out = out.map_err(|e| format!("run stt-cmd: {e}"))?;
    if !out.status.success() { return Err(format!("Parakeet transcription failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    Ok(json!({"text": String::from_utf8_lossy(&out.stdout).trim(), "engine": hive_protocol::addon::PARAKEET_DIR}))
}

fn tts_addon_status() -> Value { serde_json::from_str(&hive_protocol::addon::status_json("kokoro-tts")).unwrap_or_else(|_| json!({})) }

fn vm_tts_cmd(hive: &Hive) -> Option<std::path::PathBuf> {
    let st = tts_addon_status();
    if st["installed"].as_bool().unwrap_or(false) { return Some(std::path::PathBuf::from(s(&st["cmd"]))); }
    let legacy = hive.state.join("addons/kokoro-tts/tts-cmd");
    legacy.exists().then_some(legacy)
}

fn kokoro_html() -> &'static str {
    "<!doctype html><meta charset=utf-8><body style=background:#0e0f12;color:#f3f4f6;font:14px/1.5 Inter,system-ui,sans-serif;padding:24px><h2>Read Aloud — Kokoro TTS</h2><p>Built into Hive Settings → Voice.</p></body>"
}

pub(crate) fn save_kokoro(hive: &Hive) -> Result<Value, String> {
    save_app(hive, &json!({"slug": "kokoro-tts", "kind": "system", "title": "Read Aloud (Kokoro TTS)", "description": "On-device ONNX neural text-to-speech (~310 MB) for reading task outcomes aloud.", "html": kokoro_html()}))
}

pub fn tts_settings(hive: &Hive) -> Value {
    let mut st = hive.db.get("select state_json from apps where slug='kokoro-tts'", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["state_json"])).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let o = st.as_object_mut().unwrap();
    for (k, v) in [("run_on", json!("auto")), ("voice_id", json!(0)), ("speed", json!(1.05)), ("read_subject", json!(true))] { o.entry(k).or_insert(v); }
    st
}

pub fn save_tts_settings(hive: &Hive, patch: &Value) -> Result<Value, String> {
    if hive.db.get("select slug from apps where slug='kokoro-tts'", &[]).is_none() { save_kokoro(hive)?; }
    let mut cur = tts_settings(hive);
    if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
        if let Some(v) = src.get("run_on").and_then(Value::as_str).filter(|x| matches!(*x, "auto" | "local" | "vm" | "browser")) { dst.insert("run_on".into(), json!(v)); }
        if let Some(n) = src.get("voice_id").and_then(Value::as_i64) { dst.insert("voice_id".into(), json!(n.clamp(0, 50))); }
        if let Some(sp) = src.get("speed").and_then(Value::as_f64) { dst.insert("speed".into(), json!(sp.clamp(0.6, 2.0))); }
        if let Some(b) = src.get("read_subject").and_then(Value::as_bool) { dst.insert("read_subject".into(), json!(b)); }
    }
    let _ = update_app_state(hive, "kokoro-tts", &cur)?;
    Ok(tts_status(hive))
}

pub fn tts_status(hive: &Hive) -> Value {
    let st = tts_addon_status();
    json!({"slug": "kokoro-tts", "model": st["model"], "size_mb": st["size_mb"], "vm_installed": st["installed"].as_bool().unwrap_or(false) || hive.state.join("addons/kokoro-tts/tts-cmd").exists(), "settings": tts_settings(hive)})
}

pub fn install_vm_tts(hive: &Hive) -> Result<Value, String> {
    let message = hive_protocol::addon::install("kokoro-tts")?;
    let _ = save_kokoro(hive);
    Ok(json!({"ok": true, "message": message, "status": tts_status(hive)}))
}

pub fn synthesize_tts(hive: &Hive, text: &str, speed: Option<f64>, sid: Option<i64>) -> Result<Vec<u8>, String> {
    let clean = strip_speech_markdown(text);
    if clean.is_empty() { return Err("Nothing to speak.".into()); }
    let cmd = vm_tts_cmd(hive).ok_or("Kokoro TTS isn't set up on your Hive server yet — enable it in Settings → Voice or use browser speech fallback.")?;
    let ts = now();
    let in_txt = std::env::temp_dir().join(format!("hive-tts-{}-{ts}.txt", std::process::id()));
    let out_wav = std::env::temp_dir().join(format!("hive-tts-{}-{ts}.wav", std::process::id()));
    std::fs::write(&in_txt, short(&clean, 4000)).map_err(|e| format!("write temp text: {e}"))?;
    let st = tts_settings(hive);
    let eff_sid = sid.unwrap_or_else(|| st["voice_id"].as_i64().unwrap_or(0));
    let eff_spd = speed.unwrap_or_else(|| st["speed"].as_f64().unwrap_or(1.05));
    let out = std::process::Command::new(&cmd)
        .args([in_txt.to_string_lossy().as_ref(), out_wav.to_string_lossy().as_ref(), &eff_sid.to_string(), &format!("{eff_spd:.2}")])
        .output();
    let _ = std::fs::remove_file(&in_txt);
    let wav = std::fs::read(&out_wav);
    let _ = std::fs::remove_file(&out_wav);
    let out = out.map_err(|e| format!("run tts-cmd: {e}"))?;
    if !out.status.success() { return Err(format!("Kokoro TTS failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    wav.map_err(|e| format!("read wav: {e}"))
}

pub fn strip_speech_markdown(raw: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") { in_code = !in_code; continue; }
        if in_code || t.is_empty() || t.starts_with("![") || t.starts_with("|---") || t.starts_with("---") { continue; }
        let cleaned = t
            .trim_start_matches(|c: char| matches!(c, '#' | '-' | '*' | '>' | '•' | ' '))
            .replace("**", "")
            .replace('`', "")
            .replace('|', ", ");
        if !cleaned.is_empty() { out.push(cleaned); }
        if out.len() >= 18 { break; }
    }
    short(&out.join(". "), 1600)
}

pub fn unread_tts_queue(hive: &Hive, session_task_id: i64) -> Value {
    let aid = if session_task_id > 0 {
        hive.db.get("select agent_id from tasks where id=?", args!(session_task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0)
    } else { 0 };
    let rows = if aid > 0 {
        hive.db.all(
            "select id, title, status, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(thread_root_id,0) as thread_root_id, coalesce(follows_up_id,0) as follows_up_id, coalesce(outcome,'') as outcome, coalesce(need,'') as need, coalesce(why,'') as why from tasks where agent_id=? and mode='checklist' and status in ('done','needs') and coalesce(reviewed_at,0) < updated order by updated desc, id desc limit 40",
            args!(aid),
        )
    } else {
        hive.db.all(
            "select id, title, status, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(thread_root_id,0) as thread_root_id, coalesce(follows_up_id,0) as follows_up_id, coalesce(outcome,'') as outcome, coalesce(need,'') as need, coalesce(why,'') as why from tasks where mode='checklist' and status in ('done','needs') and coalesce(reviewed_at,0) < updated order by updated desc, id desc limit 40",
            &[],
        )
    };
    let read_subject = tts_settings(hive)["read_subject"].as_bool().unwrap_or(true);
    let mut seen_threads = std::collections::HashSet::new();
    let mut items = Vec::new();
    for r in rows {
        let tid = r["id"].as_i64().unwrap_or(0);
        let root = r["thread_root_id"].as_i64().unwrap_or(0);
        let key = if root > 0 { root } else { tid };
        if !seen_threads.insert(key) { continue; }
        let subject = s(&r["title"]).trim().to_string();
        let body_raw = if s(&r["status"]) == "needs" {
            let n = s(&r["need"]); let w = s(&r["why"]);
            if !n.is_empty() { format!("Waiting on you: {n}. {w}") } else { w }
        } else {
            s(&r["outcome"])
        };
        let spoken_body = strip_speech_markdown(&body_raw);
        let speech_text = if read_subject && !subject.is_empty() {
            format!("Subject: {subject}. {spoken_body}")
        } else {
            spoken_body.clone()
        };
        items.push(json!({
            "id": tid, "thread_root_id": key, "subject": subject, "status": s(&r["status"]),
            "updated": r["updated"], "preview": short(&spoken_body, 140), "speech_text": speech_text
        }));
    }
    json!({"count": items.len(), "items": items})
}
