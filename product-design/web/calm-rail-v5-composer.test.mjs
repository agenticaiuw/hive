import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  renderCalmRailShellHtml,
  createCalmRailV5Controller,
  deriveProjects,
} from './calm-rail-v5.js';
import { renderRightPanelHtml } from './calm-rail-v5-right-panel.js';
import { createLocalOutbox, isTransientOutboxError } from './calm-rail-v5-tabs.js';
import {
  renderInlineComposerHtml,
  readInlineComposerText,
  hasInlineComposerContent,
  handleInlineComposerKeydown,
  syncComposerDockChips,
  clearLiveComposer,
  getQueueShortcutLabel,
  decorateSessionComposerQueueHtml,
  handleSendModeClick,
  consumeComposerQueueMode,
} from './composer-inline.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const readRepo = rel => fs.readFileSync(path.join(repoRoot, rel), 'utf8');
const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('All v5 composers render inline contenteditable pills inside the textbox (no separate strip)', () => {
  const now = 1_767_500_000_000;
  const tasks = [
    { id: 101, agent_id: 10, project: 'hive', title: 'Inline chips task', session_title: 'Hive', status: 'working', mode: 'direct', agent_role: 'worker', updated: now - 1000 },
  ];
  const st = { now, projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 101 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const projects = deriveProjects(st);
  const atts = [
    { name: 'shot-a.png', isImage: true, preview: 'blob:1' },
    { name: 'notes.pdf', isImage: false, preview: null },
    { name: 'shot-b.jpg', isImage: true, preview: 'blob:2' },
  ];
  const fus = [{ id: 101, title: 'Inline chips task' }];
  const qs = ['Quoted snippet from agent'];
  const els = [{ chip: '<button#save>', selector: '#save', url: 'https://example.com', text: 'Save' }];

  // Home composer
  const homeHtml = renderCalmRailShellHtml({
    state: st, ui: { route: 'home' }, projects, views: [], market: [],
    homeAttachments: atts, homeDraft: 'check this', esc,
  });
  assert.ok(!homeHtml.includes('class="v5-comp-chips"'), 'Home composer must NOT render a separate .v5-comp-chips strip');
  assert.match(homeHtml, /id="v5-compose-inp"[^>]*contenteditable="true"[^>]*data-empty="0"/);
  assert.ok(homeHtml.includes('Image 1') && homeHtml.includes('Image 2') && homeHtml.includes('notes.pdf'));
  assert.ok(homeHtml.includes('data-v5-att-preview="0"') && homeHtml.includes('data-v5-att-rm="0"'));

  // Empty project route omits separate start composer cleanly (uses unified Home / Session composers)
  const emptyProjHtml = renderCalmRailShellHtml({
    state: st, ui: { route: 'project', projectSlug: '' }, projects, views: [], market: [], esc,
  });
  assert.ok(!emptyProjHtml.includes('v5-lead-start-composer') && !emptyProjHtml.includes('v5-lead-start-inp'), 'Empty project view must NOT render separate v5-lead-start-composer');

  // Session composer with all 5 chip types inline
  const sessHtml = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks' }, projects, views: [], market: [],
    sessAttachments: atts, sessFollowUps: fus, sessQuotes: qs, sessElements: els, sessDraft: 'look here', esc,
  });
  assert.ok(!sessHtml.includes('class="v5-comp-chips"'), 'Session composer must NOT render a separate .v5-comp-chips strip');
  const edStart = sessHtml.indexOf('id="v5-session-inp"');
  const edEnd = sessHtml.indexOf('</div>', sessHtml.lastIndexOf('data-v5-chip-kind'));
  assert.ok(edStart > 0 && edEnd > edStart);
  const edBlock = sessHtml.slice(edStart, edEnd + 6);
  for (const needle of ['Image 1', 'Image 2', 'notes.pdf', 'Follow up: Inline chips task', 'Quoted snippet', '&lt;button#save&gt;', 'contenteditable="false"', 'look here']) {
    assert.ok(edBlock.includes(needle), `Session inline editor must contain ${needle}`);
  }

  // Full-canvas Task Detail composer renders inline pills inside textbox
  const ovHtml = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', overlayTaskId: 101 }, projects, views: [], market: [],
    overlayAttachments: atts.slice(0, 1), overlayFollowUps: fus, overlayQuotes: qs, overlayElements: els, overlayDraft: 'reply text', esc,
  });
  const ovSlice = ovHtml.slice(ovHtml.indexOf('id="v5-task-canvas"'));
  assert.ok(!ovHtml.includes('id="v5-task-overlay"') && !ovHtml.includes('v5-task-backdrop'), 'Option A Task Detail must render full-canvas without dimmed modal backdrop');
  assert.ok(!ovSlice.includes('class="v5-comp-chips"'), 'Task Detail composer must NOT render a separate .v5-comp-chips strip');
  assert.match(ovSlice, /id="v5-session-inp"[^>]*contenteditable="true"/);
  assert.ok(ovSlice.includes('Image 1') && ovSlice.includes('reply text'));

  // Empty composer shows data-empty="1" for placeholder CSS
  const emptyHtml = renderInlineComposerHtml({
    formId: 'f', inputId: 'i', target: 'session', placeholder: 'Message this agent…',
    draft: '', atts: [], fus: [], qs: [], els: [], cleanLabel: s => s, esc,
  });
  assert.match(emptyHtml, /data-placeholder="Message this agent…"/);
  assert.match(emptyHtml, /data-empty="1"/);
});

