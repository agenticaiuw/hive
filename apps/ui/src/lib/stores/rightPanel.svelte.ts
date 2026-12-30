import type { MainRoute, RightPanelTab, RightPanelTabKind } from '../types/hive.js';
import { cleanLabel } from '../utils/format.js';

export type ExtendedRightPanelTabKind = RightPanelTabKind | 'subagent';
export interface ExtendedRightPanelTab extends Omit<RightPanelTab, 'kind'> {
  kind: ExtendedRightPanelTabKind;
  subagentName?: string;
}
export interface ProjectRightPanelState {
  open: boolean;
  tabs: ExtendedRightPanelTab[];
  activeTabId: string;
  width: number;
  fullscreen: boolean;
}

export const LAUNCHER_ITEMS = [
  { kind: 'files', label: 'Open File' },
  { kind: 'terminal', label: 'Terminal' },
  { kind: 'browser', label: 'Browser' },
  { kind: 'subagents', label: 'Subagents' },
] as const;

const DEFAULT_W = 420, MIN_W = 320, MAX_W = 860, PFX = 'hive.rp.v2.';
const ALLOWED = new Set<string>(['empty', 'files', 'file', 'commit', 'terminal', 'browser', 'subagents', 'subagent', 'inspector']);
let tabSeq = 0;
const nextId = (k: string): string => `${k}-${++tabSeq}`;
const norm = (s: string): string => String(s || '').trim().toLowerCase();
const skey = (s: string): string => `${PFX}${norm(s).replace(/[^a-z0-9._:-]+/g, '_')}`;
const clampW = (w: number): number => Math.min(MAX_W, Math.max(MIN_W, Math.round(w || DEFAULT_W)));
export const supportsRightSidebar = (route: MainRoute, projectSlug: string): boolean => route === 'project' && Boolean(norm(projectSlug));
const EMPTY_PANEL: ProjectRightPanelState = { open: false, tabs: [{ id: 'empty-0', kind: 'empty', title: 'New Tab' }], activeTabId: 'empty-0', width: DEFAULT_W, fullscreen: false };
const makeInit = (): ProjectRightPanelState => {
  const t: ExtendedRightPanelTab = { id: nextId('empty'), kind: 'empty', title: 'New Tab' };
  return { open: false, tabs: [t], activeTabId: t.id, width: DEFAULT_W, fullscreen: false };
};

function load(slug: string, storage: Storage | null): ProjectRightPanelState | null {
  if (!storage || !norm(slug)) return null;
  try {
    const p = JSON.parse(storage.getItem(skey(slug)) ?? 'null') as Partial<ProjectRightPanelState> | null;
    if (!p || typeof p !== 'object') return null;
    const tabs = Array.isArray(p.tabs)
      ? p.tabs.filter((t): t is ExtendedRightPanelTab => Boolean(t && typeof t.id === 'string' && ALLOWED.has(t.kind)))
      : [];
    const safe: ExtendedRightPanelTab[] = tabs.length ? tabs : [{ id: nextId('empty'), kind: 'empty', title: 'New Tab' }];
    return {
      open: Boolean(p.open),
      tabs: safe,
      activeTabId: safe.some((t) => t.id === p.activeTabId) ? (p.activeTabId as string) : safe[0]!.id,
      width: clampW(Number(p.width ?? DEFAULT_W)),
      fullscreen: false,
    };
  } catch { return null; }
}

