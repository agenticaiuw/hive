<script lang="ts">
  import type { ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../../lib/types/composer.js';
  import { draftStorageKey, findAdjacentQuoteChip, insertQuoteAtCaret, loadDraft, removeQuoteChip, saveDraft, serializeEditor } from '../../lib/utils/inline-quotes.js';
  interface Props { target: ComposerTarget; devMode?: boolean; disabled?: boolean; canQueue?: boolean; onsubmit?: (p: ComposerSubmitPayload) => void; onqueue?: (p: ComposerSubmitPayload) => void; onquote?: () => InlineQuotePayload | null | void; ondictate?: () => void; }
  const MODELS = ['auto', 'sonnet', 'opus'] as const, EFFORTS = ['auto', 'medium', 'high'] as const;
  let { target, devMode = false, disabled = false, canQueue = false, onsubmit, onqueue, onquote, ondictate }: Props = $props();
  let editorEl = $state<HTMLDivElement | null>(null), fileInput = $state<HTMLInputElement | null>(null);
  let hasContent = $state(false), modelIdx = $state(0), effortIdx = $state(0);
  let savedRange: Range | null = null, lastKey = '', seq = 0, imgSeq = 0;
  const quoteMap = new Map<string, InlineQuotePayload>(), filesByQuote = new Map<string, File>();
  const targetKey = $derived(draftStorageKey(target));
  const isMobile = $derived(typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(max-width: 768px), (hover: none) and (pointer: coarse)').matches);
  const queueShortcut = $derived(typeof navigator !== 'undefined' && /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '') ? '⌥↵' : 'Alt+↵');
  const placeholder = $derived(target.kind === 'home' ? 'Ask Hive anything...' : target.kind === 'project' ? `Ask in ${target.slug}...` : target.kind === 'task' ? `Follow up on #${target.taskId}...` : target.kind === 'decision' ? `Reply to decision #${target.taskId}...` : `Message ${target.name}...`);
  $effect(() => {
    const key = targetKey; if (!editorEl || key === lastKey) return;
    lastKey = key; quoteMap.clear(); filesByQuote.clear();
    const draft = loadDraft(target); editorEl.innerHTML = draft?.html ?? '';
    for (const q of draft?.quotes ?? []) quoteMap.set(q.id, q);
    hasContent = Boolean(editorEl.textContent?.trim() || editorEl.querySelector('.iq-chip'));
  });
  const captureCaret = (): void => { const s = editorEl?.ownerDocument.defaultView?.getSelection?.(); if (editorEl && s?.rangeCount && editorEl.contains(s.getRangeAt(0).startContainer)) savedRange = s.getRangeAt(0).cloneRange(); };
  function syncDraft(): void {
    if (!editorEl) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap);
    hasContent = Boolean(text || inlineQuotes.length || filesByQuote.size);
    saveDraft(target, { html: hasContent ? editorEl.innerHTML : '', quotes: inlineQuotes });
  }
  export function insertInlineQuote(q: InlineQuotePayload): void { if (!editorEl) return; quoteMap.set(q.id, q); insertQuoteAtCaret(editorEl, q, savedRange); captureCaret(); syncDraft(); }
  function attachFiles(list: Iterable<File>): void {
    for (const f of list) {
      const id = `q-${++seq}`, isImg = f.type.startsWith('image/'), src = isImg && typeof URL.createObjectURL === 'function' ? URL.createObjectURL(f) : undefined;
      filesByQuote.set(id, f);
      insertInlineQuote(isImg ? { id, kind: 'image', label: `Image ${++imgSeq}`, src } : { id, kind: 'file-line', label: f.name, path: f.name });
    }
  }
  function dropChip(chip: HTMLElement): void {
    const q = quoteMap.get(chip.dataset.quoteId ?? ''), id = removeQuoteChip(chip, quoteMap);
    if (id) filesByQuote.delete(id);
    if (q?.src && typeof URL.revokeObjectURL === 'function') URL.revokeObjectURL(q.src);
    syncDraft();
  }
  function onWinKey(e: KeyboardEvent): void {
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.key.toLowerCase() !== 'e') return;
    e.preventDefault(); const custom = onquote?.(); if (custom) { insertInlineQuote(custom); return; }
    const sel = window.getSelection?.()?.toString().trim() ?? '';
    if (sel) insertInlineQuote({ id: `q-${++seq}`, kind: 'text', label: sel.length > 32 ? `${sel.slice(0, 31)}…` : sel, text: sel });
  }
  function onKey(e: KeyboardEvent): void {
    if (e.isComposing) return;
    if (e.key === 'Enter' && e.altKey && !e.shiftKey && !e.metaKey && !e.ctrlKey && !isMobile && canQueue) { e.preventDefault(); submit(true); return; }
    if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && !isMobile) { e.preventDefault(); submit(false); return; }
    if ((e.key === 'Backspace' || e.key === 'Delete') && editorEl) { const chip = findAdjacentQuoteChip(editorEl, e.key === 'Backspace' ? -1 : 1); if (chip) { e.preventDefault(); dropChip(chip); } }
  }
  function onPaste(e: ClipboardEvent): void {
    const items = [...(e.clipboardData?.items ?? [])].filter(i => i.type.startsWith('image/'));
    const imgs = items.length ? items.map(i => i.getAsFile()).filter((f): f is File => Boolean(f)) : [...(e.clipboardData?.files ?? [])].filter(f => f.type.startsWith('image/'));
    if (imgs.length) { e.preventDefault(); attachFiles(imgs); return; }
    const plain = e.clipboardData?.getData('text/plain');
    if (plain != null && editorEl) { e.preventDefault(); if (!editorEl.ownerDocument.execCommand?.('insertText', false, plain)) editorEl.appendChild(editorEl.ownerDocument.createTextNode(plain)); syncDraft(); }
  }
  const onClick = (e: MouseEvent): void => { const chip = (e.target as Element | null)?.closest('[data-quote-remove]')?.closest<HTMLElement>('.iq-chip'); if (chip) { e.preventDefault(); dropChip(chip); } };
  function submit(queue = false): void {
    if (!editorEl || disabled) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap), attachments = inlineQuotes.map(q => filesByQuote.get(q.id)).filter((f): f is File => Boolean(f));
    if (!text && !inlineQuotes.length && !attachments.length) return;
    const payload: ComposerSubmitPayload = { target, text, inlineQuotes, attachments, ...(devMode ? { model: MODELS[modelIdx], effort: EFFORTS[effortIdx] } : {}) };
    if (queue && canQueue) { if (onqueue) onqueue(payload); else onsubmit?.(payload); } else onsubmit?.(payload);
    editorEl.innerHTML = ''; quoteMap.clear(); filesByQuote.clear(); saveDraft(target, { html: '', quotes: [] }); hasContent = false;
  }
