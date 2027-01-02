<script lang="ts">
  import { untrack } from 'svelte';
  import { fetchRuntimeCatalog } from '../../lib/api/client.js';
  import { fetchProjectFileList, uploadRawFile } from '../../lib/api/task-api.js';
  import { hiveNative, type NativeEventMap } from '../../lib/bridge.js';
  import type { ComposerDraft, ComposerRuntimeCatalog, ComposerRuntimeSelection, ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../../lib/types/composer.js';
  import type { HiveTask, ProjectFileEntry } from '../../lib/types/hive.js';
  import { EMPTY_RUNTIME_CATALOG, EMPTY_RUNTIME_SELECTION, resolveComposerRuntime } from '../../lib/utils/composer-runtime.js';
  import { cleanLabel } from '../../lib/utils/format.js';
  import { classifyDroppedFiles, createEditorHistory, deleteSelectedRange, draftStorageKey, findAdjacentQuoteChip, findAtMentionQuery, HIVE_CLIPBOARD_MIME, insertClipboardSegmentsAtCaret, insertPlainTextAtCaret, insertQuoteAtCaret, loadDraft, parseClipboardHtml, parseClipboardPayload, removeQuoteChip, replaceAtMention, replaceTargetRangeText, saveDraft, serializeEditor, serializeEditorComposed, serializeSelectionForClipboard, type AtMentionMatch } from '../../lib/utils/inline-quotes.js';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import ComposerRuntimePicker from './ComposerRuntimePicker.svelte';

  interface Props { target: ComposerTarget; projectSlug?: string; devMode?: boolean; disabled?: boolean; canQueue?: boolean; activeTask?: HiveTask | null; folderLabel?: string; runtimeCatalog?: ComposerRuntimeCatalog | null; runtimeSelection?: ComposerRuntimeSelection | null; onsubmit?: (p: ComposerSubmitPayload) => void; onqueue?: (p: ComposerSubmitPayload) => void; onquote?: () => InlineQuotePayload | null | void; ondictate?: () => void; oncleartarget?: () => void; onpickfolder?: () => void; onopenruntime?: () => void; onselectprovider?: (id: string) => void; onselectmodel?: (m: string) => void; onselecteffort?: (e: string) => void; onpreviewimage?: (img: { src: string; alt: string; items?: Array<{ src: string; alt: string }> }) => void; }
  let { target, projectSlug = '', devMode = false, disabled = false, canQueue = false, activeTask = null, folderLabel = '', runtimeCatalog = null, runtimeSelection = null, onsubmit, onqueue, onquote, ondictate, oncleartarget, onpickfolder, onopenruntime, onselectprovider, onselectmodel, onselecteffort, onpreviewimage }: Props = $props();
  let editorEl = $state<HTMLDivElement | null>(null), fileInput = $state<HTMLInputElement | null>(null);
  let hasContent = $state(false), draftSaved = $state(false), dragging = $state(false), voiceState = $state<NativeEventMap['voice:state'] | null>(null);
  let mentionMatch = $state<AtMentionMatch | null>(null), mentionFiles = $state<ProjectFileEntry[]>([]), mentionIdx = $state(0);
  let localCatalog = $state<ComposerRuntimeCatalog>(EMPTY_RUNTIME_CATALOG), localSelection = $state<ComposerRuntimeSelection>({ ...EMPTY_RUNTIME_SELECTION });
  let savedRange: Range | null = null, lastKey = '', lastTarget: ComposerTarget | null = null, switchEpoch = 0, fetchedProj = '', fetchedCat = false, seq = 0, imgSeq = 0;
  const quoteMap = new Map<string, InlineQuotePayload>(), filesByQuote = new Map<string, File>(), history = createEditorHistory();
  const targetKey = $derived(draftStorageKey(target)), mentionProject = $derived(projectSlug.trim() || (target.kind === 'project' ? target.slug : ''));
  const isMobile = $derived(typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(max-width: 768px), (hover: none) and (pointer: coarse)').matches);
  const isMac = $derived(typeof navigator !== 'undefined' && /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || ''));
  const queueShortcut = $derived(isMac ? '⌥↵' : 'Alt+↵');
  const placeholder = $derived(target.kind === 'home' ? 'Ask Hive anything...' : target.kind === 'project' ? `Ask in ${target.slug}...` : target.kind === 'task' ? (devMode ? `Follow up on #${target.taskId}...` : 'Follow up on this task...') : target.kind === 'decision' ? (devMode ? `Reply to decision #${target.taskId}...` : 'Reply to this decision...') : `Message ${target.name}...`);
  const inlineSubagentChip = $derived(target.kind === 'subagent' ? ('project' in target && cleanLabel(target.project) ? `Subagent in ${cleanLabel(target.project)}: ${cleanLabel(target.name)}` : `Subagent: ${cleanLabel(target.name)}`) : '');
  const mentionResults = $derived.by(() => {
    if (!mentionMatch) return [] as ProjectFileEntry[];
    const q = mentionMatch.query.trim().toLowerCase();
    return (q ? mentionFiles.filter((f) => f.path.toLowerCase().includes(q) || f.name.toLowerCase().includes(q)).sort((a, b) => Number(b.name.toLowerCase().startsWith(q)) - Number(a.name.toLowerCase().startsWith(q)) || a.path.length - b.path.length) : mentionFiles).slice(0, 8);
  });
  const voiceActive = $derived(Boolean(voiceState && voiceState.phase !== 'idle'));
  const runtimeView = $derived(resolveComposerRuntime(runtimeCatalog ?? localCatalog, runtimeSelection ?? localSelection, activeTask, target.kind === 'project' && Boolean(target.folder)));

  function syncTarget(nextTarget: ComposerTarget = target, nextKey: string = targetKey): boolean {
    if (!editorEl || nextKey === lastKey) return false;
    if (lastTarget && lastKey) {
      const prev = serializeEditor(editorEl, quoteMap);
      if (prev.text || prev.inlineQuotes.length) saveDraft(lastTarget, { html: editorEl.innerHTML, quotes: prev.inlineQuotes });
    }
    switchEpoch += 1; lastKey = nextKey; lastTarget = { ...nextTarget }; quoteMap.clear(); filesByQuote.clear(); mentionMatch = null; savedRange = null;
    const draft = loadDraft(lastTarget); editorEl.innerHTML = draft?.html ?? '';
    for (const q of draft?.quotes ?? []) quoteMap.set(q.id, q);
    hasContent = Boolean(editorEl.textContent?.trim() || editorEl.querySelector('.iq-chip'));
    draftSaved = Boolean(draft && hasContent);
    history.reset({ html: hasContent ? editorEl.innerHTML : '', quotes: [...quoteMap.values()] });
    return true;
  }
  $effect(() => hiveNative.on('voice:state', (ev) => { if (!ev.target || ev.target === 'composer') voiceState = ev; }));
  $effect.pre(() => { const key = targetKey; if (editorEl && key !== lastKey) untrack(() => { syncTarget(target, key); }); });
  $effect(() => { const key = targetKey; if (editorEl && key !== lastKey) untrack(() => { syncTarget(target, key); }); });
  const handleOpenRuntime = (): void => { if (onopenruntime) { onopenruntime(); return; } if (!runtimeCatalog && !fetchedCat) { fetchedCat = true; void fetchRuntimeCatalog().then((c) => { localCatalog = c; }).catch(() => { fetchedCat = false; }); } };
  const handlePickProvider = (id: string): void => { if (onselectprovider) { onselectprovider(id); return; } localSelection = { provider: id, model: '', effort: id !== 'codex' && localSelection.effort === 'ultra' ? 'max' : localSelection.effort }; };
  const handlePickModel = (m: string): void => { if (onselectmodel) { onselectmodel(m); return; } localSelection = { ...localSelection, model: m === runtimeView.shownDefaultModel ? '' : m }; };
  const handlePickEffort = (e: string): void => { if (onselecteffort) { onselecteffort(e); return; } localSelection = { ...localSelection, effort: e === runtimeView.shownDefaultEffort ? 'default' : e }; };
  const captureCaret = (): void => { const s = editorEl?.ownerDocument.defaultView?.getSelection?.(); if (editorEl && s?.rangeCount && editorEl.contains(s.getRangeAt(0).startContainer)) savedRange = s.getRangeAt(0).cloneRange(); };
  function refreshMention(): void {
    if (!editorEl || !mentionProject) { mentionMatch = null; return; }
    const m = findAtMentionQuery(editorEl); if (!m) { mentionMatch = null; return; }
    if (mentionMatch?.query !== m.query) mentionIdx = 0;
    mentionMatch = m;
    if (fetchedProj !== mentionProject) { const slug = mentionProject; fetchedProj = slug; mentionFiles = []; void fetchProjectFileList(slug).then((list) => { if (fetchedProj === slug) mentionFiles = list; }).catch(() => { if (fetchedProj === slug) fetchedProj = ''; }); }
  }
  function syncDraft(record = true): void {
    if (!editorEl || syncTarget() || !lastTarget || !lastKey) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap);
    hasContent = Boolean(text || inlineQuotes.length);
    const snap: ComposerDraft = { html: hasContent ? editorEl.innerHTML : '', quotes: inlineQuotes };
    draftSaved = saveDraft(lastTarget, snap) && hasContent; if (record) history.push(snap); refreshMention();
  }
  function applySnapshot(snap: ComposerDraft): void {
    if (!editorEl || syncTarget() || !lastTarget || !lastKey) return;
    editorEl.innerHTML = snap.html; quoteMap.clear(); for (const q of snap.quotes) quoteMap.set(q.id, q);
    hasContent = Boolean(editorEl.textContent?.trim() || editorEl.querySelector('.iq-chip'));
    draftSaved = saveDraft(lastTarget, snap) && hasContent; mentionMatch = null;
    const sel = editorEl.ownerDocument.defaultView?.getSelection?.();
    if (sel) { const r = editorEl.ownerDocument.createRange(); r.selectNodeContents(editorEl); r.collapse(false); sel.removeAllRanges(); sel.addRange(r); savedRange = r.cloneRange(); }
  }
  export function insertInlineQuote(q: InlineQuotePayload, opts?: { atEnd?: boolean }): void { if (!editorEl) return; syncTarget(); quoteMap.set(q.id, q); insertQuoteAtCaret(editorEl, q, opts?.atEnd ? null : savedRange, Boolean(opts?.atEnd)); captureCaret(); syncDraft(true); }
  export function insertPlainText(text: string): void { if (!editorEl || !text) return; syncTarget(); insertPlainTextAtCaret(editorEl, text, savedRange); captureCaret(); syncDraft(true); }
  function attachFiles(list: Iterable<File>, uploadNow = false, atEnd = false): void {
    syncTarget();
    for (const entry of classifyDroppedFiles(list, () => `q-${++seq}`, () => ++imgSeq)) {
      if (entry.kind === 'local-ref') { insertInlineQuote(entry.quote, { atEnd }); continue; }
      filesByQuote.set(entry.quote.id, entry.file); insertInlineQuote(entry.quote, { atEnd });
      if (uploadNow) {
        const id = entry.quote.id, uploadEpoch = switchEpoch, uploadKey = lastKey;
        void uploadRawFile(entry.file).then((up) => {
          if (switchEpoch !== uploadEpoch || lastKey !== uploadKey) return;
          const cur = quoteMap.get(id); if (!cur) return;
          const nextPath = up.url || up.path || cur.path;
          quoteMap.set(id, { ...cur, path: nextPath, ...(cur.kind === 'image' && up.url ? { src: up.url } : {}) });
          if (up.url || (nextPath && /^(?:\/api\/files\/|https?:\/\/)/i.test(nextPath))) filesByQuote.delete(id);
          syncDraft(false);
        }).catch(() => {});
      }
    }
  }
  function dropChip(chip: HTMLElement): void {
    if (syncTarget()) return;
    const q = quoteMap.get(chip.dataset.quoteId ?? ''); removeQuoteChip(chip, quoteMap);
    if (q?.id) filesByQuote.delete(q.id);
    if (q?.src && typeof URL.revokeObjectURL === 'function') URL.revokeObjectURL(q.src);
    syncDraft(true);
  }
  function pickMention(path: string): void { if (!editorEl || !mentionMatch || syncTarget()) return; replaceAtMention(editorEl, mentionMatch, path); mentionMatch = null; captureCaret(); syncDraft(true); }
  function onWinKey(e: KeyboardEvent): void {
    if (e.key === 'Escape' && !isMobile && voiceState && (voiceState.phase === 'listening' || voiceState.phase === 'transcribing')) { e.preventDefault(); void hiveNative.voice.cancel(); return; }
    if (e.defaultPrevented || !(e.metaKey || e.ctrlKey) || e.altKey || e.key.toLowerCase() !== 'e') return;
    e.preventDefault(); const custom = onquote?.(); if (custom) { insertInlineQuote(custom); return; }
    const sel = window.getSelection?.()?.toString().trim() ?? '';
    if (sel) insertInlineQuote({ id: `q-${++seq}`, kind: 'text', label: sel.length > 32 ? `${sel.slice(0, 31)}…` : sel, text: sel });
  }
  function onKey(e: KeyboardEvent): void {
    if (e.isComposing) return;
    const mod = (e.metaKey || e.ctrlKey) && !e.altKey, k = e.key.toLowerCase();
    const selectAllMod = (isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey;
    if (selectAllMod && k === 'a' && editorEl) {
      const sel = editorEl.ownerDocument.defaultView?.getSelection?.();
      if (sel) { e.preventDefault(); const r = editorEl.ownerDocument.createRange(); r.selectNodeContents(editorEl); sel.removeAllRanges(); sel.addRange(r); savedRange = r.cloneRange(); return; }
    }
    if (mod && !e.shiftKey && k === 'z') { e.preventDefault(); if (syncTarget()) return; const s = history.undo(); if (s) applySnapshot(s); return; }
    if (mod && ((e.shiftKey && k === 'z') || (!e.shiftKey && k === 'y'))) { e.preventDefault(); if (syncTarget()) return; const s = history.redo(); if (s) applySnapshot(s); return; }
    if (mentionMatch && mentionResults.length > 0) {
      if (e.key === 'ArrowDown') { e.preventDefault(); mentionIdx = (mentionIdx + 1) % mentionResults.length; return; }
      if (e.key === 'ArrowUp') { e.preventDefault(); mentionIdx = (mentionIdx - 1 + mentionResults.length) % mentionResults.length; return; }
      if (e.key === 'Enter' || e.key === 'Tab') { e.preventDefault(); pickMention(mentionResults[mentionIdx]!.path); return; }
      if (e.key === 'Escape') { e.preventDefault(); mentionMatch = null; return; }
    } else if (mentionMatch && e.key === 'Escape') { e.preventDefault(); mentionMatch = null; return; }
    if (e.key === 'Enter' && e.altKey && !e.shiftKey && !e.metaKey && !e.ctrlKey && !isMobile && canQueue) { e.preventDefault(); submit(true); return; }
    if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && !isMobile) { e.preventDefault(); submit(false); return; }
    if ((e.key === 'Backspace' || e.key === 'Delete') && editorEl) { if (syncTarget()) return; const chip = findAdjacentQuoteChip(editorEl, e.key === 'Backspace' ? -1 : 1); if (chip) { e.preventDefault(); dropChip(chip); } }
  }
  function onBeforeInput(e: InputEvent): void {
    if (!editorEl || e.isComposing || e.inputType !== 'insertReplacementText' || syncTarget()) return;
    const rep = e.data ?? e.dataTransfer?.getData('text/plain'), tr = e.getTargetRanges?.()[0];
    if (rep == null || !tr || !replaceTargetRangeText(editorEl, tr, rep)) return;
    e.preventDefault(); captureCaret(); syncDraft(true);
  }
  function onCopy(e: ClipboardEvent): void {
    if (!editorEl || !e.clipboardData) return;
    const data = serializeSelectionForClipboard(editorEl, quoteMap, filesByQuote);
    if (!data) return;
    e.preventDefault(); e.clipboardData.setData('text/plain', data.text); e.clipboardData.setData('text/html', data.html); e.clipboardData.setData(HIVE_CLIPBOARD_MIME, data.json);
  }
  function onCut(e: ClipboardEvent): void {
    if (!editorEl || disabled || !e.clipboardData || syncTarget()) return;
    const data = serializeSelectionForClipboard(editorEl, quoteMap, filesByQuote);
    if (!data) { queueMicrotask(() => syncDraft(true)); return; }
    e.preventDefault(); e.clipboardData.setData('text/plain', data.text); e.clipboardData.setData('text/html', data.html); e.clipboardData.setData(HIVE_CLIPBOARD_MIME, data.json);
    deleteSelectedRange(editorEl, quoteMap); captureCaret(); syncDraft(true);
  }
  function onPaste(e: ClipboardEvent): void {
    if (!editorEl) return;
    syncTarget();
    const hiveSegments = parseClipboardPayload(e.clipboardData?.getData(HIVE_CLIPBOARD_MIME) ?? '') ?? parseClipboardHtml(e.clipboardData?.getData('text/html') ?? '');
    if (hiveSegments?.some((s) => s.type === 'chip')) {
      e.preventDefault(); insertClipboardSegmentsAtCaret(editorEl, hiveSegments, () => `q-${++seq}`, savedRange, quoteMap, filesByQuote); captureCaret(); syncDraft(true); return;
    }
    const items = [...(e.clipboardData?.items ?? [])].filter((i) => i.type.startsWith('image/'));
    const imgs = items.length ? items.map((i) => i.getAsFile()).filter((f): f is File => Boolean(f)) : [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (imgs.length) { e.preventDefault(); attachFiles(imgs, false); return; }
    const plain = e.clipboardData?.getData('text/plain');
    if (plain != null) { e.preventDefault(); if (!editorEl.ownerDocument.execCommand?.('insertText', false, plain)) insertPlainTextAtCaret(editorEl, plain, savedRange); syncDraft(true); }
  }
  function onDrop(e: DragEvent): void { dragging = false; const files = [...(e.dataTransfer?.files ?? [])]; if (!files.length) return; e.preventDefault(); attachFiles(files, true, true); }
  const onClick = (e: MouseEvent): void => {
    const targetEl = e.target as Element | null;
    const rmChip = targetEl?.closest('[data-quote-remove]')?.closest<HTMLElement>('.iq-chip');
    if (rmChip) { e.preventDefault(); dropChip(rmChip); return; }
    const activeSel = editorEl?.ownerDocument.defaultView?.getSelection?.();
    const hasSel = Boolean(activeSel?.rangeCount && !activeSel.getRangeAt(0).collapsed);
    const imgChip = targetEl?.closest<HTMLElement>('.iq-chip[data-quote-kind="image"]');
    if (imgChip && onpreviewimage && !hasSel) {
      const q = quoteMap.get(imgChip.dataset.quoteId ?? '');
      const src = q?.src || q?.path || '';
      if (src) {
        e.preventDefault();
        const items = [...quoteMap.values()].filter((x) => x.kind === 'image' && (x.src || x.path)).map((x) => ({ src: (x.src || x.path)!, alt: x.label || 'Image' }));
        onpreviewimage({ src, alt: q?.label || 'Image', ...(items.length > 1 ? { items } : {}) });
        return;
      }
    }
    captureCaret(); refreshMention();
  };
  function submit(queue = false): void {
    if (!editorEl || disabled) return;
    const activeTarget = lastTarget ?? target;
    const { text, inlineQuotes, attachments, composedText } = serializeEditorComposed(editorEl, quoteMap, filesByQuote);
    if (!text && !inlineQuotes.length && !attachments.length) return;
    const rt = devMode ? { ...(runtimeView.shownProviderId ? { provider: runtimeView.shownProviderId } : {}), ...(runtimeView.shownModel ? { model: runtimeView.shownModel } : {}), ...(runtimeView.shownEffort ? { effort: runtimeView.shownEffort } : {}) } : {};
    const payload: ComposerSubmitPayload = { target: activeTarget, text, inlineQuotes, attachments, composedText, ...rt };
    if (queue && canQueue) { if (onqueue) onqueue(payload); else onsubmit?.(payload); } else onsubmit?.(payload);
    editorEl.innerHTML = ''; quoteMap.clear(); filesByQuote.clear(); mentionMatch = null; savedRange = null; hasContent = false; draftSaved = false;
    saveDraft(activeTarget, { html: '', quotes: [] }); history.push({ html: '', quotes: [] });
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
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="dock-input-wrap" data-composer-input-wrap="1" onclick={(e) => { if (e.target === e.currentTarget) editorEl?.focus(); }}>
      {#if inlineSubagentChip}<span class="iq-chip dock-inline-target" data-composer-target-chip="subagent" title={inlineSubagentChip}><span class="iq-lbl trunc">{inlineSubagentChip}</span>{#if oncleartarget}<button type="button" class="iq-x" data-clear-target="1" aria-label="Clear target" onclick={(e) => { e.stopPropagation(); oncleartarget(); }}>×</button>{/if}</span>{/if}
      <div bind:this={editorEl} class={['dock-editor', inlineSubagentChip && 'is-inline']} contenteditable={!disabled} role="textbox" tabindex="0" aria-multiline="true" aria-label={placeholder} data-placeholder={placeholder} data-empty={hasContent ? '0' : '1'} autocorrect="off" enterkeyhint={isMobile ? 'enter' : 'send'} oninput={(e) => { if (!(e as unknown as InputEvent).isComposing) syncDraft(true); }} oncompositionend={() => syncDraft(true)} onbeforeinput={onBeforeInput} onkeydown={onKey} onkeyup={() => { captureCaret(); refreshMention(); }} onmouseup={captureCaret} onblur={captureCaret} oncopy={onCopy} oncut={onCut} onpaste={onPaste} onclick={onClick}></div>
    </div>
    <div class="dock-foot">
      <div class="dock-tools">
        <input bind:this={fileInput} type="file" multiple hidden onchange={() => { if (fileInput?.files) { attachFiles(fileInput.files, false, true); fileInput.value = ''; } }} />
        <button type="button" class="dock-btn dock-icon-btn" {disabled} aria-label="Attach files" title="Attach images or files inline" onclick={() => fileInput?.click()}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48"/></svg></button>
        <button type="button" class={['dock-btn dock-icon-btn', voiceActive && 'is-active']} {disabled} aria-label="Dictate message" aria-pressed={voiceActive} title="Dictate message" onclick={() => ondictate?.()}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 10a7 7 0 0 0 14 0"/><line x1="12" y1="17" x2="12" y2="21"/></svg></button>
        {#if voiceActive && voiceState}<span class={['dock-voice-pill', voiceState.phase === 'error' && 'is-error']} role="status" data-voice-state={voiceState.phase}><span>{voiceState.phase === 'listening' ? 'Listening…' : voiceState.phase === 'transcribing' ? 'Transcribing…' : (voiceState.notice || 'Voice error')}</span>{#if !isMobile && (voiceState.phase === 'listening' || voiceState.phase === 'transcribing')}<span class="dock-voice-esc" data-voice-esc-hint="1"><kbd class="kbd-hint">Esc</kbd> cancel</span>{/if}</span>{/if}
        {#if folderLabel || onpickfolder}<button type="button" class="dock-btn dock-folder-pill" data-composer-folder="1" disabled={disabled || !onpickfolder} title={folderLabel || 'Attach folder'} onclick={() => onpickfolder?.()}><svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg><span class="trunc">{folderLabel || 'Folder'}</span></button>{/if}
        {#if devMode}<ComposerRuntimePicker runtime={runtimeView} {disabled} onopen={handleOpenRuntime} onselectprovider={handlePickProvider} onselectmodel={handlePickModel} onselecteffort={handlePickEffort} />{/if}
      </div>
      <div class="dock-foot-end">
        <span class={['dock-draft-hint', draftSaved && 'is-visible']} role="status" aria-live="polite" aria-hidden={draftSaved ? undefined : 'true'} data-draft-saved={draftSaved ? '1' : '0'} title="Saved locally — safe across restarts and updates"><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m9 12 2 2 4-4"/></svg><span>Draft saved</span></span>
        <div class="dock-send-wrap" data-can-queue={canQueue ? '1' : '0'}><button type="submit" class="dock-send" disabled={disabled || !hasContent}>Send</button></div>
      </div>
    </div>
  </form>
</div>
<style>
  .dock-shell { position: relative; }
  .dock-box { background: var(--surface); border: 1px solid var(--line); border-radius: var(--r-card); padding: 10px 12px 8px; display: flex; flex-direction: column; gap: 6px; }
  .dock-box:focus-within, .dock-box.is-dragging { border-color: var(--accent); }
  .dock-input-wrap { min-height: 36px; max-height: 180px; overflow-y: auto; font-size: var(--t-body); line-height: 1.5; cursor: text; }
  .dock-editor { min-height: 36px; outline: none; color: var(--text); font-size: var(--t-body); line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
  .dock-editor.is-inline { display: inline; min-height: 0; } .dock-editor[data-empty='1']::before { content: attr(data-placeholder); color: var(--faint); pointer-events: none; }
  .dock-inline-target { margin-right: 6px; } .dock-voice-pill { display: inline-flex; align-items: center; gap: 6px; padding: 2px 8px; border-radius: 6px; font-size: var(--t-meta); background: var(--accent-bg); color: var(--link); }
  .dock-voice-pill.is-error { background: var(--alert-bg); color: var(--alert); } .dock-voice-esc { display: inline-flex; align-items: center; gap: 4px; color: var(--muted); }
  .dock-foot, .dock-tools { display: flex; align-items: center; gap: 4px; min-width: 0; } .dock-foot { justify-content: space-between; gap: 8px; } .dock-tools { flex-wrap: wrap; }
  .dock-btn { display: inline-flex; align-items: center; gap: 5px; padding: 4px 8px; border-radius: var(--r-control); font-size: var(--t-meta); color: var(--muted); cursor: pointer; }
  .dock-icon-btn { padding: 5px 7px; } .dock-folder-pill { max-width: 165px; background: var(--surface-2); border-radius: 999px; padding: 3px 9px; }
  .dock-btn:hover:not(:disabled), .dock-btn.is-active { background: var(--surface-2); color: var(--text); } .dock-btn.is-active { color: var(--accent); }
  .dock-foot-end { display: inline-flex; align-items: center; gap: 10px; flex: none; }
  .dock-draft-hint { display: inline-flex; align-items: center; gap: 4px; font-size: var(--t-meta); font-weight: 500; color: var(--faint); white-space: nowrap; opacity: 0; visibility: hidden; pointer-events: none; transition: opacity 0.16s ease, visibility 0.16s ease; }
  .dock-draft-hint.is-visible { opacity: 1; visibility: visible; }
  .dock-send-wrap { position: relative; display: inline-flex; align-items: center; flex: none; }
  .dock-send { padding: 5px 12px; border-radius: var(--r-control); font-size: var(--t-meta); font-weight: 500; background: var(--accent); color: var(--on-accent); cursor: pointer; } .dock-send:hover:not(:disabled) { background: var(--accent-hover); }
  .dock-mention-menu { position: absolute; left: 0; right: 0; bottom: calc(100% + 6px); z-index: 45; max-height: 220px; overflow-y: auto; padding: 4px; border-radius: var(--r-control); background: var(--surface-2); border: 1px solid var(--strong); display: flex; flex-direction: column; gap: 2px; }
  .dock-mention-opt { width: 100%; display: flex; align-items: center; gap: 8px; padding: 6px 8px; border-radius: 6px; text-align: left; font-size: var(--t-meta); color: var(--text); cursor: pointer; }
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
</style>
