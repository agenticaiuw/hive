// Reusable high-craft trace, ANSI/file-link, breadcrumb, and @// mention helpers for Hive Web.
const defaultEsc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const jsAttr = s => String(s || '').replace(/\\/g, '\\\\').replace(/'/g, '&#39;');
const CHEV_SVG = '<svg class="v5-thought-chev" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"/></svg>';
const ANSI_FG = { red: ['v5-ansi-red', 'color:var(--alert,#f87171)'], green: ['v5-ansi-green', 'color:var(--good,#8fc79a)'], blue: ['v5-ansi-blue', 'color:var(--honey,#5b9bf8)'], cyan: ['v5-ansi-cyan', 'color:#67e8f9'], magenta: ['v5-ansi-magenta', 'color:#c084fc'], muted: ['v5-ansi-muted', 'color:var(--muted,#9ca3af)'] };
const ANSI_CODE_FG = { 30: 'muted', 31: 'red', 32: 'green', 33: 'blue', 34: 'blue', 35: 'magenta', 36: 'cyan', 37: 'muted', 90: 'muted', 91: 'red', 92: 'green', 93: 'blue', 94: 'blue', 95: 'magenta', 96: 'cyan' };
const ANSI_256_FG = { 1: 'red', 2: 'green', 3: 'blue', 4: 'blue', 5: 'magenta', 6: 'cyan', 8: 'muted', 9: 'red', 10: 'green', 11: 'blue', 12: 'blue', 13: 'magenta', 14: 'cyan' };
const TRACE_FILE_RE = /https?:\/\/[^\s<>"')]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}|(?<![A-Za-z0-9_@/.:-])((?:~\/|\.\.?\/|\/)?(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+\.(?:rs|swift|py|js|mjs|cjs|ts|tsx|jsx|svelte|go|java|kt|c|h|cc|cpp|hpp|cs|rb|php|sh|bash|zsh|sql|css|scss|html|htm|json|toml|ya?ml|md|markdown|mdx|txt|xml|vue|zig|ex|exs|lua|r|tex)(?:(?::\d+(?:-\d+)?(?::\d+)?)|(?:#L\d+(?:-L?\d+)?)))(?![A-Za-z0-9_/-])/gi;
export const MENTION_COMMANDS = [{ id: 'plan', label: '/plan', detail: 'Outline steps before making changes' }, { id: 'verify', label: '/verify', detail: 'Run checks and verify live behavior' }, { id: 'review', label: '/review', detail: 'Review recent changes for issues' }, { id: 'handoff', label: '/handoff', detail: 'Summarize progress for handoff' }];

export function parseFileLineTarget(raw) {
  let s = String(raw || '').trim(), line = null, lineEnd = null;
  if (!s) return { path: '', line, lineEnd };
  if (/^hive:\/\/file\?/i.test(s)) {
    const hi = s.indexOf('#'), oh = hi >= 0 ? s.slice(hi) : '', pm = (hi >= 0 ? s.slice(0, hi) : s).slice(s.indexOf('?') + 1).split('&').find(kv => kv.startsWith('path='));
    if (pm) { try { s = decodeURIComponent(pm.slice(5)); } catch { s = pm.slice(5); } if (!s.includes('#') && oh) s += oh; }
  }
  const hi = s.indexOf('#');
  if (hi >= 0) { const hm = s.slice(hi + 1).match(/^L(\d+)(?:-L?(\d+))?$/i); s = s.slice(0, hi); if (hm) { line = +hm[1]; if (hm[2]) lineEnd = Math.max(line, +hm[2]); } }
  if (line == null) { const cm = s.match(/^(.*?):(\d+)(?:-(\d+))?(?::\d+)?$/); if (cm && cm[1] && !/^[A-Za-z]$/.test(cm[1])) { s = cm[1]; line = +cm[2]; if (cm[3]) lineEnd = Math.max(line, +cm[3]); } }
  return { path: s.trim(), line: line > 0 ? line : null, lineEnd: lineEnd > 0 ? lineEnd : null };
}

function linkifyTraceChunk(chunk, esc, project) {
  let out = '', last = 0, m; TRACE_FILE_RE.lastIndex = 0;
  while ((m = TRACE_FILE_RE.exec(chunk))) {
    if (m.index > last) out += esc(chunk.slice(last, m.index));
    const fp = m[1]; last = m.index + m[0].length;
    if (!fp) { out += esc(m[0]); continue; }
    const { path, line, lineEnd } = parseFileLineTarget(fp), anchor = line ? `#L${line}${lineEnd && lineEnd > line ? `-L${lineEnd}` : ''}` : '';
    const t = esc(`hive://file?path=${encodeURIComponent(path.replace(/^\.\//, ''))}${project ? `&project=${encodeURIComponent(project)}` : ''}${anchor}`);
    out += `<a href="${t}" class="hive-jump hive-file-link v5-ansi-file" data-v5-file-target="${t}" title="${esc(fp)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')">${esc(fp)}</a>`;
  }
  return last < chunk.length ? out + esc(chunk.slice(last)) : out;
}

export function renderAnsiAndFileLinksHtml(raw, esc = defaultEsc, mdOpts = {}) {
  const safeEsc = typeof esc === 'function' ? esc : defaultEsc, project = String(mdOpts?.project || '').trim();
  const cleaned = String(raw ?? '').replace(/\r\n/g, '\n').replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '').replace(/\x1b\[[0-9;?]*[A-Za-ln-z]/g, '').replace(/\x1b[@-Z\\-_]/g, '').replace(/[\x07\r]/g, '');
  const st = { fg: '', b: false, d: false, i: false, u: false }, sgrRe = /\x1b\[([0-9;]*)m/g;
  const wrap = html => {
    if (!html) return '';
    const cls = [], css = [];
    if (st.fg && ANSI_FG[st.fg]) { cls.push(ANSI_FG[st.fg][0]); css.push(ANSI_FG[st.fg][1]); }
    if (st.b) { cls.push('v5-ansi-bold'); css.push('font-weight:600'); }
    if (st.d) { cls.push('v5-ansi-dim'); css.push('opacity:.72'); }
    if (st.i) { cls.push('v5-ansi-italic'); css.push('font-style:italic'); }
    if (st.u) { cls.push('v5-ansi-underline'); css.push('text-decoration:underline'); }
    return cls.length ? `<span class="${cls.join(' ')}" style="${css.join(';')}">${html}</span>` : html;
  };
  let out = '', last = 0, m;
  while ((m = sgrRe.exec(cleaned))) {
    if (m.index > last) out += wrap(linkifyTraceChunk(cleaned.slice(last, m.index), safeEsc, project));
    const codes = m[1] ? m[1].split(';').map(n => (n === '' ? 0 : +n)) : [0];
    for (let i = 0; i < codes.length; i++) {
      const c = codes[i];
      if (c === 0) { st.fg = ''; st.b = st.d = st.i = st.u = false; } else if (c === 1) st.b = true; else if (c === 2) st.d = true; else if (c === 3) st.i = true; else if (c === 4) st.u = true; else if (c === 22) st.b = st.d = false; else if (c === 23) st.i = false; else if (c === 24) st.u = false; else if (c === 39 || c === 97) st.fg = '';
      else if (c === 38 || c === 48) { if (codes[i + 1] === 5) { if (c === 38 && ANSI_256_FG[codes[i + 2]]) st.fg = ANSI_256_FG[codes[i + 2]]; i += 2; } else if (codes[i + 1] === 2) i += 4; }
      else if (ANSI_CODE_FG[c]) st.fg = ANSI_CODE_FG[c];
    }
    last = m.index + m[0].length;
  }
  return last < cleaned.length ? out + wrap(linkifyTraceChunk(cleaned.slice(last), safeEsc, project)) : out;
}

export const isRunningStepState = raw => /^(running|working|in_?progress|pending|started)$/i.test(String(raw || '').trim());
export function preferFullerStepLabel(prev, next) {
  const p = String(prev || '').trim(), n = String(next || '').trim();
  if (!n) return p; if (!p) return n;
  const pe = p.endsWith('...') || p.endsWith('…'), ne = n.endsWith('...') || n.endsWith('…');
  return (pe && !ne) || (pe === ne && n.length >= p.length) ? n : p;
}
export function stepLabelsMatch(rawA, rawB) {
  const clean = s => String(s || '').replace(/\s+/g, ' ').trim().toLowerCase().replace(/^(?:\$|ran|exec)\s+/i, '').trim();
  const stripEll = s => (s.endsWith('...') ? [s.slice(0, -3).trimEnd(), true] : s.endsWith('…') ? [s.slice(0, -1).trimEnd(), true] : [s, false]);
  const a = clean(rawA), b = clean(rawB); if (!a || !b) return false;
  if (a === b) return true;
  const [sa, ea] = stripEll(a), [sb, eb] = stripEll(b);
  if (sa && sa === sb) return true;
  const [sh, shEll, lg] = sa.length <= sb.length ? [sa, ea, sb] : [sb, eb, sa];
  const body = sh.replace(/^(?:read|edited|wrote|created|patched|searched|web search:|browsed)\s+/i, '').trim();
  return ((shEll && body.length >= 24) || body.length >= 80) && lg.startsWith(sh);
}
export function settleStaleRunningSteps(steps, isWorking = true) {
  const list = Array.isArray(steps) ? steps : [];
  let tailStart = list.length;
  if (isWorking) { let i = list.length - 1; while (i >= 0 && isRunningStepState(list[i]?.badge || list[i]?.status)) i--; tailStart = i + 1; }
  for (let i = 0; i < tailStart; i++) {
    const s = list[i]; if (!s) continue;
    if (isRunningStepState(s.badge)) s.badge = '';
    if (isRunningStepState(s.status)) s.status = 'completed';
  }
  return list;
}

export function summarizeStepGroup(steps) {
  const list = Array.isArray(steps) ? steps.filter(Boolean) : []; if (!list.length) return '';
  let reads = 0, searches = 0, edits = 0, cmds = 0, other = 0, add = 0, rem = 0; const rSet = new Set(), eSet = new Set();
  for (const s of list) {
    const k = String(s.kind || '').toLowerCase(), v = String(s.verb || '').toLowerCase(), lbl = String(s.label || '').trim(), fp = String(s.filePath || s.path || (k === 'read' || k === 'edit' || k === 'file' ? s.input : '') || '').split('\n')[0].trim();
    if (k === 'search' || v === 'search' || v === 'grep' || (k === 'read' && /^(?:Searched|Web search)/i.test(lbl)) || /^(?:grep|search|find_by_name|glob)/i.test(k)) searches++;
    else if (k === 'edit' || (k === 'file' && /^(?:edit|write|create|patch|update|delete|move)$/i.test(v)) || /^(?:Edited|Wrote|Created|Updated|Deleted|Patched)\b/i.test(lbl)) { edits++; if (fp) eSet.add(fp); add += Math.max(0, +s.added || 0); rem += Math.max(0, +s.removed || 0); }
    else if (k === 'read' || (k === 'file' && /^(?:read|view|open|cat)$/i.test(v)) || /^(?:Read|Viewed|Analyzed|Listed)\b/i.test(lbl)) { reads++; if (fp) rSet.add(fp); }
    else if (k === 'cmd' || /^(?:exec|\$)\s/i.test(lbl)) cmds++; else other++;
  }
  const pl = (n, s, p) => `${n} ${n === 1 ? s : p}`, diff = (add > 0 || rem > 0) ? ` (${[add > 0 ? `+${add}` : '', rem > 0 ? `-${rem}` : ''].filter(Boolean).join(' ')})` : '', parts = [];
  if (reads) parts.push(`Analyzed ${pl(rSet.size || reads, 'file', 'files')}`); if (searches) parts.push(`Searched ${pl(searches, 'query', 'queries')}`);
  if (edits) parts.push(`Edited ${pl(eSet.size || edits, 'file', 'files')}${diff}`); if (cmds) parts.push(`Ran ${pl(cmds, 'command', 'commands')}`);
  if (!parts.length || (other > 0 && parts.length > 0) || parts.length > 2) return pl(list.length, 'step', 'steps');
  return parts.length === 1 ? parts[0] : `${parts[0]}, ${parts[1][0].toLowerCase()}${parts[1].slice(1)}`;
}

const EDIT_TOOLS = new Set(['edit_file', 'write_file', 'write_to_file', 'replace_file_content', 'multi_replace_file_content', 'edit', 'write', 'multiedit', 'notebookedit', 'apply_patch', 'mac_put_file', 'windows_put_file', 'vm_put_file', 'patch_file', 'create_file', 'update_file', 'file_change']);
const OLD_K = ['Target', 'old_string', 'TargetContent', 'old_content', 'old_source', 'target'], NEW_K = ['Replacement', 'new_string', 'ReplacementContent', 'Content', 'content', 'CodeContent', 'code_content', 'new_source', 'new_content', 'replacement'], PATH_K = ['Path', 'path', 'file_path', 'TargetFile', 'AbsolutePath', 'notebook_path', 'file'], MULTI_K = ['Edits', 'edits', 'ReplacementChunks', 'replacement_chunks', 'chunks'];
export const isEditToolName = raw => { const l = String(raw || '').trim().toLowerCase().split(/[:/.]/).pop() || ''; return EDIT_TOOLS.has(l.split('__').pop() || l); };
export function countUnifiedDiffLines(raw) {
  let added = 0, removed = 0;
  for (const l of String(raw || '').replace(/\r\n/g, '\n').split('\n')) { if (!/^(?:\+\+\+|---|[*]{3} |diff --git |index |@@|\\ No newline)/.test(l)) { if (l.startsWith('+')) added++; else if (l.startsWith('-')) removed++; } }
  return { added, removed };
}
const patchPathFrom = raw => { const m = String(raw || '').match(/^(?:\*\*\* (?:Update|Add|Delete) File: |\+\+\+ (?:b\/)?)([^\r\n]+)/m); return m && m[1].trim() !== '/dev/null' ? m[1].trim() : ''; };
const parseOutCounts = raw => {
  const tr = String(raw || '').trim(); if (!tr) return { added: 0, removed: 0 };
  if (/(?:\*\*\* Begin Patch|(?:^|\n)@@ |\n\+\+\+ |^diff --git )/m.test(tr)) { const dc = countUnifiedDiffLines(tr); if (dc.added || dc.removed) return dc; }
  const pm = tr.match(/(?:^|[\s(,])\+([0-9]+)(?:[\s/,]+-([0-9]+))?(?=$|[\s),]|line)/i); if (pm) return { added: +pm[1] || 0, removed: +(pm[2] || 0) || 0 };
  const ins = tr.match(/(\d+)\s+insertion/i), del = tr.match(/(\d+)\s+deletion/i); return { added: ins ? +ins[1] : 0, removed: del ? +del[1] : 0 };
};
const splitL = s => { if (typeof s !== 'string' || !s) return []; const a = s.replace(/\r\n/g, '\n').split('\n'); if (a.length > 1 && a[a.length - 1] === '') a.pop(); return a; };
const buildHunk = (o, n) => {
  const ol = splitL(o), nl = splitL(n); if (!ol.length && !nl.length) return { lines: [], added: 0, removed: 0 };
  let pre = 0, suf = 0; while (pre < ol.length && pre < nl.length && ol[pre] === nl[pre]) pre++; while (pre + suf < ol.length && pre + suf < nl.length && ol[ol.length - 1 - suf] === nl[nl.length - 1 - suf]) suf++;
  const removed = Math.max(0, ol.length - pre - suf), added = Math.max(0, nl.length - pre - suf); if (!removed && !added) return { lines: [], added: 0, removed: 0 };
  const cp = Math.max(0, pre - 3), oe = ol.length - suf, ne = nl.length - suf, cs = Math.min(3, suf);
  return { lines: [`@@ -${cp + 1},${(oe - cp) + cs} +${cp + 1},${(ne - cp) + cs} @@`, ...ol.slice(cp, pre).map(l => ` ${l}`), ...ol.slice(pre, oe).map(l => `-${l}`), ...nl.slice(pre, ne).map(l => `+${l}`), ...ol.slice(oe, oe + cs).map(l => ` ${l}`)], added, removed };
};
export function extractEditStepDiff(rawPath, primary, fallback = null, { output = '', isCreate = false } = {}) {
  const pickS = (o, ks) => ks.map(k => (typeof o?.[k] === 'string' ? o[k] : '')).find(Boolean) || '', pickN = (o, ks) => ks.map(k => Number(o?.[k] || 0)).find(n => Number.isFinite(n) && n > 0) || 0, srcs = [primary, fallback].filter(o => o && typeof o === 'object');
  let path = String(rawPath || '').trim(); for (const o of srcs) if (!path) path = pickS(o, PATH_K).trim() || String(o?.changes?.[0]?.path || '').trim() || patchPathFrom(o?.diff || o?.patch || o?.unified_diff || o?.input);
  const hp = path.replace(/^\.\//, '') || 'file';
  const scan = o => {
    const ea = pickN(o, ['added', 'lines_added', 'additions']), er = pickN(o, ['removed', 'lines_removed', 'deletions']), pickC = (a, r) => (ea || er) ? { added: ea, removed: er } : { added: a, removed: r };
    const rawD = ['diff', 'patch', 'unified_diff'].map(k => (typeof o[k] === 'string' ? o[k].trim() : '')).find(Boolean) || (typeof o.input === 'string' && /(?:\*\*\* Begin Patch|(?:^|\n)@@ |\n\+\+\+ |^diff --git )/m.test(o.input) ? o.input.trim() : '');
    if (rawD) { const dc = countUnifiedDiffLines(rawD); return { diff: rawD, ...pickC(dc.added, dc.removed) }; }
    if (Array.isArray(o.changes) && o.changes.length) { let ps = [], ta = 0, tr = 0; for (const c of o.changes) { const r = scan(c); if (r.diff) ps.push(r.diff); ta += r.added; tr += r.removed; } if (ps.length || ta || tr) return { diff: ps.join('\n'), ...pickC(ta, tr) }; }
    for (const mk of MULTI_K) {
      let arr = Array.isArray(o[mk]) ? o[mk] : (typeof o[mk] === 'string' && o[mk].trim().startsWith('[') ? (() => { try { const j = JSON.parse(o[mk]); return Array.isArray(j) ? j : null; } catch { return null; } })() : null);
      if (arr?.length) { let ls = [], ta = 0, tr = 0; for (const e of arr) { const h = buildHunk(pickS(e, OLD_K), pickS(e, NEW_K)); ls.push(...h.lines); ta += h.added; tr += h.removed; } if (ls.length || ea || er) return { diff: ls.length ? [`--- a/${hp}`, `+++ b/${hp}`, ...ls].join('\n') : '', ...pickC(ta, tr) }; }
    }
    const os = pickS(o, OLD_K), ns = pickS(o, NEW_K), h = buildHunk(os, ns);
    if (h.lines.length) return { diff: [`--- ${(isCreate && !os) ? '/dev/null' : `a/${hp}`}`, `+++ b/${hp}`, ...h.lines].join('\n'), ...pickC(h.added, h.removed) };
    return { diff: '', added: ea, removed: er };
  };
  let diff = '', added = 0, removed = 0;
  for (const o of srcs) { const r = scan(o); if (!diff && r.diff) diff = r.diff; if (!added && !removed && (r.added || r.removed)) { added = r.added; removed = r.removed; } }
  if (!added && !removed) for (const h of [output, primary?.output, fallback?.output]) { const oc = parseOutCounts(h); if (oc.added || oc.removed) { added = oc.added; removed = oc.removed; break; } }
  return { path, diff, added, removed };
}

export function formatThoughtSummary(durationMs, live = false) {
  const ms = Number(durationMs || 0); if (!(ms > 0)) return 'Thinking';
  const sec = Math.max(1, Math.round(ms / 1000)), dur = sec < 60 ? `${sec}s` : (sec % 60 ? `${Math.floor(sec / 60)}m ${sec % 60}s` : `${Math.floor(sec / 60)}m`);
  return live ? `Thinking… ${dur}` : `Thought for ${dur}`;
}

export function renderThoughtDisclosureHtml(entries, esc = defaultEsc) {
  const safeEsc = typeof esc === 'function' ? esc : defaultEsc, isObj = entries && !Array.isArray(entries) && typeof entries === 'object';
  const rawList = Array.isArray(entries) ? entries : (Array.isArray(entries?.entries) ? entries.entries : (Array.isArray(entries?.thinking) ? entries.thinking : []));
  const items = rawList.map(e => (typeof e === 'string' ? { text: e.trim(), at: 0, dur: 0, live: false } : { text: String(e?.text || e?.content || '').trim(), at: +e?.at || 0, dur: +(e?.durationMs ?? e?.duration_ms ?? 0) || 0, live: Boolean(e?.live) })).filter(e => e.text);
  if (!items.length) return '';
  let dur = isObj ? Math.max(0, +(entries.durationMs ?? entries.duration_ms ?? 0) || 0) : 0;
  if (!dur) { const sum = items.reduce((n, x) => n + Math.max(0, x.dur), 0), ts = items.map(x => x.at).filter(n => n > 0); dur = sum > 0 ? sum : (ts.length >= 2 ? Math.max(...ts) - Math.min(...ts) : 0); }
  return `<details class="v5-thought-block"><summary class="v5-thought-summary" style="list-style:none"><span>${safeEsc(formatThoughtSummary(dur, Boolean((isObj && entries.live) || items.at(-1)?.live)))}</span>${CHEV_SVG}</summary><div class="v5-thought-body">${items.map(it => `<div class="v5-thought-item">${safeEsc(it.text)}</div>`).join('')}</div></details>`;
}

export function renderBreadcrumbsHtml(filePath, esc = defaultEsc) {
  const safeEsc = typeof esc === 'function' ? esc : defaultEsc, raw = parseFileLineTarget(filePath).path.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, ''), abs = raw.startsWith('/'), segs = raw ? raw.split('/').filter(Boolean) : [];
  if (!segs.length) return '';
  return `<nav class="v5-fcrumbs" aria-label="File path">${segs.map((seg, i) => i === segs.length - 1 ? `<span class="v5-crumb-leaf" title="${safeEsc(raw)}">${safeEsc(seg)}</span>` : `<button type="button" class="v5-crumb-seg" data-v5-crumb-dir="${safeEsc((abs ? '/' : '') + segs.slice(0, i + 1).join('/'))}" title="${safeEsc((abs ? '/' : '') + segs.slice(0, i + 1).join('/'))}">${safeEsc(seg)}</button>`).join('<span class="v5-crumb-sep" aria-hidden="true">/</span>')}</nav>`;
}

function fuzzyScore(target, q) {
  if (!q) return 1;
  const low = target.toLowerCase(); let qi = 0, score = 0, run = 0;
  for (let i = 0; i < low.length && qi < q.length; i++) if (low[i] === q[qi]) { const b = i === 0 || '/._- '.includes(low[i - 1]) || (target[i] >= 'A' && target[i] <= 'Z' && target[i - 1] >= 'a' && target[i - 1] <= 'z'); run++; score += 10 + (b ? 14 : 0) + (run > 1 ? run * 6 : 0); qi++; } else run = 0;
  return qi === q.length ? score : -1;
}

export function fuzzyFilterFiles(files, query = '', limit = 12) {
  const q = String(query || '').trim().toLowerCase(), cap = Math.max(1, +limit || 12), scored = [];
  for (const item of Array.isArray(files) ? files : []) {
    const raw = typeof item === 'string' ? item.trim() : String(item?.path || item?.relPath || item?.rel_path || item?.name || '').trim(); if (!raw) continue;
    const relPath = (typeof item === 'string' ? raw : String(item?.relPath || item?.rel_path || raw)).replace(/^\.\//, ''), name = (typeof item === 'string' ? '' : String(item?.name || '')) || relPath.split(/[\\/]/).pop() || relPath;
    if (!q) { scored.push({ path: raw, relPath, name, score: 1 }); continue; }
    const pScore = fuzzyScore(relPath, q); if (pScore < 0) continue;
    const nLow = name.toLowerCase(), nScore = fuzzyScore(name, q);
    scored.push({ path: raw, relPath, name, score: pScore + (nScore > 0 ? nScore + 80 : 0) + (nLow === q ? 1000 : nLow.startsWith(q) ? 500 : nLow.includes(q) ? 300 : relPath.toLowerCase().includes(q) ? 160 : 0) });
  }
  return scored.sort((a, b) => (b.score - a.score) || (a.relPath.length - b.relPath.length) || a.relPath.localeCompare(b.relPath)).slice(0, cap);
}

export function matchMentionQuery(text, cursorPos, { files = [], allowFiles = false, commands = MENTION_COMMANDS, limit = 8 } = {}) {
  const str = String(text || ''), pos = Number.isInteger(cursorPos) ? Math.max(0, Math.min(str.length, cursorPos)) : str.length, m = str.slice(0, pos).match(/(?:^|[\s(])([@/])([^\s]*)$/);
  if (!m) return null;
  const trigger = m[1], query = m[2], start = pos - query.length - 1;
  if (trigger === '@') return allowFiles ? { trigger, kind: 'file', query, start, end: pos, items: fuzzyFilterFiles(files, query, limit).map(f => ({ kind: 'file', id: f.path, label: f.name, detail: f.relPath, path: f.path, relPath: f.relPath, insertText: `@${f.relPath}`, score: f.score })) } : null;
  const q = query.toLowerCase(), cap = Math.max(1, +limit || 8);
  const items = (Array.isArray(commands) ? commands : MENTION_COMMANDS).map(c => { const id = String(c.id || '').toLowerCase(), lbl = String(c.label || `/${id}`), sc = !q ? 1 : (id === q ? 1000 : id.startsWith(q) ? 500 + fuzzyScore(id, q) : fuzzyScore(id, q)); return sc > 0 ? { kind: 'command', id: c.id, label: lbl, detail: String(c.detail || ''), insertText: `${lbl} `, score: sc } : null; }).filter(Boolean).sort((a, b) => b.score - a.score || a.label.localeCompare(b.label)).slice(0, cap);
  return { trigger, kind: 'command', query, start, end: pos, items };
}

export const isQuickOpenShortcut = e => Boolean(e && !e.altKey && !e.shiftKey && !e.isComposing && (e.metaKey || e.ctrlKey) && String(e.key || '').toLowerCase() === 'p');
export function splitQuickOpenQuery(raw) {
  const s = String(raw || '').trim(); if (!s) return { filterQuery: '', line: null, lineEnd: null };
  const hm = s.match(/^(.*?)#L(\d+)(?:-L?(\d+))?$/i);
  if (hm) { const l = +hm[2]; return { filterQuery: hm[1].trim(), line: l > 0 ? l : null, lineEnd: hm[3] ? Math.max(l, +hm[3]) : null }; }
  const cm = s.match(/^(.*?):(\d+)(?:-(\d+))?(?::\d+)?$/);
  return cm && !/^[A-Za-z]$/.test(cm[1].trim()) ? { filterQuery: cm[1].trim(), line: +cm[2] > 0 ? +cm[2] : null, lineEnd: cm[3] ? Math.max(+cm[2], +cm[3]) : null } : { filterQuery: s, line: null, lineEnd: null };
}
export function renderQuickOpenHtml({ open = false, query = '', files = [], activeIndex = 0, projectSlug = '', loading = false, fileIconSvg = null, esc = defaultEsc } = {}) {
  if (!open) return '';
  const se = typeof esc === 'function' ? esc : defaultEsc, { filterQuery, line, lineEnd } = splitQuickOpenQuery(query), hits = fuzzyFilterFiles(files, filterQuery, 16), ci = hits.length ? Math.max(0, Math.min(+activeIndex || 0, hits.length - 1)) : 0;
  const rows = hits.length ? hits.map((f, i) => { const d = f.relPath.includes('/') ? f.relPath.slice(0, f.relPath.lastIndexOf('/')) : ''; return `<button type="button" class="v5-qopen-item${i === ci ? ' on' : ''}" role="option" aria-selected="${i === ci}" data-v5-qopen-pick="${i}" data-v5-qopen-path="${se(f.path)}" title="${se(f.relPath)}">${typeof fileIconSvg === 'function' ? fileIconSvg(f.relPath || f.path || f.name) : ''}<span class="v5-qopen-main"><span class="v5-qopen-name">${se(f.name)}</span>${d ? `<span class="v5-qopen-path">${se(d)}</span>` : ''}</span></button>`; }).join('') : `<div class="v5-rp-empty">${loading ? 'Loading project files…' : (projectSlug ? 'No matching files in this project.' : 'Open a project to quick-open files.')}</div>`;
  return `<div class="v5-backdrop v5-qopen-backdrop" data-v5-qopen-close="backdrop" role="dialog" aria-modal="true" aria-label="Quick open file"><div class="v5-qopen"><div class="v5-qopen-head"><input id="v5-qopen-inp" class="v5-qopen-in" type="search" value="${se(query)}" placeholder="Open file by name (add :line to jump)…" aria-label="Quick open file" autocomplete="off" spellcheck="false"><span class="v5-meta v5-qopen-line"${line ? '' : ' hidden'}>${line ? `Line ${line}${lineEnd && lineEnd > line ? `-${lineEnd}` : ''}` : ''}</span><button type="button" class="v5-qbtn" data-v5-qopen-close="btn" aria-label="Close quick open"><span class="v5-kbd-hint">Esc</span><span class="v5-mob-only" aria-hidden="true">Close</span></button></div><div class="v5-qopen-list" role="listbox" aria-label="Matching files">${rows}</div></div></div>`;
}