</script>

<svelte:window onkeydown={onWinKey} />
<div class="dock-shell" data-can-queue={canQueue ? '1' : '0'}>
  {#if canQueue}
    <div class="dock-send-menu" role="menu" aria-label="Send options">
      <button type="button" class="dock-send-opt is-default" role="menuitem" data-send-mode="now" disabled={disabled || !hasContent} onclick={(e) => { (e.currentTarget as HTMLButtonElement).blur(); submit(false); }}>
        <span class="dock-send-opt-lead"><svg class="dock-send-opt-ic" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7"/></svg><span>Send now</span></span>
        <kbd class="dock-send-kbd">↵</kbd>
      </button>
      <button type="button" class="dock-send-opt" role="menuitem" data-send-mode="queue" disabled={disabled || !hasContent} onclick={(e) => { (e.currentTarget as HTMLButtonElement).blur(); submit(true); }}>
        <span class="dock-send-opt-lead"><svg class="dock-send-opt-ic" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><span>Queue</span></span>
        <kbd class="dock-send-kbd">{queueShortcut}</kbd>
      </button>
    </div>
  {/if}
  <form class="dock-box" data-composer-target={target.kind} data-can-queue={canQueue ? '1' : '0'} onsubmit={(e) => { e.preventDefault(); submit(false); }}>
    <div bind:this={editorEl} class="dock-editor" contenteditable={!disabled} role="textbox" tabindex="0" aria-multiline="true" aria-label={placeholder} data-placeholder={placeholder} data-empty={hasContent ? '0' : '1'} enterkeyhint={isMobile ? 'enter' : 'send'} oninput={syncDraft} onkeydown={onKey} onkeyup={captureCaret} onmouseup={captureCaret} onblur={captureCaret} onpaste={onPaste} onclick={onClick}></div>
    <div class="dock-foot">
      <div class="dock-tools">
        <input bind:this={fileInput} type="file" multiple hidden onchange={() => { if (fileInput?.files) { attachFiles(fileInput.files); fileInput.value = ''; } }} />
        <button type="button" class="dock-btn" {disabled} aria-label="Attach files" onclick={() => fileInput?.click()}>+</button>
        <button type="button" class="dock-btn" {disabled} aria-label="Dictate message" onclick={() => ondictate?.()}>Mic</button>
        {#if devMode}<button type="button" class="dock-btn" {disabled} onclick={() => { modelIdx = (modelIdx + 1) % MODELS.length; }}>{MODELS[modelIdx]}</button><button type="button" class="dock-btn" {disabled} onclick={() => { effortIdx = (effortIdx + 1) % EFFORTS.length; }}>{EFFORTS[effortIdx]}</button>{/if}
      </div>
      <div class="dock-send-wrap" data-can-queue={canQueue ? '1' : '0'}>
        <button type="submit" class="dock-send" disabled={disabled || !hasContent}>Send</button>
      </div>
    </div>
  </form>
</div>

<style>
  .dock-shell { position: relative; }
  .dock-box { background: var(--surface); border: 1px solid var(--line); border-radius: var(--r-card); padding: 10px 12px 8px; display: flex; flex-direction: column; gap: 6px; }
  .dock-box:focus-within { border-color: var(--strong); }
  .dock-editor { min-height: 36px; max-height: 180px; overflow-y: auto; outline: none; color: var(--text); font-size: var(--t-body); line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
  .dock-editor[data-empty='1']::before { content: attr(data-placeholder); color: var(--faint); pointer-events: none; }
  .dock-foot, .dock-tools { display: flex; align-items: center; gap: 6px; } .dock-foot { justify-content: space-between; }
  .dock-btn { padding: 4px 8px; border-radius: var(--r-control); font-size: var(--t-meta); color: var(--muted); cursor: pointer; } .dock-btn:hover:not(:disabled) { background: var(--surface-2); color: var(--text); }
  .dock-send-wrap { position: relative; display: inline-flex; align-items: center; flex: none; }
  .dock-send { padding: 5px 12px; border-radius: var(--r-control); font-size: var(--t-meta); font-weight: 500; background: var(--accent); color: var(--on-accent); cursor: pointer; } .dock-send:hover:not(:disabled) { background: var(--accent-hover); }
  .dock-send-menu { position: absolute; right: 12px; bottom: 42px; z-index: 40; min-width: 172px; padding: 4px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--strong); box-shadow: 0 12px 32px rgb(0 0 0 / 0.5); display: flex; flex-direction: column; gap: 1px; opacity: 0; visibility: hidden; pointer-events: none; transform: translateY(3px); transition: opacity 0.12s ease, transform 0.12s ease, visibility 0.12s ease; }
  .dock-send-menu::after { content: ''; position: absolute; left: 0; right: 0; top: 100%; height: 14px; }
  .dock-shell[data-can-queue='1']:has(.dock-send-wrap:hover) .dock-send-menu,
  .dock-shell[data-can-queue='1']:has(.dock-send-wrap:focus-within) .dock-send-menu,
  .dock-shell[data-can-queue='1'] .dock-send-menu:hover,
  .dock-shell[data-can-queue='1'] .dock-send-menu:focus-within { opacity: 1; visibility: visible; pointer-events: auto; transform: translateY(0); }
  .dock-send-opt { width: 100%; min-height: 30px; padding: 4px 8px; border: 0; border-radius: 6px; background: transparent; color: var(--text); font-size: var(--t-meta); font-weight: 500; display: flex; align-items: center; justify-content: space-between; gap: 14px; text-align: left; white-space: nowrap; cursor: pointer; }
  .dock-send-opt:hover:not(:disabled), .dock-send-opt:focus-visible:not(:disabled) { background: var(--surface-3); outline: none; }
  .dock-send-opt:disabled { opacity: 0.45; cursor: default; }
  .dock-send-opt-lead { display: inline-flex; align-items: center; gap: 7px; min-width: 0; }
  .dock-send-opt-ic { flex: none; color: var(--muted); }
  .dock-send-opt.is-default .dock-send-opt-ic { color: var(--accent); }
  .dock-send-kbd { font: 10.5px/1 var(--mono); color: var(--faint); padding: 2px 5px; border-radius: 4px; background: var(--bg); border: 0; flex: none; }
  @media (hover: none), (pointer: coarse) { .dock-send-menu { display: none; } }
  .dock-btn:disabled, .dock-send:disabled { opacity: 0.4; cursor: default; }
  .dock-editor :global(.iq-chip) { display: inline-flex; align-items: center; gap: 4px; padding: 1px 7px; border-radius: 6px; background: var(--surface-2); color: var(--text); font-size: var(--t-meta); line-height: 1.4; vertical-align: baseline; user-select: none; }
  .dock-editor :global(.iq-chip[data-quote-kind='image']), .dock-editor :global(.iq-chip[data-quote-kind='task']), .dock-editor :global(.iq-chip[data-quote-kind='decision']) { background: var(--accent-bg); color: var(--link); }
  .dock-editor :global(.iq-x) { color: var(--muted); cursor: pointer; font-size: 13px; line-height: 1; padding: 0 2px; } .dock-editor :global(.iq-x:hover) { color: var(--text); }
</style>
