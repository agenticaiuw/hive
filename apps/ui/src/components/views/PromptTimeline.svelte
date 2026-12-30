<script module lang="ts">
  const NEAR_BOTTOM_PX = 160;
  const savedScrollByHost = new WeakMap<HTMLElement, Map<string, { top: number; atBottom: boolean }>>();
  function findScrollHost(el: HTMLElement | null): HTMLElement | null {
    let cur = el?.parentElement ?? null;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      if (cur.classList.contains('workspace-scroll')) return cur;
      const oy = cur.style?.overflowY || (typeof getComputedStyle === 'function' ? getComputedStyle(cur).overflowY : '');
      if (oy === 'auto' || oy === 'scroll' || oy === 'overlay') return cur;
      cur = cur.parentElement;
    }
    const fb = el?.parentElement ?? null;
    return fb && fb !== document.body && fb !== document.documentElement ? fb : null;
  }
  const isNearBottom = (h: HTMLElement): boolean => Math.max(0, h.scrollHeight - h.scrollTop - h.clientHeight) <= NEAR_BOTTOM_PX;
  function saveHostScroll(h: HTMLElement, scope: string): void {
    let map = savedScrollByHost.get(h); if (!map) { map = new Map(); savedScrollByHost.set(h, map); }
    map.set(scope, { top: Math.max(0, h.scrollTop), atBottom: isNearBottom(h) });
  }
</script>

