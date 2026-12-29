import type { ProjectFileEntry } from '../types/hive.js';
import { escapeHtml } from './format.js';

export type DiffRowKind = 'ctx' | 'add' | 'del' | 'sep';
export interface InlineDiffRow { kind: DiffRowKind; oldLn: number | null; newLn: number | null; text: string; }
export interface MergedFileDiff { lines: InlineDiffRow[]; hunkRowIndices: number[]; added: number; removed: number; hasDiff: boolean; }
export interface DiffFileSummary { path: string; added: number; removed: number; diff: string; }

const PLUMBING = /^(?:diff --git |diff |index |--- |\+\+\+ |---$|\+\+\+$|old mode |new mode |new file mode |deleted file mode |similarity index |dissimilarity index |rename from |rename to |copy from |copy to |\\ No newline at end of file)/;
interface Hunk { oldStart: number; newStart: number; entries: Array<{ kind: 'ctx' | 'add' | 'del'; text: string }>; }

export function mergeFileWithInlineDiff(content: string | null | undefined, diffText: string | null | undefined): MergedFileDiff {
  const hasContent = typeof content === 'string' && content.length > 0;
  const fileLines = hasContent ? content.replace(/\r\n/g, '\n').split('\n') : [];
  if (hasContent && fileLines.length > 1 && fileLines[fileLines.length - 1] === '') fileLines.pop();
  const plain = (): MergedFileDiff => ({ lines: fileLines.map((text, idx) => ({ kind: 'ctx', oldLn: idx + 1, newLn: idx + 1, text })), hunkRowIndices: [], added: 0, removed: 0, hasDiff: false });
  const rawDiff = String(diffText ?? '').replace(/\r\n/g, '\n');
  if (!rawDiff.trim()) return plain();
  const hunks: Hunk[] = []; let cur: Hunk | null = null, seen = false, added = 0, removed = 0;
  for (const raw of rawDiff.split('\n')) {
    const hm = raw.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (hm) { seen = true; cur = { oldStart: Number(hm[1]) || 1, newStart: Number(hm[2]) || 1, entries: [] }; hunks.push(cur); continue; }
    if ((!seen && PLUMBING.test(raw)) || raw.startsWith('\\ No newline')) continue;
    if (!cur) { if (!raw && !seen) continue; cur = { oldStart: 1, newStart: 1, entries: [] }; hunks.push(cur); seen = true; }
    if (raw.startsWith('+')) { cur.entries.push({ kind: 'add', text: raw.slice(1) }); added++; }
    else if (raw.startsWith('-')) { cur.entries.push({ kind: 'del', text: raw.slice(1) }); removed++; }
    else if (raw.startsWith(' ')) cur.entries.push({ kind: 'ctx', text: raw.slice(1) });
    else if (raw.length > 0) cur.entries.push({ kind: 'ctx', text: raw });
  }
  if (!hunks.length || (added === 0 && removed === 0)) return plain();
  const canSplice = hasContent && hunks.every((h) => { let c = h.newStart || 1; for (const e of h.entries) { if (e.kind === 'del') continue; if (c > fileLines.length || fileLines[c - 1] !== e.text) return false; c++; } return true; });
  const out: InlineDiffRow[] = [], hunkRowIndices: number[] = [];
  if (!canSplice) {
    hunks.forEach((h, hi) => {
      if (hi > 0) out.push({ kind: 'sep', oldLn: null, newLn: null, text: '' });
      let oLn = h.oldStart || 1, nLn = h.newStart || 1, marked = false;
      for (const e of h.entries) {
        if (!marked && e.kind !== 'ctx') { hunkRowIndices.push(out.length); marked = true; }
        if (e.kind === 'del') out.push({ kind: 'del', oldLn: oLn++, newLn: null, text: e.text });
        else if (e.kind === 'add') out.push({ kind: 'add', oldLn: null, newLn: nLn++, text: e.text });
        else out.push({ kind: 'ctx', oldLn: oLn++, newLn: nLn++, text: e.text });
      }
    });
    return { lines: out, hunkRowIndices, added, removed, hasDiff: true };
  }
  let cursor = 1, oldDelta = 0;
  for (const h of [...hunks].sort((a, b) => a.newStart - b.newStart)) {
    const start = Math.max(cursor, h.newStart || 1);
    while (cursor < start && cursor <= fileLines.length) { out.push({ kind: 'ctx', oldLn: Math.max(1, cursor + oldDelta), newLn: cursor, text: fileLines[cursor - 1] ?? '' }); cursor++; }
    let oLn = h.oldStart || Math.max(1, cursor + oldDelta), marked = false;
    for (const e of h.entries) {
      if (!marked && e.kind !== 'ctx') { hunkRowIndices.push(out.length); marked = true; }
      if (e.kind === 'del') { out.push({ kind: 'del', oldLn: oLn++, newLn: null, text: e.text }); oldDelta++; }
      else if (e.kind === 'add') { out.push({ kind: 'add', oldLn: null, newLn: cursor, text: fileLines[cursor - 1] ?? e.text }); cursor++; oldDelta--; }
      else { out.push({ kind: 'ctx', oldLn: oLn++, newLn: cursor, text: fileLines[cursor - 1] ?? e.text }); cursor++; }
    }
  }
  while (cursor <= fileLines.length) { out.push({ kind: 'ctx', oldLn: Math.max(1, cursor + oldDelta), newLn: cursor, text: fileLines[cursor - 1] ?? '' }); cursor++; }
  return { lines: out, hunkRowIndices, added, removed, hasDiff: true };
}
export function parseDiffFileSummaries(fullDiff: string | null | undefined): DiffFileSummary[] {
  const raw = String(fullDiff ?? '').replace(/\r\n/g, '\n').trim(); if (!raw) return [];
  const secs: string[][] = [];
  for (const line of raw.split('\n')) {
    const starts = line.startsWith('diff --git ') || (line.startsWith('--- ') && !secs[secs.length - 1]?.slice(-4).some((l) => l.startsWith('diff --git ')));
    if (starts || !secs.length) secs.push([line]); else secs[secs.length - 1]?.push(line);
  }
  const out: DiffFileSummary[] = [];
  for (const sec of secs) {
    let path = '', added = 0, removed = 0;
    for (const l of sec) {
      if (!path && l.startsWith('+++ ')) { const p = l.slice(4).trim().replace(/^b\//, ''); if (p && p !== '/dev/null') path = p; }
      else if (!path && l.startsWith('diff --git ')) { const m = l.match(/^diff --git\s+a\/(.+?)\s+b\/(.+)$/); if (m?.[2]) path = m[2].trim(); }
      else if (l.startsWith('+') && !l.startsWith('+++')) added++; else if (l.startsWith('-') && !l.startsWith('---')) removed++;
    }
    if (!path) { const mn = sec.find((l) => l.startsWith('--- ')); if (mn) path = mn.slice(4).trim().replace(/^a\//, ''); }
    if (path && (added > 0 || removed > 0)) out.push({ path, added, removed, diff: sec.join('\n') });
  }
  return out;
}
export const gitBadgeForStatus = (s?: string): string => ({ untracked: 'A', added: 'A', deleted: 'D', renamed: 'R', conflicted: '!', modified: 'M', m: 'M' }[String(s ?? '').trim().toLowerCase()] ?? '');
export const sortProjectFilesGitFirst = (files: ProjectFileEntry[]): ProjectFileEntry[] =>
  [...files].sort((a, b) => (Number(!Boolean(a.git_status || (a.added ?? 0) > 0 || (a.removed ?? 0) > 0)) - Number(!Boolean(b.git_status || (b.added ?? 0) > 0 || (b.removed ?? 0) > 0))) || a.path.localeCompare(b.path));
const TOK_KW = new Set('as async await break case catch class const continue crate def default defer do elif else enum except export extends false finally fn for from func function go guard if impl import in interface is let loop match mod mut nil none null of or package pub public private protected raise return self static struct super switch then throw throws trait true try type typeof use var void where while with yield'.split(' '));
export function highlightCodeLine(line: string, path: string): string {
  if (!line) return ' ';
  const ext = path.split('.').pop()?.toLowerCase() ?? ''; if (!ext || ext === 'txt') return escapeHtml(line);
  const re = new RegExp(`(${['py', 'sh', 'bash', 'zsh', 'yaml', 'yml', 'toml', 'rb'].includes(ext) ? '#.*$' : '\\/\\/.*$|\\/\\*.*?\\*\\/'})|("(?:\\\\.|[^"\\\\])*"|'(?:\\\\.|[^'\\\\])*'|\`[^\`]*\`)|\\b(0x[\\da-fA-F]+|\\d+(?:\\.\\d+)?)\\b|\\b([A-Za-z_][\\w$]*)\\b`, 'g');
  let out = '', last = 0, m: RegExpExecArray | null;
  while ((m = re.exec(line)) !== null) {
    if (m.index > last) out += escapeHtml(line.slice(last, m.index));
    const tok = m[0];
    out += m[1] ? `<span class="tok-com">${escapeHtml(tok)}</span>` : m[2] ? `<span class="tok-str">${escapeHtml(tok)}</span>` : m[3] ? `<span class="tok-num">${escapeHtml(tok)}</span>` : m[4] && TOK_KW.has(tok) ? `<span class="tok-kw">${escapeHtml(tok)}</span>` : escapeHtml(tok);
    last = re.lastIndex;
  }
  return (last < line.length ? out + escapeHtml(line.slice(last)) : out) || ' ';
}
