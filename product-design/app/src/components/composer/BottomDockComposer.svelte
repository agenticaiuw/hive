<script lang="ts">
  import { fetchProjectFileList, uploadRawFile } from '../../lib/api/task-api.js';
  import { hiveNative, type NativeEventMap } from '../../lib/bridge.js';
  import type { ComposerDraft, ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../../lib/types/composer.js';
  import type { ProjectFileEntry } from '../../lib/types/hive.js';
  import { cleanLabel } from '../../lib/utils/format.js';
  import { classifyDroppedFiles, createEditorHistory, draftStorageKey, findAdjacentQuoteChip, findAtMentionQuery, insertPlainTextAtCaret, insertQuoteAtCaret, loadDraft, removeQuoteChip, replaceAtMention, saveDraft, serializeEditor, type AtMentionMatch } from '../../lib/utils/inline-quotes.js';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';

  interface Props { target: ComposerTarget; projectSlug?: string; devMode?: boolean; disabled?: boolean; canQueue?: boolean; onsubmit?: (p: ComposerSubmitPayload) => void; onqueue?: (p: ComposerSubmitPayload) => void; onquote?: () => InlineQuotePayload | null | void; ondictate?: () => void; oncleartarget?: () => void; }
  const MODELS = ['auto', 'sonnet', 'opus'] as const, EFFORTS = ['auto', 'medium', 'high'] as const;
  const MODEL_LABELS: Record<(typeof MODELS)[number], string> = { auto: 'Model: Auto', sonnet: 'Sonnet', opus: 'Opus' };
  const EFFORT_LABELS: Record<(typeof EFFORTS)[number], string> = { auto: 'Effort: Auto', medium: 'Effort: Med', high: 'Effort: High' };
  let { target, projectSlug = '', devMode = false, disabled = false, canQueue = false, onsubmit, onqueue, onquote, ondictate, oncleartarget }: Props = $props();
  let editorEl = $state<HTMLDivElement | null>(null), fileInput = $state<HTMLInputElement | null>(null);
  let hasContent = $state(false), modelIdx = $state(0), effortIdx = $state(0), dragging = $state(false);
  let voiceState = $state<NativeEventMap['voice:state'] | null>(null);
  let mentionMatch = $state<AtMentionMatch | null>(null), mentionFiles = $state<ProjectFileEntry[]>([]), mentionIdx = $state(0);
  let savedRange: Range | null = null, lastKey = '', fetchedProj = '', seq = 0, imgSeq = 0;
  const quoteMap = new Map<string, InlineQuotePayload>(), filesByQuote = new Map<string, File>(), history = createEditorHistory();
  const targetKey = $derived(draftStorageKey(target)), mentionProject = $derived(projectSlug.trim() || (target.kind === 'project' ? target.slug : ''));
  const isMobile = $derived(typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(max-width: 768px), (hover: none) and (pointer: coarse)').matches);
  const queueShortcut = $derived(typeof navigator !== 'undefined' && /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '') ? '⌥↵' : 'Alt+↵');
  const placeholder = $derived(target.kind === 'home' ? 'Ask Hive anything...' : target.kind === 'project' ? `Ask in ${target.slug}...` : target.kind === 'task' ? (devMode ? `Follow up on #${target.taskId}...` : 'Follow up on this task...') : target.kind === 'decision' ? (devMode ? `Reply to decision #${target.taskId}...` : 'Reply to this decision...') : `Message ${target.name}...`);
  const targetChip = $derived.by(() => {
    const proj = 'project' in target ? cleanLabel(target.project) : '';
    if (target.kind === 'task') {
      const title = cleanLabel(target.title) || `Task #${target.taskId}`;
      return proj ? `Replying in ${proj}: ${title}` : `Replying to ${title}`;
    }
    if (target.kind === 'decision') {
      const q = cleanLabel(target.question) || `Task #${target.taskId}`;
      return proj ? `Decision in ${proj}: ${q}` : `Decision: ${q}`;
    }
    if (target.kind === 'subagent') {
      const name = cleanLabel(target.name);
      return proj ? `Subagent in ${proj}: ${name}` : `Subagent: ${name}`;
    }
    return '';
  });
  const mentionResults = $derived.by(() => {
    if (!mentionMatch) return [] as ProjectFileEntry[];
    const q = mentionMatch.query.trim().toLowerCase();
    return (q ? mentionFiles.filter((f) => f.path.toLowerCase().includes(q) || f.name.toLowerCase().includes(q)).sort((a, b) => Number(b.name.toLowerCase().startsWith(q)) - Number(a.name.toLowerCase().startsWith(q)) || a.path.length - b.path.length) : mentionFiles).slice(0, 8);
  });
  const voiceActive = $derived(Boolean(voiceState && voiceState.phase !== 'idle'));

  $effect(() => hiveNative.on('voice:state', (ev) => { if (!ev.target || ev.target === 'composer') voiceState = ev; }));
  $effect(() => {
    const key = targetKey; if (!editorEl || key === lastKey) return;
    lastKey = key; quoteMap.clear(); filesByQuote.clear(); mentionMatch = null;
    const draft = loadDraft(target); editorEl.innerHTML = draft?.html ?? '';
    for (const q of draft?.quotes ?? []) quoteMap.set(q.id, q);
    hasContent = Boolean(editorEl.textContent?.trim() || editorEl.querySelector('.iq-chip'));
    history.reset({ html: hasContent ? editorEl.innerHTML : '', quotes: [...quoteMap.values()] });
  });
  const captureCaret = (): void => { const s = editorEl?.ownerDocument.defaultView?.getSelection?.(); if (editorEl && s?.rangeCount && editorEl.contains(s.getRangeAt(0).startContainer)) savedRange = s.getRangeAt(0).cloneRange(); };
  function refreshMention(): void {
    if (!editorEl || !mentionProject) { mentionMatch = null; return; }
    const m = findAtMentionQuery(editorEl);
    if (!m) { mentionMatch = null; return; }
    if (mentionMatch?.query !== m.query) mentionIdx = 0;
    mentionMatch = m;
    if (fetchedProj !== mentionProject) { const slug = mentionProject; fetchedProj = slug; mentionFiles = []; void fetchProjectFileList(slug).then((list) => { if (fetchedProj === slug) mentionFiles = list; }).catch(() => { if (fetchedProj === slug) fetchedProj = ''; }); }
  }
  function syncDraft(record = true): void {
    if (!editorEl) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap);
    hasContent = Boolean(text || inlineQuotes.length);
    const snap: ComposerDraft = { html: hasContent ? editorEl.innerHTML : '', quotes: inlineQuotes };
    saveDraft(target, snap); if (record) history.push(snap); refreshMention();
  }
  function applySnapshot(snap: ComposerDraft): void {
    if (!editorEl) return;
    editorEl.innerHTML = snap.html; quoteMap.clear(); for (const q of snap.quotes) quoteMap.set(q.id, q);
    hasContent = Boolean(editorEl.textContent?.trim() || editorEl.querySelector('.iq-chip'));
    saveDraft(target, snap); mentionMatch = null;
    const sel = editorEl.ownerDocument.defaultView?.getSelection?.();
    if (sel) { const r = editorEl.ownerDocument.createRange(); r.selectNodeContents(editorEl); r.collapse(false); sel.removeAllRanges(); sel.addRange(r); savedRange = r.cloneRange(); }
  }
  export function insertInlineQuote(q: InlineQuotePayload): void { if (!editorEl) return; quoteMap.set(q.id, q); insertQuoteAtCaret(editorEl, q, savedRange); captureCaret(); syncDraft(true); }
  export function insertPlainText(text: string): void { if (!editorEl || !text) return; insertPlainTextAtCaret(editorEl, text, savedRange); captureCaret(); syncDraft(true); }
  function attachFiles(list: Iterable<File>, uploadNow = false): void {
    for (const entry of classifyDroppedFiles(list, () => `q-${++seq}`, () => ++imgSeq)) {
      if (entry.kind === 'local-ref') { insertInlineQuote(entry.quote); continue; }
      filesByQuote.set(entry.quote.id, entry.file); insertInlineQuote(entry.quote);
      if (uploadNow) {
        const id = entry.quote.id;
        void uploadRawFile(entry.file).then((up) => { const cur = quoteMap.get(id); if (!cur) return; quoteMap.set(id, { ...cur, path: up.url || up.path || cur.path, ...(cur.kind === 'image' && up.url ? { src: up.url } : {}) }); filesByQuote.delete(id); syncDraft(false); }).catch(() => {});
      }
    }
  }
  function dropChip(chip: HTMLElement): void {
    const q = quoteMap.get(chip.dataset.quoteId ?? ''); removeQuoteChip(chip, quoteMap);
    if (q?.src && typeof URL.revokeObjectURL === 'function') URL.revokeObjectURL(q.src);
    syncDraft(true);
  }
  function pickMention(path: string): void { if (!editorEl || !mentionMatch) return; replaceAtMention(editorEl, mentionMatch, path); mentionMatch = null; captureCaret(); syncDraft(true); }
  function onWinKey(e: KeyboardEvent): void {
    if (e.key === 'Escape' && !isMobile && voiceState && (voiceState.phase === 'listening' || voiceState.phase === 'transcribing')) { e.preventDefault(); void hiveNative.voice.cancel(); return; }
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.key.toLowerCase() !== 'e') return;
    e.preventDefault(); const custom = onquote?.(); if (custom) { insertInlineQuote(custom); return; }
    const sel = window.getSelection?.()?.toString().trim() ?? '';
    if (sel) insertInlineQuote({ id: `q-${++seq}`, kind: 'text', label: sel.length > 32 ? `${sel.slice(0, 31)}…` : sel, text: sel });
  }
  function onKey(e: KeyboardEvent): void {
    if (e.isComposing) return;
    const mod = (e.metaKey || e.ctrlKey) && !e.altKey, k = e.key.toLowerCase();
    if (mod && !e.shiftKey && k === 'z') { e.preventDefault(); const s = history.undo(); if (s) applySnapshot(s); return; }
    if (mod && ((e.shiftKey && k === 'z') || (!e.shiftKey && k === 'y'))) { e.preventDefault(); const s = history.redo(); if (s) applySnapshot(s); return; }
    if (mentionMatch && mentionResults.length > 0) {
      if (e.key === 'ArrowDown') { e.preventDefault(); mentionIdx = (mentionIdx + 1) % mentionResults.length; return; }
      if (e.key === 'ArrowUp') { e.preventDefault(); mentionIdx = (mentionIdx - 1 + mentionResults.length) % mentionResults.length; return; }
      if (e.key === 'Enter' || e.key === 'Tab') { e.preventDefault(); pickMention(mentionResults[mentionIdx]!.path); return; }
      if (e.key === 'Escape') { e.preventDefault(); mentionMatch = null; return; }
    } else if (mentionMatch && e.key === 'Escape') { e.preventDefault(); mentionMatch = null; return; }
    if (e.key === 'Enter' && e.altKey && !e.shiftKey && !e.metaKey && !e.ctrlKey && !isMobile && canQueue) { e.preventDefault(); submit(true); return; }
    if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && !isMobile) { e.preventDefault(); submit(false); return; }
    if ((e.key === 'Backspace' || e.key === 'Delete') && editorEl) { const chip = findAdjacentQuoteChip(editorEl, e.key === 'Backspace' ? -1 : 1); if (chip) { e.preventDefault(); dropChip(chip); } }
  }
  function onPaste(e: ClipboardEvent): void {
    const items = [...(e.clipboardData?.items ?? [])].filter((i) => i.type.startsWith('image/'));
    const imgs = items.length ? items.map((i) => i.getAsFile()).filter((f): f is File => Boolean(f)) : [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (imgs.length) { e.preventDefault(); attachFiles(imgs, false); return; }
    const plain = e.clipboardData?.getData('text/plain');
    if (plain != null && editorEl) { e.preventDefault(); if (!editorEl.ownerDocument.execCommand?.('insertText', false, plain)) insertPlainTextAtCaret(editorEl, plain, savedRange); syncDraft(true); }
  }
  function onDrop(e: DragEvent): void { dragging = false; const files = [...(e.dataTransfer?.files ?? [])]; if (!files.length) return; e.preventDefault(); attachFiles(files, true); }
  const onClick = (e: MouseEvent): void => { const chip = (e.target as Element | null)?.closest('[data-quote-remove]')?.closest<HTMLElement>('.iq-chip'); if (chip) { e.preventDefault(); dropChip(chip); return; } captureCaret(); refreshMention(); };
  function submit(queue = false): void {
    if (!editorEl || disabled) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap), attachments = inlineQuotes.map((q) => filesByQuote.get(q.id)).filter((f): f is File => Boolean(f));
    if (!text && !inlineQuotes.length && !attachments.length) return;
    const payload: ComposerSubmitPayload = { target, text, inlineQuotes, attachments, ...(devMode ? { model: MODELS[modelIdx], effort: EFFORTS[effortIdx] } : {}) };
    if (queue && canQueue) { if (onqueue) onqueue(payload); else onsubmit?.(payload); } else onsubmit?.(payload);
    editorEl.innerHTML = ''; quoteMap.clear(); mentionMatch = null; hasContent = false;
    saveDraft(target, { html: '', quotes: [] }); history.push({ html: '', quotes: [] });
  }
