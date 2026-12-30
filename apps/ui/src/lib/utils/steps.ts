import type { NormalizedStep } from '../types/hive.js';

const BOOKKEEPING = new Set(['add_tasks', 'start_tasks', 'end_tasks', 'task_status', 'report_progress', 'context', 'influence', 'update_steps', 'update_focus', 'end_turn', '__end__']);
const PROSE_WHO = new Set(['agent', 'owner', 'done', 'needs you', 'handoff', 'progress', 'hive']);
export function isBookkeepingStep(who: string, tool: string, label: string, text: string): boolean {
  const w = who.trim().toLowerCase();
  if (w === 'context' || w === 'influence') return true;
  const hit = (v: string): boolean => { const h = v.trim().toLowerCase().split(/[\s(]/)[0] ?? ''; const lf = h.split(/[:/.]/).pop() ?? h; return BOOKKEEPING.has(h) || BOOKKEEPING.has(lf); };
  if (hit(tool) || hit(label)) return true;
  const tx = text.trim().toLowerCase(), ll = label.trim().toLowerCase();
  if (w === 'progress' && /^(\[ready\]|\[unblocked\]|\[done\]|\[working\]|created task:|started #|working on )/.test(tx)) return true;
  return [...BOOKKEEPING].some((k) => tx.startsWith(k) || ll.startsWith(k));
}
const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');
const num = (v: unknown): number => { const n = Number(v ?? 0); return Number.isFinite(n) && n > 0 ? n : 0; };
const parseKind = (r: string): NormalizedStep['kind'] => (['read', 'edit', 'command', 'search', 'browser', 'subagent', 'gate'].includes(r) ? (r as NormalizedStep['kind']) : 'other');
const EDIT_TOOLS = new Set(['edit_file', 'write_file', 'write_to_file', 'replace_file_content', 'multi_replace_file_content', 'edit', 'write', 'multiedit', 'notebookedit', 'apply_patch', 'mac_put_file', 'windows_put_file', 'vm_put_file', 'patch_file', 'create_file', 'update_file', 'file_change']);
const OLD_K = ['Target', 'old_string', 'TargetContent', 'old_content', 'old_source', 'target'];
const NEW_K = ['Replacement', 'new_string', 'ReplacementContent', 'Content', 'content', 'CodeContent', 'code_content', 'new_source', 'new_content', 'replacement'];
const PATH_K = ['Path', 'path', 'file_path', 'TargetFile', 'AbsolutePath', 'notebook_path', 'file'];
const MULTI_K = ['Edits', 'edits', 'ReplacementChunks', 'replacement_chunks', 'chunks'];
const isEditTool = (raw: string): boolean => { const l = raw.trim().toLowerCase().split(/[:/.]/).pop() ?? ''; return EDIT_TOOLS.has(l.split('__').pop() ?? l); };
const countDiff = (raw: string): { added: number; removed: number } => {
  let added = 0, removed = 0;
  for (const l of raw.replace(/\r\n/g, '\n').split('\n')) {
    if (/^(?:\+\+\+|---|[*]{3} |diff --git |index |@@|\\ No newline)/.test(l)) continue;
    if (l.startsWith('+')) added++; else if (l.startsWith('-')) removed++;
  }
  return { added, removed };
};
const patchPath = (raw: string): string => { const v = raw.match(/^(?:\*\*\* (?:Update|Add|Delete) File: |\+\+\+ (?:b\/)?)([^\r\n]+)/m)?.[1]?.trim() ?? ''; return v && v !== '/dev/null' ? v : ''; };
const splitLines = (s: string): string[] => { if (!s) return []; const a = s.replace(/\r\n/g, '\n').split('\n'); if (a.length > 1 && a[a.length - 1] === '') a.pop(); return a; };
const buildHunk = (oldS: string, newS: string): { lines: string[]; added: number; removed: number } => {
  const ol = splitLines(oldS), nl = splitLines(newS); if (!ol.length && !nl.length) return { lines: [], added: 0, removed: 0 };
  let pre = 0, suf = 0; while (pre < ol.length && pre < nl.length && ol[pre] === nl[pre]) pre++; while (pre + suf < ol.length && pre + suf < nl.length && ol[ol.length - 1 - suf] === nl[nl.length - 1 - suf]) suf++;
  const removed = Math.max(0, ol.length - pre - suf), added = Math.max(0, nl.length - pre - suf); if (!removed && !added) return { lines: [], added: 0, removed: 0 };
  const cp = Math.max(0, pre - 3), oe = ol.length - suf, ne = nl.length - suf, cs = Math.min(3, suf);
  return { lines: [`@@ -${cp + 1},${(oe - cp) + cs} +${cp + 1},${(ne - cp) + cs} @@`, ...ol.slice(cp, pre).map((l) => ` ${l}`), ...ol.slice(pre, oe).map((l) => `-${l}`), ...nl.slice(pre, ne).map((l) => `+${l}`), ...ol.slice(oe, oe + cs).map((l) => ` ${l}`)], added, removed };
};
function extractEditDiff(rawPath: string, srcs: Array<Record<string, unknown> | undefined>, output: string, isCreate: boolean): { path: string; diff: string; added: number; removed: number } {
  const pickS = (o: Record<string, unknown>, ks: string[]): string => ks.map((k) => (typeof o[k] === 'string' ? (o[k] as string) : '')).find(Boolean) ?? '';
  const pickN = (o: Record<string, unknown>, ks: string[]): number => ks.map((k) => num(o[k])).find((n) => n > 0) ?? 0;
  let path = rawPath;
  const list = srcs.filter((o): o is Record<string, unknown> => Boolean(o && typeof o === 'object'));
  for (const o of list) if (!path) { const ch = Array.isArray(o.changes) ? (o.changes[0] as Record<string, unknown> | undefined) : undefined; path = pickS(o, PATH_K).trim() || str(ch?.path) || patchPath(pickS(o, ['diff', 'patch', 'unified_diff', 'input'])); }
  const hp = path.replace(/^\.\//, '') || 'file';
  const scan = (o: Record<string, unknown>): { diff: string; added: number; removed: number } => {
    const ea = pickN(o, ['added', 'lines_added', 'additions']), er = pickN(o, ['removed', 'lines_removed', 'deletions']), pickC = (a: number, r: number) => (ea || er ? { added: ea, removed: er } : { added: a, removed: r });
    const rawD = ['diff', 'patch', 'unified_diff'].map((k) => str(o[k])).find(Boolean) || (typeof o.input === 'string' && /(?:\*\*\* Begin Patch|(?:^|\n)@@ |\n\+\+\+ |^diff --git )/m.test(o.input) ? o.input.trim() : '');
    if (rawD) { const dc = countDiff(rawD); return { diff: rawD, ...pickC(dc.added, dc.removed) }; }
    if (Array.isArray(o.changes) && o.changes.length) {
      const ps: string[] = []; let ta = 0, tr = 0; for (const c of o.changes) { if (c && typeof c === 'object') { const r = scan(c as Record<string, unknown>); if (r.diff) ps.push(r.diff); ta += r.added; tr += r.removed; } }
      if (ps.length || ta || tr) return { diff: ps.join('\n'), ...pickC(ta, tr) };
    }
    for (const mk of MULTI_K) {
      let arr = Array.isArray(o[mk]) ? (o[mk] as unknown[]) : null;
      if (!arr && typeof o[mk] === 'string' && (o[mk] as string).trim().startsWith('[')) try { const j = JSON.parse(o[mk] as string); if (Array.isArray(j)) arr = j; } catch {}
      if (arr?.length) { const ls: string[] = []; let ta = 0, tr = 0; for (const e of arr) { if (e && typeof e === 'object') { const h = buildHunk(pickS(e as Record<string, unknown>, OLD_K), pickS(e as Record<string, unknown>, NEW_K)); ls.push(...h.lines); ta += h.added; tr += h.removed; } } if (ls.length || ea || er) return { diff: ls.length ? [`--- a/${hp}`, `+++ b/${hp}`, ...ls].join('\n') : '', ...pickC(ta, tr) }; }
    }
    const os = pickS(o, OLD_K), ns = pickS(o, NEW_K), h = buildHunk(os, ns);
    if (h.lines.length) return { diff: [`--- ${isCreate && !os ? '/dev/null' : `a/${hp}`}`, `+++ b/${hp}`, ...h.lines].join('\n'), ...pickC(h.added, h.removed) };
    return { diff: '', added: ea, removed: er };
  };
  let diff = '', added = 0, removed = 0;
  for (const o of list) { const r = scan(o); if (!diff && r.diff) diff = r.diff; if (!added && !removed && (r.added || r.removed)) { added = r.added; removed = r.removed; } }
  if (!added && !removed) for (const h of [output, ...list.map((o) => str(o.output))]) {
    if (!h) continue;
    if (/(?:\*\*\* Begin Patch|(?:^|\n)@@ |\n\+\+\+ |^diff --git )/m.test(h)) { const dc = countDiff(h); if (dc.added || dc.removed) { added = dc.added; removed = dc.removed; break; } }
    const pm = h.match(/(?:^|[\s(,])\+([0-9]+)(?:[\s/,]+-([0-9]+))?(?=$|[\s),]|line)/i); if (pm?.[1]) { added = +pm[1] || 0; removed = +(pm[2] ?? 0) || 0; break; }
    const ins = h.match(/(\d+)\s+insertion/i)?.[1], del = h.match(/(\d+)\s+deletion/i)?.[1]; if (ins || del) { added = ins ? +ins : 0; removed = del ? +del : 0; break; }
  }
  return { path, diff, added, removed };
}

export function stepLabelsMatch(rawA: string, rawB: string): boolean {
  const clean = (s: string): string => s.replace(/\s+/g, ' ').trim().toLowerCase().replace(/^(?:\$|ran|exec)\s+/i, '').trim();
  const stripEll = (s: string): [string, boolean] => (s.endsWith('...') ? [s.slice(0, -3).trimEnd(), true] : s.endsWith('…') ? [s.slice(0, -1).trimEnd(), true] : [s, false]);
  const a = clean(rawA), b = clean(rawB); if (!a || !b) return false;
  if (a === b) return true;
  const [sa, ea] = stripEll(a), [sb, eb] = stripEll(b);
  if (sa && sa === sb) return true;
  const [sh, shEll, lg] = sa.length <= sb.length ? [sa, ea, sb] : [sb, eb, sa];
  const body = sh.replace(/^(?:read|edited|wrote|created|patched|searched|web search:|browsed)\s+/i, '').trim();
  return ((shEll && body.length >= 24) || body.length >= 80) && lg.startsWith(sh);
}
const preferFullerLabel = (prev: string, next: string): string => {
  const p = prev.trim(), n = next.trim(); if (!n) return p; if (!p) return n;
  const pe = p.endsWith('...') || p.endsWith('…'), ne = n.endsWith('...') || n.endsWith('…');
  return (pe && !ne) || (pe === ne && n.length >= p.length) ? n : p;
};

export function normalizeActivitySteps(normalizedSteps?: Array<Record<string, unknown>>, rawSteps?: Array<Record<string, unknown>>, opts?: { isWorking?: boolean }): NormalizedStep[] {
  const src = Array.isArray(normalizedSteps) && normalizedSteps.length > 0 ? normalizedSteps : (rawSteps ?? []);
  const out: NormalizedStep[] = [], calls = new Map<string, number>();
  for (let i = 0; i < src.length; i++) {
    const it = src[i]; if (!it || typeof it !== 'object') continue;
    const who = str(it.who), rawText = str(it.text);
    let p: Record<string, unknown> = {};
    if (rawText.startsWith('{')) try { const o = JSON.parse(rawText) as Record<string, unknown>; if (o && typeof o === 'object') p = o; } catch {}
    const rawArgs = p.arguments ?? p.args ?? p.parameters ?? it.arguments ?? it.args;
    let args: Record<string, unknown> | undefined = rawArgs && typeof rawArgs === 'object' ? (rawArgs as Record<string, unknown>) : undefined;
    if (!args && typeof rawArgs === 'string' && rawArgs.trim().startsWith('{')) try { const j = JSON.parse(rawArgs); if (j && typeof j === 'object') args = j as Record<string, unknown>; } catch {}
    const cmdLine = who === 'command' && !rawText.startsWith('{') ? (rawText.split('\n')[0] ?? '').trim() : '';
    const cmdOut = who === 'command' && !rawText.startsWith('{') ? rawText.split('\n').slice(1).join('\n').trim() : '';
    const tool = str(it.tool) || str(p.tool) || str(p.name);
    const rawLabel = str(it.label) || str(it.target) || str(p.label) || str(p.command) || str(args?.command) || str(args?.CommandLine) || str(args?.toolSummary) || cmdLine;
    if (isBookkeepingStep(who, tool, rawLabel, rawText)) continue;
    const firstCh = Array.isArray(p.changes) ? (p.changes[0] as Record<string, unknown> | undefined) : undefined;
    let path = str(it.path) || str(it.file_path) || str(p.path) || str(p.file_path) || str(p.Path) || str(firstCh?.path) || str(args?.path) || str(args?.Path) || str(args?.file_path) || str(args?.TargetFile) || str(args?.AbsolutePath);
    let kind = parseKind(str(it.kind)), verb = str(it.verb);
    const leaf = tool.toLowerCase().split(/[:/.]/).pop() ?? '';
    if (!verb) {
      if (who === 'gate' || who === 'check') { kind = 'gate'; verb = 'Checked'; }
      else if (who === 'files' || who === 'edit' || isEditTool(tool)) { kind = 'edit'; verb = (leaf.startsWith('write') || leaf === 'create_file' || str(p.kind) === 'create' || str(p.kind) === 'add') ? 'Created' : 'Edited'; }
      else if (/^(read|view|list|glob|find)/.test(leaf)) { kind = 'read'; verb = 'Read'; }
      else if (/^(grep|search|web_search)/.test(leaf)) { kind = 'search'; verb = 'Searched'; }
      else if (who === 'command' || /^(run_command|bash|shell|exec|command|mac_shell|vm_shell|windows_shell)/.test(leaf)) { kind = 'command'; verb = 'Ran'; }
      else if (who === 'subagent' || /^(spawn_subagent|invoke_subagent)/.test(leaf)) { kind = 'subagent'; verb = 'Delegated'; }
      else verb = path ? 'Read' : 'Ran';
    }
    let output = str(it.output) || str(it.output_preview) || str(p.output) || str(p.result) || cmdOut;
    const isEdit = kind === 'edit' || who === 'files' || who === 'edit' || isEditTool(tool);
    const ex = isEdit ? extractEditDiff(path, [args, p, it], output, verb === 'Created' || leaf.startsWith('write') || leaf.endsWith('_put_file')) : { path, diff: str(it.diff) || str(p.diff), added: num(it.added) || num(p.added), removed: num(it.removed) || num(p.removed) };
    if (!path && ex.path) path = ex.path;
    const target = path || rawLabel || tool || rawText.slice(0, 120); if (!target) continue;
    if (!output && PROSE_WHO.has(who.toLowerCase()) && rawText && !rawText.startsWith('{') && (rawText.length > target.length || rawText.includes('\n') || /hive:\/\//i.test(rawText))) output = rawText;
    const stLow = (str(it.status) || str(p.status)).toLowerCase();
    const status: NormalizedStep['status'] = /^(running|working|in_?progress|pending|started)$/.test(stLow) ? 'running' : who === 'error' || /^(error|failed|blocked)$/.test(stLow) ? 'error' : 'ok';
    const callKey = str(it.call_id) || str(p.call_id) || str(p.step_id) || str(p.id);
    const step: NormalizedStep = { id: String(it.id ?? `step-${i}`), at: num(it.at), kind, verb, label: rawLabel || target, target, path, status, added: ex.added, removed: ex.removed, diff: ex.diff || undefined, duration_ms: num(it.duration_ms) || num(p.duration_ms) || undefined, output: output || undefined, subagent_id: str(it.subagent_id) || undefined, subagent_name: str(it.subagent_name) || undefined };
    let hit = callKey && calls.has(callKey) ? calls.get(callKey)! : -1;
    if (hit < 0 && step.id !== `step-${i}`) hit = out.findIndex((x) => x.id === step.id);
    if (hit < 0) {
      for (let j = out.length - 1; j >= 0; j--) {
        const pr = out[j];
        if (pr && pr.status === 'running' && (pr.kind === step.kind || pr.verb === step.verb) && (stepLabelsMatch(pr.label, step.label) || stepLabelsMatch(pr.target, step.target))) { hit = j; break; }
      }
    }
    const prev = hit >= 0 ? out[hit] : undefined;
    if (prev) {
      out[hit] = { ...prev, ...step, id: prev.id, label: preferFullerLabel(prev.label, step.label), target: preferFullerLabel(prev.target, step.target), status: step.status === 'running' ? prev.status : step.status, added: Math.max(prev.added, step.added), removed: Math.max(prev.removed, step.removed), diff: step.diff ?? prev.diff, output: step.output ?? prev.output };
      if (callKey) calls.set(callKey, hit);
    } else {
      if (callKey) calls.set(callKey, out.length);
      out.push(step);
    }
  }
  const isWorking = opts?.isWorking ?? true;
  let tailStart = out.length;
  if (isWorking) { let i = out.length - 1; while (i >= 0 && out[i]?.status === 'running') i--; tailStart = i + 1; }
  for (let i = 0; i < tailStart; i++) { const cur = out[i]; if (cur && cur.status === 'running') out[i] = { ...cur, status: 'ok' }; }
  return out;
}