test('readInlineComposerText excludes chip labels/× text and preserves typed text & newlines', () => {
  const mkText = v => ({ nodeType: 3, nodeValue: v, textContent: v });
  const mkEl = (tag, attrs = {}, kids = [], cls = []) => ({
    nodeType: 1,
    tagName: tag.toUpperCase(),
    isContentEditable: attrs.contenteditable === 'true',
    dataset: attrs.dataset || {},
    classList: { contains: c => cls.includes(c) },
    childNodes: kids,
    getAttribute: k => attrs[k] ?? null,
    hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
    querySelector: () => null,
    querySelectorAll: sel => (sel === '[data-v5-chip-kind]' ? kids.filter(k => k.dataset?.v5ChipKind) : []),
  });
  const imgChip = mkEl('span', { contenteditable: 'false', 'data-v5-chip-kind': 'att', dataset: { v5ChipKind: 'att', v5ChipIdx: '0' } }, [
    mkEl('button', {}, [mkText('Image 1')]),
    mkEl('button', {}, [mkText('×')]),
  ], ['attachment', 'attachment-img', 'v5-inline-chip']);
  const qChip = mkEl('span', { contenteditable: 'false', 'data-v5-chip-kind': 'q', dataset: { v5ChipKind: 'q', v5ChipIdx: '0' } }, [
    mkEl('span', {}, [mkText('“Old quote”')]),
    mkEl('button', {}, [mkText('×')]),
  ], ['v5-fu-chip', 'v5-q-chip', 'v5-inline-chip']);
  const editor = mkEl('div', { contenteditable: 'true' }, [
    mkText('Before '),
    imgChip,
    mkText(' middle '),
    qChip,
    mkEl('br'),
    mkText('after'),
  ], ['v5-comp-editor']);

  const txt = readInlineComposerText(editor);
  assert.equal(txt, 'Before  middle \nafter');
  assert.ok(!txt.includes('Image 1') && !txt.includes('Old quote') && !txt.includes('×'));
  assert.equal(hasInlineComposerContent(editor), true);

  // Chip-only editor counts as having content (so placeholder stays hidden)
  const chipOnly = mkEl('div', { contenteditable: 'true' }, [imgChip], ['v5-comp-editor']);
  assert.equal(readInlineComposerText(chipOnly), '');
  assert.equal(hasInlineComposerContent(chipOnly), true);
});

test('handleInlineComposerKeydown: Enter submits, Shift+Enter newline, IME ignored, Backspace removes adjacent chip', () => {
  let submitted = 0;
  const form = { requestSubmit() { submitted += 1; } };
  const mkEditor = (kids = []) => {
    const ed = {
      classList: { contains: c => c === 'v5-comp-editor' },
      closest: sel => (sel === 'form' ? form : null),
      childNodes: kids,
      contains: n => n === ed || kids.includes(n),
      querySelectorAll: () => kids.filter(k => k.dataset?.v5ChipKind),
      setAttribute() {},
    };
    return ed;
  };
  const ed = mkEditor([]);

  // Enter submits
  let prevented = false;
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', shiftKey: false, isComposing: false, target: ed, preventDefault() { prevented = true; } }), true);
  assert.equal(prevented, true);
  assert.equal(submitted, 1);

  // Shift+Enter does NOT submit
  prevented = false;
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', shiftKey: true, isComposing: false, target: ed, preventDefault() { prevented = true; } }), false);
  assert.equal(prevented, false);
  assert.equal(submitted, 1);

  // CJK IME composition Enter must NOT submit
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', isComposing: true, target: ed, preventDefault() { prevented = true; } }), false);
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', keyCode: 229, target: ed, preventDefault() { prevented = true; } }), false);
  assert.equal(submitted, 1);

  // Backspace right after an inline image chip removes it & renumbers remaining image chip
  let removedInfo = null;
  const attrs1 = { 'data-v5-chip-kind': 'att', 'data-v5-chip-idx': '0', 'data-v5-chip-key': 'att:0' };
  const attrs2 = { 'data-v5-chip-kind': 'att', 'data-v5-chip-idx': '1', 'data-v5-chip-key': 'att:1' };
  const openBtn2 = { textContent: 'Image 2', setAttribute() {} };
  const rmBtn2 = { setAttribute() {} };
  const chip1 = {
    nodeType: 1, tagName: 'SPAN', dataset: { v5ChipKind: 'att', v5ChipIdx: '0', v5ChipKey: 'att:0' },
    classList: { contains: c => c === 'v5-inline-chip' },
    getAttribute: k => attrs1[k] ?? null, hasAttribute: k => k in attrs1, setAttribute: (k, v) => { attrs1[k] = v; },
    querySelector: sel => (sel.includes('att-rm') ? { dataset: { v5AttTarget: 'session' }, setAttribute() {} } : null),
    remove() { const i = kids.indexOf(chip1); if (i >= 0) kids.splice(i, 1); },
  };
  const chip2 = {
    nodeType: 1, tagName: 'SPAN', dataset: { v5ChipKind: 'att', v5ChipIdx: '1', v5ChipKey: 'att:1' },
    classList: { contains: c => c === 'v5-inline-chip' },
    getAttribute: k => attrs2[k] ?? null, hasAttribute: k => k in attrs2, setAttribute: (k, v) => { attrs2[k] = v; },
    querySelector: sel => (sel === '.att-open' ? openBtn2 : (sel.includes('att-rm') ? rmBtn2 : null)),
    remove() {},
  };
  const kids = [chip1, chip2];
  const edWithChips = mkEditor(kids);
  const origSel = globalThis.getSelection;
  globalThis.getSelection = () => ({ rangeCount: 1, getRangeAt: () => ({ startContainer: edWithChips, startOffset: 1, collapsed: true }) });
  try {
    prevented = false;
    const handled = handleInlineComposerKeydown(
      { key: 'Backspace', target: edWithChips, preventDefault() { prevented = true; } },
      { onRemoveChip: info => { removedInfo = info; } },
    );
    assert.equal(handled, true);
    assert.equal(prevented, true);
    assert.deepEqual(removedInfo, { kind: 'att', idx: 0, target: 'session' });
    assert.equal(kids.length, 1);
    assert.equal(openBtn2.textContent, 'Image 1', 'Remaining image chip must renumber to Image 1');
    assert.equal(chip2.dataset.v5ChipIdx, '0', 'Remaining image chip index must shift to 0');
  } finally {
    globalThis.getSelection = origSel;
  }
});