</script>

<svelte:window onkeydown={onWinKey} />
<div class="dock-shell" data-can-queue={canQueue ? '1' : '0'}>
  {#if mentionMatch && mentionResults.length > 0}
    <div class="dock-mention-menu" role="listbox" aria-label="Mention project file" data-mention-popover="1">
      {#each mentionResults as f, i (f.path)}<button type="button" role="option" aria-selected={i === mentionIdx} class={['dock-mention-opt', i === mentionIdx && 'is-active']} data-mention-path={f.path} onmousedown={(e) => { e.preventDefault(); pickMention(f.path); }}><FileTypeIcon path={f.path} size={13} /><span class="dock-mention-name">{f.name}</span><span class="faint trunc">{f.path}</span></button>{/each}
    </div>
  {/if}
  {#if canQueue}
    <div class="dock-send-menu" role="menu" aria-label="Send options">
      <button type="button" class="dock-send-opt is-default" role="menuitem" data-send-mode="now" disabled={disabled || !hasContent} onclick={(e) => { (e.currentTarget as HTMLButtonElement).blur(); submit(false); }}><span class="dock-send-opt-lead"><svg class="dock-send-opt-ic" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7"/></svg><span>Send now</span></span><kbd class="dock-send-kbd">↵</kbd></button>
      <button type="button" class="dock-send-opt" role="menuitem" data-send-mode="queue" disabled={disabled || !hasContent} onclick={(e) => { (e.currentTarget as HTMLButtonElement).blur(); submit(true); }}><span class="dock-send-opt-lead"><svg class="dock-send-opt-ic" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><span>Queue</span></span><kbd class="dock-send-kbd">{queueShortcut}</kbd></button>
    </div>
  {/if}
  <form class={['dock-box', dragging && 'is-dragging']} data-composer-target={target.kind} data-can-queue={canQueue ? '1' : '0'} ondragover={(e) => { e.preventDefault(); dragging = true; }} ondragleave={() => { dragging = false; }} ondrop={onDrop} onsubmit={(e) => { e.preventDefault(); submit(false); }}>
    {#if targetChip || voiceActive}
      <div class="dock-meta-row">
        {#if targetChip}<span class="dock-target-pill" data-composer-target-chip={target.kind} title={targetChip}><span class="trunc">{targetChip}</span>{#if oncleartarget}<button type="button" class="dock-target-x" data-clear-target="1" aria-label="Clear target" onclick={oncleartarget}>×</button>{/if}</span>{/if}
        {#if voiceActive && voiceState}<span class={['dock-voice-pill', voiceState.phase === 'error' && 'is-error']} role="status" data-voice-state={voiceState.phase}><span>{voiceState.phase === 'listening' ? 'Listening…' : voiceState.phase === 'transcribing' ? 'Transcribing…' : (voiceState.notice || 'Voice error')}</span>{#if !isMobile && (voiceState.phase === 'listening' || voiceState.phase === 'transcribing')}<span class="dock-voice-esc" data-voice-esc-hint="1"><kbd class="kbd-hint">Esc</kbd> cancel</span>{/if}</span>{/if}
      </div>
    {/if}
    <div bind:this={editorEl} class="dock-editor" contenteditable={!disabled} role="textbox" tabindex="0" aria-multiline="true" aria-label={placeholder} data-placeholder={placeholder} data-empty={hasContent ? '0' : '1'} enterkeyhint={isMobile ? 'enter' : 'send'} oninput={() => syncDraft(true)} onkeydown={onKey} onkeyup={() => { captureCaret(); refreshMention(); }} onmouseup={captureCaret} onblur={captureCaret} onpaste={onPaste} onclick={onClick}></div>
    <div class="dock-foot">
      <div class="dock-tools">
        <input bind:this={fileInput} type="file" multiple hidden onchange={() => { if (fileInput?.files) { attachFiles(fileInput.files, false); fileInput.value = ''; } }} />
        <button type="button" class="dock-btn" {disabled} aria-label="Attach files" onclick={() => fileInput?.click()}>+</button>
        <button type="button" class={['dock-btn', voiceActive && 'is-active']} {disabled} aria-label="Dictate message" aria-pressed={voiceActive} onclick={() => ondictate?.()}>Mic</button>
        {#if devMode}<button type="button" class="dock-btn" data-composer-model="1" aria-label="Cycle model" {disabled} onclick={() => { modelIdx = (modelIdx + 1) % MODELS.length; }}>{MODEL_LABELS[MODELS[modelIdx]!]}</button><button type="button" class="dock-btn" data-composer-effort="1" aria-label="Cycle effort" {disabled} onclick={() => { effortIdx = (effortIdx + 1) % EFFORTS.length; }}>{EFFORT_LABELS[EFFORTS[effortIdx]!]}</button>{/if}
      </div>
      <div class="dock-send-wrap" data-can-queue={canQueue ? '1' : '0'}><button type="submit" class="dock-send" disabled={disabled || !hasContent}>Send</button></div>
    </div>
  </form>
</div>

<style>
  .dock-shell { position: relative; }
  .dock-box { background: var(--surface); border: 1px solid var(--line); border-radius: var(--r-card); padding: 10px 12px 8px; display: flex; flex-direction: column; gap: 6px; }
  .dock-box:focus-within, .dock-box.is-dragging { border-color: var(--accent); }
  .dock-meta-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
  .dock-target-pill, .dock-voice-pill { display: inline-flex; align-items: center; gap: 6px; max-width: 100%; padding: 2px 8px; border-radius: 6px; font-size: var(--t-meta); background: var(--accent-bg); color: var(--link); }
  .dock-voice-pill.is-error { background: var(--alert-bg); color: var(--alert); } .dock-voice-esc { display: inline-flex; align-items: center; gap: 4px; color: var(--muted); }
  .dock-target-x { color: var(--muted); line-height: 1; padding: 0 2px; } .dock-target-x:hover { color: var(--text); }
  .dock-editor { min-height: 36px; max-height: 180px; overflow-y: auto; outline: none; color: var(--text); font-size: var(--t-body); line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
  .dock-editor[data-empty='1']::before { content: attr(data-placeholder); color: var(--faint); pointer-events: none; }
  .dock-foot, .dock-tools { display: flex; align-items: center; gap: 6px; } .dock-foot { justify-content: space-between; }
  .dock-btn { padding: 4px 8px; border-radius: var(--r-control); font-size: var(--t-meta); color: var(--muted); cursor: pointer; }
  .dock-btn:hover:not(:disabled), .dock-btn.is-active { background: var(--surface-2); color: var(--text); } .dock-btn.is-active { color: var(--accent); }
  .dock-send-wrap { position: relative; display: inline-flex; align-items: center; flex: none; }
  .dock-send { padding: 5px 12px; border-radius: var(--r-control); font-size: var(--t-meta); font-weight: 500; background: var(--accent); color: var(--on-accent); cursor: pointer; } .dock-send:hover:not(:disabled) { background: var(--accent-hover); }
  .dock-mention-menu { position: absolute; left: 0; right: 0; bottom: calc(100% + 6px); z-index: 45; max-height: 220px; overflow-y: auto; padding: 4px; border-radius: var(--r-control); background: var(--surface-2); border: 1px solid var(--strong); display: flex; flex-direction: column; gap: 2px; }
  .dock-mention-opt { width: 100%; display: flex; align-items: center; gap: 8px; padding: 6px 8px; border-radius: 6px; text-align: left; font-size: var(--t-meta); color: var(--text); }
  .dock-mention-opt:hover, .dock-mention-opt.is-active { background: var(--surface-3); } .dock-mention-name { font-weight: 500; flex: none; }
  .dock-send-menu { position: absolute; right: 12px; bottom: 42px; z-index: 40; min-width: 172px; padding: 4px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--strong); box-shadow: 0 12px 32px rgb(0 0 0 / 0.5); display: flex; flex-direction: column; gap: 1px; opacity: 0; visibility: hidden; pointer-events: none; transform: translateY(3px); transition: opacity 0.12s ease, transform 0.12s ease, visibility 0.12s ease; }
  .dock-send-menu::after { content: ''; position: absolute; left: 0; right: 0; top: 100%; height: 14px; }
  .dock-shell[data-can-queue='1']:has(.dock-send-wrap:hover) .dock-send-menu, .dock-shell[data-can-queue='1']:has(.dock-send-wrap:focus-within) .dock-send-menu, .dock-shell[data-can-queue='1'] .dock-send-menu:hover, .dock-shell[data-can-queue='1'] .dock-send-menu:focus-within { opacity: 1; visibility: visible; pointer-events: auto; transform: translateY(0); }
  .dock-send-opt { width: 100%; min-height: 30px; padding: 4px 8px; border: 0; border-radius: 6px; background: transparent; color: var(--text); font-size: var(--t-meta); font-weight: 500; display: flex; align-items: center; justify-content: space-between; gap: 14px; text-align: left; white-space: nowrap; cursor: pointer; }
  .dock-send-opt:hover:not(:disabled), .dock-send-opt:focus-visible:not(:disabled) { background: var(--surface-3); outline: none; } .dock-send-opt:disabled { opacity: 0.45; cursor: default; }
  .dock-send-opt-lead { display: inline-flex; align-items: center; gap: 7px; min-width: 0; } .dock-send-opt-ic { flex: none; color: var(--muted); } .dock-send-opt.is-default .dock-send-opt-ic { color: var(--accent); }
  .dock-send-kbd { font: 10.5px/1 var(--mono); color: var(--faint); padding: 2px 5px; border-radius: 4px; background: var(--bg); border: 0; flex: none; }
  @media (hover: none), (pointer: coarse) { .dock-send-menu { display: none; } }
  .dock-btn:disabled, .dock-send:disabled { opacity: 0.4; cursor: default; }
  .dock-editor :global(.iq-chip) { display: inline-flex; align-items: center; gap: 4px; padding: 1px 7px; border-radius: 6px; background: var(--surface-2); color: var(--text); font-size: var(--t-meta); line-height: 1.4; vertical-align: baseline; user-select: none; }
  .dock-editor :global(.iq-chip[data-quote-kind='image']), .dock-editor :global(.iq-chip[data-quote-kind='task']), .dock-editor :global(.iq-chip[data-quote-kind='decision']) { background: var(--accent-bg); color: var(--link); }
  .dock-editor :global(.iq-x) { color: var(--muted); cursor: pointer; font-size: 13px; line-height: 1; padding: 0 2px; } .dock-editor :global(.iq-x:hover) { color: var(--text); }
</style>
