use std::path::{Path, PathBuf};
use std::process::Command;

pub const PARAKEET_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
const PARAKEET_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
pub const KOKORO_DIR: &str = "kokoro-en-v0_19";
const KOKORO_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-en-v0_19.tar.bz2";
const KOKORO_LEXICON_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/lexicon-en-us.txt";
const KOKORO_PY: &str = r#"import array, os, re, sys, wave, sherpa_onnx
d, text_file, out_wav = sys.argv[1], sys.argv[2], sys.argv[3]
sid, speed = (int(sys.argv[4]) if len(sys.argv) > 4 and sys.argv[4] else 0), (float(sys.argv[5]) if len(sys.argv) > 5 and sys.argv[5] else 1.05)
ONES = 'zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen'.split()
TENS = '  twenty thirty forty fifty sixty seventy eighty ninety'.split(' ')
UNITS = {'mo': 'month', 'yr': 'year', 'hr': 'hour', 'wk': 'week', 'day': 'day'}
def int_words(n):
    if n < 0: return 'minus ' + int_words(-n)
    if n < 20: return ONES[n]
    if n < 100: return TENS[n // 10] + ('' if n % 10 == 0 else ' ' + ONES[n % 10])
    if n < 1000: return ONES[n // 100] + ' hundred' + ('' if n % 100 == 0 else ' ' + int_words(n % 100))
    for sc, nm in ((10**9, 'billion'), (10**6, 'million'), (10**3, 'thousand')):
        if n >= sc: return int_words(n // sc) + ' ' + nm + ('' if n % sc == 0 else ' ' + int_words(n % sc))
    return ' '.join(ONES[int(c)] for c in str(n))
def num_sub(m):
    raw_n, s = m.group(0), m.group(0).replace(',', '')
    if '.' in s: a, b = s.split('.', 1); return int_words(int(a)) + ' point ' + ' '.join(ONES[int(c)] for c in b)
    v = int(s)
    if ',' not in raw_n and len(s) == 4 and 1900 <= v <= 2099 and not (2000 <= v <= 2009):
        hi, lo = v // 100, v % 100; return int_words(hi) + (' hundred' if lo == 0 else (' oh ' if lo < 10 else ' ') + int_words(lo))
    return int_words(v) if v < 10**12 else ' '.join(ONES[int(c)] for c in s)
def clean_text(t):
    for a, b in (('\u2019', "'"), ('\u2018', "'"), ('\u201c', '"'), ('\u201d', '"')): t = t.replace(a, b)
    t = re.sub(r'https?://(?:www\.)?([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+)(?:/[^\s)`"\']*[^\s)`"\'.,;:!?])?', lambda m: m.group(1).replace('.', ' dot '), re.sub(r'!?\[([^\]]*)\]\([^)]+\)', r'\1', re.sub(r'```[\s\S]*?```', ' code block ', t)))
    t = re.sub(r"(?<!\w)'|'(?!\w)", ' ', re.sub(r'[`*_~#>\[\]|"]+|-{3,}', ' ', re.sub(r'(?m)^\s*[-*•·]+\s+', '', t)))
    num = r'([0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?)'
    t = re.sub(num + r'%', lambda m: f'{m.group(1)} percent', re.sub(r'\$' + num, lambda m: f"{m.group(1)} {'dollar' if m.group(1) == '1' else 'dollars'}", re.sub(r'\$' + num + r'\s*/\s*(mo|yr|hr|wk|day)\b', lambda m: f"{m.group(1)} dollars a {UNITS[m.group(2).lower()]}", t, flags=re.I)))
    t = re.sub(r'\b[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]+)?\b|\b[0-9]+(?:\.[0-9]+)?\b', num_sub, re.sub(r'\b([0-9]{1,2}):([0-9]{2})(?:\s*(am|pm))?\b', lambda m: ' '.join(x for x in (int_words(int(m.group(1))), ('oh ' + int_words(int(m.group(2))) if 0 < int(m.group(2)) < 10 else ('' if int(m.group(2)) == 0 else int_words(int(m.group(2))))), m.group(3) or '') if x), t, flags=re.I))
    for k, v in (('&', ' and '), ('+', ' plus '), ('=', ' equals '), ('\u2014', ', '), ('\u2013', ', '), ('(', ', '), (')', ', '), ('/', ' ')): t = t.replace(k, v)
    return re.sub(r'\s+', ' ', re.sub(r'\s+([,.;:!?])', r'\1', re.sub(r',\s*([.;:!?])', r'\1', re.sub(r'(?:,\s*){2,}', ', ', t)))).strip(' ,')
text = clean_text(open(text_file, 'r', encoding='utf-8').read().strip())
if not text: sys.stderr.write('nothing to speak\n'); sys.exit(1)
lex = f'{d}/lexicon-en-us.txt'; kw = dict(model=f'{d}/model.onnx', voices=f'{d}/voices.bin', tokens=f'{d}/tokens.txt', data_dir=f'{d}/espeak-ng-data')
if os.path.exists(lex): kw['lexicon'] = lex
audio = sherpa_onnx.OfflineTts(sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(kokoro=sherpa_onnx.OfflineTtsKokoroModelConfig(**kw), num_threads=4, provider='cpu'), max_num_sentences=1)).generate(text, sid=sid, speed=speed)
if not audio.samples or audio.sample_rate <= 0: sys.stderr.write('kokoro generated empty audio\n'); sys.exit(2)
pcm = array.array('h', (max(-32767, min(32767, int(s * 32767.0))) for s in audio.samples))
with wave.open(out_wav, 'wb') as w: w.setnchannels(1); w.setsampwidth(2); w.setframerate(audio.sample_rate); w.writeframes(pcm.tobytes())"#;

fn conf_root() -> Result<PathBuf, String> { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".config/hive")).ok_or_else(|| "No home directory.".into()) }
fn has_kokoro_lexicon(model_dir: &Path) -> bool { std::fs::metadata(model_dir.join("lexicon-en-us.txt")).is_ok_and(|m| m.len() >= 100_000) }
fn write_exec_script(root: &Path, name: &str, script: &str) -> Result<PathBuf, String> {
    let cmd = root.join(name);
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    std::fs::write(&cmd, script).map_err(|e| format!("write {}: {e}", cmd.display()))?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?; }
    Ok(cmd)
}
fn ensure_sherpa_venv(base: &Path, label: &str, slug: &str) -> Result<PathBuf, String> {
    let venv = base.join(".venv");
    let py = if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python3") };
    std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
    if !py.exists() && !Command::new("uv").args(["venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success()) && !Command::new("python3").args(["-m", "venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success()) { return Err(format!("Need python3 or uv installed to set up {label}.")); }
    if !Command::new("uv").args(["pip", "install", "--python", &py.to_string_lossy(), "sherpa-onnx"]).status().is_ok_and(|s| s.success()) && !Command::new(&py).args(["-m", "pip", "install", "-q", "sherpa-onnx"]).status().is_ok_and(|s| s.success()) { return Err(format!("Failed to install sherpa-onnx into ~/.config/hive/addons/{slug}/.venv.")); }
    Ok(py)
}
fn download_tarball(base: &Path, tar_name: &str, url: &str, check: &Path, label: &str) -> Result<(), String> {
    if check.exists() { return Ok(()); }
    let tar = base.join(tar_name);
    if !Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tar.to_string_lossy(), url]).status().map_err(|e| format!("curl: {e}"))?.success() { return Err(format!("Failed downloading {label}.")); }
    let ex = Command::new("tar").args(["-xjf", &tar.to_string_lossy(), "-C", &base.to_string_lossy()]).status().map_err(|e| format!("tar: {e}"))?;
    let _ = std::fs::remove_file(&tar);
    if ex.success() && check.exists() { Ok(()) } else { Err(format!("Failed extracting {label} archive.")) }
}
pub fn write_tts_runner(root: &Path, py: &Path) -> Result<PathBuf, String> { write_exec_script(root, "tts-cmd", &format!("#!/bin/sh\nexec \"{}\" -u - \"{}\" \"$1\" \"$2\" \"$3\" \"$4\" <<'PY'\n{KOKORO_PY}\nPY\n", py.display(), root.join("addons/kokoro-tts").join(KOKORO_DIR).display())) }
pub fn write_parakeet_runner(root: &Path, py: &Path) -> Result<PathBuf, String> {
    write_exec_script(root, "stt-cmd", &format!("#!/bin/sh\nexec \"{}\" -u - \"{}\" \"$1\" <<'PY'\nimport array, gc, json, sys, wave, sherpa_onnx\nd, arg = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else \"\")\nr = sherpa_onnx.OfflineRecognizer.from_transducer(encoder=f\"{{d}}/encoder.int8.onnx\", decoder=f\"{{d}}/decoder.int8.onnx\", joiner=f\"{{d}}/joiner.int8.onnx\", tokens=f\"{{d}}/tokens.txt\", num_threads=4, provider=\"cpu\", decoding_method=\"greedy_search\", model_type=\"nemo_transducer\")\ndef join_chunks(parts):\n    out = []\n    punc = \".,!?;:'\" + chr(34)\n    for p in parts:\n        w = p.split()\n        if not w: continue\n        if out:\n            best = 0\n            for k in range(min(8, len(out), len(w)), 0, -1):\n                if [x.strip(punc).lower() for x in out[-k:]] == [x.strip(punc).lower() for x in w[:k]]:\n                    best = k; break\n            w = w[best:]\n        out.extend(w)\n    return \" \".join(out)\ndef find_split(samples, sr, start, target, lo, hi):\n    win = max(1, int(sr * 0.25))\n    best_i, best_e, step = target, None, max(1, int(sr * 0.1))\n    for i in range(max(start + lo, start), min(start + hi, len(samples) - win), step):\n        seg = samples[i:i + win]\n        e = sum(x * x for x in seg)\n        if best_e is None or e < best_e:\n            best_e, best_i = e, i + win // 2\n    return best_i\ndef normalize_quiet(samples):\n    peak = max((abs(x) for x in samples), default=0.0)\n    if 0.0005 < peak < 0.18:\n        g = min(18.0, 0.55 / peak)\n        return [max(-1.0, min(1.0, x * g)) for x in samples]\n    return samples\ndef decode(wav):\n    try:\n        with wave.open(wav, \"rb\") as w:\n            sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())\n        pcm = array.array(\"h\", raw)\n        samples = [pcm[i] / 32768.0 for i in range(0, len(pcm), max(1, ch))]\n    except Exception:\n        data = open(wav, \"rb\").read()\n        if len(data) <= 44: return \"\"\n        body = data[44:len(data) - ((len(data) - 44) % 2)]\n        sr, samples = 16000, [x / 32768.0 for x in array.array(\"h\", body)]\n    if not samples: return \"\"\n    samples = normalize_quiet(samples)\n    pad_lead, pad_trail = [0.0] * int(sr * 0.2), [0.0] * int(sr * 0.8)\n    if len(samples) <= int(sr * 180.0):\n        s = r.create_stream(); s.accept_waveform(sr, pad_lead + samples + pad_trail); r.decode_stream(s)\n        out = s.result.text.strip(); del s\n        if len(samples) > int(sr * 45.0): gc.collect()\n        return out\n    parts, i, overlap = [], 0, int(sr * 3.0)\n    while i < len(samples):\n        if len(samples) - i <= int(sr * 165.0):\n            seg, nxt = samples[i:], len(samples)\n        else:\n            cut = find_split(samples, sr, i, i + int(sr * 140.0), int(sr * 115.0), int(sr * 155.0))\n            seg, nxt = samples[i:cut], max(i + int(sr * 60.0), cut - overlap)\n        s = r.create_stream(); s.accept_waveform(sr, pad_lead + seg + pad_trail); r.decode_stream(s)\n        t = s.result.text.strip(); del s\n        if t: parts.append(t)\n        if nxt >= len(samples): break\n        i = nxt\n    gc.collect()\n    return join_chunks(parts)\nif arg == \"--serve\":\n    print(\"READY\", flush=True)\n    for line in sys.stdin:\n        wav = line.strip()\n        if not wav: continue\n        try: print(json.dumps({{\"text\": decode(wav)}}), flush=True)\n        except Exception as e: print(json.dumps({{\"error\": str(e)}}), flush=True)\nelse:\n    print(decode(arg))\nPY\n", py.display(), root.join("addons/parakeet-voice").join(PARAKEET_DIR).display()))
}
pub fn status_json(slug: &str) -> String {
    let slug = if slug.is_empty() { "parakeet-voice" } else { slug };
    let is_kokoro = slug.eq_ignore_ascii_case("kokoro-tts");
    let (out_slug, cmd_name, rel, model_file, model_name, size_mb) = if is_kokoro {
        ("kokoro-tts", "tts-cmd", format!("addons/kokoro-tts/{KOKORO_DIR}"), "model.onnx", KOKORO_DIR, 310)
    } else { (slug, "stt-cmd", format!("addons/parakeet-voice/{PARAKEET_DIR}"), "encoder.int8.onnx", PARAKEET_DIR, 640) };
    let (installed, cmd_s) = conf_root().map(|root| {
        let (cmd, dir) = (root.join(cmd_name), root.join(&rel));
        (cmd.exists() && dir.join(model_file).exists() && (!is_kokoro || has_kokoro_lexicon(&dir)), cmd.to_string_lossy().into_owned())
    }).unwrap_or((false, String::new()));
    serde_json::json!({"slug": out_slug, "installed": installed, "model": model_name, "size_mb": size_mb, "cmd": cmd_s}).to_string()
}
pub fn install(slug: &str) -> Result<String, String> {
    let (slug_norm, root) = (slug.trim().to_ascii_lowercase(), conf_root()?);
    if slug_norm == "kokoro-tts" {
        let base = root.join("addons/kokoro-tts");
        let py = ensure_sherpa_venv(&base, "Kokoro local TTS", "kokoro-tts")?;
        let model_dir = base.join(KOKORO_DIR);
        download_tarball(&base, "kokoro.tar.bz2", KOKORO_URL, &model_dir.join("model.onnx"), "Kokoro-82M ONNX TTS (~310 MB)")?;
        if !has_kokoro_lexicon(&model_dir) {
            let (lex, tmp) = (model_dir.join("lexicon-en-us.txt"), model_dir.join("lexicon-en-us.txt.tmp"));
            let ok = Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tmp.to_string_lossy(), KOKORO_LEXICON_URL]).status().map_err(|e| format!("curl: {e}"))?.success();
            if !ok || std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0) < 100_000 { let _ = std::fs::remove_file(&tmp); return Err("Failed downloading Kokoro English lexicon (lexicon-en-us.txt).".into()); }
            std::fs::rename(&tmp, &lex).map_err(|e| format!("save lexicon: {e}"))?;
        }
        return Ok(format!("Installed Kokoro-82M ONNX local TTS (~310 MB) at {}. Click Read Unread in any session to listen.", write_tts_runner(&root, &py)?.display()));
    }
    if slug_norm != "parakeet-voice" { return Err(format!("Unknown local add-on '{slug}'. Supported: parakeet-voice, kokoro-tts")); }
    let base = root.join("addons/parakeet-voice");
    let py = ensure_sherpa_venv(&base, "Parakeet local voice", "parakeet-voice")?;
    download_tarball(&base, "parakeet.tar.bz2", PARAKEET_URL, &base.join(PARAKEET_DIR).join("encoder.int8.onnx"), "NVIDIA Parakeet TDT 0.6B v3 INT8 (~465 MB)")?;
    Ok(format!("Installed NVIDIA Parakeet TDT 0.6B v3 INT8 (~640 MB) at {}. Press fn and click mic to dictate locally.", write_parakeet_runner(&root, &py)?.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_executable_runners_and_normalizes_kokoro_speech() {
        let dir = std::env::temp_dir().join(format!("hive-proto-addon-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let stt = std::fs::read_to_string(write_parakeet_runner(&dir, Path::new("/tmp/venv/bin/python3")).unwrap()).unwrap();
        assert!(stt.contains("sherpa_onnx.OfflineRecognizer.from_transducer") && stt.contains("nemo_transducer") && stt.contains("encoder.int8.onnx") && stt.contains("--serve") && stt.contains("READY"));
        let tts = std::fs::read_to_string(write_tts_runner(&dir, Path::new("/tmp/venv/bin/python3")).unwrap()).unwrap();
        assert!(tts.contains("lexicon-en-us.txt") && tts.contains("max_num_sentences=1") && tts.contains("kokoro generated empty audio") && tts.contains("def clean_text"));
        let model_dir = dir.join("addons/kokoro-tts").join(KOKORO_DIR);
        std::fs::create_dir_all(&model_dir).unwrap(); assert!(!has_kokoro_lexicon(&model_dir));
        std::fs::write(model_dir.join("lexicon-en-us.txt"), vec![b'a'; 100_000]).unwrap(); assert!(has_kokoro_lexicon(&model_dir));
        if let Ok(out) = Command::new("python3").args(["-c", &format!("import re\n{}\nprint(clean_text('**Plan** (2026): $64/mo for 25,050 users — 100% at 1:13pm (CST)! [docs](https://example.com) https://a.example.org/x'))", KOKORO_PY.split("text = clean_text").next().unwrap().lines().skip(3).collect::<Vec<_>>().join("\n"))]).output() {
            if out.status.success() { let s = String::from_utf8_lossy(&out.stdout); assert!(s.contains("sixty four dollars a month") && s.contains("twenty five thousand fifty") && s.contains("one hundred percent") && s.contains("one thirteen pm, CST") && s.contains("twenty twenty six") && s.contains("a dot example dot org"), "got: {s}"); }
        }
        assert!(install("unknown").is_err()); std::fs::remove_dir_all(&dir).ok();
    }
}