test('syncComposerDockChips updates patchCache so post-send patching never skips clearing stuck images', () => {
  const mkChip = label => ({
    dataset: { v5ChipKey: 'att:0', v5ChipKind: 'att' },
    innerHTML: label,
    outerHTML: `<span data-v5-chip-key="att:0">${label}</span>`,
    className: 'attachment attachment-img v5-inline-chip',
    getAttribute: k => (k === 'data-v5-chip-key' ? 'att:0' : null),
    setAttribute() {},
    remove() { this._removed = true; },
    cloneNode() { return { ...this }; },
  });
  const curEd = {
    ownerDocument: null,
    childNodes: [],
    lastChild: null,
    querySelectorAll: () => [],
    appendChild(n) { this.childNodes.push(n); },
    setAttribute() {},
  };
  const nxtChip = mkChip('Image 1');
  const nxtEd = {
    querySelectorAll: () => [nxtChip],
  };
  const curDock = {
    innerHTML: '<form><div class="v5-comp-editor"></div></form>',
    outerHTML: '<div class="v5-composer-dock"><form><div class="v5-comp-editor"></div></form></div>',
    querySelector: sel => (sel === '.v5-comp-editor' ? curEd : null),
  };
  const nxtDock = {
    innerHTML: '<form><div class="v5-comp-editor"><span data-v5-chip-key="att:0">Image 1</span></div></form>',
    outerHTML: '<div class="v5-composer-dock"><form><div class="v5-comp-editor"><span data-v5-chip-key="att:0">Image 1</span></div></form></div>',
    querySelector: sel => (sel === '.v5-comp-editor' ? nxtEd : null),
  };
  const patchCache = new Map([
    ['ov-comp', curDock.innerHTML],
    ['bg-dock', curDock.outerHTML],
  ]);

  syncComposerDockChips(curDock, nxtDock, patchCache, 'ov-comp', false);
  assert.equal(patchCache.get('ov-comp'), nxtDock.innerHTML, 'syncComposerDockChips MUST update patchCache for ov-comp');
  assert.equal(curEd.childNodes.length, 1, 'new inline chip must be appended into live editor');

  // When sending clears the chip, post-send empty HTML differs from updated patchCache!
  assert.notEqual(patchCache.get('ov-comp'), curDock.innerHTML, 'post-send empty HTML must differ from cached with-chip HTML');

  syncComposerDockChips(curDock, nxtDock, patchCache, 'bg-dock', true);
  assert.equal(patchCache.get('bg-dock'), nxtDock.outerHTML, 'syncComposerDockChips MUST update patchCache for outerHTML bg-dock');

  // clearLiveComposer clears editor innerHTML, sets data-empty="1", removes chips, and clears file picker value
  let emptyAttr = '0';
  const liveEd = { innerHTML: '<span>Image 1</span> hi', setAttribute: (k, v) => { if (k === 'data-empty') emptyAttr = v; }, querySelectorAll: () => [], childNodes: [], isContentEditable: true, getAttribute: k => (k === 'contenteditable' ? 'true' : null) };
  const strayChip = { removed: false, remove() { this.removed = true; } };
  const picker = { value: 'C:\\fakepath\\photo.png' };
  clearLiveComposer({
    querySelectorAll: sel => (sel === '.v5-comp-editor' ? [liveEd] : (sel.includes('v5-chip') ? [strayChip] : [])),
    querySelector: sel => (sel === '.v5-comp-editor' ? liveEd : null),
  }, picker);
  assert.equal(liveEd.innerHTML, '');
  assert.equal(emptyAttr, '1');
  assert.equal(strayChip.removed, true);
  assert.equal(picker.value, '');
});