<script lang="ts">
  import { fetchPromptTrace } from '../../lib/api/client.js';
  import { fetchTimelinePage, normalizeStoredFileUrl } from '../../lib/api/task-api.js';
  import type { HiveTask, NormalizedStep, TaskContextMenuState, TimelinePrompt } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskUnread, linkifyPlainText } from '../../lib/utils/format.js';
  import { handleHiveLinkClick } from '../../lib/utils/hive-links.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ActivityTimeline from '../inspector/ActivityTimeline.svelte';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import ImageLightbox from '../shared/ImageLightbox.svelte';

  type RawAtt = string | { url?: string; path?: string; preview?: string; name?: string; is_image?: boolean };
  type RichPrompt = TimelinePrompt & { followup_task_id?: number; followup_task_title?: string; attachments?: RawAtt[]; trace_summary?: { steps?: number; subagents?: number; thinking?: number; thinking_duration_ms?: number; has_trace?: boolean } };
  type TraceBundle = { thinking: Array<{ id: string; text: string; durationMs: number; live: boolean }>; steps: NormalizedStep[]; subagents: Array<{ id: string; task_id: number; name: string; status: string }> };
  type LoadRes = TimelinePrompt[] | { prompts?: TimelinePrompt[]; has_more?: boolean } | void;

  let { projectSlug = '', prompts, tasks, now, hasMore, onloadearlier, onopentask, onopenfile, onopenhivelink, oncontextmenu, onlightbox, onopensubagent }: {
    projectSlug?: string; prompts: TimelinePrompt[]; tasks: HiveTask[]; now: number; hasMore?: boolean; onloadearlier?: (beforeAt: number) => Promise<LoadRes> | LoadRes;
    onopentask: (id: number) => void; onopenfile: (opts: { path: string; commit?: string; diff?: string; line?: number }) => void; onopenhivelink?: (href: string) => void; oncontextmenu: (m: TaskContextMenuState) => void;
    onlightbox?: (img: { src: string; alt: string }) => void; onopensubagent?: (sub: { id: string; name: string; task_id?: number }) => void;
  } = $props();

  const IMG_RE = /\.(?:png|jpe?g|webp|gif|heic|heif|svg|bmp|tiff?)(?:$|[?#])/i;
  let listEl = $state<HTMLDivElement | null>(null), previewImg = $state<{ src: string; alt: string } | null>(null);
  let openTraces = $state<Record<string, boolean>>({}), openThink = $state<Record<string, boolean>>({}), traces = $state<Record<string, TraceBundle>>({});
  let earlierPrompts = $state<TimelinePrompt[]>([]), loadingEarlier = $state(false), pageHasMore = $state<boolean | null>(null);
  const scopeKey = $derived(projectSlug.trim().toLowerCase() || '__default__');
  const showLoadEarlier = $derived(hasMore === false ? false : pageHasMore !== null ? pageHasMore : Boolean(hasMore || (onloadearlier && prompts.length > 0) || (projectSlug && prompts.length >= 40)));
  const fmtThought = (ms: number, live = false): string => { if (!(ms > 0)) return 'Thinking'; const s = Math.max(1, Math.round(ms / 1000)), d = s < 60 ? `${s}s` : s % 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 60)}m`; return live ? `Thinking… ${d}` : `Thought for ${d}`; };
  const subStatusLabel = (s: string): string => (/^(working|running|active|in_?progress)$/i.test(s) ? 'Running' : /^(error|failed)$/i.test(s) ? 'Failed' : s === 'needs' ? 'Waiting' : 'Done');

  type InlinePart = { kind: 'fu'; title: string; taskId: number } | { kind: 'quote'; text: string } | { kind: 'img'; url: string; name: string; label: string } | { kind: 'file'; path: string; name: string } | { kind: 'text'; text: string };
  function parsePrompt(rawP: RichPrompt) {
    const parts: InlinePart[] = [], seen = new Set<string>(); let imgN = 0;
    const mkAtt = (item: RawAtt, forceImg = false): InlinePart | null => {
      const o = typeof item === 'object' && item ? item : null, rawPath = String(o ? (o.path || o.url || o.preview || '') : item).trim(), normUrl = normalizeStoredFileUrl(String(o ? (o.preview || o.url || o.path || '') : item).trim());
      if (!rawPath && !normUrl) return null;
      const key = (normUrl || rawPath).toLowerCase(); if (seen.has(key)) return null; seen.add(key);
      const base = (rawPath.split(/[\\/]/).pop() || normUrl.split(/[\\/]/).pop() || 'Attachment').replace(/^\d+-/, '') || 'Attachment', name = String(o?.name || base).trim() || 'Attachment';
      const isImg = Boolean(forceImg || o?.is_image || /^blob:|^data:image\//i.test(normUrl) || IMG_RE.test(normUrl) || IMG_RE.test(rawPath) || IMG_RE.test(name));
      return isImg ? { kind: 'img', url: normUrl || rawPath, name, label: `Image ${++imgN}` } : { kind: 'file', path: normUrl || rawPath, name };
    };
    const preAtts: InlinePart[] = [];
    if (Array.isArray(rawP.attachments)) rawP.attachments.forEach((a) => { const p = mkAtt(a); if (p) preAtts.push(p); });
    let rawText = String(rawP.text || '').replace(/\r\n/g, '\n').trim(), handoff: { sender: string; taskId: number } | null = null;
    if ((rawP.who && rawP.who !== 'owner') || rawP.sender_name || rawP.sender_project || Number(rawP.sender_task_id || 0) > 0) handoff = { sender: cleanLabel(rawP.sender_name || (rawP.sender_project ? `${rawP.sender_project} Lead` : 'Agent')), taskId: Number(rawP.sender_task_id || 0) };
    const hm = rawText.match(/^(?:Message from\s+([^:\n]+?)|\[handoff:[a-z0-9_-]+\s+from\s+(?:subagent|worker|agent)\s+#(\d+)(?:\s+\(([^)\n]+)\))?\]):\s*([\s\S]*)$/i);
    if (hm) { const who = (hm[3] || hm[1] || '').trim(); if (!/^owner\b/i.test(who)) { const tid = Number(hm[2] || who.match(/#(\d+)/)?.[1] || 0); handoff = handoff ?? { sender: cleanLabel(who || `Agent #${tid}`), taskId: tid }; } rawText = (hm[4] ?? '').trim(); }
    let fuTitle = cleanLabel(rawP.followup_task_title || '');
    const qBuf: string[] = [], tBuf: string[] = [];
    const flQ = () => { if (qBuf.length) { parts.push({ kind: 'quote', text: qBuf.join('\n') }); qBuf.length = 0; } }, flT = () => { const s = tBuf.join('\n').replace(/\n{3,}/g, '\n\n').trim(); if (s) parts.push({ kind: 'text', text: s }); tBuf.length = 0; };
    for (const line of rawText.split('\n')) {
      const tr = line.trim(), fuM = tr.match(/^>\s*Follow up on\s+[“"](.+?)[”"]\s*$/i);
      if (fuM && !parts.length && !tBuf.length && !qBuf.length) { if (!fuTitle) fuTitle = cleanLabel(fuM[1] ?? ''); continue; }
      const attM = tr.match(/^Attachment:\s*(.+)$/i); if (attM?.[1]) { flQ(); flT(); const p = mkAtt(attM[1]); if (p) parts.push(p); continue; }
      const imgM = tr.match(/^\[Image\s+\d+(?::\s*([^\]]+))?\]$/i); if (imgM) { flQ(); flT(); if (imgM[1]?.trim()) { const p = mkAtt(imgM[1].trim(), true); if (p) parts.push(p); } continue; }
      const lfM = tr.match(/^\[File:\s*([^\](]+?)(?:\s*\(local [^:]+:\s*([^,)]+)[^)]*\))?\]$/i); if (lfM?.[1]) { flQ(); flT(); const p = mkAtt({ path: (lfM[2] || lfM[1]).trim(), name: lfM[1].trim() }); if (p) parts.push(p); continue; }
      const inlineImgs: InlinePart[] = [];
      const cleaned = line.replace(/!\[([^\]]*)\]\(((?:\/api\/files\/|\/var\/lib\/hive\/files\/|blob:|data:image\/|https?:\/\/)[^)\s]+)\)/gi, (_, alt: string, src: string) => { const p = mkAtt({ url: src, path: src, name: alt, is_image: true }, true); if (p) inlineImgs.push(p); return ''; });
      if (tr.startsWith('>')) { flT(); const q = tr.replace(/^>\s?/, '').trim(); if (q) qBuf.push(q); continue; }
      flQ(); if (inlineImgs.length) { flT(); parts.push(...inlineImgs); } if (cleaned.trim() || tBuf.length) tBuf.push(cleaned);
    }
    flQ(); flT();
    const fuTaskId = Number(rawP.followup_task_id || 0) || (fuTitle ? (tasks.find((t) => cleanLabel(t.title).toLowerCase() === fuTitle.toLowerCase())?.id ?? 0) : 0);
    if (fuTitle) parts.unshift({ kind: 'fu', title: fuTitle, taskId: fuTaskId });
    if (preAtts.length) parts.push(...preAtts);
    return { handoff, parts };
  }

  const rows = $derived.by(() => {
    const merged: RichPrompt[] = prompts.length || earlierPrompts.length
      ? [...earlierPrompts.filter((ep) => !prompts.some((p) => p.id === ep.id)), ...prompts]
      : tasks.map((t) => ({ id: `t:${t.id}`, at: Number(t.at ?? t.updated ?? 0), text: (t.quote || cleanLabel(t.title)).trim(), tasks: [{ id: t.id, title: t.title, status: t.status, updated: t.updated, at: t.at, started_at: t.started_at, completed_at: t.completed_at, reviewed_at: t.reviewed_at, unread: isTaskUnread(t) }] }));
    return merged.map((p) => {
      const ts = p.trace_summary;
      return {
        p, parsed: parsePrompt(p), isOpen: Boolean(openTraces[p.id]), trace: traces[p.id],
        hasTrace: Boolean(ts?.has_trace || (ts?.steps ?? 0) > 0 || (ts?.subagents ?? 0) > 0 || (ts?.thinking ?? 0) > 0 || (ts?.thinking_duration_ms ?? 0) > 0),
        tasks: (p.tasks ?? []).map((pt) => { const live = tasks.find((x) => x.id === pt.id) ?? pt; const done = isTaskDone(live), unread = done && isTaskUnread(live); return { live, done, unread }; }),
      };
    });
  });

  let activeScope = '', initialScrolledScope = '', initialScrolledServerScope = '', prevFirstId = '', prevLastId = '', prevCount = 0;
  let pendingAction: 'none' | 'initial' | 'bottom' | 'prepend' = 'none', prependPrevHeight = 0, prependPrevTop = 0, pinnedToBottom = true;
  $effect(() => {
    const host = findScrollHost(listEl), scope = scopeKey; if (!host) return;
    const onScroll = (): void => { if (initialScrolledScope !== scope) return; pinnedToBottom = isNearBottom(host); saveHostScroll(host, scope); };
    host.addEventListener('scroll', onScroll, { passive: true });
    return () => { host.removeEventListener('scroll', onScroll); };
  });
  $effect.pre(() => {
    const scope = scopeKey, curRows = rows, hasServer = prompts.length > 0, host = findScrollHost(listEl);
    if (scope !== activeScope) { if (activeScope && host) savedScrollByHost.get(host)?.delete(scope); activeScope = scope; initialScrolledScope = ''; initialScrolledServerScope = ''; prevFirstId = ''; prevLastId = ''; prevCount = 0; pinnedToBottom = true; earlierPrompts = []; pageHasMore = null; loadingEarlier = false; }
    const firstId = curRows[0]?.p.id ?? '', lastId = curRows.at(-1)?.p.id ?? '', count = curRows.length;
    if (count === 0) pendingAction = 'none';
    else if (initialScrolledScope !== scope || (hasServer && initialScrolledServerScope !== scope)) pendingAction = 'initial';
    else if (prevFirstId && firstId !== prevFirstId && count > prevCount && curRows.some((r) => r.p.id === prevFirstId)) { pendingAction = 'prepend'; prependPrevHeight = host?.scrollHeight ?? 0; prependPrevTop = host?.scrollTop ?? 0; }
    else if (lastId !== prevLastId || count !== prevCount) pendingAction = (host ? isNearBottom(host) : pinnedToBottom) ? 'bottom' : 'none';
    else pendingAction = 'none';
    prevFirstId = firstId; prevLastId = lastId; prevCount = count;
  });
  $effect(() => {
    const scope = scopeKey, curRows = rows, hasServer = prompts.length > 0, host = findScrollHost(listEl);
    if (!host || curRows.length === 0) return;
    const action = pendingAction; pendingAction = 'none';
    if (action === 'initial' || initialScrolledScope !== scope || (hasServer && initialScrolledServerScope !== scope)) { const saved = savedScrollByHost.get(host)?.get(scope); host.scrollTop = saved && !saved.atBottom ? saved.top : host.scrollHeight; pinnedToBottom = saved && !saved.atBottom ? isNearBottom(host) : true; initialScrolledScope = scope; if (hasServer) initialScrolledServerScope = scope; saveHostScroll(host, scope); }
    else if (action === 'prepend') { host.scrollTop = prependPrevTop + Math.max(0, host.scrollHeight - prependPrevHeight); pinnedToBottom = isNearBottom(host); saveHostScroll(host, scope); }
    else if (action === 'bottom') { host.scrollTop = host.scrollHeight; pinnedToBottom = true; saveHostScroll(host, scope); }
  });

  async function loadEarlier(): Promise<void> {
    if (loadingEarlier) return; loadingEarlier = true;
    try {
      const res = onloadearlier ? await onloadearlier(rows[0]?.p.at ?? 0) : (projectSlug ? await fetchTimelinePage(projectSlug, rows[0]?.p.at ?? 0) : undefined);
      const incRaw = Array.isArray(res) ? res : (res && typeof res === 'object' ? (res.prompts ?? []) : null);
      if (incRaw) {
        const seen = new Set([...earlierPrompts, ...prompts].map((p) => p.id)), inc = incRaw.filter((p) => !seen.has(p.id));
        if (inc.length) earlierPrompts = [...inc, ...earlierPrompts];
        pageHasMore = !Array.isArray(res) && typeof res?.has_more === 'boolean' ? res.has_more : inc.length > 0;
      }
    } finally { loadingEarlier = false; }
  }
  async function toggleTrace(pid: string): Promise<void> {
    const next = !openTraces[pid]; openTraces = { ...openTraces, [pid]: next };
    if (!next || traces[pid] || pid.startsWith('t:')) return;
    try {
      const raw = await fetchPromptTrace(pid), thinking: TraceBundle['thinking'] = [], rawSteps: Record<string, unknown>[] = [];
      const addThink = (it: unknown, i: number) => { const o = typeof it === 'object' && it ? (it as Record<string, unknown>) : null, text = typeof it === 'string' ? it.trim() : String(o?.text ?? o?.content ?? '').trim(); if (text) thinking.push({ id: String(o?.id ?? `th-${i}`), text, durationMs: Math.max(0, Number(o?.duration_ms ?? o?.durationMs ?? 0)), live: Boolean(o?.live) }); };
      if (Array.isArray(raw.thinking)) raw.thinking.forEach(addThink);
      for (const s of raw.steps ?? []) { if (s && (s.who === 'thinking' || s.who === 'thought' || s.kind === 'thinking')) addThink(s, thinking.length); else rawSteps.push(s); }
      const subagents = (raw.subagents ?? []).map((s, i) => ({ id: String(s.id ?? (Number(s.task_id) > 0 ? `task-${s.task_id}` : `sub-${i}`)), task_id: Number(s.task_id || 0), name: cleanLabel(s.name || s.title || 'Subagent') || 'Subagent', status: String(s.status || 'done') }));
      traces = { ...traces, [pid]: { thinking, steps: normalizeActivitySteps(undefined, rawSteps), subagents } };
    } catch { traces = { ...traces, [pid]: { thinking: [], steps: [], subagents: [] } }; }
  }
  const openImg = (img: { src: string; alt: string }): void => { if (onlightbox) onlightbox(img); else previewImg = img; };
  const openSub = (sub: TraceBundle['subagents'][number]): void => { if (onopensubagent) onopensubagent(sub); else if (sub.task_id > 0) onopentask(sub.task_id); };
  const toggleThink = (k: string): void => { openThink = { ...openThink, [k]: !openThink[k] }; };
  const onBubbleClick = (e: MouseEvent): void => { handleHiveLinkClick(e, { onopenhivelink, onopenfile, onopentask }); };
