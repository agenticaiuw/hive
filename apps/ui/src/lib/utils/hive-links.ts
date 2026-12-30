export type ParsedHiveLink =
  | { kind: 'memory'; id: number }
  | { kind: 'commit'; sha: string; project?: string }
  | { kind: 'subagent'; id: string; taskId?: number; project?: string }
  | { kind: 'project'; slug: string; tab?: string }
  | { kind: 'task'; id: number; logId?: number }
  | { kind: 'object'; id: number }
  | { kind: 'device'; id: string }
  | { kind: 'vault'; domain: string }
  | { kind: 'rule'; id: number }
  | { kind: 'file'; path: string; line?: number; project?: string; commit?: string }
  | { kind: 'app'; slug: string }
  | { kind: 'addons' }
  | { kind: 'settings'; tab?: string; focus?: string }
  | { kind: 'knowledge'; focus?: string }
  | { kind: 'home' };

export const BARE_HIVE_LINK_RE = /(?<![A-Za-z0-9_@:/-])(hive:\/\/(?:(?:memory|memories|commit|commits|subagent|subagents|project|projects|task|tasks|task-view|object|objects|bug_class|bug-class|device|devices|node|nodes|vault|credential|credentials|rule|rules|app|apps)\/[^\s<>"')\]`]+|file(?:\?[^\s<>"')\]`]+|\/[^\s<>"')\]`]+)|(?:addons|addon|settings|knowledge|home)(?:[/?#][^\s<>"')\]`]+)?))/gi;
const HEX_SHA_RE = /^[0-9a-f]{6,40}$/i;
const safeDecode = (s: string): string => { try { return decodeURIComponent(s); } catch { return s; } };
const posInt = (raw: string | null | undefined): number | null => { const s = String(raw ?? '').trim(); if (!/^\d+$/.test(s)) return null; const n = Number(s); return Number.isSafeInteger(n) && n > 0 ? n : null; };