test('Controller submit synchronously clears live composer DOM, chips, and file picker', async () => {
  let htmlNow = '';
  const rootListeners = new Map();
  let filePickerCleared = false;
  const fakePicker = {
    id: 'v5-file-picker', type: 'file', multiple: true, tabIndex: -1, isConnected: true, style: {},
    _val: 'photo.png',
    get value() { return this._val; },
    set value(v) { this._val = v; if (v === '') filePickerCleared = true; },
    setAttribute() {}, addEventListener() {},
  };
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = {
    body: { classList: { add() {}, remove() {} }, append() {} },
    activeElement: null,
    getElementById: id => (id === 'v5-root' ? fakeRoot : (id === 'v5-file-picker' ? fakePicker : null)),
    addEventListener() {}, querySelector: () => null,
  };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const now = 1_767_500_000_000;
    const tasks = [{ id: 701, agent_id: 70, project: 'hive', title: 'Chip test', status: 'working', mode: 'direct', agent_role: 'worker', updated: now - 100 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now, projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 70, lead_task_id: 701 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
    let sentPayload = null;
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => {
        if (url === '/api/files?name=shot.png' || url.startsWith('/api/files?')) return { path: '/var/lib/hive/files/1-shot.png' };
        if (url.endsWith('/message')) { sentPayload = body; return { ok: true }; }
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });

    ctl.openProject('hive');
    // Attach an image via paste event
    const fakeFile = { name: 'shot.png', size: 1200, type: 'image/png' };
    for (const fn of rootListeners.get('paste') || []) {
      fn({ preventDefault() {}, clipboardData: { files: [fakeFile], items: [] } });
    }
    assert.ok(htmlNow.includes('Image 1'), 'pasted image must render inline inside composer');

    // Submit using a mock live editor node with an image chip inside
    let clearedInner = false, emptyVal = '0';
    const liveEditor = {
      isContentEditable: true,
      getAttribute: k => (k === 'contenteditable' ? 'true' : null),
      setAttribute: (k, v) => { if (k === 'data-empty') emptyVal = v; },
      _html: '<span>Image 1</span>explain',
      get innerHTML() { return this._html; },
      set innerHTML(v) { this._html = v; if (v === '') clearedInner = true; },
      childNodes: [{ nodeType: 3, nodeValue: 'explain' }],
      querySelectorAll: () => [],
    };
    const fakeForm = {
      id: 'v5-session-composer',
      querySelector: sel => (sel === '.v5-comp-editor' ? liveEditor : null),
      querySelectorAll: sel => (sel === '.v5-comp-editor' ? [liveEditor] : []),
    };
    // Simulate upload response path
    const origFR = globalThis.FileReader;
    globalThis.FileReader = class {
      readAsDataURL() { this.result = 'data:image/png;base64,AA=='; this.onload?.(); }
    };
    try {
      for (const fn of rootListeners.get('submit') || []) {
        await fn({ preventDefault() {}, target: fakeForm });
      }
    } finally {
      globalThis.FileReader = origFR;
    }
    assert.equal(clearedInner, true, 'submit must synchronously clear live editor innerHTML');
    assert.equal(emptyVal, '1', 'submit must reset data-empty="1" on live editor');
    assert.equal(filePickerCleared, true, 'submit must clear #v5-file-picker value');
    assert.ok(!htmlNow.includes('Image 1'), 're-rendered HTML after submit must contain NO stuck Image 1 chip');
    assert.ok(sentPayload?.text?.includes('explain') && sentPayload?.text?.includes('/var/lib/hive/files/1-shot.png'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Send button uses vivid Hive cobalt blue on Web and cobalt-tinted resting state on Mac', () => {
  const v5Css = readRepo('product-design/web/calm-rail-v5.css');
  const sendMatch = v5Css.match(/\.v5-send\s*\{([^}]+)\}/);
  assert.ok(sendMatch, '.v5-send rule must exist in calm-rail-v5.css');
  assert.ok(sendMatch[1].includes('background:var(--honey)'), '.v5-send must use solid Hive cobalt (--honey) background at rest');
  assert.ok(sendMatch[1].includes('border:1px solid var(--honey)'), '.v5-send must use cobalt border');
  assert.ok(sendMatch[1].includes('color:var(--ink)'), '.v5-send must use high-contrast --ink icon color');
  assert.ok(!sendMatch[1].includes('--surface-2'), '.v5-send must NOT revert to muted gray --surface-2');
  assert.match(v5Css, /\.v5-send:hover\s*\{[^}]*background:var\(--honey-hover\)/);
  assert.match(v5Css, /\.v5-send:active\s*\{/);

  for (const macPath of ['automation/desktop/mac/ComposerSendQueueButton.swift']) {
    const src = readRepo(macPath);
    assert.ok(src.includes('Ink.honey.opacity(0.28)'), `${macPath} must give blank send button a clear cobalt-tinted circle`);
    assert.ok(src.includes('foregroundStyle(blank ? Ink.honey : Ink.onHoney)'), `${macPath} must use Ink.honey arrow when blank and Ink.onHoney when ready`);
  }
  for (const macPath of ['automation/desktop/mac/Composer.swift']) {
    const src = readRepo(macPath);
    assert.ok(!src.includes('if overrideText == nil { editorRef.view?.clearLiveText() }'), `${macPath} must clear live editor unconditionally on send`);
    assert.ok(src.includes('pendingAttachments.removeAll()'), `${macPath} must clear pendingAttachments on send`);
  }
  assert.ok(!readRepo('automation/desktop/mac/CalmRailPages.swift').includes('EmptyProjectComposer') && !readRepo('automation/desktop/mac/CalmRailV5.swift').includes('EmptyProjectComposer') && !readRepo('automation/desktop/mac/CalmRailRightPanel.swift').includes('SubagentWaitingReplyBar'), 'Deprecated Mac EmptyProjectComposer and SubagentWaitingReplyBar must stay deleted');
});

test('All image containers preserve aspect ratio without vertical stretching', () => {
  const appCss = readRepo('product-design/web/app.css');
  const v5Css = readRepo('product-design/web/calm-rail-v5.css');
  const rpJs = readRepo('product-design/web/calm-rail-v5-right-panel.js');

  assert.match(appCss, /\.md-rich \.ev-shot\s*\{[^}]*align-items:flex-start/);
  assert.match(appCss, /\.md-rich \.ev-shot img\s*\{[^}]*width:auto;[^}]*height:auto;[^}]*max-width:100%;[^}]*object-fit:contain;[^}]*align-self:flex-start/);
  assert.match(appCss, /\.shot, \.owner-shot\s*\{[^}]*display:flex;[^}]*flex-direction:column;[^}]*align-items:flex-start/);
  assert.match(appCss, /\.shot img, \.owner-shot img\s*\{[^}]*width:auto;[^}]*height:auto;[^}]*object-fit:contain;[^}]*align-self:flex-start/);
  assert.match(appCss, /#v5-root \.md-rich img, #v5-root \.v5-logs-wrap img\s*\{[^}]*width:auto;[^}]*height:auto;[^}]*max-width:100%;[^}]*object-fit:contain;[^}]*align-self:flex-start/);
  assert.match(v5Css, /\.v5-logs-wrap img, \.v5-task-ov-inner img\s*\{[^}]*width:auto;[^}]*height:auto;[^}]*max-width:100%;[^}]*object-fit:contain;[^}]*align-self:flex-start/);
  assert.ok(!rpJs.includes('data-v5-file-lightbox="1" style="width:100%"'), 'Files image preview button must not force width:100% stretch');
  assert.ok(!rpJs.includes('data-v5-machine-img="${esc(imgSrc)}" style="width:100%"'), 'Machine Browser preview button must not force width:100% stretch');
});

