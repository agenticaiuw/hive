//! UI bundle generation (adaptive light/dark tokens CSS, default HTML/CSS/JS shell) for generated Mac apps.
use super::{design_tokens, html_escape, slugify, tok_num, tok_str, AppSpec};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct UiBundle {
    pub index_html: String,
    pub style_css: String,
    pub app_js: String,
}

const LIGHT_COLORS: &[(&str, &str)] = &[
    ("--bg", "#ffffff"), ("--side", "#f6f7f9"), ("--surface", "#f9fafb"), ("--surface2", "#f1f3f5"),
    ("--surface3", "#e5e7eb"), ("--text", "#111827"), ("--muted", "#4b5563"), ("--faint", "#6b7280"),
    ("--line", "#e5e7eb"), ("--strong", "#d1d5db"), ("--accent", "#2563eb"), ("--accent-hover", "#1d4ed8"),
    ("--on-accent", "#ffffff"), ("--accent-bg", "#eff6ff"), ("--link", "#1d4ed8"), ("--good", "#166534"),
    ("--good-bg", "#f0fdf4"), ("--alert", "#c2410c"), ("--alert-bg", "#fff7ed"), ("--alert-line", "#fed7aa"),
];

const COLOR_KEYS: &[(&str, &str)] = &[
    ("bg", "--bg"), ("side", "--side"), ("surface", "--surface"), ("surface2", "--surface2"),
    ("surface3", "--surface3"), ("text", "--text"), ("muted", "--muted"), ("faint", "--faint"),
    ("line", "--line"), ("strong", "--strong"), ("accent", "--accent"), ("accentHover", "--accent-hover"),
    ("onAccent", "--on-accent"), ("accentBg", "--accent-bg"), ("link", "--link"), ("good", "--good"),
    ("goodBg", "--good-bg"), ("alert", "--alert"), ("alertBg", "--alert-bg"), ("alertLine", "--alert-line"),
];

pub fn render_tokens_css(tokens: &Value) -> String {
    let mono = tok_str(tokens, "typography", "mono");
    let mono = if mono.is_empty() { "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" } else { mono };
    let mut css = String::from(":root {\n  color-scheme: light dark;\n");
    for (var, val) in LIGHT_COLORS {
        css.push_str(&format!("  {var}: {val};\n"));
    }
    css.push_str(&format!(
        "  --sans: system-ui, -apple-system, BlinkMacSystemFont, sans-serif;\n  \
           --mono: {mono};\n  --radius-card: {}px;\n  --radius-control: {}px;\n  --radius-pill: {}px;\n}}\n\
         @media (prefers-color-scheme: dark) {{\n  :root {{\n",
        tok_num(tokens, "radii", "card", 14),
        tok_num(tokens, "radii", "control", 10),
        tok_num(tokens, "radii", "pill", 999),
    ));
    for (k, var) in COLOR_KEYS {
        css.push_str(&format!("    {var}: {};\n", tok_str(tokens, "colors", k)));
    }
    css.push_str("  }\n}\n");
    css
}

