<script lang="ts">
  import type { ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../../lib/types/composer.js';
  import { draftStorageKey, findAdjacentQuoteChip, insertQuoteAtCaret, loadDraft, removeQuoteChip, saveDraft, serializeEditor } from '../../lib/utils/inline-quotes.js';
  interface Props { target: ComposerTarget; devMode?: boolean; disabled?: boolean; onsubmit?: (p: ComposerSubmitPayload) => void; onquote?: () => InlineQuotePayload | null | void; ondictate?: () => void; }
  const MODELS = ['auto', 'sonnet', 'opus'] as const, EFFORTS = ['auto', 'medium', 'high'] as const;
  let { target, devMode = false, disabled = false, onsubmit, onquote, ondictate }: Props = $props();
  let editorEl = $state<HTMLDivElement | null>(null), fileInput = $state<HTMLInputElement | null>(null);
  let hasContent = $state(false), modelIdx = $state(0), effortIdx = $state(0);
  let savedRange: Range | null = null, lastKey = '', seq = 0, imgSeq = 0;
  const quoteMap = new Map<string, InlineQuotePayload>(), filesByQuote = new Map<string, File>();
  const targetKey = $derived(draftStorageKey(target));
  const isMobile = $derived(typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(max-width: 768px), (hover: none) and (pointer: coarse)').matches);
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
    if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && !isMobile) { e.preventDefault(); submit(); return; }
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
  function submit(): void {
    if (!editorEl || disabled) return;
    const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap), attachments = inlineQuotes.map(q => filesByQuote.get(q.id)).filter((f): f is File => Boolean(f));
    if (!text && !inlineQuotes.length && !attachments.length) return;
    onsubmit?.({ target, text, inlineQuotes, attachments, ...(devMode ? { model: MODELS[modelIdx], effort: EFFORTS[effortIdx] } : {}) });
    editorEl.innerHTML = ''; quoteMap.clear(); filesByQuote.clear(); saveDraft(target, { html: '', quotes: [] }); hasContent = false;
  }
</script>

<svelte:window onkeydown={onWinKey} />
<form class="dock-box" data-composer-target={target.kind} onsubmit={(e) => { e.preventDefault(); submit(); }}>
  <div bind:this={editorEl} class="dock-editor" contenteditable={!disabled} role="textbox" tabindex="0" aria-multiline="true" aria-label={placeholder} data-placeholder={placeholder} data-empty={hasContent ? '0' : '1'} enterkeyhint={isMobile ? 'enter' : 'send'} oninput={syncDraft} onkeydown={onKey} onkeyup={captureCaret} onmouseup={captureCaret} onblur={captureCaret} onpaste={onPaste} onclick={onClick}></div>
  <div class="dock-foot">
    <div class="dock-tools">
      <input bind:this={fileInput} type="file" multiple hidden onchange={() => { if (fileInput?.files) { attachFiles(fileInput.files); fileInput.value = ''; } }} />
      <button type="button" class="dock-btn" {disabled} aria-label="Attach files" onclick={() => fileInput?.click()}>+</button>
      <button type="button" class="dock-btn" {disabled} aria-label="Dictate message" onclick={() => ondictate?.()}>Mic</button>
      {#if devMode}<button type="button" class="dock-btn" {disabled} onclick={() => { modelIdx = (modelIdx + 1) % MODELS.length; }}>{MODELS[modelIdx]}</button><button type="button" class="dock-btn" {disabled} onclick={() => { effortIdx = (effortIdx + 1) % EFFORTS.length; }}>{EFFORTS[effortIdx]}</button>{/if}
    </div>
    <button type="submit" class="dock-send" disabled={disabled || !hasContent}>Send</button>
  </div>
</form>

<style>
  .dock-box { background: var(--surface); border: 1px solid var(--line); border-radius: var(--r-card); padding: 10px 12px 8px; display: flex; flex-direction: column; gap: 6px; }
  .dock-box:focus-within { border-color: var(--strong); }
  .dock-editor { min-height: 36px; max-height: 180px; overflow-y: auto; outline: none; color: var(--text); font-size: var(--t-body); line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
  .dock-editor[data-empty='1']::before { content: attr(data-placeholder); color: var(--faint); pointer-events: none; }
  .dock-foot, .dock-tools { display: flex; align-items: center; gap: 6px; } .dock-foot { justify-content: space-between; }
  .dock-btn { padding: 4px 8px; border-radius: var(--r-control); font-size: var(--t-meta); color: var(--muted); cursor: pointer; } .dock-btn:hover:not(:disabled) { background: var(--surface-2); color: var(--text); }
  .dock-send { padding: 5px 12px; border-radius: var(--r-control); font-size: var(--t-meta); font-weight: 500; background: var(--accent); color: var(--on-accent); cursor: pointer; } .dock-send:hover:not(:disabled) { background: var(--accent-hover); }
  .dock-btn:disabled, .dock-send:disabled { opacity: 0.4; cursor: default; }
  .dock-editor :global(.iq-chip) { display: inline-flex; align-items: center; gap: 4px; padding: 1px 7px; border-radius: 6px; background: var(--surface-2); color: var(--text); font-size: var(--t-meta); line-height: 1.4; vertical-align: baseline; user-select: none; }
  .dock-editor :global(.iq-chip[data-quote-kind='image']), .dock-editor :global(.iq-chip[data-quote-kind='task']), .dock-editor :global(.iq-chip[data-quote-kind='decision']) { background: var(--accent-bg); color: var(--link); }
  .dock-editor :global(.iq-x) { color: var(--muted); cursor: pointer; font-size: 13px; line-height: 1; padding: 0 2px; } .dock-editor :global(.iq-x:hover) { color: var(--text); }
</style>
