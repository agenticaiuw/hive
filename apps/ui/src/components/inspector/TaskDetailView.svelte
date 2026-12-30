<script lang="ts">
  import { fetchSubagentById, fetchSubagentHistory } from '../../lib/api/client.js';
  import { applyTaskSetting, endTask, markTaskReviewStatus, type ExtendedOutcomeRevision, type ExtendedTaskOutcome, type TaskSettingControl } from '../../lib/api/task-api.js';
  import { hiveNative } from '../../lib/bridge.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { HiveSubagent, HiveTask, TaskOutcome } from '../../lib/types/hive.js';
  import { parseDiffFileSummaries, type DiffFileSummary } from '../../lib/utils/diff.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, linkifyPlainText, parseOutcomeDeliverable, renderRichMarkdown, taskDisplayTime } from '../../lib/utils/format.js';
  import { extractClickedHiveHref, parseHiveLink } from '../../lib/utils/hive-links.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import ActivityTimeline from './ActivityTimeline.svelte';
  import InfluenceDrawer from './InfluenceDrawer.svelte';
  import StructuredReviewCard from './StructuredReviewCard.svelte';

  type OutcomeFile = { path: string; added?: number; removed?: number; diff?: string };
  type DetailOutcome = (TaskOutcome | ExtendedTaskOutcome) & { files?: OutcomeFile[]; setting_controls?: TaskSettingControl[]; controls?: TaskSettingControl[]; quote?: string; depends_on?: number | number[]; depends_on_ids?: number[]; depends_on_titles?: string[]; blocked_by?: number[]; needs_is_error?: boolean; provider?: string };
  export interface SameProjectStepper { index: number; total: number; canPrev: boolean; canNext: boolean; }
  let { task, outcome, subagent = null, loading = false, devMode, now, showInlineNav = true, stepper = null, onback, onopenfile, onopeninspector, oneditsettings, onopenhivelink, onlightbox, onquote, onopentask, onstep, onpark, onresume, onsubmitted, onend, ontoggleread }: {
    task: HiveTask; outcome: DetailOutcome | null; subagent?: HiveSubagent | null; loading?: boolean; devMode: boolean; now: number; showInlineNav?: boolean; stepper?: SameProjectStepper | null;
    onback: () => void; onopenfile: (opts: { path: string; taskId?: number; commit?: string; diff?: string; line?: number }) => void;
    onopeninspector: (tid: number) => void; oneditsettings: (focus: string) => void; onopenhivelink?: (href: string) => void;
    onlightbox: (img: { src: string; alt: string; items?: Array<{ src: string; alt: string }> }) => void; onquote: (q: InlineQuotePayload) => void;
    onopentask?: (taskId: number) => void; onstep?: (delta: -1 | 1) => void; onpark?: (taskId: number) => void; onresume?: (taskId: number) => void;
    onsubmitted?: (taskId: number) => void; onend?: (taskId: number) => void; ontoggleread?: (taskId: number, reviewed: boolean) => void;
  } = $props();

  let detailEl = $state<HTMLDivElement | null>(null), iframeEl = $state<HTMLIFrameElement | null>(null), lastTid = 0, baseSig = '';
  let showInf = $state(false), showFiles = $state(false), showEarlier = $state(false), showQuote = $state(false), showControls = $state(false), showPrereqs = $state(false);
  let speaking = $state(false), markedDone = $state(false), markedUnread = $state(false), busyAct = $state(false), pinnedRev = $state<number | null>(null), hasNewUpdate = $state(false);
  let appliedCtrl = $state<Record<string, boolean>>({}), selPill = $state<{ x: number; y: number; text: string; fromIframe?: boolean } | null>(null);
  let liveSubLog = $state<Array<Record<string, unknown>>>([]), subCursor = $state(0), lastSubKey = '';

  const history = $derived<ExtendedOutcomeRevision[]>((outcome?.outcome_history ?? []) as ExtendedOutcomeRevision[]);
  const latestRev = $derived(history.length ? history[history.length - 1] ?? null : null);
  const viewingRev = $derived(pinnedRev != null ? (history.find((r) => r.rev === pinnedRev) ?? null) : null);
  const normRev = (v?: string): string => String(v ?? '').replace(/\s+/g, ' ').trim();
  const outcomeContentSig = (o: DetailOutcome | null, rev: number): string => o ? `${rev}\0${normRev(o.outcome)}\0${normRev(o.outcome_html)}\0${normRev(o.outcome_diff)}\0${o.setting_controls?.length ?? o.controls?.length ?? 0}` : '';
  const earlierRevs = $derived.by(() => {
    const curO = normRev(outcome?.outcome || task.outcome), curH = normRev(outcome?.outcome_html);
    const seen = new Set<string>([`${curO}\0${curH}`]);
    return history.filter((r) => {
      if (r.is_current || (latestRev && r.rev >= latestRev.rev && (!curO || normRev(r.outcome) === curO))) return false;
      const k = `${normRev(r.outcome)}\0${normRev(r.outcome_html)}`;
      if (!k.replace('\0', '') || seen.has(k)) return false;
      seen.add(k);
      return true;
    });
  });
  const effStatus = $derived(markedDone ? 'done' : (outcome?.status ?? task.status));
  const shownOutcome = $derived(viewingRev ? viewingRev.outcome : (outcome?.outcome || task.outcome || ''));
  const shownHtml = $derived(viewingRev ? (viewingRev.outcome_html ?? '') : (outcome?.outcome_html ?? ''));
  const shownDiff = $derived(viewingRev ? (viewingRev.outcome_diff ?? '') : (outcome?.outcome_diff || task.outcome_diff || ''));
  const iframeSrc = $derived(viewingRev?.id ? `/api/tasks/${task.id}/outcome/view?rev=${viewingRev.id}` : `/api/tasks/${task.id}/outcome/view`);
  const deliverable = $derived(parseOutcomeDeliverable(shownOutcome));
  const codeFiles = $derived.by<DiffFileSummary[]>(() => {
    const byPath = new Map(parseDiffFileSummaries(shownDiff).map((f) => [f.path, f]));
    for (const f of outcome?.files ?? []) if (f?.path && !byPath.has(f.path)) byPath.set(f.path, { path: f.path, added: Number(f.added ?? 0), removed: Number(f.removed ?? 0), diff: f.diff ?? '' });
    return [...byPath.values()];
  });
  const codeTotals = $derived.by(() => codeFiles.reduce((acc, f) => ({ added: acc.added + f.added, removed: acc.removed + f.removed }), { added: 0, removed: 0 }));
  const influences = $derived(outcome?.influences ?? outcome?.recalled ?? []);
  const mergedRawSteps = $derived.by(() => {
    const base = outcome?.steps ?? [];
    if (!liveSubLog.length) return base;
    const out: Array<Record<string, unknown>> = [...(base as Array<Record<string, unknown>>)], seen = new Set(out.map((x) => String(x?.id ?? '')));
    for (const row of liveSubLog) { const k = String(row?.id ?? ''); if (!k || !seen.has(k)) { out.push(row); if (k) seen.add(k); } }
    return out;
  });
  const isSubLive = $derived(effStatus === 'working' || /^(working|running|active|in_?progress)$/i.test(String(subagent?.status || '').trim()));
  const fmtRevAge = (at?: number): string => { const r = formatRelativeTime(at, now); return r === 'just now' ? 'now' : r.replace(/\s+ago$/, ''); };
  const isUpdatesOpen = $derived(effStatus === 'done' ? showEarlier : true);
  const steps = $derived(normalizeActivitySteps(outcome?.normalized_steps, mergedRawSteps, { isWorking: isSubLive }));
  const origQuote = $derived((outcome?.quote || task.quote || '').trim()), taskProgress = $derived((outcome?.progress || task.progress || '').trim()), controls = $derived<TaskSettingControl[]>(outcome?.setting_controls ?? outcome?.controls ?? []);
  const hasOutcomeBody = $derived(Boolean(shownHtml || deliverable.summaryHtml || deliverable.visuals.length > 0));
  const cleanTitle = $derived(cleanLabel(outcome?.title || task.title));
  const isDupQuote = $derived(Boolean(origQuote) && cleanLabel(origQuote).toLowerCase() === cleanTitle.toLowerCase());
  const inlineQuoteFallback = $derived(!(loading && !outcome) && !hasOutcomeBody && Boolean(origQuote) && !isDupQuote);
  const prereqs = $derived.by<Array<{ id: number; title: string }>>(() => {
    if (effStatus === 'done') return [];
    const t = task as HiveTask & { depends_on?: number | number[]; depends_on_ids?: number[]; depends_on_titles?: string[]; blocked_by?: number[] };
    const toIds = (v: unknown): number[] => (Array.isArray(v) ? v : typeof v === 'number' ? [v] : []).map(Number).filter((id) => id > 0 && id !== task.id);
    const depIds = [...new Set([...toIds(outcome?.depends_on_ids), ...toIds(t.depends_on_ids), ...toIds(outcome?.depends_on), ...toIds(t.depends_on)])];
    const titles = outcome?.depends_on_titles ?? t.depends_on_titles ?? [], titleById = new Map<number, string>();
    depIds.forEach((id, i) => { if (titles[i]) titleById.set(id, cleanLabel(titles[i]!)); });
    const blockedRaw = Array.isArray(outcome?.blocked_by) ? outcome.blocked_by : Array.isArray(t.blocked_by) ? t.blocked_by : null;
    const activeIds = blockedRaw ? [...new Set(toIds(blockedRaw))] : depIds;
    return activeIds.map((id) => ({ id, title: titleById.get(id) || `Task #${id}` }));
  });
  const activeClarify = $derived.by(() => {
    if (effStatus === 'idle' || effStatus === 'dropped') return null;
    if (effStatus === 'done') return outcome?.follow_up ?? task.follow_up ?? null;
    return outcome?.clarify ?? task.clarify ?? outcome?.follow_up ?? task.follow_up ?? null;
  });
  const elapsed = $derived(formatWallClockElapsed({ status: effStatus, started_at: outcome?.started_at ?? task.started_at, completed_at: outcome?.completed_at ?? task.completed_at, at: outcome?.at ?? task.at, updated: outcome?.updated ?? task.updated }, now));
  const displayAt = $derived(taskDisplayTime({ status: effStatus, completed_at: outcome?.completed_at ?? task.completed_at, outcome_at: (outcome as { outcome_at?: number } | null)?.outcome_at ?? (task as { outcome_at?: number }).outcome_at, updated: outcome?.updated ?? task.updated, at: outcome?.at ?? task.at }));
  const stPill = $derived.by(() => effStatus === 'working' ? { label: 'Working', cls: 'accent' } : effStatus === 'needs' ? { label: (outcome?.needs_is_error ?? task.needs_is_error) ? 'Error' : 'Waiting on you', cls: 'alert' } : effStatus === 'idle' ? { label: 'Parked', cls: '' } : null);

  const emitTts = (on: boolean): void => { window.__hiveNativeEvent?.('tts:state', { speaking: on, label: task.title, localInstalled: false, installing: false }); };
  async function loadTaskSubLog(tid: number, subId: string, subName: string, reset: boolean): Promise<void> {
    if (!tid && !subId) return;
    try {
      let r: { log?: Array<Record<string, unknown>>; cursor?: number } | null = null;
      if (tid > 0 && subId) {
        try { r = await fetchSubagentHistory(tid, subId, reset ? 0 : subCursor); } catch {}
        if (reset && (!r || !Array.isArray(r.log) || !r.log.length)) {
          try { const fb = await fetchSubagentById(subId, 0); if (Array.isArray(fb.log) && fb.log.length) r = fb; else if (!r) r = fb; } catch {}
        }
      } else if (subId) {
        r = await fetchSubagentById(subId, reset ? 0 : subCursor);
      }
      if (!r || !Array.isArray(r.log)) return;
      const tagged = r.log.map((row) => (subName && !('subagent_name' in row) ? { ...row, subagent_name: subName } : row));
      if (reset) { liveSubLog = tagged; subCursor = r.cursor ?? tagged.length; }
      else if (tagged.length) { const seen = new Set(liveSubLog.map((x) => String(x.id ?? ''))); liveSubLog = [...liveSubLog, ...tagged.filter((x) => !x.id || !seen.has(String(x.id)))]; subCursor = r.cursor ?? subCursor; }
    } catch {}
  }
  $effect(() => { if (task.id !== lastTid) { lastTid = task.id; lastSubKey = ''; liveSubLog = []; subCursor = 0; showInf = showFiles = showEarlier = showQuote = showControls = showPrereqs = markedDone = markedUnread = hasNewUpdate = false; pinnedRev = null; baseSig = ''; selPill = null; appliedCtrl = {}; if (speaking) { void hiveNative.tts.stop(); window.speechSynthesis?.cancel?.(); speaking = false; emitTts(false); } } });
  $effect(() => {
    const subId = String(subagent?.id || '').trim(), subName = cleanLabel(subagent?.name || '') || '';
    if (!subId || (!isSubLive && effStatus === 'done')) return;
    const key = `${task.id}:${subId}`;
    if (lastSubKey !== key) { lastSubKey = key; liveSubLog = []; subCursor = 0; void loadTaskSubLog(task.id, subId, subName, true); }
    if (!isSubLive) return;
    const timer = setInterval(() => { void loadTaskSubLog(task.id, subId, subName, false); }, 3000);
    return () => { clearInterval(timer); };
  });
  $effect(() => { if (!outcome) return; const sig = outcomeContentSig(outcome, latestRev?.rev ?? 0); if (!baseSig) baseSig = sig; else if (sig !== baseSig) hasNewUpdate = true; });
  $effect(() => { const off = hiveNative.on('tts:state', (ev) => { speaking = Boolean(ev.speaking); }), onSel = () => { selPill = inspectSelection(); }; document.addEventListener('selectionchange', onSel); return () => { off(); document.removeEventListener('selectionchange', onSel); }; });

  const openTaskTarget = (id: number): void => { if (onopentask) onopentask(id); else if (typeof window !== 'undefined') window.location.hash = `#task=${id}`; };
  function collectDetailGallery(clickedSrc: string, clickedAlt: string): Array<{ src: string; alt: string }> {
    const out: Array<{ src: string; alt: string }> = [], seen = new Set<string>();
    const add = (src: string, alt: string): void => { const s = src.trim(); if (!s || seen.has(s)) return; seen.add(s); out.push({ src: s, alt: alt || 'Image' }); };
    if (detailEl) for (const a of detailEl.querySelectorAll<HTMLElement>('[data-hive-lightbox]')) add(a.dataset.hiveLightbox || '', a.dataset.hiveAlt || a.querySelector('img')?.getAttribute('alt') || 'Image');
    for (const v of deliverable.visuals) add(v.src, v.alt);
    add(clickedSrc, clickedAlt);
    return out;
  }
  function openHiveTarget(raw: string, el?: HTMLElement | null): void {
    const lb = el?.dataset.hiveLightbox; if (lb) { const alt = el?.dataset.hiveAlt || 'Image', items = collectDetailGallery(lb, alt); onlightbox({ src: lb, alt, items: items.length > 1 ? items : undefined }); return; }
    const href = raw.trim(), fp = el?.dataset.hiveFile;
    if (fp && !(href && /[?&](?:project|commit)=/i.test(href) && onopenhivelink)) { const ln = Number(el?.dataset.hiveLine || 0); onopenfile({ path: fp, taskId: task.id, ...(ln > 0 ? { line: ln } : {}) }); return; }
    if (!href) return;
    const p = parseHiveLink(href);
    if (p) {
      if (p.kind === 'file' && !(p.project && onopenhivelink)) onopenfile({ path: p.path, taskId: task.id, ...(p.line ? { line: p.line } : {}), ...(p.commit ? { commit: p.commit } : {}) });
      else if (onopenhivelink) onopenhivelink(href);
      else if (p.kind === 'rule') oneditsettings(`r:${p.id}`); else if (p.kind === 'memory') oneditsettings(`m:${p.id}`); else if (p.kind === 'object') oneditsettings(`o:${p.id}`); else if (p.kind === 'device') oneditsettings(`device:${p.id}`); else if (p.kind === 'vault') oneditsettings(`vault:${p.domain}`); else if (p.kind === 'task') openTaskTarget(p.id);
      return;
    }
    if (/^https?:\/\//i.test(href)) { void hiveNative.fs.openExternal(href); return; }
    const pm = href.match(/^([^:\s][^:]*?)(?::L?(\d+)(?:(?:-L?\d+)?(?:,\s*L?\d+(?:-L?\d+)?)*|:\d+)?)?$/i); if (pm?.[1]) { const ln = Number(pm[2] || 0); onopenfile({ path: pm[1], taskId: task.id, ...(ln > 0 ? { line: ln } : {}) }); }
  }
  const handleRichClick = (e: MouseEvent): void => { const a = (e.target as Element | null)?.closest<HTMLAnchorElement>('a[href], a[data-hive-href], a[data-hive-file], a[data-hive-lightbox]'); if (!a) return; const h = a.dataset.hiveHref || a.getAttribute('href') || ''; if (a.dataset.hiveLightbox || a.dataset.hiveFile || /^(?:hive:|https?:)/i.test(h)) { e.preventDefault(); openHiveTarget(h, a); } };
  const handleActClick = (e: MouseEvent): void => { const hiveHref = extractClickedHiveHref(e.target); if (hiveHref) { e.preventDefault(); openHiveTarget(hiveHref, (e.target as Element | null)?.closest<HTMLElement>('a')); return; } const a = (e.target as Element | null)?.closest<HTMLAnchorElement>('a[href]'); const h = a?.getAttribute('href') || ''; if (/^https?:\/\//i.test(h)) { e.preventDefault(); openHiveTarget(h, a); } };
  function inspectSelection(): { x: number; y: number; text: string } | null {
    if (!detailEl) return null;
    const sel = window.getSelection?.(); if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
    const range = sel.getRangeAt(0), text = sel.toString().trim(); if (!text || !detailEl.contains(range.commonAncestorContainer)) return null;
    const node = range.startContainer.nodeType === 1 ? (range.startContainer as Element) : range.startContainer.parentElement;
    if (node?.closest('input,textarea,[contenteditable="true"],button')) return null;
    const r = typeof range.getBoundingClientRect === 'function' ? range.getBoundingClientRect() : null, box = detailEl.getBoundingClientRect();
    const cx = r && r.width > 0 ? r.left + r.width / 2 : box.left + 80, topY = r && r.height > 0 ? (r.top > 44 ? r.top - 34 : r.bottom + 6) : box.top + 8;
    return { text: text.slice(0, 400), x: Math.min(Math.max(56, Math.round(cx)), Math.max(56, window.innerWidth - 64)), y: Math.max(8, Math.round(topY)) };
  }
  function commitSelectionQuote(): boolean {
    const info = selPill ?? inspectSelection(); if (!info) return false;
    onquote({ id: `sel-${task.id}-${Date.now()}`, kind: 'text', label: info.text.slice(0, 36), text: info.text, taskId: task.id });
    if (selPill?.fromIframe) iframeEl?.contentWindow?.postMessage({ type: 'hive:clearSelection' }, '*'); else window.getSelection?.()?.removeAllRanges();
    selPill = null; return true;
  }
  function toggleListen(): void {
    if (speaking) { speaking = false; void hiveNative.tts.stop(); window.speechSynthesis?.cancel?.(); emitTts(false); return; }
    const plain = (shownOutcome || task.title || '').replace(/<details\b[^>]*>[\s\S]*?<\/details>/gi, ' ').replace(/```[\s\S]*?```/g, ' ').replace(/\[([^\]]+)\]\((?:https?|hive|file):\/\/[^)\s]+\)/gi, '$1').replace(/(?:https?|hive|file):\/\/[^\s<>)\]]+/gi, ' ').replace(/<[^>]+>/g, ' ').replace(/[#*_`>\[\]()]/g, ' ').replace(/\s+/g, ' ').trim();
    if (!plain) return;
    speaking = true;
    if (!hiveNative.capabilities.localTts && typeof window !== 'undefined' && 'speechSynthesis' in window && typeof SpeechSynthesisUtterance !== 'undefined') {
      try { window.speechSynthesis.cancel(); const u = new SpeechSynthesisUtterance(plain); u.onend = () => { speaking = false; emitTts(false); }; u.onerror = () => { speaking = false; emitTts(false); }; emitTts(true); window.speechSynthesis.speak(u); return; }
      catch { speaking = false; emitTts(false); }
    }
    void hiveNative.tts.speak(plain, cleanLabel(outcome?.title || task.title)).catch(() => { speaking = false; emitTts(false); });
  }
  const handleMarkDone = async (): Promise<void> => { if (busyAct) return; busyAct = true; try { if (onend) onend(task.id); else await endTask(task.id); markedDone = true; } finally { busyAct = false; } };
  const handleToggleUnread = async (): Promise<void> => { if (busyAct) return; busyAct = true; const nxt = !markedUnread; try { if (ontoggleread) ontoggleread(task.id, !nxt); else await markTaskReviewStatus(task.id, !nxt); markedUnread = nxt; } finally { busyAct = false; } };
  const isCtrlOn = (c: TaskSettingControl): boolean => appliedCtrl[`${c.key}:${c.target_value ?? ''}`] ?? Boolean(c.active);
  async function toggleControl(c: TaskSettingControl): Promise<void> { const k = `${c.key}:${c.target_value ?? ''}`, nxt = !isCtrlOn(c); let extra = c.extra; if (extra == null && c.extra_json) try { extra = JSON.parse(c.extra_json); } catch {} await applyTaskSetting(c.key, nxt ? (c.target_value ?? true) : (c.undo_value ?? false), extra, task.id); appliedCtrl = { ...appliedCtrl, [k]: nxt }; }
  function handleFrameMessage(e: MessageEvent): void {
    const rawType = String((e.data as { type?: string } | null)?.type || ''); if (!rawType.startsWith('hive:')) return;
    if (iframeEl && e.source && e.source !== iframeEl.contentWindow) return;
    const type = rawType.slice(5), b = (e.data as { body?: Record<string, unknown> })?.body ?? {};
    if (type === 'clearSelection') { selPill = null; return; }
    if (type === 'selection') { const txt = String(b.text ?? '').trim(), r = b.rect as { left?: number; top?: number; width?: number; height?: number } | null; if (!txt || !r || (!r.width && !r.height)) { selPill = null; return; } const fr = iframeEl?.getBoundingClientRect() ?? { left: 0, top: 0 }; selPill = { text: txt.slice(0, 400), x: Math.max(56, Math.round(fr.left + Number(r.left || 0) + Number(r.width || 0) / 2)), y: Math.max(8, Math.round(fr.top + Number(r.top || 0) - 34)), fromIframe: true }; return; }
    if (type === 'quote') { const txt = String(b.text ?? '').trim(); if (txt) onquote({ id: `fq-${task.id}-${Date.now()}`, kind: 'text', label: txt.slice(0, 36), text: txt, taskId: task.id }); selPill = null; return; }
    if (type === 'pointPick') { const src = String(b.src ?? '').trim(), label = String(b.label || b.selector || b.tag || 'Element').trim(); onquote({ id: `pt-${task.id}-${Date.now()}`, kind: src ? 'image' : 'element', label: label.slice(0, 36), selector: String(b.selector || b.tag || 'element'), text: String(b.text ?? '').slice(0, 180), ...(src ? { src } : {}), taskId: task.id }); return; }
    if (type === 'applySetting' && b.key) void applyTaskSetting(String(b.key), b.value, b.extra ?? null, task.id);
    else if (type === 'openNative' && b.target) openHiveTarget(String(b.target));
  }
  function handleKeydown(e: KeyboardEvent): void {
    const el = e.target instanceof HTMLElement ? e.target : null, inEdit = Boolean(el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable));
    if (e.key === 'Escape' && selPill) { selPill = null; return; }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'e' && commitSelectionQuote()) { e.preventDefault(); return; }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'l' && !inEdit) { e.preventDefault(); toggleListen(); return; }
    if (!stepper || stepper.total < 2 || !onstep) return;
    if (((e.metaKey || e.ctrlKey) && !e.altKey && e.key === '[') || (e.altKey && !e.metaKey && !e.ctrlKey && !inEdit && e.key === 'ArrowLeft')) { if (stepper.canPrev) { e.preventDefault(); onstep(-1); } }
    else if (((e.metaKey || e.ctrlKey) && !e.altKey && e.key === ']') || (e.altKey && !e.metaKey && !e.ctrlKey && !inEdit && e.key === 'ArrowRight')) { if (stepper.canNext) { e.preventDefault(); onstep(1); } }
  }