export function parseHiveLink(raw: string): ParsedHiveLink | null {
  const trimmed = String(raw || '').trim(); if (!/^hive:\/\//i.test(trimmed)) return null;
  const rest = trimmed.slice(7), hi = rest.indexOf('#'), hash = hi >= 0 ? rest.slice(hi + 1) : '', bh = hi >= 0 ? rest.slice(0, hi) : rest;
  const qi = bh.indexOf('?'), params = new URLSearchParams(qi >= 0 ? bh.slice(qi + 1) : ''), ap = qi >= 0 ? bh.slice(0, qi) : bh;
  const si = ap.indexOf('/'), host = (si >= 0 ? ap.slice(0, si) : ap).toLowerCase(), path = (si >= 0 ? ap.slice(si + 1) : '').replace(/\/+$/, ''), seg = safeDecode(path).trim();
  if (host === 'memory' || host === 'memories') { const id = posInt(seg); return id ? { kind: 'memory', id } : null; }
  if (host === 'commit' || host === 'commits') {
    const parts = path.split('/').filter(Boolean).map((p) => safeDecode(p).trim());
    let sha = parts.length === 1 ? (parts[0] ?? '') : '', project = (params.get('project') || '').trim();
    if (parts.length === 2 && HEX_SHA_RE.test(parts[1] ?? '')) { project = project || (parts[0] ?? ''); sha = parts[1] ?? ''; }
    return HEX_SHA_RE.test(sha) ? { kind: 'commit', sha: sha.toLowerCase(), ...(project ? { project } : {}) } : null;
  }
  if (host === 'subagent' || host === 'subagents') { if (!seg) return null; const taskId = posInt(params.get('task') ?? params.get('task_id')) ?? undefined, project = (params.get('project') || '').trim() || undefined; return { kind: 'subagent', id: seg, ...(taskId ? { taskId } : {}), ...(project ? { project } : {}) }; }
  if (host === 'project' || host === 'projects') { if (!seg) return null; const tab = (params.get('tab') || '').trim() || undefined; return { kind: 'project', slug: seg, ...(tab ? { tab } : {}) }; }
  if (host === 'task' || host === 'tasks' || host === 'task-view') { const parts = path.split('/').filter(Boolean), id = (parts.length === 1 || (parts.length === 2 && parts[1]?.toLowerCase() === 'view')) ? posInt(parts[0]) : null; if (!id) return null; const logId = posInt(params.get('log') ?? params.get('log_id')) ?? undefined; return { kind: 'task', id, ...(logId ? { logId } : {}) }; }
  if (host === 'object' || host === 'objects' || host === 'bug_class' || host === 'bug-class') { const id = posInt(seg); return id ? { kind: 'object', id } : null; }
  if (host === 'device' || host === 'devices' || host === 'node' || host === 'nodes') return seg ? { kind: 'device', id: seg } : null;
  if (host === 'vault' || host === 'credential' || host === 'credentials') { const domain = seg || (params.get('domain') || params.get('site') || '').trim(); return domain ? { kind: 'vault', domain } : null; }
  if (host === 'rule' || host === 'rules') { const id = posInt(seg); return id ? { kind: 'rule', id } : null; }
  if (host === 'file') { const fp = (params.get('path') ?? seg).trim(); if (!fp) return null; const line = posInt(hash.match(/^L?(\d+)$/i)?.[1] ?? params.get('line')) ?? undefined, project = (params.get('project') || '').trim() || undefined, commit = (params.get('commit') || '').trim() || undefined; return { kind: 'file', path: fp, ...(line ? { line } : {}), ...(project ? { project } : {}), ...(commit ? { commit } : {}) }; }
  if (host === 'app' || host === 'apps') { const slug = seg.replace(/\.+$/, ''); return slug ? { kind: 'app', slug } : null; }
  if (host === 'addons' || host === 'addon') return { kind: 'addons' };
  if (host === 'settings') { const tab = (params.get('tab') || seg).trim() || undefined, focus = (params.get('focus') || '').trim() || undefined; return { kind: 'settings', ...(tab ? { tab } : {}), ...(focus ? { focus } : {}) }; }
  if (host === 'knowledge') { const focus = (params.get('focus') || seg).trim() || undefined; return { kind: 'knowledge', ...(focus ? { focus } : {}) }; }
  return host === 'home' ? { kind: 'home' } : null;
}

export function extractClickedHiveHref(target: EventTarget | null): string | null {
  const el = target instanceof Element ? target : (target as Node | null)?.parentElement ?? null;
  const a = el?.closest<HTMLAnchorElement>('a[data-hive-href], a[href]');
  const href = (a?.dataset.hiveHref || a?.getAttribute('href') || '').trim();
  return /^hive:\/\//i.test(href) ? href : null;
}

export function handleHiveLinkClick(
  e: MouseEvent,
  h: { onopenhivelink?: (href: string) => void; onopenfile?: (o: { path: string; line?: number }) => void; onopentask?: (id: number) => void; oneditsettings?: (focus: string) => void; stop?: boolean },
): boolean {
  const el = e.target instanceof Element ? e.target : (e.target as Node | null)?.parentElement ?? null;
  const a = el?.closest<HTMLAnchorElement>('a[data-hive-file], a[data-hive-href], a[href]'); if (!a) return false;
  const href = extractClickedHiveHref(a), fp = a.dataset.hiveFile;
  if (fp && h.onopenfile && !(href && /[?&](?:project|commit)=/i.test(href) && h.onopenhivelink)) { e.preventDefault(); if (h.stop) e.stopPropagation(); const ln = Number(a.dataset.hiveLine || 0); h.onopenfile({ path: fp, ...(ln > 0 ? { line: ln } : {}) }); return true; }
  if (!href) return false;
  e.preventDefault(); if (h.stop) e.stopPropagation();
  if (h.onopenhivelink) { h.onopenhivelink(href); return true; }
  const p = parseHiveLink(href);
  if (p?.kind === 'rule') h.oneditsettings?.(`r:${p.id}`); else if (p?.kind === 'memory') h.oneditsettings?.(`m:${p.id}`); else if (p?.kind === 'object') h.oneditsettings?.(`o:${p.id}`); else if (p?.kind === 'device') h.oneditsettings?.(`device:${p.id}`); else if (p?.kind === 'vault') h.oneditsettings?.(`vault:${p.domain}`); else if (p?.kind === 'task') h.onopentask?.(p.id); else if (p?.kind === 'file') h.onopenfile?.({ path: p.path, ...(p.line ? { line: p.line } : {}) });
  return true;
}