test('Right-panel subagent header & mobile CSS prevent clipping on 375px-430px iOS viewports', () => {
  const html = renderRightPanelHtml({
    open: true,
    tab: 'subagents',
    openSubId: 'sub-1',
    subagents: [{ id: 'sub-1', name: 'Mac UI: Sidebar, 4 Filter Tabs, Transfer & Subagent Wake', status: 'needs', human_required: true, task_id: 999 }],
    openSubTranscript: { loading: false, name: 'Mac UI: Sidebar, 4 Filter Tabs, Transfer & Subagent Wake', html: '<div class="msg"><code>/opt/hive/automation/desktop/mac/very-long-path-file.swift</code></div>' },
    esc,
  });
  const navStart = html.indexOf('class="v5-rp-subnav"');
  const navEnd = html.indexOf('class="v5-rp-submeta"');
  assert.ok(navStart > 0 && navEnd > navStart, 'Subagent detail header must split nav row (.v5-rp-subnav) and title row (.v5-rp-submeta)');
  const navRow = html.slice(navStart, navEnd);
  assert.ok(navRow.includes('← Subagents') && navRow.includes('Refresh'), 'Both ← Subagents and Refresh buttons must sit cleanly in .v5-rp-subnav');
  assert.ok(!navRow.includes('Mac UI: Sidebar'), 'Long subagent title must NOT crowd the ← Subagents / Refresh button row');
  const metaRow = html.slice(navEnd, html.indexOf('</div></div>', navEnd) + 6);
  assert.ok(metaRow.includes('Mac UI: Sidebar, 4 Filter Tabs, Transfer &amp; Subagent Wake'), 'Subagent title must render cleanly inside .v5-rp-submeta');

  const v5Css = readRepo('product-design/web/calm-rail-v5.css');
  const mobBlock = v5Css.slice(v5Css.indexOf('@media (max-width:900px) {'));
  assert.match(mobBlock, /\.v5-rpanel\s*\{[^}]*left:0;[^}]*width:100vw;[^}]*max-width:100vw/);
  assert.match(v5Css, /\.v5-rp-subhead\s*\{[^}]*min-width:0;[^}]*max-width:100%;[^}]*flex-wrap:wrap/);
  assert.match(v5Css, /\.v5-rp-subnav\s*\{[^}]*justify-content:space-between/);
  assert.match(v5Css, /\.v5-rp-submeta \.v5-rp-stitle\s*\{[^}]*white-space:normal;[^}]*overflow-wrap:anywhere/);
  assert.match(v5Css, /\.v5-sub-row\s*\{[^}]*min-width:0;[^}]*flex-wrap:wrap/);
  assert.match(v5Css, /\.v5-comp-editor[^{]*\{[^}]*font-size:16px/);
  assert.match(v5Css, /\.v5-ov-close \.v5-kbd\s*\{\s*display:none/);
});

test('Web composer Cmd+Z / Cmd+Shift+Z / Ctrl+Z / Ctrl+Y undo & redo across clear, chips, typing, and session isolation', () => {
  const mkEd = (id = '', html = '', scope = '') => {
    const dispatched = [], form = { requestSubmit() {}, querySelector: s => (s === '.v5-comp-editor' ? ed : null), querySelectorAll: s => (s === '.v5-comp-editor' ? [ed] : []) };
    const parseChips = () => [...html.matchAll(/<span([^>]*data-v5-chip-kind="([^"]+)"[^>]*)>(.*?)<\/span>/g)].map(m => {
      const kind = m[2], key = (m[1].match(/data-v5-chip-key="([^"]+)"/) || [])[1] || '', idx = (m[1].match(/data-v5-chip-idx="([^"]+)"/) || [])[1] || '0', full = m[0];
      return { nodeType: 1, tagName: 'SPAN', innerHTML: m[3], outerHTML: full, className: 'v5-inline-chip', dataset: { v5ChipKind: kind, v5ChipKey: key, v5ChipIdx: idx }, classList: { contains: c => c === 'v5-inline-chip' }, getAttribute: k => (k === 'data-v5-chip-kind' ? kind : k === 'data-v5-chip-key' ? key : k === 'data-v5-chip-idx' ? idx : null), setAttribute() {}, querySelector: s => (s.includes('att-rm') ? { dataset: { v5AttTarget: 'session' }, setAttribute() {} } : null), remove() { html = html.replace(full, ''); } };
    });
    const ed = {
      id, isContentEditable: true, dataset: { target: 'session', empty: html ? '0' : '1', ...(scope ? { v5Scope: scope } : {}) }, classList: { contains: c => c === 'v5-comp-editor' }, closest: s => (s === 'form' ? form : null),
      get innerHTML() { return html; }, set innerHTML(v) { html = String(v ?? ''); },
      get childNodes() { const ch = parseChips(); const plain = html.replace(/<span[^>]*data-v5-chip-kind="[^"]+"[^>]*>.*?<\/span>/g, ''); return plain ? [...ch, { nodeType: 3, nodeValue: plain, textContent: plain }] : ch; },
      get textContent() { return html.replace(/<[^>]+>/g, ''); },
      getAttribute: k => (k === 'contenteditable' ? 'true' : k === 'data-target' ? 'session' : k === 'data-v5-scope' ? (ed.dataset.v5Scope || null) : k === 'data-empty' ? ed.dataset.empty : null),
      setAttribute: (k, v) => { if (k === 'data-empty') ed.dataset.empty = v; },
      contains: n => n === ed, querySelectorAll: s => (s.includes('data-v5-chip-kind') ? parseChips() : []), querySelector: () => null,
      dispatchEvent: ev => { dispatched.push(ev.type); return true; }, _dispatched: dispatched, _form: form,
    };
    return ed;
  };
  const chipHtml = '<span class="attachment attachment-img v5-inline-chip" contenteditable="false" data-v5-chip-kind="att" data-v5-chip-key="att:0" data-v5-chip-idx="0"><button type="button" class="att-open" data-v5-att-preview="0">Image 1</button></span>';
  const ed1 = mkEd('v5-session-inp', `${chipHtml} explain this`, 'sess:a:1');
  clearLiveComposer(ed1._form, null, { atts: [{ name: 'pic.png', isImage: true }] });
  assert.equal(ed1.innerHTML, ''); assert.equal(ed1.dataset.empty, '1');
  const edOther = mkEd('v5-session-inp', '', 'sess:a:2');
  assert.equal(handleInlineComposerKeydown({ key: 'z', metaKey: true, target: edOther, preventDefault() {} }), false, 'Cmd+Z in Session B must NOT restore Session A draft');
  assert.equal(edOther.innerHTML, '');
  let restoredMeta = null;
  const ed1New = mkEd('v5-session-inp', '', 'sess:a:1');
  assert.equal(handleInlineComposerKeydown({ key: 'z', metaKey: true, target: ed1New, preventDefault() {} }, { onRestoreMeta: m => { restoredMeta = m; } }), true);
  assert.equal(ed1New.innerHTML, `${chipHtml} explain this`); assert.equal(ed1New.dataset.empty, '0'); assert.deepEqual(ed1New._dispatched, ['input']);
  assert.equal(restoredMeta?.atts?.[0]?.name, 'pic.png');
  assert.equal(handleInlineComposerKeydown({ key: 'Z', metaKey: true, shiftKey: true, target: ed1New, preventDefault() {} }), true);
  assert.equal(ed1New.innerHTML, ''); assert.equal(ed1New.dataset.empty, '1');

  const ed2 = mkEd('', chipHtml), origSel = globalThis.getSelection;
  globalThis.getSelection = () => ({ rangeCount: 1, getRangeAt: () => ({ startContainer: ed2, startOffset: 1, collapsed: true }) });
  try {
    let removed = null;
    assert.equal(handleInlineComposerKeydown({ key: 'Backspace', target: ed2, preventDefault() {} }, { onRemoveChip: info => { removed = info; } }), true);
    assert.deepEqual(removed, { kind: 'att', idx: 0, target: 'session' }); assert.equal(ed2.innerHTML, '');
    assert.equal(handleInlineComposerKeydown({ key: 'z', metaKey: true, target: ed2, preventDefault() {} }), true);
    assert.equal(ed2.innerHTML, chipHtml);
  } finally { globalThis.getSelection = origSel; }

  const ed3 = mkEd('', '');
  handleInlineComposerKeydown({ key: 'h', target: ed3, preventDefault() {} }); ed3.innerHTML = 'h';
  handleInlineComposerKeydown({ key: 'i', target: ed3, preventDefault() {} }); ed3.innerHTML = 'hi';
  handleInlineComposerKeydown({ key: 'Backspace', target: ed3, preventDefault() {} }); ed3.innerHTML = 'h';
  assert.equal(handleInlineComposerKeydown({ key: 'z', ctrlKey: true, target: ed3, preventDefault() {} }), true); assert.equal(ed3.innerHTML, 'hi');
  assert.equal(handleInlineComposerKeydown({ key: 'z', ctrlKey: true, target: ed3, preventDefault() {} }), true); assert.equal(ed3.innerHTML, '');
  assert.equal(handleInlineComposerKeydown({ key: 'y', ctrlKey: true, target: ed3, preventDefault() {} }), true); assert.equal(ed3.innerHTML, 'hi');
  assert.equal(handleInlineComposerKeydown({ key: 'y', ctrlKey: true, target: ed3, preventDefault() {} }), true); assert.equal(ed3.innerHTML, 'h');
});

