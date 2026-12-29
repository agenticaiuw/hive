import type { NormalizedStep } from '../types/hive.js';

const BOOKKEEPING = new Set(['add_tasks', 'start_tasks', 'end_tasks', 'task_status', 'report_progress', 'context', 'influence', 'update_steps', 'update_focus', 'end_turn', '__end__']);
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

export function normalizeActivitySteps(normalizedSteps?: Array<Record<string, unknown>>, rawSteps?: Array<Record<string, unknown>>): NormalizedStep[] {
  const src = Array.isArray(normalizedSteps) && normalizedSteps.length > 0 ? normalizedSteps : (rawSteps ?? []);
  const out: NormalizedStep[] = [];
  for (let i = 0; i < src.length; i++) {
    const it = src[i]; if (!it || typeof it !== 'object') continue;
    const who = str(it.who), rawText = str(it.text);
    let p: Record<string, unknown> = {};
    if (rawText.startsWith('{')) try { const o = JSON.parse(rawText) as Record<string, unknown>; if (o && typeof o === 'object') p = o; } catch {}
    const tool = str(it.tool) || str(p.tool) || str(p.name), rawLabel = str(it.label) || str(it.target) || str(p.label) || str(p.command);
    if (isBookkeepingStep(who, tool, rawLabel, rawText)) continue;
    const args = (p.arguments ?? p.args) as Record<string, unknown> | undefined;
    const path = str(it.path) || str(it.file_path) || str(args?.path) || str(args?.Path) || str(args?.file_path);
    let kind = parseKind(str(it.kind)), verb = str(it.verb);
    if (!verb) {
      const leaf = tool.toLowerCase().split(/[:/.]/).pop() ?? '';
      if (who === 'gate' || who === 'check') { kind = 'gate'; verb = 'Checked'; }
      else if (who === 'files' || /^(edit|write|replace|multi_replace|apply_patch)/.test(leaf)) { kind = 'edit'; verb = leaf.startsWith('write') ? 'Created' : 'Edited'; }
      else if (/^(read|view|list|glob|find)/.test(leaf)) { kind = 'read'; verb = 'Read'; }
      else if (/^(grep|search|web_search)/.test(leaf)) { kind = 'search'; verb = 'Searched'; }
      else if (who === 'command' || /^(run_command|bash|shell|exec|command)/.test(leaf)) { kind = 'command'; verb = 'Ran'; }
      else if (who === 'subagent' || /^(spawn_subagent|invoke_subagent)/.test(leaf)) { kind = 'subagent'; verb = 'Delegated'; }
      else verb = path ? 'Read' : 'Ran';
    }
    const target = path || rawLabel || tool || rawText.slice(0, 120); if (!target) continue;
    const stLow = (str(it.status) || str(p.status)).toLowerCase();
    const status: NormalizedStep['status'] = /^(running|working|in_?progress|pending|started)$/.test(stLow) ? 'running' : who === 'error' || /^(error|failed|blocked)$/.test(stLow) ? 'error' : 'ok';
    const output = str(it.output) || str(it.output_preview) || str(p.output) || str(p.result);
    const step: NormalizedStep = { id: String(it.id ?? `step-${i}`), at: num(it.at), kind, verb, label: rawLabel || target, target, path, status, added: num(it.added), removed: num(it.removed), diff: str(it.diff) || undefined, duration_ms: num(it.duration_ms) || num(p.duration_ms) || undefined, output: output || undefined, subagent_id: str(it.subagent_id) || undefined, subagent_name: str(it.subagent_name) || undefined };
    const prev = out[out.length - 1];
    if (prev && ((prev.id === step.id && step.id !== `step-${i}`) || (prev.status === 'running' && prev.verb === step.verb && prev.target === step.target))) out[out.length - 1] = { ...prev, ...step, diff: step.diff ?? prev.diff, output: step.output ?? prev.output };
    else out.push(step);
  }
  return out;
}
