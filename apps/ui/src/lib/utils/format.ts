import type { HiveProject, HiveTask } from '../types/hive.js';
import { BARE_HIVE_LINK_RE, parseHiveLink } from './hive-links.js';

export const cleanLabel = (s: unknown): string => String(s ?? '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\s*\([0-9a-f]{7,10}\)/g, '').replace(/\s*#\d{3,5}\b/g, '').replace(/\s*[·|¶§]\s*/g, ' — ').replace(/\s+/g, ' ').trim();
export const prettySlug = (slug: string): string => (!slug ? 'General' : slug.replace(/[-_]+/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase()));
export function projectLabel(p: Pick<HiveProject, 'slug' | 'name' | 'title' | 'path'>): string {
  const base = p.path?.replace(/\\/g, '/').replace(/\/+$/, '').split('/').filter(Boolean).pop();
  return (base || p.name || p.title || prettySlug(p.slug)).trim();
}
export const isTaskDone = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'done';
export const isTaskInProgress = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'working';
export const isTaskNotStarted = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'open' || t.status === 'queued' || t.status === 'waiting_on' || t.status === 'idle';
export const taskDisplayTime = (t: { status?: string; completed_at?: number; outcome_at?: number; updated?: number; at?: number }): number => {
  if (t.status === 'done') return Number(t.completed_at || t.outcome_at || t.updated || t.at || 0);
  return Number(t.updated || t.at || 0);
};
export const isTaskUnread = (t: { status?: string; reviewed_at?: number; updated?: number; at?: number; completed_at?: number; outcome_at?: number }): boolean => {
  if (t.status !== 'done' && t.status !== 'needs') return false;
  const rev = Number(t.reviewed_at ?? 0), refTs = t.status === 'done' ? taskDisplayTime(t) : Number(t.updated ?? t.at ?? 0);
  return rev <= 0 || (refTs > 0 && rev < refTs);
};

/** Wall-clock elapsed ms: active tasks ALWAYS use started_at -> now (never fragmented active_ms). */
export function computeWallClockMs(t: { status?: string; started_at?: number; completed_at?: number; at?: number; updated?: number }, now = Date.now()): number {
  const start = Number(t.started_at || t.at || 0);
  if (start <= 0) return 0;
  if (t.status === 'done') { const end = Number(t.completed_at || t.updated || 0); return end > start ? end - start : 0; }
  return t.status === 'working' || t.status === 'needs' ? Math.max(0, now - start) : 0;
}
export function formatDurationCompact(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  if (totalSec < 60) return `${totalSec}s`;
  const mins = Math.floor(totalSec / 60), secs = totalSec % 60;
  if (mins < 60) return secs > 0 && mins < 10 ? `${mins}m ${secs}s` : `${mins}m`;
  const hrs = Math.floor(mins / 60), rem = mins % 60;
  return rem > 0 ? `${hrs}h ${rem}m` : `${hrs}h`;
}
export const formatWallClockElapsed = (t: { status?: string; started_at?: number; completed_at?: number; at?: number; updated?: number }, now = Date.now()): string => {
  const ms = computeWallClockMs(t, now);
  return ms > 0 ? formatDurationCompact(ms) : '';
};
export function formatRelativeTime(at?: number, now = Date.now()): string {
  const ts = Number(at || 0); if (ts <= 0) return '';
  const m = Math.max(0, (now - ts) / 60_000);
  return m < 1 ? 'just now' : m < 60 ? `${Math.floor(m)}m ago` : m < 1440 ? `${Math.floor(m / 60)}h ago` : `${Math.floor(m / 1440)}d ago`;
}
export const escapeHtml = (raw: string): string => raw.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

const TEX_L: Record<string, string> = { alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ϵ', varepsilon: 'ε', zeta: 'ζ', eta: 'η', theta: 'θ', iota: 'ι', kappa: 'κ', lambda: 'λ', mu: 'μ', nu: 'ν', xi: 'ξ', pi: 'π', rho: 'ρ', sigma: 'σ', tau: 'τ', upsilon: 'υ', phi: 'ϕ', varphi: 'φ', chi: 'χ', psi: 'ψ', omega: 'ω' };
const TEX_U: Record<string, string> = { Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π', Sigma: 'Σ', Upsilon: 'Υ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω' };
const TEX_S: Record<string, string> = { nabla: '∇', partial: '∂', hbar: 'ℏ', ell: 'ℓ', infty: '∞', emptyset: '∅', varnothing: '∅', sim: '∼', approx: '≈', equiv: '≡', propto: '∝', neq: '≠', ne: '≠', le: '≤', leq: '≤', ge: '≥', geq: '≥', pm: '±', mp: '∓', times: '×', div: '÷', cdot: '\u00B7', ast: '∗', circ: '∘', oplus: '⊕', otimes: '⊗', to: '→', rightarrow: '→', leftarrow: '←', leftrightarrow: '↔', mapsto: '↦', Rightarrow: '⇒', implies: '⇒', Leftarrow: '⇐', Leftrightarrow: '⇔', iff: '⇔', in: '∈', notin: '∉', subset: '⊂', subseteq: '⊆', supset: '⊃', supseteq: '⊇', cup: '∪', cap: '∩', setminus: '∖', forall: '∀', exists: '∃', neg: '¬', land: '∧', lor: '∨', mid: '∣', sum: '∑', prod: '∏', int: '∫', oint: '∮', dots: '…', ldots: '…', cdots: '⋯', langle: '⟨', rangle: '⟩', prime: '′', degree: '°', '{': '{', '}': '}', '%': '%', _: '_', $: '$', '&': '&', '#': '#', '|': '‖' };
const TEX_FN = new Set(['sin', 'cos', 'tan', 'cot', 'sec', 'csc', 'exp', 'log', 'ln', 'lim', 'sup', 'inf', 'max', 'min', 'arg', 'det', 'dim', 'gcd', 'ker', 'deg', 'Tr', 'tr', 'rank']);
const TEX_ACC: Record<string, string> = { dot: '˙', ddot: '¨', hat: '^', widehat: '^', bar: '¯', overline: '¯', tilde: '~', widetilde: '~', vec: '→' };
const TEX_SP: Record<string, string> = { ',': '0.17em', ':': '0.22em', ';': '0.28em', ' ': '0.25em', quad: '1em', qquad: '2em', '!': '-0.17em' };
const TEX_BB: Record<string, string> = { R: 'ℝ', C: 'ℂ', Z: 'ℤ', N: 'ℕ', Q: 'ℚ', P: 'ℙ', E: '𝔼', H: 'ℍ', F: '𝔽', 1: '𝟙' };
const TEX_ENV: Record<string, [string, string]> = { cases: ['{', ''], pmatrix: ['(', ')'], bmatrix: ['[', ']'], Bmatrix: ['{', '}'], vmatrix: ['|', '|'] };
const TEX_SKIP = new Set(['displaystyle', 'textstyle', 'scriptstyle', 'limits', 'nolimits', 'nonumber', 'big', 'Big', 'bigg', 'Bigg', 'bigl', 'bigr']);

export function renderLatexMathMl(tex: string, display = false): string {
  const src = String(tex || '').trim(); if (!src) return '';
  const parse = (s: string, d = 0): string => {
    if (d > 10) return `<mtext>${escapeHtml(s)}</mtext>`;
    let i = 0; const n = s.length, ws = (): void => { while (i < n && /\s/.test(s[i] ?? '')) i++; };
    const cmdOf = (): string => { i++; if (i >= n) return ''; if (!/[a-zA-Z]/.test(s[i] ?? '')) return s[i++] ?? ''; let k = ''; while (i < n && /[a-zA-Z]/.test(s[i] ?? '')) k += s[i++]; return k; };
    const arg = (): string => { ws(); if (i >= n) return ''; if (s[i] !== '{') return s[i] === '\\' ? `\\${cmdOf()}` : (s[i++] ?? ''); i++; let lv = 1, o = ''; while (i < n && lv > 0) { const c = s[i++] ?? ''; if (c === '\\' && i < n) { o += c + (s[i++] ?? ''); continue; } if (c === '{') { lv++; o += c; } else if (c === '}') { lv--; if (lv > 0) o += c; } else o += c; } return o; };
    const atom = (): string => {
      ws(); if (i >= n) return ''; const c = s[i] ?? '';
      if (c === '{') return `<mrow>${parse(arg(), d + 1)}</mrow>`;
      if (c === '\\') {
        const k = cmdOf(); if (TEX_SKIP.has(k)) return '';
        if (k === 'left' || k === 'right') { ws(); if (i < n && s[i] === '.') { i++; return ''; } if (i < n && s[i] === '\\') { const dc = cmdOf(); return `<mo stretchy="true">${escapeHtml(TEX_S[dc] || dc)}</mo>`; } return i < n ? `<mo stretchy="true">${escapeHtml(s[i++] ?? '')}</mo>` : ''; }
        if (k in TEX_SP) return `<mspace width="${TEX_SP[k]}"/>`;
        if (k === 'text' || k === 'textrm' || k === 'mbox') return `<mtext>${escapeHtml(arg())}</mtext>`;
        if (k === 'operatorname' || k === 'mathrm' || k === 'mathbf' || k === 'boldsymbol' || k === 'bm' || k === 'mathtt' || k === 'mathit') { const mv = (k === 'mathbf' || k === 'boldsymbol' || k === 'bm') ? 'bold' : k === 'mathtt' ? 'monospace' : k === 'mathit' ? 'italic' : 'normal', r = arg(); return /^[a-zA-Z0-9\s._-]+$/.test(r) ? `<mi mathvariant="${mv}">${escapeHtml(r)}</mi>` : `<mrow mathvariant="${mv}">${parse(r, d + 1)}</mrow>`; }
        if (k === 'mathbb') return `<mi mathvariant="normal">${escapeHtml([...arg()].map((ch) => TEX_BB[ch] || ch).join(''))}</mi>`;
        if (k === 'frac' || k === 'dfrac' || k === 'tfrac') return `<mfrac><mrow>${parse(arg(), d + 1)}</mrow><mrow>${parse(arg(), d + 1)}</mrow></mfrac>`;
        if (k === 'binom') return `<mrow><mo stretchy="true">(</mo><mfrac linethickness="0"><mrow>${parse(arg(), d + 1)}</mrow><mrow>${parse(arg(), d + 1)}</mrow></mfrac><mo stretchy="true">)</mo></mrow>`;
        if (k === 'sqrt') { ws(); let idx = ''; if (i < n && s[i] === '[') { i++; while (i < n && s[i] !== ']') idx += s[i++]; if (i < n) i++; } const b = parse(arg(), d + 1); return idx ? `<mroot><mrow>${b}</mrow><mrow>${parse(idx, d + 1)}</mrow></mroot>` : `<msqrt><mrow>${b}</mrow></msqrt>`; }
        if (k in TEX_ACC) return `<mover accent="true"><mrow>${parse(arg(), d + 1)}</mrow><mo>${escapeHtml(TEX_ACC[k] ?? '')}</mo></mover>`;
        if (k === 'begin') { const env = arg(), end = `\\end{${env}}`, idx = s.indexOf(end, i), inn = idx >= 0 ? s.slice(i, idx) : s.slice(i); i = idx >= 0 ? idx + end.length : n; const tbl = `<mtable>${inn.split(/\\\\/).map((r) => r.trim()).filter(Boolean).map((r) => `<mtr>${r.split('&').map((cl) => `<mtd>${parse(cl, d + 1)}</mtd>`).join('')}</mtr>`).join('')}</mtable>`, dl = TEX_ENV[env]; return dl ? `<mrow>${dl[0] ? `<mo stretchy="true">${escapeHtml(dl[0])}</mo>` : ''}${tbl}${dl[1] ? `<mo stretchy="true">${escapeHtml(dl[1])}</mo>` : ''}</mrow>` : tbl; }
        if (k in TEX_L) return `<mi>${TEX_L[k]}</mi>`; if (k in TEX_U) return `<mi mathvariant="normal">${TEX_U[k]}</mi>`;
        if (TEX_FN.has(k)) return `<mi mathvariant="normal">${k}</mi>`;
        if (k in TEX_S) return `<mo>${escapeHtml(TEX_S[k] ?? '')}</mo>`;
        return `<mi mathvariant="normal">${escapeHtml(k)}</mi>`;
      }
      i++;
      if (c === '-') return '<mo>−</mo>'; if (c === '\'') return '<mo>′</mo>';
      if (/[0-9]/.test(c)) { let num = c; while (i < n && (/[0-9]/.test(s[i] ?? '') || (s[i] === '.' && /[0-9]/.test(s[i + 1] ?? '')))) num += s[i++]; return `<mn>${num}</mn>`; }
      return /[a-zA-Z]/.test(c) ? `<mi>${c}</mi>` : `<mo>${escapeHtml(c)}</mo>`;
    };
    const items: string[] = [];
    while (i < n) {
      ws(); if (i >= n) break; if (s[i] === '}') { i++; break; }
      let base = (s[i] === '^' || s[i] === '_') ? '<mrow></mrow>' : atom(), sub = '', sup = '';
      for (;;) { const sv = i; ws(); if (i < n && s[i] === '\'') { let pr = ''; while (i < n && s[i] === '\'') { pr += '′'; i++; } sup = sup ? `<mrow>${sup}<mo>${pr}</mo></mrow>` : `<mo>${pr}</mo>`; continue; } if (i < n && (s[i] === '^' || s[i] === '_')) { const up = s[i++] === '^', v = atom() || '<mrow></mrow>'; if (up) sup = v; else sub = v; continue; } i = sv; break; }
      if (sub || sup) { const big = display && ['∑', '∏', '∫', '∮'].some((op) => base.includes(`>${op}<`)); base = sub && sup ? (big ? `<munderover>${base}${sub}${sup}</munderover>` : `<msubsup>${base}${sub}${sup}</msubsup>`) : sup ? (big ? `<mover>${base}${sup}</mover>` : `<msup>${base}${sup}</msup>`) : (big ? `<munder>${base}${sub}</munder>` : `<msub>${base}${sub}</msub>`); }
      if (base) items.push(base);
    }
    return items.length === 1 ? (items[0] ?? '') : items.join('');
  };
  return `<math xmlns="http://www.w3.org/1998/Math/MathML" display="${display ? 'block' : 'inline'}"><mrow>${parse(src, 0)}</mrow></math>`;
}
function maskMath(text: string, tokens: string[]): string {
  let out = '', i = 0; const n = text.length, push = (tx: string, dp: boolean): string => { const idx = tokens.length; tokens.push(renderLatexMathMl(tx, dp)); return `\uE002MATH${idx}\uE003`; };
  while (i < n) {
    const c = text[i] ?? '';
    if (c === '\\') { if (text[i + 1] === '(' || text[i + 1] === '[') { const dp = text[i + 1] === '[', end = text.indexOf(dp ? '\\]' : '\\)', i + 2); if (end > i + 2 && text.slice(i + 2, end).trim()) { out += push(text.slice(i + 2, end), dp); i = end + 2; continue; } } out += c + (text[i + 1] ?? ''); i += 2; continue; }
    if (c === '$') {
      if (text[i + 1] === '$') { const end = text.indexOf('$$', i + 2); if (end > i + 2 && text.slice(i + 2, end).trim()) { out += push(text.slice(i + 2, end), true); i = end + 2; continue; } out += '$$'; i += 2; continue; }
      if (i + 1 < n && !/\s/.test(text[i + 1] ?? '')) { let j = i + 1, hit = -1; while (j < n) { if (text[j] === '\\') { j += 2; continue; } if (text[j] === '\n') break; if (text[j] === '$') { if (!/\s/.test(text[j - 1] ?? '') && !/[0-9$]/.test(text[j + 1] ?? '')) hit = j; break; } j++; } if (hit > i + 1) { out += push(text.slice(i + 1, hit), false); i = hit + 1; continue; } }
    }
    out += c; i++;
  }
  return out;
}

export interface OutcomeVisual { src: string; alt: string; }
const F_EXT = 'md|markdown|mdx|txt|pdf|html|htm|sh|bash|zsh|rs|swift|py|js|mjs|cjs|ts|tsx|jsx|svelte|json|toml|yaml|yml|css|scss|sql|lean|c|h|cpp|go|java|kt|csv|tsv|xml|png|jpg|jpeg|webp|svg|tex';
const F_PATH = `(?:~\\/|\\.\\.?\\/|\\/)?(?:[A-Za-z0-9_.-]+\\/)*[A-Za-z0-9_.-]+\\.(?:${F_EXT})`;
const F_LINE_CODE = ':L?\\d+(?:(?:-L?\\d+)?(?:,\\s*L?\\d+(?:-L?\\d+)?)*|:\\d+)';
const F_LINE_PROSE = ':L?\\d+(?:(?:-L?\\d+)?(?:,L?\\d+(?:-L?\\d+)?)*|:\\d+)';
const CODE_F_RE = new RegExp(`^${F_PATH}(?:${F_LINE_CODE})?$`, 'i');
const PROSE_F_RE = new RegExp(`https?:\\/\\/[^\\s<>"')]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\\.[A-Za-z]{2,}|(?<![A-Za-z0-9_@/.:-])(${F_PATH}(?:${F_LINE_PROSE})?)(?![A-Za-z0-9_/-]|\\.[A-Za-z0-9])`, 'gi');
const FILE_LOC_RE = /^(.*?):L?(\d+)(?:(?:-L?\d+)?(?:,\s*L?\d+(?:-L?\d+)?)*|:\d+)$/i;
const ROUTE_RE = /(?<![A-Za-z0-9_@:/-])(?:(?:hive:\/\/app\/|\/app\/)([a-z0-9][a-z0-9._-]{0,95})|\/api\/tasks\/(\d+)\/view)(?![A-Za-z0-9_/-])/gi;
const RULE_RE = /https?:\/\/[^\s<>"')]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}|(?<![A-Za-z0-9_/:.-])R(\d{1,5})(?![A-Za-z0-9_-])/g;
const IMG_EXT_RE = /\.(?:png|jpe?g|webp|gif|svg|heic)(?:[?#]|$)/i;
const CHEV_SVG = '<svg class="md-chev" width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.5 6.25 8 9.75l3.5-3.5"/></svg>';
const fileLink = (raw: string, inner: string): string => { const m = raw.match(FILE_LOC_RE), p = (m?.[1] ?? raw).replace(/^\.\//, ''), ln = m?.[2] && Number(m[2]) > 0 ? String(Number(m[2])) : '', h = `hive://file?path=${encodeURIComponent(p)}${ln ? `#L${ln}` : ''}`; return `<a href="${escapeHtml(h)}" class="hive-link hive-file-link" data-hive-file="${escapeHtml(p)}"${ln ? ` data-hive-line="${escapeHtml(ln)}"` : ''} data-hive-href="${escapeHtml(h)}" title="${escapeHtml(raw)}">${inner}</a>`; };
const hiveLink = (h: string, inner: string, title?: string): string => { const fm = h.match(/^hive:\/\/file\?([^#]+)/i), p = fm?.[1] ? (new URLSearchParams(fm[1]).get('path') ?? '') : '', ln = h.match(/#L(\d+)/i)?.[1] ?? ''; return `<a href="${escapeHtml(h)}" class="hive-link" data-hive-href="${escapeHtml(h)}"${p ? ` data-hive-file="${escapeHtml(p)}"` : ''}${ln ? ` data-hive-line="${escapeHtml(ln)}"` : ''}${title ? ` title="${escapeHtml(title)}"` : ''}>${inner}</a>`; };
function linkifyBareHive(seg: string, stash: (h: string) => string): string {
  return seg.replace(BARE_HIVE_LINK_RE, (rawEsc) => {
    let body = rawEsc, trail = '';
    while (body.length > 0 && /[.,;:!?]$/.test(body) && !/&(?:amp|lt|gt|quot|#39);$/.test(body)) { trail = body.slice(-1) + trail; body = body.slice(0, -1); }
    const url = body.replace(/&amp;/g, '&');
    return parseHiveLink(url) ? `${stash(hiveLink(url, escapeHtml(url), url))}${trail}` : rawEsc;
  });
}

function inlineRich(raw: string, onVisual?: (v: OutcomeVisual) => void): string {
  const cs: string[] = [], ms: string[] = [], ls: string[] = [];
  const stash = (h: string): string => { const i = ls.length; ls.push(h); return `\uE002LNK${i}\uE003`; };
  const expCode = (s: string): string => s.replace(/\uE002CODE(\d+)\uE003/g, (_, i: string) => `<code class="md-code">${escapeHtml(cs[Number(i)] ?? '')}</code>`);
  let masked = String(raw || '').replace(/`([^`]+)`/g, (_, c: string) => { const i = cs.length; cs.push(c); return `\uE002CODE${i}\uE003`; });
  if (masked.includes('$') || masked.includes('\\(') || masked.includes('\\[')) masked = maskMath(masked, ms);
  let out = escapeHtml(masked).replace(/\*\*((?:(?!\*\*).)+)\*\*/g, '<strong>$1</strong>').replace(/(?<![\w*])\*(?!\s|\*)([^*]+?)(?<!\s|\*)\*(?![\w*])/g, '<em>$1</em>');
  out = out.replace(/(!?)\[([^\]]*)\]\(((?:[^()\s]|\([^()\s]*\))+)\)/g, (m, bang: string, rl: string, rh: string) => {
    const h = rh.replace(/&amp;/g, '&').trim(), lbl = expCode(rl), plain = lbl.replace(/<[^>]+>/g, '').trim();
    if (bang && /^(?:\/api\/files\/|https?:\/\/|data:image\/|blob:)/i.test(h)) { onVisual?.({ src: h, alt: plain || 'Visual output' }); return ''; }
    if (/^hive:\/\//i.test(h)) return stash(hiveLink(h, lbl || escapeHtml(h)));
    if (/^file:\/\//i.test(h)) { let fp = h.slice(7); try { fp = decodeURIComponent(fp); } catch {} return stash(fileLink(fp.replace(/#L(\d+)(?:-L?\d+)?$/i, ':$1'), lbl || escapeHtml(fp))); }
    if (/^\/app\/[a-z0-9._-]+/i.test(h)) return stash(hiveLink(`hive://app/${h.slice(5)}`, lbl || escapeHtml(h)));
    const tv = h.match(/^\/api\/tasks\/(\d+)\/view$/i); if (tv?.[1]) return stash(hiveLink(`hive://task-view/${tv[1]}`, lbl || escapeHtml(h)));
    if (/^\/api\/files\//i.test(h)) { if (IMG_EXT_RE.test(h) || IMG_EXT_RE.test(plain)) { onVisual?.({ src: h, alt: plain || 'Image' }); return stash(`<a href="${escapeHtml(h)}" class="hive-link" data-hive-lightbox="${escapeHtml(h)}" data-hive-alt="${escapeHtml(plain || 'Image')}">${lbl || 'Image'}</a>`); } return stash(fileLink(h, lbl || escapeHtml(h))); }
    return /^https?:\/\//i.test(h) ? stash(`<a class="md-link" href="${escapeHtml(h)}" data-hive-external="1" target="_blank" rel="noopener">${lbl || escapeHtml(h)}</a>`) : m;
  });
  if (cs.length) out = out.replace(/\uE002CODE(\d+)\uE003/g, (_, i: string) => { const rc = cs[Number(i)] ?? '', tr = rc.trim(); if (parseHiveLink(tr)) return stash(hiveLink(tr, `<code class="md-code">${escapeHtml(rc)}</code>`, tr)); const rm = tr.match(/^(?:\/app\/([a-z0-9][a-z0-9._-]{0,95})|\/api\/tasks\/(\d+)\/view)$/i); if (rm) return stash(hiveLink(rm[1] ? `hive://app/${rm[1].replace(/\.+$/, '')}` : `hive://task-view/${rm[2]}`, `<code class="md-code">${escapeHtml(rc)}</code>`, tr)); return CODE_F_RE.test(tr) && !/:\/\//.test(tr) && !tr.includes('@') ? stash(fileLink(tr, `<code class="md-code">${escapeHtml(rc)}</code>`)) : stash(`<code class="md-code">${escapeHtml(rc)}</code>`); });
  out = out.split(/(<[^>]+>|\uE002[A-Z]+\d+\uE003)/g).map((seg) => (!seg || seg.startsWith('<') || seg.startsWith('\uE002')) ? seg : linkifyBareHive(seg, stash)).join('');
  out = out.split(/(<[^>]+>|\uE002[A-Z]+\d+\uE003)/g).map((seg) => (!seg || seg.startsWith('<') || seg.startsWith('\uE002')) ? seg : seg.replace(PROSE_F_RE, (m, fp?: string) => (fp ? stash(fileLink(fp, escapeHtml(fp))) : m)).replace(ROUTE_RE, (m, sl?: string, tid?: string) => stash(hiveLink(sl ? `hive://app/${sl.replace(/\.+$/, '')}` : `hive://task-view/${tid}`, escapeHtml(m), m)))).join('');
  out = out.split(/(<[^>]+>|\uE002[A-Z]+\d+\uE003)/g).map((seg) => (!seg || seg.startsWith('<') || seg.startsWith('\uE002')) ? seg : seg.replace(RULE_RE, (m, rid?: string) => (rid && Number(rid) > 0 ? stash(`<a href="hive://rule/${rid}" class="hive-link" data-hive-href="hive://rule/${rid}">R${rid}</a>`) : m))).join('');
  if (ls.length) out = out.replace(/\uE002LNK(\d+)\uE003/g, (_, i: string) => ls[Number(i)] ?? '');
  if (ms.length) out = out.replace(/\uE002MATH(\d+)\uE003/g, (_, i: string) => ms[Number(i)] ?? '');
  return out;
}

export function renderRichMarkdown(raw: string, opts: { stripDiffs?: boolean; onVisual?: (v: OutcomeVisual) => void } = {}): string {
  const cleaned = String(raw || '').replace(/\s*\[M\d+\]/g, '').replace(/\r\n/g, '\n'); if (!cleaned.trim()) return '';
  const lines = cleaned.split('\n'), out: string[] = [];
  let inCode = false, lang = '', cBuf: string[] = [], listTag: '' | 'ul' | 'ol' = '', tbl: string[] = [], qBuf: string[] = [];
  const flList = (): void => { if (listTag) { out.push(`</${listTag}>`); listTag = ''; } };
  const flQ = (): void => { if (qBuf.length) { out.push(`<blockquote class="md-quote">${qBuf.map((q) => inlineRich(q, opts.onVisual)).join('<br>')}</blockquote>`); qBuf = []; } };
  const flTbl = (): void => { if (!tbl.length) return; const rs = tbl.filter((r) => !/^\|?\s*[-:| ]+\|?\s*$/.test(r)); if (rs.length) { const cs = (r: string): string[] => r.replace(/^\||\|$/g, '').split('|').map((c) => c.trim()); out.push(`<div class="md-table-wrap"><table class="md-table"><thead><tr>${cs(rs[0] ?? '').map((c) => `<th>${inlineRich(c, opts.onVisual)}</th>`).join('')}</tr></thead><tbody>${rs.slice(1).map((r) => `<tr>${cs(r).map((c) => `<td>${inlineRich(c, opts.onVisual)}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`); } tbl = []; };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i] ?? '', t = line.trim();
    if (t.startsWith('```')) { flList(); flTbl(); flQ(); if (inCode) { if (!(opts.stripDiffs && (lang === 'diff' || lang === 'patch'))) out.push(`<pre class="md-pre"><code>${escapeHtml(cBuf.join('\n'))}</code></pre>`); cBuf = []; lang = ''; inCode = false; } else { lang = t.slice(3).trim().toLowerCase(); inCode = true; } continue; }
    if (inCode) { cBuf.push(line); continue; }
    if (t.startsWith('$$') || t.startsWith('\\[')) { const cl = t.startsWith('\\[') ? '\\]' : '$$', rest = t.slice(2), ep = rest.indexOf(cl), mb: string[] = []; let ok = false, j = i + 1; if (ep >= 0) { mb.push(rest.slice(0, ep)); ok = true; } else { mb.push(rest); while (j < lines.length) { const lt = (lines[j] ?? '').trim(), p = lt.indexOf(cl); if (p >= 0) { mb.push(lt.slice(0, p)); ok = true; j++; break; } mb.push(lines[j] ?? ''); j++; } } if (ok && mb.join('\n').trim()) { flList(); flTbl(); flQ(); out.push(`<div class="md-math-block">${renderLatexMathMl(mb.join('\n').trim(), true)}</div>`); i = j - 1; continue; } }
    if (/^<details\b[^>]*>/i.test(t)) { flList(); flTbl(); flQ(); const inn = [t.replace(/^<details\b[^>]*>/i, '')]; let dp = /<\/details>/i.test(inn[0] ?? '') ? (inn[0] = (inn[0] ?? '').replace(/<\/details>[\s\S]*$/i, ''), 0) : 1; while (dp > 0 && ++i < lines.length) { const cur = lines[i] ?? ''; if (/<details\b/i.test(cur)) dp++; if (/<\/details>/i.test(cur)) { dp--; if (dp === 0) { const b = cur.replace(/<\/details>[\s\S]*$/i, ''); if (b.trim()) inn.push(b); break; } } inn.push(cur); } let body = inn.join('\n').trim(), sum = 'Details'; const sm = body.match(/<summary\b[^>]*>([\s\S]*?)<\/summary>/i); if (sm?.[1]) { const st = sm[1].replace(/<[^>]+>/g, '').trim(); if (st) sum = st; body = body.replace(sm[0], '').trim(); } if (body) out.push(`<details class="md-details"><summary class="md-summary"><span>${inlineRich(sum)}</span>${CHEV_SVG}</summary><div class="md-details-body">${renderRichMarkdown(body, opts)}</div></details>`); continue; }
    if (t.startsWith('|') && t.endsWith('|') && t.includes('|')) { flList(); flQ(); tbl.push(t); continue; }
    flTbl();
    if (t.startsWith('> ') || t === '>') { flList(); qBuf.push(t === '>' ? '' : t.slice(2)); continue; }
    flQ();
    const imgM = t.match(/^!\[([^\]]*)\]\(((?:\/api\/files\/|https?:\/\/|data:image\/|blob:)[^)\s]+)\)$/i); if (imgM?.[2]) { flList(); opts.onVisual?.({ src: imgM[2].trim(), alt: (imgM[1] ?? '').trim() || 'Visual output' }); continue; }
    const hM = t.match(/^(#{1,4})\s+(.+)$/); if (hM?.[1] && hM[2]) { flList(); const lv = Math.min(4, Math.max(2, hM[1].length + 1)); out.push(`<h${lv} class="md-h">${inlineRich(hM[2], opts.onVisual)}</h${lv}>`); continue; }
    const ulM = t.match(/^[-*]\s+(.+)$/); if (ulM?.[1]) { if (listTag !== 'ul') { flList(); listTag = 'ul'; out.push('<ul class="md-list">'); } out.push(`<li>${inlineRich(ulM[1], opts.onVisual)}</li>`); continue; }
    const olM = t.match(/^\d+\.\s+(.+)$/); if (olM?.[1]) { if (listTag !== 'ol') { flList(); listTag = 'ol'; out.push('<ol class="md-list">'); } out.push(`<li>${inlineRich(olM[1], opts.onVisual)}</li>`); continue; }
    flList(); if (!t) continue;
    if (/^---+$/.test(t)) { out.push('<hr class="md-hr">'); continue; }
    const r = inlineRich(t, opts.onVisual).trim(); if (r) out.push(`<p class="md-p">${r}</p>`);
  }
  if (inCode && cBuf.length && !(opts.stripDiffs && (lang === 'diff' || lang === 'patch'))) out.push(`<pre class="md-pre"><code>${escapeHtml(cBuf.join('\n'))}</code></pre>`);
  flList(); flTbl(); flQ(); return out.join('');
}
export function parseOutcomeDeliverable(raw: string): { summaryHtml: string; visuals: OutcomeVisual[] } {
  const visuals: OutcomeVisual[] = [], seen = new Set<string>();
  const summaryHtml = renderRichMarkdown(raw, { stripDiffs: true, onVisual: (v) => { const s = v.src.trim(); if (s && !seen.has(s)) { seen.add(s); visuals.push({ src: s, alt: v.alt || 'Visual output' }); } } });
  return { summaryHtml, visuals };
}
export function linkifyPlainText(raw: string): string {
  const ls: string[] = [], stash = (h: string): string => { const i = ls.length; ls.push(h); return `\uE002LNK${i}\uE003`; };
  const mapPlain = (src: string, fn: (seg: string) => string): string => src.split(/(\uE002LNK\d+\uE003)/g).map((seg) => (seg.startsWith('\uE002') ? seg : fn(seg))).join('');
  let out = escapeHtml(String(raw || '')).replace(/\[([^\]]+)\]\((hive:\/\/(?:[^()\s]|\([^()\s]*\))+)\)/gi, (_, lbl: string, rh: string) => { const h = rh.replace(/&amp;/g, '&').trim(); return stash(hiveLink(h, lbl || escapeHtml(h), h)); });
  out = mapPlain(out, (seg) => linkifyBareHive(seg, stash));
  out = mapPlain(out, (seg) => seg.replace(PROSE_F_RE, (m, fp?: string) => (fp ? stash(fileLink(fp, escapeHtml(fp))) : m)));
  out = mapPlain(out, (seg) => seg.replace(RULE_RE, (m, rid?: string) => (rid && Number(rid) > 0 ? stash(`<a href="hive://rule/${rid}" class="hive-link" data-hive-href="hive://rule/${rid}">R${rid}</a>`) : m)));
  return ls.length ? out.replace(/\uE002LNK(\d+)\uE003/g, (_, i: string) => ls[Number(i)] ?? '') : out;
}