test('createLocalOutbox persists FIFO entries, avoids duplicate concurrent flushes, and stops on failure', async () => {
  const mem = new Map();
  const storage = { getItem: k => mem.get(k) ?? null, setItem: (k, v) => mem.set(k, String(v)) };
  const ob = createLocalOutbox({ storageKey: 'test.outbox', storage });
  ob.enqueue({ id: 'a', client_msg_id: 'c1', scopeKey: 'project:hive', endpoint: '/api/tasks/1/message', payload: { text: 'First' }, text: 'First', at: 100 });
  ob.enqueue({ id: 'b', client_msg_id: 'c2', scopeKey: 'project:hive', endpoint: '/api/tasks/1/message', payload: { text: 'Second' }, text: 'Second', at: 200 });
  assert.equal(ob.list().length, 2);

  // Reload from same storage
  const ob2 = createLocalOutbox({ storageKey: 'test.outbox', storage });
  assert.deepEqual(ob2.list().map(x => x.client_msg_id), ['c1', 'c2']);

  // Failure on 2nd entry removes 1st, marks error on 2nd, stops pass
  let calls = [];
  const res1 = await ob2.flush(async e => {
    calls.push(e.client_msg_id);
    if (e.client_msg_id === 'c2') throw new Error('Hive answered 503');
  });
  assert.deepEqual(calls, ['c1', 'c2']);
  assert.equal(res1.sent, 1);
  assert.equal(res1.remaining, 1);
  assert.equal(ob2.list()[0].attempts, 1);
  assert.match(ob2.list()[0].lastError, /503/);

  // Concurrent flush deduplicates to a single in-flight call
  let release; const gate = new Promise(r => { release = r; });
  let slowCalls = 0;
  const p1 = ob2.flush(async () => { slowCalls++; await gate; });
  const p2 = ob2.flush(async () => { slowCalls++; });
  release();
  await Promise.all([p1, p2]);
  assert.equal(slowCalls, 1);
  assert.equal(ob2.list().length, 0);
  assert.equal(isTransientOutboxError(new Error('Hive answered 400')), false);
  assert.equal(isTransientOutboxError(new Error('Failed to fetch')), true);
});