const DEFAULT_APP_CSS: &str = r##"
* { box-sizing: border-box; }
html, body { height: 100%; margin: 0; background: var(--bg); color: var(--text); font: 14px/1.5 var(--sans); -webkit-font-smoothing: antialiased; }
.shell { height: 100%; display: flex; flex-direction: column; padding: 18px 22px 14px; gap: 14px; }
.topbar { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; padding-bottom: 10px; border-bottom: 1px solid var(--line); }
.title { margin: 0; font-size: 16px; font-weight: 600; letter-spacing: -0.01em; }
.summary { margin: 2px 0 0; font-size: 12.5px; color: var(--muted); }
.status { font-size: 11.5px; color: var(--muted); white-space: nowrap; }
.status.ok { color: var(--good); }
.stage { flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 12px; }
.compose { display: flex; gap: 8px; }
.input, .editor { width: 100%; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--surface); color: var(--text); outline: none; transition: border-color .12s; }
.input { height: 34px; padding: 0 12px; font: 13.5px var(--sans); }
.input:focus, .editor:focus { border-color: var(--accent); }
.editor { flex: 1; min-height: 180px; padding: 12px 14px; resize: none; font: 13.5px/1.55 var(--mono); }
.btn { height: 34px; padding: 0 14px; border-radius: var(--radius-control); border: 1px solid var(--strong); background: var(--surface2); color: var(--text); font: 500 13px var(--sans); cursor: pointer; transition: background .12s; }
.btn:hover { background: var(--surface3); }
.btn.primary { border-color: transparent; background: var(--accent); color: var(--on-accent); font-weight: 600; }
.btn.primary:hover { background: var(--accent-hover); }
.btn.ghost { border-color: transparent; background: transparent; color: var(--muted); height: 28px; padding: 0 8px; font-size: 12.5px; }
.btn.ghost:hover { color: var(--text); background: var(--surface2); }
.list { flex: 1; overflow-y: auto; list-style: none; margin: 0; padding: 0; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 9px 2px; border-bottom: 1px solid var(--line); }
.row-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.empty { padding: 18px 2px; font-size: 13px; color: var(--faint); }
.timer-wrap { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 16px; }
.clock { font: 700 54px/1 var(--mono); letter-spacing: -0.03em; color: var(--accent); font-variant-numeric: tabular-nums; }
.controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; justify-content: center; }
.foot { display: flex; align-items: center; padding-top: 8px; border-top: 1px solid var(--line); font: 11px var(--mono); color: var(--faint); }
.cli-btn { border: 0; background: transparent; color: var(--faint); font: inherit; cursor: pointer; padding: 2px 4px; border-radius: 6px; text-align: left; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cli-btn:hover { color: var(--link); background: var(--surface2); }
"##;

const DEFAULT_APP_JS: &str = r##"(() => {
  const bridge = window.hiveNative || {
    call: (method, payload) => window.webkit?.messageHandlers?.hiveNative
      ? window.webkit.messageHandlers.hiveNative.postMessage({ method, payload: payload || {} })
      : Promise.resolve({}),
    readState() { return this.call("readState"); },
    writeState(state, replace) { return this.call("writeState", { state: state || {}, replace: !!replace }); },
    notify(title, body) { return this.call("notify", { title, body }); },
    openURL(url) { return this.call("openURL", { url }); },
    copyClipboard(text) { return this.call("copyClipboard", { text }); }
  };
  const meta = document.body.dataset, root = document.getElementById("app"), statusEl = document.getElementById("status");
  let state = {}, timerHandle = null, noteTimer = null;
  const setStatus = (txt, ok) => { statusEl.textContent = txt; statusEl.className = ok ? "status ok" : "status"; };
  const patch = async (updates) => {
    state = Object.assign({}, state, updates);
    const next = await bridge.writeState(updates, false);
    if (next && typeof next === "object") state = next;
    setStatus("Saved", true); render();
  };
  function renderTimer() {
    const rem = Number.isFinite(Number(state.remaining)) ? Math.max(0, Number(state.remaining)) : 1500;
    const running = Boolean(state.running);
    if (!root.querySelector(".timer-wrap")) {
      root.innerHTML = `<div class="timer-wrap"><div class="clock" id="clk"></div><div class="controls" id="presets"></div><div class="controls"><button class="btn primary" id="toggle"></button><button class="btn" id="reset">Reset</button></div></div>`;
      [15, 25, 45].forEach((m) => {
        const b = Object.assign(document.createElement("button"), { className: "btn", textContent: `${m}m` });
        b.onclick = () => patch({ remaining: m * 60, running: false });
        root.querySelector("#presets").appendChild(b);
      });
      root.querySelector("#toggle").onclick = () => patch({ running: !Boolean(state.running) });
      root.querySelector("#reset").onclick = () => patch({ running: false, remaining: 1500 });
    }
    root.querySelector("#clk").textContent = `${String(Math.floor(rem / 60)).padStart(2, "0")}:${String(rem % 60).padStart(2, "0")}`;
    root.querySelector("#toggle").textContent = running ? "Pause" : "Start";
    clearInterval(timerHandle);
    if (running && rem > 0) timerHandle = setInterval(() => {
      const nextRem = Math.max(0, (Number(state.remaining) || 0) - 1), done = nextRem === 0;
      patch({ remaining: nextRem, running: !done });
      if (done) bridge.notify(meta.title || "Timer", "Session complete.");
    }, 1000);
  }
  function renderScratchpad() {
    let ta = root.querySelector("textarea.editor");
    if (!ta) {
      root.innerHTML = "";
      ta = Object.assign(document.createElement("textarea"), { className: "editor", placeholder: "Write notes..." });
      ta.oninput = () => { clearTimeout(noteTimer); noteTimer = setTimeout(() => patch({ text: ta.value }), 160); };
      root.appendChild(ta);
    }
    const latest = typeof state.text === "string" ? state.text : "";
    if (ta.value !== latest && document.activeElement !== ta) ta.value = latest;
  }
  function renderUtility() {
    let list = root.querySelector("ul.list");
    if (!list) {
      root.innerHTML = "";
      const form = Object.assign(document.createElement("form"), { className: "compose" });
      const inp = Object.assign(document.createElement("input"), { className: "input", placeholder: "Add item..." });
      const btn = Object.assign(document.createElement("button"), { className: "btn primary", type: "submit", textContent: "Add" });
      form.append(inp, btn);
      form.onsubmit = (e) => {
        e.preventDefault(); const t = inp.value.trim(); if (!t) return;
        const items = Array.isArray(state.items) ? state.items.slice() : [];
        items.unshift(t); inp.value = ""; patch({ items });
      };
      list = Object.assign(document.createElement("ul"), { className: "list" });
      root.append(form, list);
    }
    const items = Array.isArray(state.items) ? state.items : [];
    list.innerHTML = "";
    if (!items.length) { list.appendChild(Object.assign(document.createElement("li"), { className: "empty", textContent: "No items yet." })); return; }
    items.forEach((item, idx) => {
      const li = Object.assign(document.createElement("li"), { className: "row" });
      const span = Object.assign(document.createElement("span"), { className: "row-text", textContent: String(item) });
      const done = Object.assign(document.createElement("button"), { className: "btn ghost", type: "button", textContent: "Done" });
      done.onclick = () => { const next = items.slice(); next.splice(idx, 1); patch({ items: next }); };
      li.append(span, done); list.appendChild(li);
    });
  }
  const render = () => meta.template === "timer" ? renderTimer() : (meta.template === "scratchpad" || meta.template === "notes") ? renderScratchpad() : renderUtility();
  document.getElementById("cli-copy")?.addEventListener("click", async () => { await bridge.copyClipboard(`hive-app-${meta.slug} --cli get`); setStatus("Copied CLI", true); });
  window.addEventListener("hive:state", (e) => { if (e.detail && typeof e.detail === "object") { state = e.detail; setStatus("Updated via CLI", true); render(); } });
  window.addEventListener("hive:hotreload", () => setStatus("Reloaded", true));
  bridge.readState().then((s) => { state = (s && typeof s === "object") ? s : {}; render(); });
})();
"##;

