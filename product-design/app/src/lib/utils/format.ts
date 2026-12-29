import type { HiveProject, HiveTask } from '../types/hive.js';

export const cleanLabel = (s: unknown): string => String(s ?? '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\s*\([0-9a-f]{7,10}\)/g, '').replace(/\s*#\d{3,5}\b/g, '').replace(/\s*[·|¶§]\s*/g, ' — ').replace(/\s+/g, ' ').trim();
export const prettySlug = (slug: string): string => (!slug ? 'General' : slug.replace(/[-_]+/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase()));
export function projectLabel(p: Pick<HiveProject, 'slug' | 'name' | 'title' | 'path'>): string {
  const base = p.path?.replace(/\\/g, '/').replace(/\/+$/, '').split('/').filter(Boolean).pop();
  return (base || p.name || p.title || prettySlug(p.slug)).trim();
}
export const isTaskDone = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'done';
export const isTaskInProgress = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'working';
export const isTaskNotStarted = (t: Pick<HiveTask, 'status'>): boolean => t.status === 'open' || t.status === 'queued' || t.status === 'waiting_on';
export const isTaskUnread = (t: Pick<HiveTask, 'status' | 'reviewed_at' | 'updated' | 'at'>): boolean => {
  if (t.status !== 'done' && t.status !== 'needs') return false;
  const rev = Number(t.reviewed_at ?? 0), upd = Number(t.updated ?? t.at ?? 0);
  return rev <= 0 || (upd > 0 && rev < upd);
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

export interface OutcomeVisual { src: string; alt: string; }
const IMG_MD_RE = /!\[([^\]]*)\]\(((?:\/api\/files\/|https?:\/\/|data:image\/|blob:)[^)\s]+)\)/gi;
const DIFF_FENCE_RE = /```(?:diff|patch)[\s\S]*?```/gi;
const inlineMd = (l: string): string => escapeHtml(l).replace(/`([^`]+)`/g, '<code class="md-code">$1</code>').replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>').replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a class="md-link" href="$2" target="_blank" rel="noopener">$1</a>');

export function parseOutcomeDeliverable(raw: string): { summaryHtml: string; visuals: OutcomeVisual[] } {
  const visuals: OutcomeVisual[] = [], seen = new Set<string>();
  const stripped = String(raw || '').replace(DIFF_FENCE_RE, '').replace(IMG_MD_RE, (_m, alt: string, src: string) => {
    const s = src.trim(); if (!seen.has(s)) { seen.add(s); visuals.push({ src: s, alt: alt.trim() || 'Visual output' }); } return '';
  }).trim();
  if (!stripped) return { summaryHtml: '', visuals };
  const summaryHtml = stripped.split(/\n{2,}/).map((blk) => {
    const t = blk.trim(); if (!t) return '';
    const lines = t.split('\n');
    if (lines.every((l) => /^[-*]\s+/.test(l.trim()))) return `<ul class="md-list">${lines.map((l) => `<li>${inlineMd(l.trim().replace(/^[-*]\s+/, ''))}</li>`).join('')}</ul>`;
    const h = t.match(/^(#{1,3})\s+(.+)$/); if (h) return `<h4 class="md-h">${inlineMd(h[2] ?? '')}</h4>`;
    return `<p class="md-p">${lines.map(inlineMd).join('<br>')}</p>`;
  }).filter(Boolean).join('');
  return { summaryHtml, visuals };
}