test('Controller persists offline prompt across reload, hydrates timeline, flushes FIFO on online, and drops on Discard', async () => {
  const mem = new Map();
  const storage = { getItem: k => mem.get(k) ?? null, setItem: (k, v) => mem.set(k, String(v)) };
  const makeEnv = () => {
    let htmlNow = '';
    const rootListeners = new Map(), winListeners = new Map(), scScroll = { scrollTop: 420 };
    const fakeRoot = {
      id: 'v5-root', hidden: false,
      get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
      contains: () => false,
      querySelector: sel => (sel === '.v5-agent-scroll' ? scScroll : null),
      querySelectorAll: () => [],
      addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
    };
    const fakeWin = {
      addEventListener(t, fn) { (winListeners.get(t) || winListeners.set(t, []).get(t)).push(fn); },
      dispatch(t) { return Promise.all((winListeners.get(t) || []).map(fn => fn())); },
    };
    const fakeDoc = {
      body: { classList: { add() {}, remove() {} }, append() {} },
      activeElement: null, hidden: false,
      getElementById: id => (id === 'v5-root' ? fakeRoot : null),
      addEventListener() {}, querySelector: () => null,
    };
    return { fakeRoot, fakeWin, fakeDoc, rootListeners, scScroll, getHtml: () => htmlNow };
  };
  const now = 1_767_500_000_000;
  const tasks = [{ id: 801, agent_id: 80, project: 'hive', title: 'Outbox task', status: 'working', mode: 'direct', agent_role: 'worker', updated: now - 100 }];
  const byId = new Map(tasks.map(t => [t.id, t]));
  const st = { now, projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 80, lead_task_id: 801 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '', search: '' };
  try {
    // 1. Offline send persists into localStorage and renders offline queued badge + Retry/Discard
    const env1 = makeEnv();
    globalThis.document = env1.fakeDoc;
    let offline = true;
    const delivered = [];
    const ctl1 = createCalmRailV5Controller({
      storage, window: env1.fakeWin, document: env1.fakeDoc,
      api: async (url, body) => {
        if (url.endsWith('/message')) {
          if (offline) throw new Error('Connection to Hive Server dropped — try sending again.');
          delivered.push({ url, body });
          return { ok: true };
        }
        return { ok: true, prompts: [], log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl1.openProject('hive');
    const submitForm = async (listeners, text) => {
      const ed = { isContentEditable: true, getAttribute: k => (k === 'contenteditable' ? 'true' : null), setAttribute() {}, innerHTML: text, childNodes: [{ nodeType: 3, nodeValue: text }], querySelectorAll: () => [] };
      const form = { id: 'v5-session-composer', querySelector: s => (s === '.v5-comp-editor' ? ed : null), querySelectorAll: s => (s === '.v5-comp-editor' ? [ed] : []) };
      for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: form });
    };
    await submitForm(env1.rootListeners, 'Offline prompt one');
    await submitForm(env1.rootListeners, 'Offline prompt two');
    const stored = JSON.parse(storage.getItem('hive.outbox.v1') || '[]');
    assert.equal(stored.length, 2, 'Both failed offline prompts must persist in localStorage');
    assert.ok(env1.getHtml().includes('Offline prompt one') && env1.getHtml().includes('Queued offline — will retry'));
    assert.ok(env1.getHtml().includes('data-v5-outbox-retry') && env1.getHtml().includes('data-v5-outbox-drop'));

    // Fix A: Switching agentTaskFilter away from prompts resets .v5-agent-scroll.scrollTop = 0
    env1.scScroll.scrollTop = 350;
    for (const fn of env1.rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => (sel.includes('data-v5-atfilt') ? { dataset: { v5Atfilt: 'in_progress' } } : null) }, stopPropagation() {}, preventDefault() {} });
    }
    assert.equal(env1.scScroll.scrollTop, 0, 'Switching agentTaskFilter away from prompts must reset scrollTop to 0');

    // 2. Simulate page reload: fresh controller hydrates queued prompts immediately into Prompt Timeline
    const env2 = makeEnv();
    globalThis.document = env2.fakeDoc;
    const ctl2 = createCalmRailV5Controller({
      storage, window: env2.fakeWin, document: env2.fakeDoc,
      api: async (url, body) => {
        if (url.endsWith('/message')) {
          if (offline) throw new Error('Failed to fetch');
          delivered.push({ url, body });
          return { ok: true };
        }
        return { ok: true, prompts: [], log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl2.openProject('hive');
    assert.ok(env2.getHtml().includes('Offline prompt one') && env2.getHtml().includes('Offline prompt two'));
    assert.ok(env2.getHtml().includes('Queued offline — will retry'));

    // 3. Reconnect (`online` event) delivers FIFO with client_msg_id and clears localStorage
    offline = false;
    await env2.fakeWin.dispatch('online');
    assert.deepEqual(delivered.map(d => d.body.text), ['Offline prompt one', 'Offline prompt two']);
    assert.ok(delivered.every(d => Boolean(d.body.client_msg_id)), 'Delivered outbox entries must carry client_msg_id');
    assert.equal(JSON.parse(storage.getItem('hive.outbox.v1') || '[]').length, 0, 'Outbox must clear storage after delivery');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Visual Polish Fixes: legacy shell & ?legacy=1 purged, no Audit codebase button, truncated timeline runner label', () => {
  const idxHtml = readRepo('product-design/web/index.html');
  assert.match(idxHtml, /<style>html,body\{background:#0b0d12\}<\/style>/);
  assert.match(idxHtml, /<body class="v5-on">/);
  assert.ok(!idxHtml.includes('<main ') && !idxHtml.includes("get('legacy')==='1'"), 'Legacy <main> shell and ?legacy=1 toggle must be completely purged from index.html');
  assert.ok(!idxHtml.includes('id="audit-btn"') && !idxHtml.includes('Audit codebase'), 'Legacy Audit codebase button must be removed from index.html');

  const v5Css = readRepo('product-design/web/calm-rail-v5.css');
  assert.match(v5Css, /\.v5-tl-run-lbl\s*\{[^}]*max-width:150px;[^}]*overflow:hidden;[^}]*text-overflow:ellipsis/);
  const mob640 = v5Css.slice(v5Css.indexOf('@media (max-width:640px)'));
  assert.match(mob640, /\.v5-tl-run-lbl\s*\{\s*max-width:92px;\s*\}/);
});

test('Antigravity hover selector with shortcut hints for Send now vs Queue (Web + Mac)', async () => {
  assert.equal(getQueueShortcutLabel({ platform: 'MacIntel' }), '⌥↵');
  assert.equal(getQueueShortcutLabel({ platform: 'Win32' }), 'Alt+↵');
  assert.equal(getQueueShortcutLabel({ userAgent: 'Mozilla/5.0 (X11; Linux x86_64)' }), 'Alt+↵');

  const baseHtml = renderInlineComposerHtml({
    formId: 'v5-session-composer', inputId: 'v5-session-inp', target: 'session',
    placeholder: 'Message this agent…', draft: '', atts: [], fus: [], qs: [], els: [], cleanLabel: s => s, esc,
  });
  assert.ok(!baseHtml.includes('v5-send-menu') && !baseHtml.includes('data-v5-can-queue="1"'));

  const directQueueHtml = renderInlineComposerHtml({
    formId: 'v5-session-composer', inputId: 'v5-session-inp', target: 'session',
    placeholder: 'Message this agent…', canQueue: true, queueShortcut: '⌥↵',
    draft: '', atts: [], fus: [], qs: [], els: [], cleanLabel: s => s, esc,
  });
  assert.ok(directQueueHtml.includes('data-v5-can-queue="1"') && directQueueHtml.includes('v5-send-wrap') && directQueueHtml.includes('v5-send-menu'));
  assert.ok(directQueueHtml.includes('data-v5-send-mode="now"') && directQueueHtml.includes('>Send now<') && directQueueHtml.includes('>↵<'));
  assert.ok(directQueueHtml.includes('data-v5-send-mode="queue"') && directQueueHtml.includes('>Queue<') && directQueueHtml.includes('>⌥↵<'));

  const decorated = decorateSessionComposerQueueHtml(baseHtml, true, '⌥↵');
  assert.ok(decorated.includes('data-v5-can-queue="1"') && decorated.includes('data-v5-send-mode="queue"') && decorated.includes('>⌥↵<'));
  assert.equal(decorateSessionComposerQueueHtml(decorated, true, '⌥↵'), decorated, 'decorateSessionComposerQueueHtml must be idempotent');

  // Alt+Enter queues only when data-v5-can-queue="1"; plain Enter sends now
  const submits = [];
  const mkForm = canQueue => {
    const f = {
      dataset: canQueue ? { v5CanQueue: '1' } : {},
      getAttribute: k => (k === 'data-v5-can-queue' ? (f.dataset.v5CanQueue ?? null) : (k === 'data-v5-submit-mode' ? (f.dataset.v5SubmitMode ?? null) : null)),
      setAttribute: (k, v) => { if (k === 'data-v5-submit-mode') f.dataset.v5SubmitMode = v; },
      removeAttribute: k => { if (k === 'data-v5-submit-mode') delete f.dataset.v5SubmitMode; },
      requestSubmit() { submits.push({ queue: consumeComposerQueueMode(f) }); },
    };
    return f;
  };
  const qForm = mkForm(true), idleForm = mkForm(false);
  const mkEd = form => ({ classList: { contains: c => c === 'v5-comp-editor' }, closest: s => (s === 'form' ? form : null) });
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', altKey: true, target: mkEd(idleForm), preventDefault() {} }), false);
  assert.equal(submits.length, 0);
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', altKey: true, target: mkEd(qForm), preventDefault() {} }), true);
  assert.equal(handleInlineComposerKeydown({ key: 'Enter', altKey: false, target: mkEd(qForm), preventDefault() {} }), true);
  assert.deepEqual(submits, [{ queue: true }, { queue: false }]);

  // Clicking Send now / Queue menu rows triggers submit with matching mode
  let blurred = false;
  const clickMode = mode => handleSendModeClick({
    preventDefault() {}, stopPropagation() {},
    target: { closest: sel => (sel === '[data-v5-send-mode]' ? { dataset: { v5SendMode: mode }, closest: s => (s === 'form' ? qForm : null), blur() { blurred = true; } } : null) },
  });
  assert.equal(clickMode('queue'), true);
  assert.equal(blurred, true);
  assert.equal(clickMode('now'), true);
  assert.deepEqual(submits.slice(2), [{ queue: true }, { queue: false }]);

  // Controller end-to-end: working agent renders hover selector and posts queue:true on Queue mode
  let htmlNow = '';
  const rootListeners = new Map();
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const now = 1_767_500_000_000;
    const tasks = [{ id: 901, agent_id: 90, project: 'hive', title: 'Working task', status: 'working', mode: 'direct', agent_role: 'worker', updated: now - 50 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now, projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 90, lead_task_id: 901 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
    const sentBodies = [];
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => {
        if (url.endsWith('/message')) { sentBodies.push(body); return { ok: true, queued: Boolean(body?.queue) }; }
        return { ok: true, log: [], subagents: [], prompts: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    assert.ok(htmlNow.includes('data-v5-can-queue="1"') && htmlNow.includes('data-v5-send-mode="queue"') && htmlNow.includes('data-v5-send-mode="now"'));

    const submitWith = async (text, queue) => {
      const ed = { isContentEditable: true, getAttribute: k => (k === 'contenteditable' ? 'true' : null), setAttribute() {}, innerHTML: text, childNodes: [{ nodeType: 3, nodeValue: text }], querySelectorAll: () => [] };
      const form = {
        id: 'v5-session-composer',
        dataset: queue ? { v5SubmitMode: 'queue' } : {},
        getAttribute: k => (k === 'data-v5-submit-mode' ? (form.dataset.v5SubmitMode ?? null) : null),
        setAttribute: (k, v) => { if (k === 'data-v5-submit-mode') form.dataset.v5SubmitMode = v; },
        removeAttribute: k => { if (k === 'data-v5-submit-mode') delete form.dataset.v5SubmitMode; },
        querySelector: s => (s === '.v5-comp-editor' ? ed : null),
        querySelectorAll: s => (s === '.v5-comp-editor' ? [ed] : []),
      };
      for (const fn of rootListeners.get('submit') || []) await fn({ preventDefault() {}, target: form });
    };
    await submitWith('Run after turn', true);
    await submitWith('Steer right now', false);
    assert.equal(sentBodies[0]?.queue, true);
    assert.equal(sentBodies[0]?.text, 'Run after turn');
    assert.equal(sentBodies[1]?.queue, undefined);
    assert.equal(sentBodies[1]?.text, 'Steer right now');

    // Idle agent omits hover queue menu
    tasks[0].status = 'done';
    ctl.render(true);
    assert.ok(!htmlNow.includes('v5-send-menu') && !htmlNow.includes('data-v5-can-queue="1"'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }

  // CSS hover bridge + touch-mobile hiding + Mac SwiftUI hover selector verification
  const v5Css = readRepo('product-design/web/calm-rail-v5.css');
  assert.match(v5Css, /\.v5-send-menu::after\s*\{[^}]*top:100%/);
  assert.match(v5Css, /\.v5-send-wrap\[data-v5-can-queue="1"\]:hover \.v5-send-menu/);
  assert.match(v5Css, /@media \(hover:none\), \(pointer:coarse\)\s*\{\s*\.v5-send-menu\s*\{\s*display:none !important;\s*\}\s*\}/);

  const macBtn = readRepo('automation/desktop/mac/ComposerSendQueueButton.swift');
  const macComp = readRepo('automation/desktop/mac/Composer.swift');
  assert.ok(macBtn.includes('"Send now"') && macBtn.includes('"Queue"') && macBtn.includes('"↵"') && macBtn.includes('"⌥↵"') && macBtn.includes('.onHover') && macBtn.includes('closeGraceSeconds'));
  assert.ok(macComp.includes('ComposerSendQueueButton(') && !macComp.includes('Text("Queue")') && macComp.includes('queueSubmit: canQueueMessage ?'));
});
