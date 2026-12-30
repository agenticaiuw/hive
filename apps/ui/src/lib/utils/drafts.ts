export interface ActiveDrafts {
  taskIds: ReadonlySet<number>;
  projectSlugs: ReadonlySet<string>;
}

export const DRAFT_KEY_PREFIX = 'hive:composer:draft:';
export const DRAFT_CHANGE_EVENT = 'hive:draft-change';

const stripHtmlText = (html: string): string =>
  html.replace(/<[^>]*>/g, '').replace(/&nbsp;/gi, ' ').replace(/[\u200B\u00A0]/g, ' ').trim();

export function isDraftValueNonEmpty(raw: string | null): boolean {
  if (!raw) return false;
  try {
    const parsed = JSON.parse(raw) as { html?: unknown; quotes?: unknown } | null;
    const hasText = typeof parsed?.html === 'string' && stripHtmlText(parsed.html).length > 0;
    const hasQuotes = Array.isArray(parsed?.quotes) && parsed.quotes.length > 0;
    return hasText || hasQuotes;
  } catch {
    return false;
  }
}

export function readActiveDrafts(storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null): ActiveDrafts {
  const taskIds = new Set<number>();
  const projectSlugs = new Set<string>();
  if (!storage) return { taskIds, projectSlugs };
  try {
    for (let i = 0; i < storage.length; i += 1) {
      const key = storage.key(i);
      if (!key || !key.startsWith(DRAFT_KEY_PREFIX)) continue;
      if (!isDraftValueNonEmpty(storage.getItem(key))) continue;
      const rest = key.slice(DRAFT_KEY_PREFIX.length);
      const taskMatch = rest.match(/^(?:task|decision):(\d+)$/);
      if (taskMatch) {
        const id = Number(taskMatch[1]);
        if (id > 0) taskIds.add(id);
        continue;
      }
      if (rest.startsWith('project:')) {
        const slug = rest.slice('project:'.length).trim().toLowerCase();
        if (slug) projectSlugs.add(slug);
      }
    }
  } catch {}
  return { taskIds, projectSlugs };
}

export function sameActiveDrafts(a: ActiveDrafts, b: ActiveDrafts): boolean {
  if (a.taskIds.size !== b.taskIds.size || a.projectSlugs.size !== b.projectSlugs.size) return false;
  for (const id of a.taskIds) if (!b.taskIds.has(id)) return false;
  for (const slug of a.projectSlugs) if (!b.projectSlugs.has(slug)) return false;
  return true;
}

export function notifyDraftChange(): void {
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new CustomEvent(DRAFT_CHANGE_EVENT));
  }
}

export function bindDraftListeners(onChange: () => void): () => void {
  if (typeof window === 'undefined') return () => {};
  let queued = false;
  const schedule = (): void => {
    if (queued) return;
    queued = true;
    queueMicrotask(() => { queued = false; onChange(); });
  };
  const onStorage = (e: StorageEvent): void => {
    if (e.key === null || e.key.startsWith(DRAFT_KEY_PREFIX)) onChange();
  };
  window.addEventListener(DRAFT_CHANGE_EVENT, onChange);
  window.addEventListener('storage', onStorage);
  window.addEventListener('focus', onChange);
  window.addEventListener('input', schedule, true);
  window.addEventListener('submit', schedule, true);
  window.addEventListener('keydown', schedule, true);
  window.addEventListener('click', schedule, true);
  return () => {
    window.removeEventListener(DRAFT_CHANGE_EVENT, onChange);
    window.removeEventListener('storage', onStorage);
    window.removeEventListener('focus', onChange);
    window.removeEventListener('input', schedule, true);
    window.removeEventListener('submit', schedule, true);
    window.removeEventListener('keydown', schedule, true);
    window.removeEventListener('click', schedule, true);
  };
}