export function createRightPanelStore(storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null) {
  let byProject = $state<Record<string, ProjectRightPanelState>>({});
  const ensure = (slug: string): ProjectRightPanelState => {
    const k = norm(slug); if (!k) return makeInit();
    if (byProject[k]) return byProject[k]!;
    const loaded = load(k, storage) ?? makeInit();
    byProject = { ...byProject, [k]: loaded };
    return loaded;
  };
  const commit = (slug: string, next: ProjectRightPanelState): void => {
    const k = norm(slug); if (!k) return;
    byProject = { ...byProject, [k]: next };
    if (storage) {
      try {
        storage.setItem(skey(k), JSON.stringify({ open: next.open, tabs: next.tabs, activeTabId: next.activeTabId, width: next.width }));
      } catch {}
    }
  };
  const upsert = (slug: string, tab: Omit<ExtendedRightPanelTab, 'id'>, match: (t: ExtendedRightPanelTab) => boolean): ExtendedRightPanelTab => {
    const st = ensure(slug), act = st.tabs.find((t) => t.id === st.activeTabId), hit = st.tabs.find(match);
    if (hit) {
      const upd: ExtendedRightPanelTab = { ...hit, ...tab, id: hit.id, fromNewTab: Boolean(tab.fromNewTab) };
      const dropAct = Boolean(tab.fromNewTab && act?.kind === 'empty' && act.id !== hit.id);
      const tabs = st.tabs.filter((t) => !dropAct || t.id !== act!.id).map((t) => (t.id === hit.id ? upd : t));
      commit(slug, { ...st, open: true, tabs, activeTabId: upd.id });
      return upd;
    }
    const created: ExtendedRightPanelTab = { ...tab, id: nextId(tab.kind) };
    const tabs = act?.kind === 'empty' ? st.tabs.map((t) => (t.id === act.id ? created : t)) : [...st.tabs, created];
    commit(slug, { ...st, open: true, tabs, activeTabId: created.id });
    return created;
  };
  const read = (slug: string): ProjectRightPanelState => {
    const k = norm(slug);
    return (k && (byProject[k] ?? load(k, storage))) || EMPTY_PANEL;
  };
  return {
    getState: read,
    isOpen: (route: MainRoute, slug: string): boolean => (supportsRightSidebar(route, slug) ? read(slug).open : false),
    setOpen: (slug: string, open: boolean): void => { const st = ensure(slug); commit(slug, { ...st, open, fullscreen: open ? st.fullscreen : false }); },
    toggleOpen: (slug: string): void => { const st = ensure(slug); commit(slug, { ...st, open: !st.open, fullscreen: !st.open ? st.fullscreen : false }); },
    setWidth: (slug: string, w: number): void => { const st = ensure(slug); commit(slug, { ...st, width: clampW(w) }); },
    setFullscreen: (slug: string, fullscreen: boolean): void => { const st = ensure(slug); commit(slug, { ...st, open: fullscreen ? true : st.open, fullscreen }); },
    toggleFullscreen: (slug: string): void => { const st = ensure(slug); commit(slug, { ...st, open: true, fullscreen: !st.fullscreen }); },
    openNewTab: (slug: string): void => {
      const st = ensure(slug), t: ExtendedRightPanelTab = { id: nextId('empty'), kind: 'empty', title: 'New Tab' };
      commit(slug, { ...st, open: true, tabs: [...st.tabs, t], activeTabId: t.id });
    },
    returnToNewTab: (slug: string, id: string): void => {
      const st = ensure(slug);
      if (!st.tabs.some((t) => t.id === id)) return;
      const t: ExtendedRightPanelTab = { id: nextId('empty'), kind: 'empty', title: 'New Tab' };
      commit(slug, { ...st, open: true, tabs: st.tabs.map((x) => (x.id === id ? t : x)), activeTabId: t.id });
    },
    activateTab: (slug: string, id: string): void => {
      const st = ensure(slug);
      if (st.tabs.some((t) => t.id === id)) commit(slug, { ...st, open: true, activeTabId: id });
    },
    closeTab: (slug: string, id: string): void => {
      const st = ensure(slug), idx = st.tabs.findIndex((t) => t.id === id); if (idx < 0) return;
      const rest = st.tabs.filter((t) => t.id !== id);
      if (!rest.length) {
        const f: ExtendedRightPanelTab = { id: nextId('empty'), kind: 'empty', title: 'New Tab' };
        commit(slug, { ...st, open: false, fullscreen: false, tabs: [f], activeTabId: f.id });
        return;
      }
      commit(slug, { ...st, tabs: rest, activeTabId: st.activeTabId === id ? (rest[Math.min(idx, rest.length - 1)]?.id ?? rest[0]!.id) : st.activeTabId });
    },
    openFiles: (slug: string, fromNewTab = false): void => { upsert(slug, { kind: 'files', title: 'Files', ...(fromNewTab ? { fromNewTab: true } : {}) }, (t) => t.kind === 'files'); },
    openFile: (slug: string, o: { path: string; taskId?: number; commit?: string; inlineDiff?: string; line?: number }): void => {
      const name = o.path.split(/[\\/]/).filter(Boolean).pop() || o.path;
      upsert(slug, { kind: 'file', title: name, ...o }, (t) => t.kind === 'file' && t.path === o.path);
    },
    openCommit: (slug: string, sha: string, fromNewTab = false): ExtendedRightPanelTab => { const s = String(sha || '').trim(); return upsert(slug, { kind: 'commit', title: s.slice(0, 7) || 'Commit', commit: s, ...(fromNewTab ? { fromNewTab: true } : {}) }, (t) => t.kind === 'commit' && (t.commit || '').toLowerCase() === s.toLowerCase()); },
    openTerminal: (slug: string, fromNewTab = false): void => { upsert(slug, { kind: 'terminal', title: 'Terminal', ...(fromNewTab ? { fromNewTab: true } : {}) }, (t) => t.kind === 'terminal'); },
    openBrowser: (slug: string, url = '', fromNewTab = false): void => { upsert(slug, { kind: 'browser', title: 'Browser', url, ...(fromNewTab ? { fromNewTab: true } : {}) }, (t) => t.kind === 'browser'); },
    updateBrowserTab: (slug: string, tabId: string, patch: { url?: string; title?: string }): void => {
      const st = ensure(slug);
      if (!st.tabs.some((t) => t.id === tabId)) return;
      commit(slug, { ...st, tabs: st.tabs.map((t) => (t.id === tabId ? { ...t, ...patch } : t)) });
    },
    openSubagents: (slug: string, subagentId?: string, fromNewTab = false): void => { upsert(slug, { kind: 'subagents', title: 'Subagents', subagentId, ...(fromNewTab ? { fromNewTab: true } : {}) }, (t) => t.kind === 'subagents'); },
    openSubagentTab: (slug: string, sub: { id: string; name?: string; task_id?: number }, fromNewTab = false): ExtendedRightPanelTab => {
      const title = cleanLabel(sub.name) || 'Subagent';
      const taskId = Number(sub.task_id) > 0 ? Number(sub.task_id) : 0;
      return upsert(
        slug,
        { kind: 'subagent', title, subagentId: sub.id, subagentName: title, taskId, ...(fromNewTab ? { fromNewTab: true } : {}) },
        (t) => t.kind === 'subagent' && t.subagentId === sub.id,
      );
    },
    openInspector: (slug: string, taskId: number): void => { upsert(slug, { kind: 'inspector', title: `Inspect #${taskId}`, taskId }, (t) => t.kind === 'inspector' && t.taskId === taskId); },
  };
}
export const rightPanelStore = createRightPanelStore();