pub fn render_ui_bundle(spec: &AppSpec) -> UiBundle {
    let mut tokens_css = render_tokens_css(&design_tokens());
    if spec.bundle_inter {
        tokens_css = format!(
            "@font-face {{ font-family: \"Inter\"; src: local(\"Inter\"), url(\"inter.woff2\") format(\"woff2\"); font-weight: 100 900; font-display: swap; }}\n\
             {tokens_css}:root {{ --sans: \"Inter\", system-ui, -apple-system, BlinkMacSystemFont, sans-serif; }}\n"
        );
    }
    let slug = slugify(&spec.name);
    let (h_title, h_slug, h_tmpl) = (html_escape(&spec.name), html_escape(&slug), html_escape(&spec.template));
    let summary_html = if spec.summary.is_empty() { String::new() } else { format!("\n        <p class=\"summary\">{}</p>", html_escape(&spec.summary)) };
    let index_html = if !spec.ui_html.trim().is_empty() {
        spec.ui_html.clone()
    } else {
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  \
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n  \
             <meta name=\"color-scheme\" content=\"light dark\">\n  <title>{h_title}</title>\n  \
             <link id=\"hive-style-link\" rel=\"stylesheet\" href=\"style.css\">\n</head>\n\
             <body data-template=\"{h_tmpl}\" data-slug=\"{h_slug}\" data-title=\"{h_title}\">\n  \
             <div class=\"shell\">\n    <header class=\"topbar\">\n      <div>\n        \
             <h1 class=\"title\">{h_title}</h1>{summary_html}\n      </div>\n      \
             <span id=\"status\" class=\"status\">Synced</span>\n    </header>\n    \
             <main id=\"app\" class=\"stage\"></main>\n    <footer class=\"foot\">\n      \
             <button id=\"cli-copy\" class=\"cli-btn\" type=\"button\" title=\"Copy CLI command\">hive-app-{h_slug} --cli get</button>\n    \
             </footer>\n  </div>\n  <script src=\"app.js\" defer></script>\n</body>\n</html>\n"
        )
    };
    let style_css = if !spec.ui_css.trim().is_empty() {
        if spec.ui_css.contains(":root") { spec.ui_css.clone() } else { format!("{tokens_css}\n{}", spec.ui_css) }
    } else {
        format!("{tokens_css}{DEFAULT_APP_CSS}")
    };
    let app_js = if !spec.ui_js.trim().is_empty() { spec.ui_js.clone() } else { DEFAULT_APP_JS.to_string() };
    UiBundle { index_html, style_css, app_js }
}