</script>
<div class="timeline-list" data-prompt-timeline="1" bind:this={listEl}>
  {#if showLoadEarlier}<div class="tl-more-wrap"><button type="button" class="btn ghost" data-load-earlier-prompts="1" disabled={loadingEarlier} onclick={() => void loadEarlier()}>{loadingEarlier ? 'Loading earlier prompts…' : 'Load earlier prompts'}</button></div>{/if}
  {#each rows as item (item.p.id)}
    <div class="prompt-group" data-prompt-id={item.p.id}>
      {#if item.parsed.handoff}<div class="tl-handoff" data-handoff-header="1"><span class="muted">Message from</span>{#if item.parsed.handoff.taskId > 0}<button type="button" class="tl-sender-btn" onclick={() => onopentask(item.parsed.handoff!.taskId)}>{item.parsed.handoff.sender}</button>{:else}<span class="tl-sender">{item.parsed.handoff.sender}</span>{/if}</div>{/if}
      <div class={['owner-bubble', item.parsed.handoff && 'is-handoff']} data-prompt-body="1">
        {#each item.parsed.parts as pt, pi (pi)}{#if pi > 0}{' '}{/if}{#if pt.kind === 'fu'}{#if pt.taskId > 0}<button type="button" class="iq-chip iq-chip-btn" data-quote-kind="task" data-followup-chip={pt.taskId} onclick={() => onopentask(pt.taskId)}>Follow up on {pt.title}</button>{:else}<span class="iq-chip" data-quote-kind="task" data-followup-chip="0">Follow up on {pt.title}</span>{/if}{:else if pt.kind === 'quote'}<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions --><span class="iq-chip" data-quote-kind="text" data-prompt-quote="1" onclick={onBubbleClick}>{@html linkifyPlainText(pt.text)}</span>{:else if pt.kind === 'img'}<button type="button" class="iq-chip iq-chip-btn" data-quote-kind="image" data-prompt-image={pt.url} title={pt.name} onclick={() => openImg({ src: pt.url, alt: pt.name })}><span>{pt.label}</span></button>{:else if pt.kind === 'file'}<button type="button" class="iq-chip iq-chip-btn" data-quote-kind="file-line" data-prompt-file={pt.path} title={pt.path} onclick={() => onopenfile({ path: pt.path })}><FileTypeIcon path={pt.path} size={12} /><span>{pt.name}</span></button>{:else}<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions --><span class="tl-text" onclick={onBubbleClick}>{@html linkifyPlainText(pt.text)}</span>{/if}{/each}
      </div>
      {#if item.p.at > 0}<span class="owner-meta tabular">{formatRelativeTime(item.p.at, now)}</span>{/if}
      {#if item.tasks.length}
        <div class="flat-list">{#each item.tasks as t (t.live.id)}<button type="button" class={['flat-row', t.done && !t.unread && 'is-read']} data-task-row={t.live.id} onclick={() => onopentask(t.live.id)} oncontextmenu={(e) => { e.preventDefault(); oncontextmenu({ taskId: t.live.id, title: cleanLabel(t.live.title), isUnread: t.unread, x: e.clientX, y: e.clientY }); }}><span class="row-title">{cleanLabel(t.live.title)}</span><span class="row-end">{#if t.live.status === 'needs'}<span class="pill alert">Needs input</span>{:else if t.live.status === 'working'}<span class="pill accent tabular">{formatWallClockElapsed(t.live, now) || 'Working'}</span>{:else if t.unread}<span class="dot"></span>{/if}{#if t.done}<span class="tabular">{formatRelativeTime(t.live.updated ?? t.live.at, now)}</span>{/if}</span></button>{/each}</div>
      {/if}
      {#if item.hasTrace}
        <button type="button" class="drawer-toggle" data-trace-toggle={item.p.id} aria-expanded={item.isOpen} onclick={() => void toggleTrace(item.p.id)}><span>Trace</span><ChevronIcon rotated={item.isOpen} /></button>
        {#if item.isOpen}<div class="tl-trace" data-trace-drawer={item.p.id}>{#if item.trace?.thinking.length}{#each item.trace.thinking as th (th.id)}<button type="button" class="drawer-toggle tl-think-btn" data-trace-thinking={th.id} aria-expanded={Boolean(openThink[`${item.p.id}:${th.id}`])} onclick={() => toggleThink(`${item.p.id}:${th.id}`)}><span>{fmtThought(th.durationMs || (item.trace.thinking.length === 1 ? Number(item.p.trace_summary?.thinking_duration_ms ?? 0) : 0), th.live)}</span><ChevronIcon rotated={Boolean(openThink[`${item.p.id}:${th.id}`])} size={12} /></button>{#if openThink[`${item.p.id}:${th.id}`]}<div class="tl-think-body" data-trace-thinking-body={th.id}>{th.text}</div>{/if}{/each}{/if}<ActivityTimeline steps={item.trace?.steps ?? []} defaultOpen={true} {onopenfile} {onopenhivelink} />{#if item.trace?.subagents.length}<div class="tl-subs" data-trace-subagents="1">{#each item.trace.subagents as sub (sub.id)}<button type="button" class="tl-sub-chip" data-trace-subagent={sub.id} onclick={() => openSub(sub)}><span class="trunc">{sub.name}</span><span class={['pill', /^(working|running)$/i.test(sub.status) && 'accent', /^(error|failed)$/i.test(sub.status) && 'alert']}>{subStatusLabel(sub.status)}</span></button>{/each}</div>{/if}</div>{/if}
      {/if}
    </div>
  {:else}<div class="muted" style="padding:18px 0">No prompts in this project yet.</div>{/each}
</div>
{#if !onlightbox}<ImageLightbox image={previewImg} onclose={() => { previewImg = null; }} />{/if}
<style>
  .tl-more-wrap { display: flex; justify-content: center; padding-bottom: 10px; } .tl-handoff { display: flex; align-items: center; gap: 6px; font-size: var(--t-meta); } .tl-sender-btn, .tl-sender { font-weight: 500; color: var(--link); } .tl-sender-btn:hover { text-decoration: underline; }
  .owner-bubble.is-handoff { align-self: flex-start; background: var(--surface); } .tl-text { white-space: pre-wrap; word-break: break-word; }
  .tl-subs { display: flex; flex-wrap: wrap; gap: 6px; } .tl-trace { display: flex; flex-direction: column; gap: 6px; }
  .tl-think-body { padding: 8px 10px; border-radius: 8px; background: var(--surface); color: var(--muted); font-size: var(--t-meta); white-space: pre-wrap; } .tl-sub-chip { display: inline-flex; align-items: center; gap: 8px; max-width: 100%; padding: 5px 10px; border-radius: var(--r-control); background: var(--surface); color: var(--text); font-size: var(--t-meta); } .tl-sub-chip:hover { background: var(--surface-2); }
  .owner-bubble :global(.hive-link) { color: var(--link); text-decoration: none; } .owner-bubble :global(.hive-link:hover) { text-decoration: underline; }
</style>