</script>
<svelte:window onkeydown={handleKeydown} onmessage={handleFrameMessage} />
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="col-wrap" bind:this={detailEl} data-task-detail={task.id} onmouseup={() => { selPill = inspectSelection(); }} onkeyup={() => { selPill = inspectSelection(); }}>
  <div class="td-head">
    {#if showInlineNav}
      <div class="td-row">
        <button type="button" class="btn ghost" onclick={onback}>Back</button>
        {#if stepper && stepper.total > 1}<div class="td-acts" data-detail-stepper="1"><span class="muted tabular">{stepper.index + 1} / {stepper.total}</span><button type="button" class="icon-btn" aria-label="Previous task in project" data-detail-step-prev="1" disabled={!stepper.canPrev} onclick={() => stepper.canPrev && onstep?.(-1)}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button><button type="button" class="icon-btn" aria-label="Next task in project" data-detail-step-next="1" disabled={!stepper.canNext} onclick={() => stepper.canNext && onstep?.(1)}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg></button></div>{/if}
      </div>
    {/if}
    <h1 class="page-h td-title">{cleanLabel(outcome?.title || task.title)}</h1>
    <div class="td-row td-sub">
      <div class="td-acts">
        {#if stPill}<span class={['td-status', stPill.cls]} data-task-status="1">{stPill.label}</span>{/if}
        {#if elapsed}<span class="muted tabular" data-wall-clock="1">{elapsed}</span>{/if}
        {#if displayAt > 0}<span class="faint tabular" data-task-time="1">{formatRelativeTime(displayAt, now)}</span>{/if}
        {#if viewingRev}<button type="button" class="btn ghost td-act" data-return-latest="1" onclick={() => { pinnedRev = null; }}>Viewing {fmtRevAge(viewingRev.at) || 'update'} — Show latest</button>{/if}
        {#if influences.length > 0}<button type="button" class="pill accent" data-influence-chip="1" aria-expanded={showInf} onclick={() => { showInf = !showInf; }}>Adjusted by {influences.length} {influences.length === 1 ? 'rule & memory' : 'rules & memories'}</button>{/if}
      </div>
      <div class="td-acts">
        <button type="button" class={['btn ghost td-act', speaking && 'accent-on']} data-listen-toggle="1" aria-pressed={speaking} title="Listen (⌘L)" onclick={toggleListen}><span>{speaking ? 'Stop' : 'Listen'}</span><span class="kbd-hint">⌘L</span></button>
        {#if effStatus !== 'done'}<button type="button" class="btn ghost td-act" data-mark-done="1" disabled={busyAct} onclick={() => void handleMarkDone()}>Mark done</button>{:else}<button type="button" class="btn ghost td-act" data-mark-unread="1" disabled={busyAct} onclick={() => void handleToggleUnread()}>{markedUnread ? 'Mark read' : 'Mark unread'}</button>{/if}
        {#if devMode}<button type="button" class="btn ghost td-act" data-open-dev-inspector="1" onclick={() => onopeninspector(task.id)}>Inspect</button>{/if}
      </div>
    </div>
  </div>
  {#if hasNewUpdate && viewingRev}<div class="td-banner" data-new-update-banner="1" role="status"><span>New update available</span><button type="button" class="btn" data-apply-latest="1" onclick={() => { pinnedRev = null; hasNewUpdate = false; baseSig = outcomeContentSig(outcome, latestRev?.rev ?? 0); }}>View latest</button></div>{/if}
  {#if showInf && influences.length > 0}<InfluenceDrawer {influences} oneditsettings={(k) => { const mm = k.match(/^memory:(\d+)$/i); if (mm?.[1]) { if (onopenhivelink) onopenhivelink(`hive://memory/${mm[1]}`); else oneditsettings(`m:${mm[1]}`); return; } oneditsettings(k.replace(/^rule:/i, 'r:')); }} onopenhivelink={(h) => openHiveTarget(h)} />{/if}
  <section class="outcome-card" data-outcome-card="1">
    {#if loading && !outcome}<div class="muted">Loading deliverable…</div>
    {:else if shownHtml}<iframe bind:this={iframeEl} class="outcome-frame" title={cleanLabel(task.title)} src={iframeSrc} sandbox="allow-scripts allow-popups" allow="autoplay; fullscreen" allowfullscreen></iframe>
    {:else if hasOutcomeBody}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      {#if deliverable.summaryHtml}<div class="rich-md" onclick={handleRichClick}>{@html deliverable.summaryHtml}</div>{/if}
      {#if deliverable.visuals.length > 0}<div class="outcome-visuals">{#each deliverable.visuals as v (v.src)}<button type="button" onclick={() => onlightbox({ ...v, items: deliverable.visuals })}><img src={v.src} alt={v.alt} class="visual-thumb" /></button>{/each}</div>{/if}
    {:else}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      {#if taskProgress}<div class="td-progress" data-task-progress="1" onclick={handleRichClick}>{@html linkifyPlainText(taskProgress)}</div>{/if}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      {#if origQuote && !isDupQuote}<div class="td-inline-quote" data-inline-quote="1" onclick={handleRichClick}>{@html linkifyPlainText(origQuote)}</div>{/if}
      {#if !taskProgress && (!origQuote || isDupQuote)}<div class="muted">{effStatus === 'working' ? 'Working on your request…' : 'No summary recorded yet.'}</div>{/if}
    {/if}
  </section>
  {#if effStatus === 'needs' || effStatus === 'idle' || activeClarify}<StructuredReviewCard {task} clarify={activeClarify} why={outcome?.why ?? task.why ?? ''} need={outcome?.need ?? task.need ?? ''} hideWhy={hasOutcomeBody} isError={Boolean(outcome?.needs_is_error ?? task.needs_is_error)} provider={outcome?.provider ?? ''} onchoose={(opt) => onquote({ id: `opt-${task.id}-${Date.now()}`, kind: 'decision', label: opt.label, text: opt.detail ? `${opt.label}: ${opt.detail}` : opt.label, taskId: task.id })} {onpark} {onresume} {onsubmitted} onopenhivelink={(h) => openHiveTarget(h)} />{/if}
  {#if codeFiles.length > 0}
    <section class="drawer" data-code-changes="1">
      <button type="button" class="drawer-toggle td-changes-toggle" data-code-changes-toggle="1" aria-expanded={showFiles} onclick={() => { showFiles = !showFiles; }}><span class="td-changes-l"><span>Code Changes</span><span class="faint tabular">{codeFiles.length}</span><ChevronIcon rotated={showFiles} /></span>{#if codeTotals.added > 0 || codeTotals.removed > 0}<span class="row-end tabular" data-code-changes-totals="1"><span class="diff-add">+{codeTotals.added}</span><span class="diff-del">-{codeTotals.removed}</span></span>{/if}</button>
      <div class="coll-body" data-code-changes-body="1" hidden={!showFiles}><div class="flat-list" data-edited-files="1">{#each codeFiles as f (f.path)}<button type="button" class="flat-row" data-open-edited-file={f.path} onclick={() => onopenfile({ path: f.path, taskId: task.id, diff: f.diff })}><span class="step-main"><FileTypeIcon path={f.path} /><code class="step-path">{f.path}</code></span><span class="row-end tabular"><span class="diff-add">+{f.added}</span><span class="diff-del">-{f.removed}</span></span></button>{/each}</div></div>
    </section>
  {/if}
  {#if controls.length > 0}
    <section class="drawer" data-setting-controls="1">
      <button type="button" class="drawer-toggle" data-setting-controls-toggle="1" aria-expanded={showControls} onclick={() => { showControls = !showControls; }}><span>Quick Settings</span><span class="faint tabular">{controls.length}</span><ChevronIcon rotated={showControls} /></button>
      {#if showControls}<div class="flat-list">{#each controls as c (`${c.key}:${c.target_value ?? ''}`)}<div class="flat-row" data-setting-control={c.key}><div class="td-ctrl"><span class="row-title">{c.title}</span>{#if c.detail || c.current_text}<span class="muted">{c.detail || c.current_text}</span>{/if}</div><button type="button" class={['btn', isCtrlOn(c) && 'accent-on']} data-apply-setting={c.key} onclick={() => void toggleControl(c)}>{isCtrlOn(c) ? 'Undo' : (c.button_label || 'Apply setting')}</button></div>{/each}</div>{/if}
    </section>
  {/if}
  {#if prereqs.length > 0}
    <section class="drawer" data-prereqs="1">
      <button type="button" class="drawer-toggle" data-prereqs-toggle="1" aria-expanded={showPrereqs} onclick={() => { showPrereqs = !showPrereqs; }}><span>Waiting on prerequisites</span><span class="faint tabular">{prereqs.length}</span><ChevronIcon rotated={showPrereqs} /></button>
      {#if showPrereqs}<div class="td-acts">{#each prereqs as dep (dep.id)}<button type="button" class="btn" data-prereq-task={dep.id} onclick={() => openTaskTarget(dep.id)}>{dep.title}</button>{/each}</div>{/if}
    </section>
  {/if}
  {#if earlierRevs.length > 0}
    <section class="drawer" data-earlier-updates="1">
      <button type="button" class="drawer-toggle" data-earlier-updates-toggle="1" aria-expanded={isUpdatesOpen} onclick={() => { showEarlier = !isUpdatesOpen; }}><span>Updates</span><span class="faint tabular">{earlierRevs.length}</span><ChevronIcon rotated={isUpdatesOpen} /></button>
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      {#if isUpdatesOpen}<div class="td-updates-list">{#each earlierRevs as rev (rev.id || rev.rev)}<div class="td-upd-row" data-earlier-rev={rev.rev}><div class="td-upd-body">{#if rev.outcome}<div class="rich-md muted" onclick={handleRichClick}>{@html renderRichMarkdown(rev.outcome, { stripDiffs: true })}</div>{/if}</div><button type="button" class="td-upd-age faint tabular" onclick={() => { pinnedRev = rev.rev; }}>{fmtRevAge(rev.at) || 'now'}</button></div>{/each}</div>{/if}
    </section>
  {/if}
  {#if origQuote && !isDupQuote && !inlineQuoteFallback}
    <section class="drawer" data-original-instruction="1">
      <button type="button" class="drawer-toggle" data-original-instruction-toggle="1" aria-expanded={showQuote} onclick={() => { showQuote = !showQuote; }}><span>Original instruction</span><ChevronIcon rotated={showQuote} /></button>
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      {#if showQuote}<div class="td-orig" data-original-instruction-body="1" onclick={handleRichClick}>{@html linkifyPlainText(origQuote)}</div>{/if}
    </section>
  {/if}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div onclick={handleActClick}>{#key task.id}<ActivityTimeline {steps} {now} defaultOpen={isSubLive} onopenfile={(o) => onopenfile({ ...o, taskId: task.id })} oneditsettings={(f) => oneditsettings(f.replace(/^rule:/i, 'r:'))} onopenhivelink={(h) => openHiveTarget(h)} />{/key}</div>
</div>
{#if selPill}<button type="button" class="sel-quote-pill" data-selection-quote-pill="1" style={`left:${selPill.x}px;top:${selPill.y}px`} onmousedown={(e) => e.preventDefault()} onclick={() => { commitSelectionQuote(); }}><span>Quote</span><span class="sel-quote-kbd">⌘E</span></button>{/if}
<style>
  .td-head, .td-ctrl { display: flex; flex-direction: column; gap: 8px; min-width: 0; } .td-row, .td-acts, .td-banner { display: flex; align-items: center; gap: 8px; }
  .td-row, .td-banner { justify-content: space-between; flex-wrap: wrap; } .td-sub { gap: 6px 12px; } .td-acts { flex-wrap: wrap; }
  .td-title { line-height: 1.3; white-space: normal; overflow-wrap: break-word; } .td-act { padding: 4px 8px; }
  .td-status { font-size: var(--t-meta); font-weight: 500; color: var(--muted); } .td-status.accent { color: var(--link); } .td-status.alert { color: var(--alert); }
  .td-progress { color: var(--text); font-size: var(--t-body); line-height: 1.5; white-space: pre-wrap; overflow-wrap: break-word; }
  .td-inline-quote { color: var(--muted); font-size: var(--t-body); line-height: 1.55; white-space: pre-wrap; overflow-wrap: break-word; }
  .td-banner { padding: 8px 12px; border-radius: var(--r-control); background: var(--accent-bg); color: var(--link); font-size: var(--t-meta); }
  .outcome-frame { width: 100%; min-height: 360px; border: 0; border-radius: 8px; background: var(--bg); display: block; } .coll-body[hidden] { display: none; }
  .td-updates-list { display: flex; flex-direction: column; gap: 12px; padding: 6px 0 2px; } .td-upd-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; padding: 0 4px; } .td-upd-body { flex: 1; min-width: 0; } .td-upd-age { flex: none; white-space: nowrap; text-align: right; font-size: var(--t-meta); line-height: 1.5; padding: 0; cursor: pointer; } .td-upd-age:hover { color: var(--text); } .accent-on { background: var(--accent-bg); color: var(--link); border-color: var(--accent); }
  .td-changes-toggle { width: 100%; justify-content: space-between; } .td-changes-l { display: inline-flex; align-items: center; gap: 6px; }
  .td-orig { padding: 8px 10px; border-radius: 8px; background: var(--surface); color: var(--muted); white-space: pre-wrap; font-size: var(--t-meta); }
  .rich-md :global(.hive-link), .td-progress :global(.hive-link), .td-inline-quote :global(.hive-link), .td-orig :global(.hive-link) { color: var(--link); text-decoration: none; }
  .rich-md :global(.hive-link:hover), .td-progress :global(.hive-link:hover), .td-inline-quote :global(.hive-link:hover), .td-orig :global(.hive-link:hover) { text-decoration: underline; }
  .rich-md :global(.md-pre) { margin: 8px 0; padding: 10px 12px; border-radius: 8px; background: var(--bg); overflow-x: auto; font-family: var(--mono); font-size: 12px; }
  .rich-md :global(.md-table-wrap), .rich-md :global(.md-math-block) { margin: 8px 0; overflow-x: auto; }
  .rich-md :global(.md-table) { width: 100%; border-collapse: collapse; font-size: var(--t-meta); }
  .rich-md :global(.md-table th), .rich-md :global(.md-table td) { padding: 6px 8px; border-bottom: 1px solid var(--line); text-align: left; }
  .rich-md :global(.md-quote) { margin: 8px 0; padding: 6px 10px; border-radius: 6px; background: var(--surface-2); color: var(--muted); }
  .rich-md :global(.md-summary) { display: inline-flex; align-items: center; gap: 6px; color: var(--muted); font-size: var(--t-meta); }
  .rich-md :global(.md-details[open] .md-chev) { transform: rotate(180deg); }
</style>
