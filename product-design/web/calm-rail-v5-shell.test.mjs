import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { renderRichOutcomeHtml, stripTrailingEndTurn, foldLogBlocks } from './chat.js';
import { devicesPageHtml, taskOutcomeWorkspaceHtml, resolveHiveTarget } from './panels.js';
import { canonicalProjectSlug, sessionRuntimeStatus, deriveProjects, sidebarRowMeta, deriveFolderProjects, renderCalmRailShellHtml, renderRightPanelHtml, renderContextMenuHtml, createCalmRailV5Controller, buildUnreadTaskQueue, createUnreadReviewSession, isEditableKeyTarget, unreadShortcutDelta, filterShortcutIndex, isReviewUnreadShortcut, isFocusComposerShortcut, isToggleRightPanelShortcut, firstUnreadTaskId, renderUnreadStepperHtml, isSubagentBackedWorking, waitingBlockerLabel, isTaskInProgress, isTaskNotStarted, countTaskFilterBuckets, sortDoneTasks, groupFollowUpThreads } from './calm-rail-v5.js';
import { buildProjectFileTree, isNonRepoArtifactPath, createRightPanelController, extractSessionMentionedFiles } from './calm-rail-v5-right-panel.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('Exact server done_count/unread_done_count in sidebar, 60-row task pagination (Show N more), and no-op 4s poll DOM skip', async () => {
  const now = 1_766_900_000_000;
  // 1. deriveProjects / deriveFolderProjects honor server done_count and unread_done_count when higher than capped task rows
  const tasks = [];
  for (let i = 1; i <= 145; i++) {
    const working = i <= 5;
    const unread = !working && i === 6;
    tasks.push({
      id: 1000 + i, agent_id: 10, project: 'hive', title: `Hive task ${i}`, session_title: 'Hive',
      status: working ? 'working' : 'done', mode: i === 1 ? 'direct' : 'checklist',
      updated: now - i * 60_000 - 10_000, reviewed_at: working || unread ? 0 : (now - i * 30_000),
    });
  }
  tasks.push(
    { id: 2001, agent_id: 20, project: 'capped-read', title: 'Recent read task', session_title: 'Capped', status: 'done', updated: now - 2000, reviewed_at: now - 1000 },
    { id: 3001, agent_id: 30, project: 'local-higher', title: 'Local done 1', session_title: 'Local', status: 'done', updated: now - 3000, reviewed_at: 0 },
    { id: 3002, agent_id: 30, project: 'local-higher', title: 'Local done 2', session_title: 'Local', status: 'done', updated: now - 4000, reviewed_at: now - 2000 },
  );
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [],
    projects: [
      { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1001, done_count: 412, unread_done_count: 7 },
      { slug: 'capped-read', name: 'Capped Read', path: '/Users/you/capped', has_folder: true, lead_agent_id: 20, lead_task_id: 2001, done_count: 383, unread_done_count: 0 },
      { slug: 'local-higher', name: 'Local Higher', path: '/Users/you/local', has_folder: true, lead_agent_id: 30, lead_task_id: 3001, done_count: 1, unread_done_count: 0 },
    ],
    tasks,
  };
  const allProjs = deriveProjects(st), folderProjs = deriveFolderProjects(st);
  const pHive = folderProjs.find(p => p.slug === 'hive');
  const pCapped = folderProjs.find(p => p.slug === 'capped-read');
  const pLocal = folderProjs.find(p => p.slug === 'local-higher');
  assert.deepEqual([pHive.done, pHive.unreadDone], [412, 7]);
  assert.deepEqual([pCapped.done, pCapped.unreadDone], [383, 0]);
  assert.deepEqual([pLocal.done, pLocal.unreadDone], [2, 1]);
  assert.deepEqual(sidebarRowMeta(pHive), { text: '7', dotCls: ' good', metaCls: ' v5-good' });
  assert.deepEqual(sidebarRowMeta(pCapped), { text: '', dotCls: '', metaCls: '' });
  const railHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'projects' }, projects: allProjs, views: [], market: [], esc });
  const railSlice = railHtml.slice(railHtml.indexOf('id="v5-rail"'), railHtml.indexOf('</aside>'));
  assert.ok(railSlice.includes('v5-meta v5-good">7</span>') && railSlice.includes('hive (7 unread, 1 running)') && !railSlice.includes('7 done'));
  assert.ok(!railSlice.includes('>383<') && !railSlice.includes('383 done'));

  // 2. Task list windowing (60 rows + Show N more), filter/route reset, and no-op DOM skip on identical 4s polls
  const rootListeners = new Map();
  let htmlNow = '', replaceCount = 0;
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; },
    set innerHTML(v) { htmlNow = v; replaceCount += 1; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const byId = new Map(tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [] }),
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '<div>Outcome</div>', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const countRows = () => (htmlNow.match(/data-v5-task="\d+"/g) || []).length;
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };

    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('data-v5-atfilt="prompts"') && htmlNow.includes('data-v5-atfilt="not_started"') && htmlNow.includes('data-v5-atfilt="in_progress"') && htmlNow.includes('data-v5-atfilt="done"') && !htmlNow.includes('data-v5-atfilt="unread"'));
    assert.ok(!htmlNow.includes('data-v5-atfilt="all"') && !htmlNow.includes('data-v5-atfilt="waiting"'));
    await clickAttr({ v5Atfilt: 'done' });
    assert.equal(countRows(), 60, 'Unified Done tab must cap rendered task rows at 60');
    assert.ok(htmlNow.includes('data-v5-more-tasks="1"') && htmlNow.includes('Show 80 more'), 'must show Show 80 more button for 140 done tasks');

    // 4s state poll with no visual delta must skip root.innerHTML write completely (both sync() and async session poll)
    const writesAfterOpen = replaceCount;
    st.now = now + 4000;
    ctl.sync();
    await new Promise(r => setTimeout(r, 0));
    ctl.render(false);
    assert.equal(replaceCount, writesAfterOpen, '4s state poll with identical shell HTML must skip root.innerHTML write');

    // Clicking Show 80 more reveals 120 rows and updates button to Show 20 more
    await clickAttr({ v5MoreTasks: '1' });
    assert.equal(countRows(), 120);
    assert.ok(htmlNow.includes('data-v5-more-tasks="1"') && htmlNow.includes('Show 20 more'));

    // Clicking Show 20 more reveals all 140 rows and hides pagination button
    await clickAttr({ v5MoreTasks: '1' });
    assert.equal(countRows(), 140);
    assert.ok(!htmlNow.includes('data-v5-more-tasks="1"'));

    // Switching task filter resets limit back to 60
    await clickAttr({ v5Atfilt: 'in_progress' });
    assert.equal(countRows(), 1);
    await clickAttr({ v5Atfilt: 'done' });
    assert.equal(countRows(), 60);
    assert.ok(htmlNow.includes('Show 80 more'));

    // Navigating to another project and back resets limit to 60 while keeping saved filter per project
    ctl.openProject('capped-read');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(countRows(), 1, 'capped-read defaults to Prompts timeline showing its 1 task row');
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(countRows(), 60, 'returning to hive restores its remembered Done tab');
    assert.ok(htmlNow.includes('Show 80 more'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Auto-link /app/<slug> & /api/tasks/:id/view, remove v5-deliv-bar & Machine Code, and load internal apps directly in Browser iframe', () => {
  const outcome = 'Built minimal explainer in `explainer/index.html`, live in Workspace and published at `/app/physics-sim-explainer` or /api/tasks/3526/view.';
  const mdHtml = renderRichOutcomeHtml(outcome, esc, { project: 'physics-sim', baseDir: '/Users/you/physics-sim' });
  assert.ok(mdHtml.includes('href="hive://app/physics-sim-explainer"'), 'backticked /app/<slug> must auto-link to hive://app/<slug>');
  assert.ok(mdHtml.includes('href="hive://task-view/3526"'), 'bare /api/tasks/:id/view must auto-link to hive://task-view/:id');
  assert.ok(mdHtml.includes('hive://file?path=explainer%2Findex.html'), 'explainer/index.html must auto-link to file viewer');

  const task = { id: 3526, title: 'Build minimal PhysicsSim explainer dashboard', status: 'done', project: 'physics-sim', agent_id: 628, has_view: true, outcome };
  const shell = renderCalmRailShellHtml({
    state: { tasks: [task], projects: [{ slug: 'physics-sim', name: 'PhysicsSim', path: '/tmp/q', has_folder: true, lead_agent_id: 628, lead_task_id: 3526 }], approvals: [], apps: [], now: 10000 },
    ui: { route: 'task', taskId: 3526 },
    taskOutcomeHtml: '<div class="task-ws"><h2 class="task-ws-title">Build minimal PhysicsSim explainer dashboard</h2><div class="md-rich">ok</div></div>',
    esc,
  });
  assert.ok(!shell.includes('v5-deliv-bar'), 'v5-deliv-bar must be completely removed');

  const internalPanel = renderRightPanelHtml({ open: true, tab: 'browser', browserState: { url: '/app/physics-sim-explainer' }, esc });
  assert.ok(internalPanel.includes('src="/app/physics-sim-explainer"') && !internalPanel.includes('/api/browser/proxy?url=%2Fapp%2F'), 'internal /app/ URLs must load directly without /api/browser/proxy');
  assert.ok(internalPanel.includes('title="Browser"') && internalPanel.includes('allow="fullscreen; autoplay"') && !internalPanel.includes('Machine Code') && !internalPanel.includes('Machine Browser') && !internalPanel.includes('data-v5-browser-mode'), 'removed Machine Code / Interactive toggle');

  const externalPanel = renderRightPanelHtml({ open: true, tab: 'browser', browserState: { url: 'https://example.com' }, esc });
  assert.ok(externalPanel.includes('src="/api/browser/proxy?url=https%3A%2F%2Fexample.com"'), 'external URLs must continue using /api/browser/proxy');

  let openedUrl = '';
  resolveHiveTarget('hive://app/physics-sim-explainer', { openBrowserUrl: u => { openedUrl = u; } });
  assert.equal(openedUrl, '/app/physics-sim-explainer');
  resolveHiveTarget('hive://task-view/3526', { openBrowserUrl: u => { openedUrl = u; } });
  assert.equal(openedUrl, '/api/tasks/3526/view');
});

test('Right panel fullscreen, drag-resize, video/audio playback, Changes tab, inline find/quote, mentioned files, and auto-hidden console error badge', async () => {
  // 1. Fullscreen toggle & reset on close + drag-resize handle
  const rp = createRightPanelController({
    api: async url => {
      if (url.includes('/changes?file=')) return { ok: true, is_git: true, diff: '@@ -1,1 +1,2 @@\n-old line\n+new line\n' };
      if (url.includes('/changes')) return { ok: true, is_git: true, branch: 'main', files: [{ path: 'src/app.js', status: 'modified', added: 1, removed: 1 }] };
      return { files: [] };
    },
    getProjectSlug: () => 'hive',
    getSessionTasks: () => [{ outcome: 'Updated `README.md` and `src/app.js`.' }],
    onQuote: q => { quotes.push(q); return true; },
    onRender: () => {},
  });
  const quotes = [];
  rp.setOpen(true, 'browser');
  assert.equal(rp.isFullscreen(), false);
  await rp.handleClick({ target: { closest: sel => sel.includes('data-v5-rpanel-full') ? { dataset: { v5RpanelFull: '1' } } : null } });
  assert.equal(rp.isFullscreen(), true);
  const fullHtml = renderRightPanelHtml({ ...rp.getRenderProps(), esc });
  assert.ok(fullHtml.includes('is-fullscreen') && fullHtml.includes('v5-rp-full') && fullHtml.includes('data-v5-rpanel-full="1"') && fullHtml.includes('data-v5-rp-resizer="1"'));
  rp.setOpen(false);
  assert.equal(rp.isFullscreen(), false, 'closing panel must reset fullscreen');

  // 2. Auto-hidden console error badge (hidden at 0 errors, shown & clears on click)
  rp.setOpen(true, 'browser');
  rp.navigateBrowser('https://example.com');
  assert.ok(!renderRightPanelHtml({ ...rp.getRenderProps(), esc }).includes('v5-console-err-pill'), 'console badge must stay hidden when 0 errors');
  rp.handleMessage({ data: { type: 'hive-console-error', message: 'TypeError: boom' } });
  assert.ok(renderRightPanelHtml({ ...rp.getRenderProps(), esc }).includes('Send 1 error'));
  await rp.handleClick({ target: { closest: sel => sel.includes('data-v5-send-console-errors') ? { dataset: { v5SendConsoleErrors: '1' } } : null } });
  assert.ok(quotes.some(q => q.includes('TypeError: boom')));
  assert.ok(!renderRightPanelHtml({ ...rp.getRenderProps(), esc }).includes('v5-console-err-pill'));

  // 3. Video & Audio playback in Files pane
  const vidHtml = renderRightPanelHtml({ open: true, tab: 'files', fileState: { path: '/tmp/demo.mp4', data: { path: '/tmp/demo.mp4', name: 'demo.mp4', kind: 'video', raw_url: '/api/file-preview?path=%2Ftmp%2Fdemo.mp4&raw=1' } }, esc });
  assert.ok(vidHtml.includes('<video class="v5-rp-video"') && vidHtml.includes('playsinline') && vidHtml.includes('preload="metadata"'));
  const audHtml = renderRightPanelHtml({ open: true, tab: 'files', fileState: { path: '/tmp/clip.mp3', data: { path: '/tmp/clip.mp3', name: 'clip.mp3', kind: 'audio', raw_url: '/api/file-preview?path=%2Ftmp%2Fclip.mp3&raw=1' } }, esc });
  assert.ok(audHtml.includes('<audio class="v5-rp-audio"') && audHtml.includes('preload="metadata"'));

  // 4. In-file find & line quote + Project files with git change badges (no Mentioned/Artifacts section)
  assert.deepEqual(extractSessionMentionedFiles([{ outcome: 'Check README.md and src/app.js' }]).map(f => f.name), ['README.md', 'app.js']);
  const codeHtml = renderRightPanelHtml({ open: true, tab: 'files', fileFindOpen: true, fileFindQuery: 'needle', fileState: { path: '/repo/a.js', data: { path: '/repo/a.js', name: 'a.js', kind: 'code', content: 'alpha\nneedle here\nomega' } }, esc });
  assert.ok(codeHtml.includes('id="v5-file-find-inp"') && codeHtml.includes('1 line') && codeHtml.includes('is-match') && codeHtml.includes('data-v5-quote-line="2"'));
  const filesGitHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'hive', mentionedFiles: [{ path: 'README.md', relPath: 'README.md', name: 'README.md', size: 0 }], projectFiles: [{ path: 'src/app.js', relPath: 'src/app.js', name: 'app.js', gitStatus: 'modified', added: 3, removed: 1 }], esc });
  assert.ok(!filesGitHtml.includes('Mentioned in session') && !filesGitHtml.includes('Artifacts') && filesGitHtml.includes('Changed since last commit') && filesGitHtml.includes('+3') && filesGitHtml.includes('-1'));

  // 5. Full-file inline diff via openDiffTab + line quote (no separate Review Changes tab)
  rp.openDiffTab('src/app.js', { project: 'hive', inlineDiff: '@@ -1,1 +1,2 @@\n-old line\n+new line\n' });
  await new Promise(r => setTimeout(r, 0));
  const chDiffHtml = renderRightPanelHtml({ ...rp.getRenderProps(), esc });
  assert.ok(chDiffHtml.includes('v5-diff-add') && chDiffHtml.includes('v5-diff-del') && chDiffHtml.includes('new line') && !chDiffHtml.includes('Review Changes'));
  await rp.handleClick({ target: { closest: sel => sel.includes('data-v5-quote-path') ? { dataset: { v5QuotePath: 'src/app.js', v5QuoteLine: '1', v5QuoteText: 'new line' } } : null } });
  assert.ok(quotes.some(q => q.includes('`src/app.js:1` new line')));

  // 6. Zero forbidden legacy strings in owned Web right-panel sources
  const webDir = import.meta.dirname;
  for (const file of ['calm-rail-v5-right-panel.js', 'calm-rail-v5.js']) {
    const src = fs.readFileSync(path.join(webDir, file), 'utf8');
    assert.ok(!/Machine Code|Open MachineBrowser|machine-render|InteractiveDeliverablesBar|v5-deliv-bar|renderInteractiveDeliverablesHtml|extractInteractiveDeliverables/.test(src), `${file} must not contain removed legacy symbols`);
  }
});

test('Sidebar vs header isCloud parity on external Mac checklist sessions + unified project naming', () => {
  const now = 1_767_000_000_000;
  // 1. Explicit execution_target takes precedence, session_is_external is recognized, and checklist working task of an external Mac session never falls through to vmConnected/Cloud
  assert.deepEqual(sessionRuntimeStatus({ id: 1, status: 'working', execution_target: 'mac' }, [], { vmConnected: true }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 2, status: 'working', execution_target: 'windows' }, [], { vmConnected: true }), { label: 'Running on Windows', location: 'Windows', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 3, status: 'working', execution_target: 'vm' }, [{ id: 4, mode: 'external', status: 'done' }], { vmConnected: true }), { label: 'Running in Cloud', location: 'Cloud', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 5, status: 'working', mode: 'checklist', session_is_external: true, device: 'MacBook Pro' }, [], { vmConnected: true }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  const ckWorking = { id: 10, agent_id: 42, project: '/Users/you/hive', title: 'Checklist subtask', session_title: 'Divergent Agent Title', status: 'working', mode: 'checklist', device: '', updated: now - 500 };
  const extRoot = { id: 9, agent_id: 42, project: 'hive', title: 'External root', session_title: 'Divergent Agent Title', status: 'done', mode: 'external', agent_role: 'external', agent_name: 'claude:42', device: "Owner's MacBook", updated: now - 2000 };
  const rtMixed = sessionRuntimeStatus(ckWorking, [ckWorking, extRoot], { vmConnected: true });
  assert.deepEqual(rtMixed, { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });

  // 2. Folder-backed project canonicalization & sidebar/header runtime + naming parity
  const projects = [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', vm_path: '/opt/hive', has_folder: true, lead_agent_id: 42, lead_task_id: 9 }];
  assert.equal(canonicalProjectSlug('/Users/you/hive', projects), 'hive');
  assert.equal(canonicalProjectSlug('/opt/hive/', projects), 'hive');
  assert.equal(canonicalProjectSlug('/Users/you/hive/product-design/web', projects), 'hive');
  assert.equal(canonicalProjectSlug('folder:/Users/you/hive', projects), 'hive');
  assert.equal(canonicalProjectSlug('~/hive', projects), 'hive');

  const st = {
    now, projects: [...projects, { slug: '/Users/you/hive', path: '/Users/you/hive' }],
    tasks: [ckWorking, extRoot, { id: 11, agent_id: 99, project: '', title: 'Solo chat', session_title: 'Solo Brainstorm', status: 'idle', mode: 'direct', updated: now - 3000 }],
    nodes: [{ kind: 'vm', seen: now - 1000 }], approvals: [], apps: [], always_on_agents: [], objects: [],
  };
  const derived = deriveProjects(st);
  assert.equal(derived.filter(p => p.hasFolder).length, 1, 'duplicate raw folder-path project must fold into canonical slug');
  const html = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', railTab: 'projects' }, projects: derived, views: [], market: [], esc });
  const railSlice = html.slice(html.indexOf('id="v5-rail"'), html.indexOf('</aside>'));
  const mainSlice = html.slice(html.indexOf('id="v5-main"'));
  assert.ok(railSlice.includes('data-v5-proj="hive"') && railSlice.includes('title="hive (Mac,') && railSlice.includes('v5-rail-loc') && !railSlice.includes('(Cloud'), 'sidebar project row renders Mac/Cloud device icon and keeps local Mac runtime in tooltip');
  assert.ok(mainSlice.includes('data-v5-runtime="Mac"') && mainSlice.includes('title="Running on Mac"') && mainSlice.includes('data-v5-runtime-menu="1"') && !mainSlice.includes('v5-rt-badge'), 'v2 header renders quiet clickable muted runtime subtitle (no green/heavy runtime pill)');
  const hiveSubBar = mainSlice.slice(mainSlice.indexOf('class="v5-sub-bar"'), mainSlice.indexOf('class="v5-agent-wrap"'));
  assert.ok(hiveSubBar.includes('data-v5-atfilt="prompts"') && !hiveSubBar.includes('<span class="v5-hdr-title"') && !mainSlice.includes('v5-grp-hd') && !mainSlice.includes('<h1 class="v5-h1">') && !mainSlice.includes('v5-sess-meta') && !mainSlice.includes('Divergent Agent Title'), 'folder-backed named project merges filter tabs into sticky header without redundant project title or duplicate scrolling bar');
  assert.ok(!mainSlice.includes('data-v5-add-proj-owner') && !mainSlice.includes('Your tasks') && !mainSlice.includes('Owner tasks') && mainSlice.includes('data-v5-atfilt="done"'), 'named project lead page must omit Your tasks/Owner tasks and + Your task control');
  const emptyProjSt = { ...st, projects: [{ slug: 'emptyproj', name: 'Empty Project', path: '/Users/you/emptyproj', has_folder: true }], tasks: [] };
  const emptyProjHtml = renderCalmRailShellHtml({ state: emptyProjSt, ui: { route: 'agent', projectSlug: 'emptyproj', agentTab: 'tasks', railTab: 'projects' }, projects: deriveProjects(emptyProjSt), views: [], market: [], esc });
  const emptyMainSlice = emptyProjHtml.slice(emptyProjHtml.indexOf('id="v5-main"'));
  assert.ok(emptyMainSlice.includes('<span class="v5-hdr-title" title="emptyproj">emptyproj</span>') && !emptyMainSlice.includes('<h1 class="v5-h1">') && !emptyMainSlice.includes('Lead agent') && emptyMainSlice.includes('Agent tasks') && !emptyMainSlice.includes('data-v5-add-proj-owner') && !emptyMainSlice.includes('Your tasks') && !emptyMainSlice.includes('Owner tasks'), 'empty named project lead page must omit redundant H1, Lead agent subtitle, and Your tasks');
  const soloHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', agentKey: 'a:99', agentTab: 'tasks' }, projects: derived, views: [], market: [], esc });
  assert.ok(soloHtml.includes('<span class="v5-hdr-title" title="Solo Brainstorm">Solo Brainstorm</span>'), 'standalone sessions must display agent.title in minimal 48px header');
});

test('One-click Mark all read + Transfer to Cloud live progress indicator and state transition', async () => {
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '', resolveTransfer = null;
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
    const now = 1_767_100_000_000;
    const tasks = [
      { id: 501, agent_id: 50, project: 'hive', title: 'Active external task', session_title: 'Hive', status: 'working', mode: 'external', agent_role: 'external', agent_name: 'claude:50', device: 'This Mac', updated: now - 500, reviewed_at: 0 },
      { id: 502, agent_id: 50, project: 'hive', title: 'Unread done 1', session_title: 'Hive', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:50', updated: now - 1000, reviewed_at: 0 },
      { id: 503, agent_id: 50, project: 'hive', title: 'Unread done 2', session_title: 'Hive', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:50', updated: now - 2000, reviewed_at: 0 },
    ];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now, projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 50, lead_task_id: 501, done_count: 2, unread_done_count: 2 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => {
        apiCalls.push({ url, body, method });
        if (url.includes('/transfer')) return new Promise(res => { resolveTransfer = res; });
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };

    ctl.openProject('hive');
    assert.ok(htmlNow.includes('data-v5-mark-all-read="1"') && htmlNow.includes('Mark all read'));
    assert.ok(!htmlNow.includes('data-v5-atfilt="unread"') && htmlNow.includes('data-v5-atfilt="done"') && htmlNow.includes('<span>Done</span><span class="v5-fbtn-unread" aria-label="2 unread">2</span>') && !htmlNow.includes('v5-fbtn-unread"><span class="v5-dot'), 'project view with unread done tasks must expose Done with unread-only count and zero green dot');
    assert.ok(htmlNow.includes('data-v5-atfilt="not_started"') && htmlNow.includes('data-v5-atfilt="in_progress"') && htmlNow.includes('data-v5-atfilt="done"'));
    assert.ok(!htmlNow.includes('data-v5-atfilt="all"') && !htmlNow.includes('data-v5-atfilt="waiting"'), 'filter bar must omit All and Waiting tabs');
    assert.ok(htmlNow.includes('data-v5-task="502" title="Unread done 1"><span class="v5-trunc">Unread done 1</span>') && !htmlNow.includes('class="v5-st'), 'task rows must start cleanly with title and omit leading status/check icons');
    // Full-canvas Task Detail composer draft must stay strictly isolated from main project page composer
    for (const fn of rootListeners.get('input') || []) fn({ target: { id: 'v5-session-inp', value: 'Main project draft' } });
    await clickAttr({ v5Task: '502' });
    assert.ok(htmlNow.includes('id="v5-task-canvas"') && !htmlNow.includes('id="v5-task-overlay"'), 'clicking task must open Option A full-canvas Task Detail');
    assert.ok(!htmlNow.slice(htmlNow.indexOf('id="v5-task-canvas"')).includes('Main project draft'), 'opening task detail must NOT copy project page draft into task textbox');
    for (const fn of rootListeners.get('input') || []) fn({ target: { id: 'v5-session-inp', value: 'Task 502 reply draft' } });
    await clickAttr({ v5CloseTaskOverlay: 'btn' });
    assert.ok(htmlNow.includes('>Main project draft</div>') && !htmlNow.includes('Task 502 reply draft'), 'closing task detail must preserve project page draft without leaking task draft');
    await clickAttr({ v5Task: '502' });
    assert.ok(htmlNow.slice(htmlNow.indexOf('id="v5-task-canvas"')).includes('>Task 502 reply draft</div>'), 'reopening task detail must restore its own per-task draft');
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => ({ value: 'Task 502 reply draft' }) } });
    }
    await clickAttr({ v5CloseTaskOverlay: 'btn' });
    assert.ok(htmlNow.includes('>Main project draft</div>'), 'sending from task detail must NOT clear the main project page draft');
    await clickAttr({ v5Atfilt: 'done' });
    assert.ok(htmlNow.includes('data-v5-task="502"') && htmlNow.includes('data-v5-task="503"') && !htmlNow.includes('data-v5-task="501"'), 'Done filter must show completed tasks');
    await clickAttr({ v5MarkAllRead: '1', v5MarProj: 'hive', v5MarAgent: '50' });
    const marCall = apiCalls.find(c => c.url === '/api/tasks/mark-all-read');
    assert.ok(marCall && marCall.body.project === 'hive' && marCall.body.agent_id === 50);
    assert.ok(tasks[1].reviewed_at >= tasks[1].updated && tasks[2].reviewed_at >= tasks[2].updated && st.projects[0].unread_done_count === 0);
    assert.ok(!htmlNow.includes('data-v5-mark-all-read="1"') && htmlNow.includes('<span>Done</span></button>') && !htmlNow.includes('v5-fbtn-unread') && htmlNow.includes('is-read'), 'Mark all read must clear unread state in-place inside unified Done tab without disappearing tasks');
    await clickAttr({ v5Atfilt: 'in_progress' });

    // Transfer to Cloud shows in-flight spinner + disabled button, blocks double-clicks, and transitions to Cloud on completion
    const txPromise = clickAttr({ v5Transfer: '501', v5Target: 'hive' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('Transferring to Cloud…') && htmlNow.includes('class="spin"') && htmlNow.includes('disabled aria-busy="true"') && htmlNow.includes('v5-tx-banner'));
    await clickAttr({ v5Transfer: '501', v5Target: 'hive' });
    assert.equal(apiCalls.filter(c => c.url.includes('/transfer')).length, 1, 'in-flight transfer must ignore duplicate clicks');
    resolveTransfer({ ok: true, agent_id: 50, task_id: 501, message: 'Moved to Cloud VM.' });
    await txPromise;
    assert.ok(!htmlNow.includes('Transferring to Cloud…') && htmlNow.includes('data-v5-runtime="Cloud"') && htmlNow.includes('Running in Cloud') && !htmlNow.includes('data-v5-transfer='));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Right-panel Files collapsible folder tree: buildProjectFileTree, smart-expand, filter auto-expand, and controller toggle', async () => {
  const files = [
    { path: '/repo/README.md', rel_path: 'README.md', size: 512 },
    { path: '/repo/src/app.js', rel_path: 'src/app.js', size: 1200 },
    { path: '/repo/src/nested/util.js', rel_path: 'src/nested/util.js', size: 300 },
    { path: '/repo/src/README.md', rel_path: 'src/README.md', size: 200 },
    { path: '/repo/docs/guide.md', rel_path: 'docs/guide.md', size: 800 },
  ];
  const tree = buildProjectFileTree(files);
  assert.equal(tree.fileCount, 5);
  assert.deepEqual(tree.dirs.map(d => [d.name, d.fileCount]), [['docs', 1], ['src', 3]]);
  assert.deepEqual(tree.files.map(f => f.name), ['README.md']);
  assert.deepEqual(tree.dirs[1].files.map(f => f.name), ['README.md', 'app.js']);
  assert.deepEqual(tree.dirs[1].dirs.map(d => [d.path, d.fileCount]), [['src/nested', 1]]);

  // Smart-expanded when <= 12 files
  const smallHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: files, esc });
  assert.ok(smallHtml.includes('data-v5-dir-toggle="src"') && smallHtml.includes('aria-expanded="true"') && smallHtml.includes('data-v5-open-file="/repo/src/nested/util.js"'));

  // Default collapsed when > 12 files, auto-expanded when fileFilter is non-empty
  const manyFiles = Array.from({ length: 15 }, (_, i) => ({ path: `/repo/pkg/file-${i}.js`, rel_path: `pkg/file-${i}.js`, size: 100 }));
  const collapsedHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: manyFiles, esc });
  assert.ok(collapsedHtml.includes('data-v5-dir-toggle="pkg"') && collapsedHtml.includes('aria-expanded="false"') && !collapsedHtml.includes('file-0.js'));
  const filteredHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: manyFiles, fileFilter: 'file-3', esc });
  assert.ok(filteredHtml.includes('data-v5-dir-toggle="pkg"') && filteredHtml.includes('aria-expanded="true"') && filteredHtml.includes('data-v5-open-file="/repo/pkg/file-3.js"'));

  // Right-panel controller toggles & persists folder collapse/expand state
  let renders = 0;
  const rp = createRightPanelController({
    api: async () => ({ files: manyFiles }),
    getProjectSlug: () => 'repo',
    onRender: () => { renders += 1; },
  });
  rp.setOpen(true, 'files');
  await new Promise(r => setTimeout(r, 0));
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), undefined);
  await rp.handleClick({ target: { closest: () => ({ dataset: { v5DirToggle: 'pkg' } }) } });
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), true);
  const expandedHtml = renderRightPanelHtml({ ...rp.getRenderProps(), esc });
  assert.ok(expandedHtml.includes('aria-expanded="true"') && expandedHtml.includes('file-0.js'));
  await rp.handleClick({ target: { closest: () => ({ dataset: { v5DirToggle: 'pkg' } }) } });
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), false);
  assert.ok(renders >= 3);
});

test('Logs view strips trailing/standalone end_turn JSON, raw JSON blobs, internal UI chrome, and duplicate bubbles', () => {
  assert.equal(stripTrailingEndTurn('Summary text\n```json\n{"done":true,"outcome":"ok"}\n```'), 'Summary text');
  assert.equal(stripTrailingEndTurn('{"done":true,"outcome":"ok"}'), '');
  assert.equal(stripTrailingEndTurn('{"tool":"end_turn","arguments":{"done":true}}'), '');
  assert.equal(stripTrailingEndTurn('{"ok":true}'), '{"ok":true}');

  const STEPS = new Set(['tool-item', 'tool', 'gate', 'command', 'subagent', 'files', 'progress']);
  const rows = [
    { id: 1, who: 'owner', text: 'Run checks' },
    { id: 2, who: 'agent', text: 'Running checks now.\n{"done":false,"need":""}' },
    { id: 3, who: 'ui', text: '<div class="v5-shell">chrome</div>' },
    { id: 4, who: 'agent', text: '{"status":"ok","step":2}' },
    { id: 5, who: 'tool-item', text: '{"id":"t1","tool":"end_turn","arguments":{"done":true}}' },
    { id: 6, who: 'tool-item', text: '{"id":"t2","tool":"run_command","arguments":{"command":"npm test"}}' },
    { id: 7, who: 'done', text: 'Running checks now.' },
    { id: 8, who: 'agent', text: '<!doctype html><html><body>raw</body></html>' },
    { id: 9, who: 'agent', text: '<!-- hidden comment only -->' },
    { id: 10, who: 'agent', text: 'All tests passed!\n```json\n{"done":true}\n```' },
    { id: 11, who: 'orchestrator', text: 'Internal orchestrator control message' },
    { id: 12, who: 'hive', text: 'Hive runtime status notice' },
  ];
  const folded = foldLogBlocks(rows, { steps: STEPS, repTaskId: 77 });
  assert.deepEqual(folded.map(b => b.steps ? ['steps', b.steps.map(s => s.label)] : [b.who, b.text]), [
    ['owner', 'Run checks'],
    ['agent', 'Running checks now.'],
    ['steps', ['$ npm test']],
    ['agent', 'All tests passed!'],
    ['hive', 'Hive runtime status notice'],
  ]);
  const indexSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  assert.ok(indexSrc.includes('message(b, null, Boolean(repTask?.id))'), 'V5 session Logs must pass inSession=true so legacy !chat task-tag buttons never render');
});

test('Legacy Life Coach, Always-On, Orchestrator, catchup.html & owner-task surfaces removed while keeping Knowledge Base, Add-ons, Autopilot/MDM, and Voice intact', () => {
  const webDir = import.meta.dirname;
  assert.ok(!fs.existsSync(path.join(webDir, 'planner.html')) && !fs.existsSync(path.join(webDir, 'life-os.html')) && !fs.existsSync(path.join(webDir, 'catchup.html')));
  const devHtml = devicesPageHtml({ state: { nodes: [], rules: [] }, settingsTab: 'voice', voiceStatus: { vm_installed: true, settings: { run_on: 'auto', auto_paste: true } }, ttsStatus: { vm_installed: true }, accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(!devHtml.includes('Life Coach') && devHtml.includes('Parakeet dictation') && devHtml.includes('Kokoro TTS') && devHtml.includes('tab=transcripts'));
  const stWait = { now: Date.now(), tasks: [{ id: 1, agent_id: 10, status: 'needs', project: 'hive', title: 'Approve deploy' }, { id: 2, assignee: 'owner', status: 'open', project: 'hive', title: 'Legacy owner row' }], approvals: [], apps: [], projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }], objects: [] };
  const homeHtml = renderCalmRailShellHtml({ state: stWait, ui: { route: 'home' }, projects: deriveProjects(stWait), views: [], market: [], esc });
  const railFoot = homeHtml.slice(homeHtml.indexOf('class="v5-foot'), homeHtml.indexOf('</aside>'));
  assert.ok(!homeHtml.includes('Life Coach') && !homeHtml.includes('Your day') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks') && homeHtml.includes('Approve deploy') && !homeHtml.includes('Legacy owner row') && homeHtml.includes('Waiting on you') && homeHtml.includes('id="v5-home-composer"') && !railFoot.includes('Always-On') && !railFoot.includes('Knowledge') && railFoot.includes('Settings') && homeHtml.includes('Add-ons') && !homeHtml.includes('data-v5-route="chat"') && !homeHtml.includes('data-v5-route="work"') && !homeHtml.includes('data-v5-route="objects"'));
  const advHtml = devicesPageHtml({ state: { nodes: [], rules: [] }, settingsTab: 'advanced', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(!advHtml.includes('Always-On Monitors') && !advHtml.includes('openAlwaysOnRoute'), 'Always-On Monitors must be removed from Settings Advanced tab');
  assert.ok(advHtml.includes('Autopilot &amp; Device Management') && advHtml.includes("openSettingsSubView('autopilot'"), 'Autopilot / MDM must remain accessible inline from Settings Advanced tab');
  assert.ok(/data-v5-route="home"[^>]*>[\s\S]*?<span>Home<\/span><span class="v5-meta">1<\/span><\/button>/.test(homeHtml), 'Home sidebar badge must match canonical sidebar waiting count');
  const projHtml = renderCalmRailShellHtml({ state: stWait, ui: { route: 'agent', projectSlug: 'hive' }, projects: deriveProjects(stWait), views: [], market: [], esc });
  assert.ok(!projHtml.includes('Your tasks') && !projHtml.includes('Owner tasks') && !projHtml.includes('Legacy owner row'), 'Project view must never render Your tasks or Owner tasks');
});

test('Empty project right-click context menu renders actionable items, archives via API, and deriveProjects excludes archived projects', async () => {
  const now = 1_767_200_000_000;
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [
      { slug: 'empty-proj', name: 'Empty Project', path: '/Users/you/empty-proj', has_folder: true },
      { slug: 'no-path-proj', name: 'No Path Project', has_folder: true },
      { slug: 'old-proj', name: 'Old Project', path: '/Users/you/old-proj', has_folder: true, status: 'archived' },
    ],
    tasks: [
      { id: 701, agent_id: 70, project: 'old-proj', title: 'Archived task', status: 'done', updated: now - 5000 },
    ],
  };

  // 1. deriveProjects excludes archived projects even if historical tasks remain
  const derived = deriveProjects(st);
  assert.ok(derived.some(p => p.slug === 'empty-proj') && derived.some(p => p.slug === 'no-path-proj'));
  assert.ok(!derived.some(p => p.slug === 'old-proj'), 'deriveProjects must exclude projects with status: archived');

  // 2. Controller right-click on 0-task project renders Open project, Copy folder path, Archive project… (never dead label) and archive-project posts to /api/projects/<encoded>/archive
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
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
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => { apiCalls.push({ url, body, method }); return { ok: true, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });

    // Right-click 0-task project with path
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'empty-proj' } }) } });
    }
    assert.ok(htmlNow.includes('data-v5-ctx-act="open-project"') && htmlNow.includes('Open project'));
    assert.ok(htmlNow.includes('data-v5-ctx-act="copy-path"') && htmlNow.includes('Copy folder path'));
    assert.ok(htmlNow.includes('data-v5-ctx-act="archive-project"') && htmlNow.includes('Archive project…'));
    assert.ok(!htmlNow.includes('No active session yet'));

    // Click open-project navigates into project, then right-click + click archive-project posts archive API and returns Home
    for (const fn of rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => sel.includes('data-v5-ctx-act') ? { dataset: { v5CtxAct: 'open-project' } } : null } });
    }
    assert.ok(htmlNow.includes('No active session for this folder yet') && htmlNow.includes('Start from Home') && !htmlNow.includes('v5-lead-start-composer'));

    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'empty-proj' } }) } });
    }
    for (const fn of rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => sel.includes('data-v5-ctx-act') ? { dataset: { v5CtxAct: 'archive-project' } } : null } });
    }
    assert.ok(apiCalls.some(c => c.url === '/api/projects/empty-proj/archive' && c.body?.slug === 'empty-proj'), 'archive-project must call POST /api/projects/<encoded>/archive with { slug }');
    assert.ok(htmlNow.includes('id="v5-home-composer"') && !htmlNow.includes('Active tasks'), 'archiving currently viewed project must navigate back to Home');

    // Right-click 0-task project without path omits Copy folder path but keeps Open project and Archive project…
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'no-path-proj' } }) } });
    }
    assert.ok(htmlNow.includes('data-v5-ctx-act="open-project"') && htmlNow.includes('data-v5-ctx-act="archive-project"'));
    assert.ok(!htmlNow.includes('data-v5-ctx-act="copy-path"') && !htmlNow.includes('No active session yet'));
    ctl.render(true);
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Empty project clean fallback (named + general, zero separate start composer) and Home Ready to review section (cap, disclosure, 1-click Mark all read, auto-hide when empty)', async () => {
  const now = 1_767_400_000_000;
  const projects = [
    { slug: 'empty-app', name: 'Empty App', path: '/Users/you/empty-app', has_folder: true, unread_done_count: 0 },
    { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, done_count: 8, unread_done_count: 7 },
  ];
  // 1. Empty named project (route === 'agent' && !agent && namedSlug) AND general/empty project (route === 'project') omit separate start composer and show clean fallback + Start from Home
  const emptySt = { now, projects, tasks: [], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const derivedEmpty = deriveProjects(emptySt);
  const emptyNamedHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'agent', projectSlug: 'empty-app' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(!emptyNamedHtml.includes('v5-lead-start-composer') && !emptyNamedHtml.includes('v5-lead-start-inp') && emptyNamedHtml.includes('No active session for this folder yet') && emptyNamedHtml.includes('data-v5-route="home"') && emptyNamedHtml.includes('>Start from Home</button>'), 'empty named project must show clean fallback without separate start composer');
  const generalProjHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'project', projectSlug: '' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(!generalProjHtml.includes('v5-lead-start-composer') && !generalProjHtml.includes('v5-lead-start-inp') && generalProjHtml.includes('No active session for this folder yet') && generalProjHtml.includes('data-v5-route="home"') && generalProjHtml.includes('>Start from Home</button>'), 'general/empty route === project must show clean fallback without separate start composer');

  // 2. Home Ready to review auto-hides completely when no unread completed agent tasks exist (zero 0-count chrome)
  const emptyHomeHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'home' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(!emptyHomeHtml.includes('Ready to review') && !emptyHomeHtml.includes('data-v5-mark-all-read="all"') && !emptyHomeHtml.includes('Active tasks') && !emptyHomeHtml.includes('Your tasks'));

  // 3. Home Ready to review shows unread done agent tasks below Waiting on you, caps at 6 with Show all N, excludes read/owner/bg/subagent, and Mark all read clears all in 1 click
  const reviewTasks = Array.from({ length: 7 }, (_, i) => ({
    id: 8741 + i, agent_id: 10, project: i === 0 ? '' : 'hive', title: `Completed result ${i + 1}`,
    status: 'done', updated: now - (i + 1) * 60_000, reviewed_at: 0,
  }));
  const st = {
    now, projects: projects.map(p => ({ ...p })), approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [
      { id: 8700, agent_id: 10, project: 'hive', title: 'Approve rollout', status: 'needs', updated: now - 30_000 },
      ...reviewTasks,
      { id: 8790, agent_id: 10, project: 'hive', title: 'Already read task', status: 'done', updated: now - 20_000, reviewed_at: now - 10_000 },
      { id: 8791, agent_id: 10, project: 'hive', title: 'Owner completed', assignee: 'owner', status: 'done', updated: now - 15_000, reviewed_at: 0 },
      { id: 8792, agent_id: 10, project: 'hive', is_system_service: true, title: 'Background service', status: 'done', updated: now - 10_000, reviewed_at: 0 },
      { id: 8793, agent_id: 11, project: 'hive', parent_task_id: 8700, is_subagent: true, title: 'Subagent done', status: 'done', updated: now - 5_000, reviewed_at: 0 },
    ],
  };
  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects: deriveProjects(st), views: [], market: [], esc });
  assert.ok(homeHtml.includes('Waiting on you') && homeHtml.includes('Ready to review') && homeHtml.indexOf('Waiting on you') < homeHtml.indexOf('Ready to review'), 'Ready to review must appear directly below Waiting on you');
  assert.ok(!homeHtml.includes('v5-st-unread') && !homeHtml.includes('class="v5-dot') && homeHtml.includes('data-v5-task="8741" title="Completed result 1"><span class="v5-trunc">Completed result 1</span>') && homeHtml.includes('General, 1m') && homeHtml.includes('hive, 2m') && !homeHtml.includes('·'), 'Home Waiting and Ready to review rows must omit leading status/dot icons and show clean title + project/time without middle dot');
  assert.ok(!homeHtml.includes('Completed result 7') && homeHtml.includes('data-v5-more-review="1"') && homeHtml.includes('Show all 7'), 'Ready to review must cap at 6 visible rows with Show all 7 progressive disclosure');
  assert.ok(!homeHtml.includes('Already read task') && !homeHtml.includes('Owner completed') && !homeHtml.includes('Background service') && !homeHtml.includes('Subagent done'));
  assert.ok(!homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks'));

  // 4. Controller interactions: Show all 7 toggle, 1-click Mark all read on Home, and submitting from both empty named project and General project
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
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
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => { apiCalls.push({ url, body, method }); return { ok: true, id: 9901, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };
    await clickAttr({ v5MoreReview: '1' });
    assert.ok(htmlNow.includes('Completed result 7') && htmlNow.includes('Show fewer'), 'Show all 7 must expand remaining Ready to review rows');
    await clickAttr({ v5MarkAllRead: 'all' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/mark-all-read' && Object.keys(c.body || {}).length === 0), 'Home Mark all read must post {} to /api/tasks/mark-all-read');
    assert.ok(st.projects.every(p => p.unread_done_count === 0) && !htmlNow.includes('Ready to review'), 'Home Mark all read must immediately clear all unread done counts and auto-hide Ready to review');

    // Empty named project shows clean fallback (no separate start composer) and Start from Home navigates cleanly to Home
    ctl.openProject('empty-app');
    assert.ok(!htmlNow.includes('v5-lead-start-composer') && !htmlNow.includes('v5-lead-start-inp') && htmlNow.includes('No active session for this folder yet') && htmlNow.includes('Start from Home'));
    await clickAttr({ v5Route: 'home' });
    assert.ok(htmlNow.includes('id="v5-home-composer"'), 'Start from Home must return cleanly to Home composer');

    // General project (route === 'project') omits separate start composer cleanly
    ctl.openProject('');
    assert.ok(!htmlNow.includes('v5-lead-start-composer') && !htmlNow.includes('v5-lead-start-inp'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Unread task left/right arrow navigation: strict same-project & standalone-session isolation, Home scoping, bounds, keyboard guards, and stepper UI', async () => {
  const now = 1_767_500_000_000, projects = [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }, { slug: 'alpha', name: 'Alpha', path: '/Users/you/alpha', has_folder: true, lead_agent_id: 20, lead_task_id: 10 }];
  const makeTasks = () => [
    { id: 1, agent_id: 10, project: '/Users/you/hive', title: 'H1', status: 'done', updated: now - 40_000, reviewed_at: 0 }, { id: 2, agent_id: 10, project: 'hive', title: 'H2', status: 'done', updated: now - 10_000, reviewed_at: 0 },
    { id: 3, agent_id: 10, project: 'hive', title: 'Read', status: 'done', updated: now - 5_000, reviewed_at: now - 1_000 }, { id: 4, agent_id: 10, project: 'hive', title: 'Owner', assignee: 'owner', status: 'done', updated: now - 2_000, reviewed_at: 0 },
    { id: 5, agent_id: 10, project: 'hive', title: 'Drop', status: 'dropped', updated: now - 1_000, reviewed_at: 0 }, { id: 6, agent_id: 11, project: 'hive', parent_task_id: 2, is_subagent: true, title: 'Sub', status: 'done', updated: now - 1_000, reviewed_at: 0 },
    { id: 10, agent_id: 20, project: 'alpha', title: 'A1', status: 'needs', updated: now - 15_000, reviewed_at: 0 }, { id: 11, agent_id: 20, project: 'alpha', title: 'A2', status: 'done', updated: now - 30_000, reviewed_at: 0 },
    { id: 50, agent_id: 50, project: '', title: 'Solo A1', status: 'done', updated: now - 12_000, reviewed_at: 0 }, { id: 51, agent_id: 50, project: 'general', title: 'Solo A2', status: 'done', updated: now - 25_000, reviewed_at: 0 },
    { id: 60, agent_id: 60, project: '', title: 'Solo B1', status: 'done', updated: now - 8_000, reviewed_at: 0 },
  ];
  const tasks = makeTasks(), nav = createUnreadReviewSession();
  assert.deepEqual([
    buildUnreadTaskQueue(tasks, projects, { preferredProjectSlug: 'hive' }),
    buildUnreadTaskQueue(tasks, projects, { preferredProjectSlug: 'alpha' }),
    buildUnreadTaskQueue(tasks, projects, { taskId: 10 }),
    buildUnreadTaskQueue(tasks, projects, { preferredAgentKey: 'a:50' }),
    buildUnreadTaskQueue(tasks, projects, { taskId: 50 }),
    buildUnreadTaskQueue(tasks, projects),
  ], [[2, 1], [10, 11], [10, 11], [50, 51], [50, 51], [60, 2, 50, 10, 51, 11, 1]]);
  // Opening inside project 'hive' strictly includes only 'hive' tasks (including canonical path alias), never 'alpha' or standalone
  let s = nav.open(2, tasks, projects, { preferredProjectSlug: 'hive' });
  assert.deepEqual([s.position, s.total, s.prevId, s.nextId, s.queue], [1, 2, 0, 1, [2, 1]]);
  assert.equal(nav.step(-1, tasks, projects), 0, 'cannot step before first task in project');
  tasks[1].reviewed_at = now; assert.equal(nav.step(1, tasks, projects), 1); s = nav.focus(1, tasks, projects);
  assert.deepEqual([s.position, s.total, s.prevId, s.nextId], [2, 2, 2, 0]);
  assert.equal(nav.step(1, tasks, projects), 0, 'must stop at last task in project and never jump to alpha');
  tasks[0].reviewed_at = now; assert.equal(nav.step(-1, tasks, projects), 2);
  // Syncing newly arrived tasks ignores other projects/sessions and appends only same-project unread
  tasks.push({ id: 99, agent_id: 20, project: 'alpha', title: 'New Alpha', status: 'done', updated: now, reviewed_at: 0 });
  assert.deepEqual(nav.sync(tasks, projects, 1).queue, [2, 1], 'new alpha task must never enter active hive stepper queue');
  tasks.push({ id: 98, agent_id: 10, project: 'hive', title: 'New Hive', status: 'done', updated: now + 1000, reviewed_at: 0 });
  assert.deepEqual(nav.sync(tasks, projects, 1).queue, [2, 1, 98]);
  assert.equal(nav.step(1, tasks, projects), 98);
  tasks[tasks.length - 1].reviewed_at = now + 2000;
  // Opening a read task in 'hive' when 'hive' has 0 unread must NOT fall back to 'alpha'
  nav.reset(); s = nav.open(3, tasks, projects, { preferredProjectSlug: 'hive' });
  assert.deepEqual([s.position, s.total, s.prevId, s.nextId], [0, 0, 0, 0]);
  // Opening an 'alpha' task from Home (no preferredProjectSlug) locks stepper strictly to 'alpha'
  nav.reset(); s = nav.open(10, makeTasks(), projects, { preferredProjectSlug: '' });
  assert.deepEqual([s.position, s.total, s.prevId, s.nextId, s.queue], [1, 2, 0, 11, [10, 11]]);
  // Standalone session isolation: opening task 50 (a:50) never includes a:60 or named projects
  nav.reset(); s = nav.open(50, makeTasks(), projects, { preferredProjectSlug: '' });
  assert.deepEqual([s.position, s.total, s.prevId, s.nextId, s.queue], [1, 2, 0, 51, [50, 51]]);
  assert.deepEqual([isEditableKeyTarget({ tagName: 'INPUT' }), isEditableKeyTarget({ tagName: 'DIV', isContentEditable: true }), isEditableKeyTarget({ tagName: 'BUTTON' })], [true, true, false]);
  assert.deepEqual([unreadShortcutDelta({ key: 'ArrowRight', target: { tagName: 'DIV' } }), unreadShortcutDelta({ key: 'ArrowLeft', altKey: true, target: { tagName: 'BODY' } }), unreadShortcutDelta({ key: 'ArrowRight', target: { tagName: 'INPUT' } }), unreadShortcutDelta({ key: 'ArrowLeft', altKey: true, target: { tagName: 'TEXTAREA' } }), unreadShortcutDelta({ key: 'ArrowRight', metaKey: true, target: { tagName: 'DIV' } }), unreadShortcutDelta({ key: 'ArrowLeft', shiftKey: true, target: { tagName: 'DIV' } }), unreadShortcutDelta({ key: 'n', target: { tagName: 'DIV' } })], [1, -1, 0, 0, 0, 0, 0]);
  const eH = renderUnreadStepperHtml(null, esc), cH = renderUnreadStepperHtml(nav.open(10, makeTasks(), projects, { preferredProjectSlug: '' }), esc);
  assert.ok(eH.includes('data-v5-unread-prev="1" disabled') && eH.includes('data-v5-unread-next="1" disabled') && cH.includes('1 / 2') && cH.includes('data-v5-unread-prev="1" disabled') && !cH.includes('data-v5-unread-next="1" disabled') && !cH.includes('v5-ov-unread-proj') && cH.includes('⌥→') && !eH.includes('·') && !cH.includes('·'));
  const ct = makeTasks(), rl = new Map(), dl = new Map(); let html = '';
  const root = { id: 'v5-root', hidden: false, get innerHTML() { return html; }, set innerHTML(v) { html = v; }, contains: () => false, querySelector: () => null, querySelectorAll: () => [], addEventListener: (t, f) => (rl.get(t) || rl.set(t, []).get(t)).push(f) };
  const od = globalThis.document, oh = globalThis.history, ol = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? root : null), querySelector: () => null, addEventListener: (t, f) => (dl.get(t) || dl.set(t, []).get(t)).push(f) };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  try {
    const byId = new Map(ct.map(t => [t.id, t])), st = { now, projects, tasks: ct, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
    const ctl = createCalmRailV5Controller({ api: async () => ({ ok: true, log: [], subagents: [] }), esc, byId: () => byId, getState: () => st, markTaskRead: id => { byId.get(id).reviewed_at = now; }, renderSessionLogs: () => '', renderTaskOutcome: t => `<div>Outcome ${t?.id}</div>`, renderApprovals: () => '', renderSettingsBody: () => '' });
    ctl.openProject('hive'); ctl.openTask(2);
    assert.ok(html.includes('1 / 2') && html.includes('data-v5-unread-prev="1" disabled') && !html.includes('v5-ov-unread-proj') && byId.get(2).reviewed_at > 0);
    for (const f of rl.get('click') || []) await f({ preventDefault() {}, stopPropagation() {}, target: { closest: x => (x.includes('data-v5-') ? { dataset: { v5UnreadNext: '1' } } : null) } });
    assert.ok(ctl.getTaskId() === 1 && html.includes('2 / 2') && !html.includes('data-v5-unread-prev="1" disabled') && html.includes('data-v5-unread-next="1" disabled'));
    // Pressing ArrowRight / Alt+ArrowRight at last task of 'hive' MUST NOT jump to 'alpha'
    for (const f of dl.get('keydown') || []) f({ preventDefault() {}, key: 'ArrowRight', target: { tagName: 'DIV' } });
    for (const f of dl.get('keydown') || []) f({ preventDefault() {}, key: 'ArrowRight', altKey: true, target: { tagName: 'DIV' } });
    assert.deepEqual([ctl.getTaskId(), ctl.getActiveProject()], [1, 'hive'], 'Right arrow at project boundary must stay on task 1 in hive');
    for (const f of dl.get('keydown') || []) f({ preventDefault() {}, key: 'ArrowLeft', altKey: true, target: { tagName: 'DIV' } });
    assert.deepEqual([ctl.getTaskId(), ctl.getActiveProject()], [2, 'hive']);
    // Closing overlay in 'hive' when all 'hive' unread tasks are read: ⌘⇧U must NOT jump into 'alpha'
    ctl.closeTaskOverlay();
    assert.equal(ctl.reviewUnread(), false, '⌘⇧U inside hive with 0 unread must not jump to alpha');
    assert.equal(ctl.getActiveProject(), 'hive');
    // Opening a task from Home still scopes < > strictly to that task's project ('alpha')
    ctl.openRoute('home'); ctl.openTask(10);
    assert.ok(ctl.getTaskId() === 10 && html.includes('1 / 2') && html.includes('data-v5-unread-prev="1" disabled') && !html.includes('data-v5-unread-next="1" disabled'));
    for (const f of dl.get('keydown') || []) f({ preventDefault() {}, key: 'ArrowRight', target: { tagName: 'DIV' } });
    assert.ok(ctl.getTaskId() === 11 && html.includes('2 / 2') && html.includes('data-v5-unread-next="1" disabled'));
    for (const f of dl.get('keydown') || []) f({ preventDefault() {}, key: 'ArrowRight', target: { tagName: 'DIV' } });
    assert.equal(ctl.getTaskId(), 11, 'Home-opened task stepper must stop at last unread task in alpha');
  } finally { globalThis.document = od; globalThis.history = oh; globalThis.location = ol; }
});

test('Calm HCI shortcuts (⌘1-4 filter tabs, ⌘⇧U review unread, ⌘⇧R focus composer) & zero Your/Owner tasks across routes', async () => {
  const now = 1_767_900_000_000;
  const projects = [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }];
  const tasks = [
    { id: 1, agent_id: 10, project: 'hive', title: 'Working item', status: 'working', mode: 'checklist', updated: now - 1000 },
    { id: 2, agent_id: 10, project: 'hive', title: 'Unread result', status: 'done', mode: 'checklist', updated: now - 500, reviewed_at: 0 },
    { id: 3, agent_id: 10, project: 'hive', title: 'Blocked task', status: 'waiting_on', mode: 'checklist', updated: now - 2000 },
    { id: 4, agent_id: 10, project: 'hive', assignee: 'owner', title: 'Legacy owner todo', status: 'open', updated: now - 100 },
  ];
  const st = { now, projects, tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  // Pure helpers: zero bare single-letter shortcuts, editable-input guards respected (4 tabs: ⌘1-4)
  assert.deepEqual([
    filterShortcutIndex({ key: '1', metaKey: true, target: { tagName: 'DIV' } }),
    filterShortcutIndex({ key: '2', ctrlKey: true, target: { tagName: 'DIV' } }),
    filterShortcutIndex({ key: '3', altKey: true, target: { tagName: 'BODY' } }),
    filterShortcutIndex({ key: '4', metaKey: true, target: { tagName: 'DIV' } }),
    filterShortcutIndex({ key: '1', metaKey: true, target: { tagName: 'INPUT' } }),
    filterShortcutIndex({ key: '1', target: { tagName: 'DIV' } }),
    filterShortcutIndex({ key: '1', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } }),
  ], [0, 1, 2, 3, -1, -1, -1]);
  assert.deepEqual([
    isReviewUnreadShortcut({ key: 'u', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } }),
    isReviewUnreadShortcut({ key: 'U', altKey: true, shiftKey: true, target: { tagName: 'BODY' } }),
    isReviewUnreadShortcut({ key: 'U', altKey: true, shiftKey: true, target: { tagName: 'INPUT' } }),
    isReviewUnreadShortcut({ key: 'u', target: { tagName: 'DIV' } }),
    isFocusComposerShortcut({ key: 'r', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } }),
    isFocusComposerShortcut({ key: 'R', altKey: true, shiftKey: true, target: { tagName: 'BODY' } }),
    isFocusComposerShortcut({ key: 'R', altKey: true, shiftKey: true, target: { tagName: 'TEXTAREA' } }),
    isFocusComposerShortcut({ key: 'r', target: { tagName: 'DIV' } }),
    isFocusComposerShortcut({ key: 'l', metaKey: true, target: { tagName: 'DIV' } }),
    firstUnreadTaskId(tasks, projects, { preferredProjectSlug: 'hive' }),
  ], [true, true, false, false, true, true, false, false, false, 2]);

  // Zero Your tasks / Owner tasks across Home, Project, and Agent routes (Prompts tab omits owner tasks; Home surfaces unblocked owner blockers)
  for (const ui of [{ route: 'home' }, { route: 'project', projectSlug: '' }, { route: 'agent', projectSlug: 'hive', agentTab: 'tasks' }]) {
    const h = renderCalmRailShellHtml({ state: st, ui, projects: deriveProjects(st), views: [], market: [], esc });
    assert.ok(!h.includes('Your tasks') && !h.includes('Owner tasks') && (ui.route === 'home' || !h.includes('Legacy owner todo')) && !h.includes('data-v5-add-proj-owner'), `route ${ui.route} must omit Your tasks/Owner tasks`);
  }
  const homeH = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects: deriveProjects(st), views: [], market: [], esc });
  assert.ok(!homeH.includes('Review unread') && !homeH.includes('data-v5-review-unread'), 'redundant Review unread button must be removed while ⌘⇧U shortcut stays active');

  // Controller keydown wiring: ⌘1-4 filter switch, ⌘⇧U open unread review, ⌘⇧R focus composer (overlay vs session)
  const dl = new Map(), rl = new Map(), store = new Map(), focused = [];
  let html = '';
  const fakeInput = label => ({ focus: () => focused.push(label) });
  const root = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return html; }, set innerHTML(v) { html = v; },
    contains: () => false,
    querySelector: sel => (sel.includes('#v5-task-canvas') ? fakeInput('task-canvas') : sel.includes('#v5-session-inp') ? fakeInput('session') : sel === '#v5-compose-inp' ? fakeInput('home') : null),
    querySelectorAll: () => [],
    addEventListener: (t, f) => (rl.get(t) || rl.set(t, []).get(t)).push(f),
  };
  const od = globalThis.document, oh = globalThis.history, ol = globalThis.location, ols = globalThis.localStorage;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? root : null), querySelector: () => null, addEventListener: (t, f) => (dl.get(t) || dl.set(t, []).get(t)).push(f) };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
  try {
    const byId = new Map(tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({ api: async () => ({ ok: true, log: [], subagents: [] }), esc, byId: () => byId, getState: () => st, renderSessionLogs: () => '', renderTaskOutcome: t => `<div>Task ${t?.id}</div>`, renderApprovals: () => '', renderSettingsBody: () => '' });
    const press = ev => { let stopped = false, prevented = false; for (const f of dl.get('keydown') || []) f({ ...ev, preventDefault: () => { prevented = true; }, stopPropagation: () => { stopped = true; } }); return { stopped, prevented }; };

    ctl.openProject('hive');
    assert.ok(html.includes('Prompts (⌘1 or Alt+1)') && html.includes('Not started (⌘2 or Alt+2)') && html.includes('In progress (⌘3 or Alt+3)') && html.includes('Done (⌘4 or Alt+4)') && !html.includes('Unread (⌘'));
    assert.ok(!html.includes('data-v5-review-unread="1"') && !html.includes('Review unread'));
    // Editable input ignores ⌘3
    press({ key: '3', metaKey: true, target: { tagName: 'INPUT' } });
    assert.ok(!html.includes('data-v5-atfilt="in_progress" class') && !store.has('hive.v5.taskFilterByScope'));
    // ⌘3 switches to In progress and stops propagation so index.html window listener won't hijack it
    const p3 = press({ key: '3', metaKey: true, target: { tagName: 'DIV' } });
    assert.ok(p3.prevented && p3.stopped && JSON.parse(store.get('hive.v5.taskFilterByScope'))['project:hive'] === 'in_progress' && html.includes('Working item'));
    // Alt+2 switches to Not started
    press({ key: '2', altKey: true, target: { tagName: 'BODY' } });
    assert.ok(JSON.parse(store.get('hive.v5.taskFilterByScope'))['project:hive'] === 'not_started' && html.includes('Blocked task'));
    // ⌘⇧R focuses session composer when task detail is closed
    press({ key: 'r', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } });
    assert.equal(focused.at(-1), 'session');
    // ⌘⇧U opens first unread task directly in full-canvas Task Detail with unread stepper armed
    press({ key: 'u', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } });
    assert.ok(ctl.getTaskId() === 2 && html.includes('id="v5-task-canvas"') && html.includes('1 / 1'));
    // ⌘⇧R inside task detail focuses task detail composer
    press({ key: 'r', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } });
    assert.equal(focused.at(-1), 'task-canvas');
    // ⌘4 while task detail is open must NOT switch background filter
    press({ key: '4', metaKey: true, target: { tagName: 'DIV' } });
    assert.equal(JSON.parse(store.get('hive.v5.taskFilterByScope'))['project:hive'], 'not_started');
  } finally { globalThis.document = od; globalThis.history = oh; globalThis.location = ol; globalThis.localStorage = ols; }
});

test('Right panel project toggle, localStorage persistence, ⌘\\ shortcut, and clickable agent/subagent navigation', async () => {
  const now = 1_768_000_000_000;
  const projects = [
    { slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 100 },
    { slug: 'alpha', name: 'alpha', path: '/Users/you/alpha', has_folder: true, lead_agent_id: 20, lead_task_id: 200 },
  ];
  const tasks = [
    { id: 100, agent_id: 10, project: 'hive', title: 'Hive lead', session_title: 'Hive Lead', status: 'working', mode: 'direct', updated: now - 1000 },
    { id: 200, agent_id: 20, project: 'alpha', title: 'Alpha lead', session_title: 'Alpha Lead', status: 'working', mode: 'direct', updated: now - 900 },
    { id: 201, agent_id: 21, project: 'alpha', parent_task_id: 200, is_subagent: true, title: 'Alpha Sub Worker', session_title: 'Alpha Sub Worker', status: 'working', mode: 'subagent', updated: now - 800 },
    { id: 300, agent_id: 30, project: '', title: 'Solo chat', session_title: 'Solo Researcher', status: 'idle', mode: 'direct', updated: now - 700 },
    { id: 301, agent_id: 31, project: '', parent_task_id: 300, is_subagent: true, title: 'Solo Sub', session_title: 'Solo Sub', status: 'done', mode: 'subagent', updated: now - 600 },
  ];
  const st = { now, projects, tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const derived = deriveProjects(st);

  // 1. Right panel toggle button rendered consistently on project, agent, and task routes with ⌘⌥B / ⌘\ desktop tooltip (zero visible kbd chrome)
  for (const ui of [
    { route: 'project', projectSlug: '' },
    { route: 'agent', projectSlug: 'hive', agentTab: 'tasks' },
    { route: 'task', taskId: 100 },
  ]) {
    const closedH = renderCalmRailShellHtml({ state: st, ui, projects: derived, views: [], market: [], rightPanel: { open: false }, esc });
    assert.ok(closedH.includes('data-v5-rpanel-toggle="1"') && closedH.includes('Toggle right panel (⌘⌥B / ⌘\\)') && !closedH.includes('<kbd>⌘⌥B'), `route ${ui.route} must render right panel toggle button with desktop tooltip only`);
    const openH = renderCalmRailShellHtml({ state: st, ui, projects: derived, views: [], market: [], rightPanel: { open: true, tab: 'files' }, esc });
    assert.ok(openH.includes('Hide right panel (⌘⌥B / ⌘\\)') && openH.includes('id="v5-rpanel"'), `route ${ui.route} must render open right panel and Hide tooltip`);
  }

  // 2. isToggleRightPanelShortcut matches ⌘⌥B, Ctrl+Alt+B, ⌘⌥S, Ctrl+Alt+S, ⌘\, Ctrl+\, non-editable Alt+\; rejects ⌘⇧\, ⌘J, ⌘B, ⌘S, bare keys
  assert.deepEqual([
    isToggleRightPanelShortcut({ key: '\\', metaKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: '\\', ctrlKey: true, target: { tagName: 'INPUT' } }),
    isToggleRightPanelShortcut({ key: '«', code: 'Backslash', altKey: true, target: { tagName: 'BODY' } }),
    isToggleRightPanelShortcut({ key: '\\', altKey: true, target: { tagName: 'INPUT' } }),
    isToggleRightPanelShortcut({ key: '\\', target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: '\\', metaKey: true, shiftKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'b', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'TEXTAREA' } }),
    isToggleRightPanelShortcut({ key: '∫', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'b', ctrlKey: true, altKey: true, target: { tagName: 'INPUT' } }),
    isToggleRightPanelShortcut({ key: 's', code: 'KeyS', metaKey: true, altKey: true, target: { tagName: 'TEXTAREA' } }),
    isToggleRightPanelShortcut({ key: 'ß', code: 'KeyS', metaKey: true, altKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 's', ctrlKey: true, altKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'j', metaKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'b', metaKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 's', metaKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'b', altKey: true, target: { tagName: 'DIV' } }),
    isToggleRightPanelShortcut({ key: 'b', metaKey: true, altKey: true, shiftKey: true, target: { tagName: 'DIV' } }),
  ], [true, true, true, false, false, false, true, true, true, true, true, true, false, false, false, false, false]);

  // 3. localStorage persistence for rightPanelOpen & rightPanelTab + ⌘\ keydown + openAgentForTask (cross-project, standalone, subagents, overlay close)
  const dl = new Map(), rl = new Map(), store = new Map(), apiCalls = [];
  let html = '';
  const root = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return html; }, set innerHTML(v) { html = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener: (t, f) => (rl.get(t) || rl.set(t, []).get(t)).push(f),
  };
  const od = globalThis.document, oh = globalThis.history, ol = globalThis.location, ols = globalThis.localStorage;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? root : null), querySelector: () => null, addEventListener: (t, f) => (dl.get(t) || dl.set(t, []).get(t)).push(f) };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
  try {
    // Fresh controller defaults to closed with empty New Tab launcher when localStorage is empty
    const rp1 = createRightPanelController({ api: async () => ({ files: [] }), getProjectSlug: () => 'hive', onRender: () => {} });
    assert.deepEqual([rp1.isOpen(), rp1.getTab()], [false, 'empty']);
    rp1.setOpen(true, 'files');
    assert.deepEqual([store.get('hive.v5.rightPanelOpen'), store.get('hive.v5.rightPanelTab')], ['1', 'files']);
    // Second controller restores persisted open + tab across reload
    const rp2 = createRightPanelController({ api: async () => ({ files: [] }), getProjectSlug: () => 'hive', onRender: () => {} });
    assert.deepEqual([rp2.isOpen(), rp2.getTab()], [true, 'files']);
    rp2.setOpen(false);
    assert.equal(store.get('hive.v5.rightPanelOpen'), '0');

    // Controller ⌘\ shortcut toggles right panel and persists state
    const byId = new Map(tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        apiCalls.push(url);
        if (url.includes('/subagent/')) return { subagent: { id: 'task-201', task_id: 201, name: 'Alpha Sub Worker', status: 'working' }, log: [{ id: 1, who: 'agent', text: 'Working on subagent task' }] };
        return { ok: true, log: [], subagents: [{ id: 'sub-201', task_id: 201, name: 'Alpha Sub Worker', status: 'working' }] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: rows => rows.map(r => `<div class="msg">${esc(r.text)}</div>`).join(''),
      renderTaskOutcome: t => `<div>Outcome ${t?.id}</div>`, renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const press = ev => { let stopped = false, prevented = false; for (const f of dl.get('keydown') || []) f({ ...ev, preventDefault: () => { prevented = true; }, stopPropagation: () => { stopped = true; } }); return { stopped, prevented }; };

    ctl.openProject('hive');
    assert.ok(!html.includes('id="v5-rpanel"'));
    const pOpen = press({ key: '\\', metaKey: true, target: { tagName: 'DIV' } });
    assert.ok(pOpen.prevented && pOpen.stopped && html.includes('id="v5-rpanel"') && store.get('hive.v5.rightPanelOpen') === '1');
    press({ key: '\\', altKey: true, target: { tagName: 'BODY' } });
    assert.ok(!html.includes('id="v5-rpanel"') && store.get('hive.v5.rightPanelOpen') === '0');
    // ⌘⌥B and ⌘⌥S toggle even while focused inside composer textarea/editor
    const pOptB = press({ key: '∫', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'TEXTAREA' } });
    assert.ok(pOptB.prevented && pOptB.stopped && html.includes('id="v5-rpanel"'));
    const pOptS = press({ key: 'ß', code: 'KeyS', metaKey: true, altKey: true, target: { isContentEditable: true, tagName: 'DIV' } });
    assert.ok(pOptS.prevented && pOptS.stopped && !html.includes('id="v5-rpanel"'));
    // Shortcuts also work when Task Detail overlay is open
    ctl.openTaskOverlay(100);
    assert.ok(html.includes('id="v5-task-canvas"') && !html.includes('id="v5-rpanel"'));
    const pOvOpen = press({ key: 'b', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'DIV' } });
    assert.ok(pOvOpen.prevented && html.includes('id="v5-rpanel"'));
    press({ key: '\\', metaKey: true, target: { tagName: 'DIV' } });
    assert.ok(!html.includes('id="v5-rpanel"'));
    ctl.closeTaskOverlay();
    // Ignored when Settings modal is open or on Home / Add-ons routes
    ctl.openSettings();
    const pSet = press({ key: 'b', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'DIV' } });
    assert.ok(!pSet.prevented && !html.includes('id="v5-rpanel"'));
    ctl.closeSettings();
    ctl.openRoute('home');
    const pHome = press({ key: 'b', code: 'KeyB', metaKey: true, altKey: true, target: { tagName: 'DIV' } });
    assert.ok(!pHome.prevented && !html.includes('id="v5-rpanel"'));
    ctl.openRoute('addons');
    const pAddons = press({ key: 's', code: 'KeyS', metaKey: true, altKey: true, target: { tagName: 'DIV' } });
    assert.ok(!pAddons.prevented && !html.includes('id="v5-rpanel"'));
    ctl.openProject('hive');

    // openAgentForTask closes open task detail & switches cross-project from hive -> alpha
    ctl.openTaskOverlay(100);
    assert.ok(html.includes('id="v5-task-canvas"'));
    ctl.openAgentForTask(200);
    assert.ok(!html.includes('id="v5-task-canvas"') && ctl.getActiveProject() === 'alpha', 'openAgentForTask must close task detail and navigate cross-project');

    // openAgentForTask on a named-project subagent navigates to parent lead AND opens right panel on subagents inspecting it
    ctl.openProject('hive');
    ctl.closeRightPanel();
    ctl.openAgentForTask(201);
    await new Promise(r => setTimeout(r, 0));
    assert.equal(ctl.getActiveProject(), 'alpha');
    assert.ok(html.includes('id="v5-rpanel"') && html.includes('Alpha Sub Worker') && apiCalls.some(u => u.includes('/api/tasks/200/subagent/')), 'subagent task click must open parent session and subagent transcript in right panel');

    // openAgentForTask on a standalone session's subagent opens parent standalone session + right panel subagents
    ctl.closeRightPanel();
    ctl.openAgentForTask(301);
    await new Promise(r => setTimeout(r, 0));
    assert.ok(html.includes('Solo Researcher') && html.includes('id="v5-rpanel"') && apiCalls.some(u => u.includes('/api/tasks/300/subagent/')), 'standalone subagent click must navigate to parent standalone agent and inspect subagent');

    // index.html exposes openAgentView on window directly through v5
    const idxSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
    assert.ok(idxSrc.includes('openAgentView: id => v5.openAgentForTask(id)'));
  } finally { globalThis.document = od; globalThis.history = oh; globalThis.location = ol; globalThis.localStorage = ols; }
});

test('Task Detail modal follow-up composer renders as a flush borderless footer dock under a single top hairline (desktop & mobile)', () => {
  const css = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.css'), 'utf8');
  const v5js = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.js'), 'utf8');
  assert.ok(css.includes('.v5-task-modal .v5-composer-dock { padding:0; background:var(--surface); border-top:1px solid var(--line); border-right:0; border-bottom:0; border-left:0; }'), 'modal composer dock must be flush with single top hairline on var(--surface)');
  assert.ok(css.includes('.v5-task-modal .v5-composer-dock:focus-within { border-top-color:var(--honey); }'), 'modal composer dock focus must highlight only top hairline');
  assert.ok(css.includes('.v5-task-modal .v5-composer-dock-in { padding:0; max-width:100%; }'), 'modal composer inner container must remove side gutters');
  assert.ok(css.includes('.v5-task-modal .v5-sess-comp { padding:10px 16px 12px; border:0; border-radius:0; background:var(--surface); box-shadow:none; }'), 'modal composer form must have zero nested border and zero border-radius');
  assert.ok(css.includes('.v5-task-modal .v5-sess-comp:focus-within { border:0; box-shadow:none; }'), 'modal composer focus must not reinstate a nested box border');
  assert.ok(css.includes('.v5-task-modal .v5-comp-editor { border:0; outline:none; box-shadow:none; -webkit-appearance:none; }'), 'modal composer editor must have zero browser outline/border');
  assert.ok(css.includes('.v5-task-modal .v5-sess-comp { padding:9px 12px max(10px,env(safe-area-inset-bottom)); }'), 'mobile modal composer must align flush with header and safe-area inset');
  // Standalone session composer outside .v5-task-modal must keep its bordered pill box intact
  assert.ok(css.includes('.v5-sess-comp { display:flex; flex-direction:column; gap:6px; min-width:0; padding:6px 8px 6px 8px; border-radius:12px; background:var(--surface); border:1px solid var(--line-strong); }'));
  assert.ok(css.includes('.v5-sess-comp:focus-within { border-color:var(--honey); }'));
  // Lightbox takes priority over unread task arrows
  assert.ok(v5js.includes("!document.getElementById('img-lightbox')?.open && unreadShortcutDelta(e)"), 'unread arrow shortcuts must yield when lightbox is open');
});

test('Unified Done, single Send composer, full-canvas detail, threads, right sidebar, and subagent-backed In progress', async () => {
  const now = 1_769_000_000_000;

  // 1. Subagent-backed waiting_on tasks classify under In progress (NOT Not started) + clear blocker labels
  const subWorking = { id: 227, agent_id: 90, project: 'alpha-app', parent_task_id: 200, is_subagent: true, title: 'Subagent worker', session_title: 'AlphaApp Fixer', status: 'working', mode: 'subagent', updated: now - 500 };
  const subDone = { id: 228, agent_id: 91, project: 'alpha-app', parent_task_id: 200, is_subagent: true, title: 'Done sub', status: 'done', mode: 'subagent', updated: now - 1000 };
  const ckBacked = { id: 214, agent_id: 10, project: 'alpha-app', title: 'Fix ranking card', status: 'waiting_on', mode: 'checklist', depends_on: 227, depends_on_ids: [227], depends_on_titles: ['AlphaApp Fixer'], updated: now - 400 };
  const ckBlocked = { id: 220, agent_id: 10, project: 'alpha-app', title: 'Deploy to TestFlight', status: 'waiting_on', mode: 'checklist', depends_on: 221, depends_on_ids: [221], depends_on_titles: ['iPhone fix'], updated: now - 300 };
  const ckBlockedId = { id: 222, agent_id: 10, project: 'alpha-app', title: 'Post release note', status: 'waiting_on', mode: 'checklist', depends_on: 211, depends_on_ids: [211], updated: now - 200 };
  const ckQueuedOnDoneSub = { id: 223, agent_id: 10, project: 'alpha-app', title: 'Verify done sub', status: 'waiting_on', mode: 'checklist', depends_on: 228, depends_on_ids: [228], updated: now - 100 };
  const ctxSub = { allTasks: [subWorking, subDone, ckBacked, ckBlocked, ckBlockedId, ckQueuedOnDoneSub], projects: [{ slug: 'alpha-app', has_folder: true, lead_agent_id: 10 }] };

  assert.equal(isSubagentBackedWorking(ckBacked, ctxSub), true, 'waiting_on depending on working subagent must count as subagent-backed working');
  assert.equal(isTaskInProgress(ckBacked, ctxSub), true);
  assert.equal(isTaskNotStarted(ckBacked, ctxSub), false);
  assert.equal(isTaskInProgress(ckBlocked, ctxSub), false);
  assert.equal(isTaskNotStarted(ckBlocked, ctxSub), true);
  assert.equal(isSubagentBackedWorking(ckQueuedOnDoneSub, ctxSub), false, 'completed subagent must not keep waiting_on in In progress');
  assert.equal(waitingBlockerLabel(ckBacked, ctxSub), 'Running: AlphaApp Fixer');
  assert.equal(waitingBlockerLabel(ckBlocked, ctxSub), 'Waiting on iPhone fix');
  assert.equal(waitingBlockerLabel(ckBlockedId, ctxSub), 'Waiting on prerequisite');
  const ckLegacyRawProg = { id: 224, agent_id: 10, project: 'alpha-app', title: 'Ship build', status: 'waiting_on', mode: 'checklist', progress: 'Waiting on #220 (overlapping writes/reads: a.rs)', updated: now - 50 };
  const ckLegacyUnknownProg = { id: 225, agent_id: 10, project: 'alpha-app', title: 'Ship notes', status: 'waiting_on', mode: 'checklist', progress: 'Waiting on #999', updated: now - 40 };
  assert.equal(waitingBlockerLabel(ckLegacyRawProg, ctxSub), 'Waiting on Deploy to TestFlight', 'legacy Waiting on #<id> progress must resolve to human-readable task title');
  assert.equal(waitingBlockerLabel(ckLegacyUnknownProg, ctxSub), 'Waiting on prerequisite', 'legacy Waiting on #<unknown> progress must never show raw #<id>');
  assert.deepEqual(countTaskFilterBuckets([ckBacked, ckBlocked, ckBlockedId], ctxSub), { notStarted: 2, inProgress: 1, unread: 0, done: 0 });

  // 2. Unified Done tab floats unread to top, Mark all read only when >= 2 unread, per-row hover read toggle
  const dUnreadNew = { id: 601, agent_id: 10, project: 'hive', title: 'Unread newest', status: 'done', mode: 'checklist', updated: now - 100, reviewed_at: 0 };
  const dReadNewer = { id: 602, agent_id: 10, project: 'hive', title: 'Read newer', status: 'done', mode: 'checklist', updated: now - 50, reviewed_at: now - 10 };
  const dUnreadOld = { id: 603, agent_id: 10, project: 'hive', title: 'Unread older', status: 'done', mode: 'checklist', updated: now - 500, reviewed_at: 0 };
  assert.deepEqual(sortDoneTasks([dReadNewer, dUnreadOld, dUnreadNew]).map(t => t.id), [601, 603, 602], 'Done tab must float unread completed tasks above read ones');

  const st1Unread = {
    now, projects: [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, unread_done_count: 1 }],
    tasks: [dUnreadNew, dReadNewer], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
  };
  const h1Unread = renderCalmRailShellHtml({ state: st1Unread, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', agentTaskFilter: 'done' }, projects: deriveProjects(st1Unread), views: [], market: [], esc });
  assert.ok(!h1Unread.includes('data-v5-mark-all-read="1"'), 'Mark all read must stay hidden when fewer than 2 unread items exist');
  assert.ok(!h1Unread.includes('data-v5-task-menu=') && !h1Unread.includes('data-v5-toggle-read=') && !h1Unread.includes('v5-row-hover-acts') && !h1Unread.includes('data-v5-atfilt="unread"'), 'Done rows omit inline hover buttons and ••• menu (right-click context menu only)');
  const ctxRead = renderContextMenuHtml({ x: 10, y: 10, kind: 'task', taskId: 601, unread: true });
  const ctxUnread = renderContextMenuHtml({ x: 10, y: 10, kind: 'task', taskId: 602, unread: false });
  assert.ok(ctxRead.includes('Open task') && ctxRead.includes('Mark as read') && ctxRead.includes('Copy title') && ctxUnread.includes('Mark as unread'));

  // 3. Direct 1-hop Follow-up Task Threads grouping, status roll-up, auto-expand vs collapse
  const tV3 = { id: 700, agent_id: 10, project: 'hive', title: 'Ship v3', status: 'done', mode: 'checklist', thread_root_id: 700, updated: now - 4000, reviewed_at: now - 3000 };
  const tV31 = { id: 701, agent_id: 10, project: 'hive', title: 'Ship v3.1', status: 'done', mode: 'checklist', follows_up_id: 700, thread_root_id: 700, updated: now - 3000, reviewed_at: now - 2000 };
  const tV32 = { id: 702, agent_id: 10, project: 'hive', title: 'Ship v3.2', status: 'done', mode: 'checklist', follows_up_id: 700, thread_root_id: 700, updated: now - 2000, reviewed_at: 0 };
  const threadsActive = groupFollowUpThreads([tV3, tV31, tV32]);
  assert.equal(threadsActive.length, 1);
  assert.equal(threadsActive[0].parent.id, 700);
  assert.deepEqual(threadsActive[0].children.map(c => c.id), [701, 702]);
  assert.equal(threadsActive[0].rolledStatusKind, 'unreadDone', 'unread child must roll up unreadDone status to parent thread');
  assert.equal(threadsActive[0].expanded, true, 'thread with unread child must auto-expand');

  const tV32Read = { ...tV32, reviewed_at: now - 1000 };
  const threadsCollapsed = groupFollowUpThreads([tV3, tV31, tV32Read]);
  assert.equal(threadsCollapsed[0].rolledStatusKind, 'readDone');
  assert.equal(threadsCollapsed[0].expanded, false, 'thread where all children are read-done must default collapsed');

  const stThread = {
    now, projects: [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10 }],
    tasks: [tV3, tV31, tV32], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
  };
  const hThread = renderCalmRailShellHtml({ state: stThread, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', agentTaskFilter: 'done' }, projects: deriveProjects(stThread), views: [], market: [], esc });
  assert.ok(hThread.includes('data-v5-thread="700"') && hThread.includes('2 follow-ups') && hThread.includes('class="v5-thread-kids"') && hThread.includes('Ship v3.1') && hThread.includes('Ship v3.2'));

  // 4. Unified single Send composer with removable choices chip, Full-Canvas Task Detail, and flat Right Sidebar tabs
  const choiceTask = {
    id: 800, agent_id: 10, project: 'hive', title: 'Pick trigger gesture', status: 'needs', mode: 'checklist', updated: now - 50,
    clarify: { id: 'c-800', task_id: 800, question: 'Confirm gesture', fields: [{ id: 'g', label: 'Gesture', kind: 'choice', default: 'double', options: [{ value: 'double', label: 'Double-tap' }, { value: 'float', label: 'Floating' }] }] },
  };
  const stChoice = {
    now, projects: [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10 }],
    tasks: [choiceTask], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
  };
  const hChoice = renderCalmRailShellHtml({
    state: stChoice,
    ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', overlayTaskId: 800 },
    projects: deriveProjects(stChoice), views: [], market: [],
    rightPanel: { open: true, tab: 'browser', browserState: { url: 'http://localhost:3000' } },
    taskChoicesChip: { label: '✓ 1 choice selected', hint: 'Press Send to submit' },
    overlayOutcomeHtml: '<section id="structured-review" class="sr-card">fields</section>',
    esc,
  });
  assert.ok(hChoice.includes('id="v5-task-canvas"') && !hChoice.includes('v5-task-backdrop') && !hChoice.includes('v5-task-modal'), 'Option A full-canvas Task Detail must have zero modal backdrop');
  assert.ok(hChoice.includes('✓ 1 choice selected') && hChoice.includes('data-v5-choices-rm="1"') && !hChoice.includes('Submit choices') && !hChoice.includes('id="v5-decision-reply"'), 'Task Detail must have ONE unified Send composer with removable choices chip and zero duplicate submit buttons');
  assert.ok(hChoice.includes('class="v5-rp-tabs"') && hChoice.includes('data-v5-rptab="browser"') && hChoice.includes('data-v5-rp-add="1"'), 'Right sidebar must render active tab and + launcher');

  // 5. DOM patcher guard: navigating directly to #task=N before state arrives must mount .v5-composer-dock once state loads
  const srcV5 = fs.readFileSync(new URL('./calm-rail-v5.js', import.meta.url), 'utf8');
  assert.ok(srcV5.includes('const layoutChanged = Boolean(curAgentScroll) !== Boolean(nxtAgentScroll)'), 'DOM patcher must detect no-composer -> composer layout transitions on #task=N');

  // 6. Task duration estimates & actual duration render quietly on Calm Rail rows and Task Detail header
  const durOpen = { id: 901, agent_id: 10, project: 'hive', title: 'Queued estimate', status: 'open', mode: 'checklist', estimated_mins: 22, updated: now - 10 };
  const durWork = { id: 902, agent_id: 10, project: 'hive', title: 'Working estimate', status: 'working', mode: 'checklist', estimated_mins: 22, started_at: now - 4 * 60_000, updated: now - 10 };
  const durDone = { id: 903, agent_id: 10, project: 'hive', title: 'Done actual', status: 'done', mode: 'checklist', estimated_mins: 15, started_at: now - 10 * 60_000, completed_at: now - 4 * 60_000, updated: now - 4 * 60_000 };
  const stDur = {
    now, projects: [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10 }],
    tasks: [durOpen, durWork, durDone], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
  };
  const hDurOpen = renderCalmRailShellHtml({ state: stDur, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', agentTaskFilter: 'not_started' }, projects: deriveProjects(stDur), views: [], market: [], esc });
  const hDurWork = renderCalmRailShellHtml({ state: stDur, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', agentTaskFilter: 'in_progress' }, projects: deriveProjects(stDur), views: [], market: [], esc });
  const hDurDone = renderCalmRailShellHtml({ state: stDur, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', agentTaskFilter: 'done' }, projects: deriveProjects(stDur), views: [], market: [], esc });
  const hDurDetail = renderCalmRailShellHtml({ state: stDur, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTab: 'tasks', overlayTaskId: 902 }, projects: deriveProjects(stDur), views: [], market: [], overlayOutcomeHtml: taskOutcomeWorkspaceHtml({ inspected: durWork, det: null, pTasks: [durWork], hasCanvas: false, kept: false, now, ago: () => 'now', stepInfo: () => ({ label: '' }), esc }), esc });
  assert.ok(hDurOpen.includes('~22m') && hDurOpen.includes('data-v5-duration="1"'), 'Not started row must show ~22m duration estimate');
  assert.ok(hDurWork.includes('>4m<') && !hDurWork.includes('~22m'), 'In progress row must show continuous elapsed time without generic / ~est');
  assert.ok(!hDurDone.includes('Took 6m') && !hDurDone.includes('v5-chev'), 'Done row must show single timestamp without Took Xm or trailing chevron');
  const hDurDetailMeta = hDurDetail.slice(hDurDetail.indexOf('task-ws-meta-l'), hDurDetail.indexOf('</div>', hDurDetail.indexOf('task-ws-meta-l')));
  assert.ok(hDurDetail.includes('id="v5-task-canvas"') && hDurDetailMeta.includes('>4m<') && !hDurDetailMeta.includes('Est 22m') && !hDurDetailMeta.includes('>now<') && !hDurDetail.slice(hDurDetail.indexOf('v5-task-ov-head'), hDurDetail.indexOf('</header>')).includes('Working estimate'), 'Task Detail renders clean continuous elapsed time without generic Est or conflicting updated-ago');
});

test('Composer: purged #alwayson hash falls back cleanly, client_msg_id dedups posts, and in-flight refresh queues (no standalone Logs tab)', async () => {
  const now = 1_767_200_000_000, urls = [], posts = [], listeners = new Map();
  let htmlNow = '', chatFetches = 0, releaseInFlight = null;
  const st = {
    now, approvals: [], apps: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 701 }],
    tasks: [{ id: 701, agent_id: 10, project: 'hive', title: 'Composer perf', status: 'working', mode: 'direct', updated: now - 100 }],
  };
  const fakeRoot = {
    id: 'v5-root', hidden: false, get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (listeners.get(t) || listeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '#alwayson/orchestrator' };
  try {
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => {
        urls.push(url);
        if (method === 'POST') { posts.push({ url, body }); return { ok: true }; }
        if (url.startsWith('/api/tasks/701?session=1&after=')) {
          chatFetches += 1;
          if (chatFetches === 2) await new Promise(r => { releaseInFlight = r; });
          const after = Number(url.split('after=')[1] || 0);
          const log = after === 0 ? [{ id: 10, who: 'owner', text: 'Hi', at: now }] : (chatFetches >= 3 ? [{ id: 11, who: 'owner', text: 'Follow-up', at: now + 1 }] : []);
          return { log, subagents: [], has_older: false };
        }
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: rows => rows.map(r => `<p>${r.text}</p>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.onHash(); await new Promise(r => setTimeout(r, 15));
    assert.ok(!urls.some(u => u.includes('/api/orchestrator')) && !htmlNow.includes('Always-On') && htmlNow.includes('id="v5-home-composer"'), 'purged #alwayson route must fall back to Home without calling /api/orchestrator');
    globalThis.location.hash = '#project/hive';
    ctl.onHash(); await new Promise(r => setTimeout(r, 15));
    assert.ok(!htmlNow.includes('data-v5-atab-sess="logs"') && !htmlNow.includes('>Logs<'), 'standalone Logs tab must not render');
    const mkForm = (id, txt) => { const ed = { isContentEditable: true, getAttribute: k => (k === 'contenteditable' ? 'true' : null), setAttribute() {}, innerHTML: txt, childNodes: [{ nodeType: 3, nodeValue: txt }], querySelectorAll: () => [] }; return { id, querySelector: s => (s === '.v5-comp-editor' ? ed : null), querySelectorAll: s => (s === '.v5-comp-editor' ? [ed] : []) }; };
    for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: mkForm('v5-home-composer', 'New session') });
    ctl.sync(); await new Promise(r => setTimeout(r, 10));
    assert.equal(chatFetches, 2);
    for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: mkForm('v5-session-composer', 'Follow-up') });
    assert.ok(posts[0]?.body?.client_msg_id && posts[1]?.body?.client_msg_id && posts[0].body.client_msg_id !== posts[1].body.client_msg_id);
    releaseInFlight(); await new Promise(r => setTimeout(r, 20));
    assert.equal(chatFetches, 3, 'Queued follow-up refresh must run in .finally after in-flight poll');
  } finally { globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; }
});

test('v2 Files fixes: cross-project file tab isolation, exclude non-repo scratch paths & compact chains, newest-first subagent deliverables', async () => {
  const now = 1_769_500_000_000;
  // Fix 2: Exclude /var/lib/hive, /api/files, /tmp from Project files tree + compact single-child dir chains + dedupe in Mentioned in session
  assert.ok(isNonRepoArtifactPath('/var/lib/hive/work/4407/v34/demo-v3.4.mp4') && isNonRepoArtifactPath('/api/files/881-clip.mp4') && isNonRepoArtifactPath('/tmp/scratch.txt') && !isNonRepoArtifactPath('src/app.js'));
  const mixedFiles = [
    { path: '/var/lib/hive/work/4407/v34/vocals/track.wav', rel_path: 'var/lib/hive/work/4407/v34/vocals/track.wav', size: 400 },
    { path: '/api/files/912-preview.mp4', rel_path: '/api/files/912-preview.mp4', size: 900 },
    { path: '/tmp/debug.log', rel_path: '/tmp/debug.log', size: 120 },
    { path: '/repo/packages/core/src/index.js', rel_path: 'packages/core/src/index.js', size: 250 },
    { path: '/repo/README.md', rel_path: 'README.md', size: 100 },
  ];
  const tree = buildProjectFileTree(mixedFiles);
  assert.equal(tree.fileCount, 2, 'non-repo scratch/API paths must be excluded from Project files tree');
  assert.deepEqual(tree.dirs.map(d => [d.name, d.path, d.fileCount]), [['packages/core/src', 'packages/core/src', 1]], 'single-child dir chain must compact to packages/core/src');
  assert.ok(!tree.dirs.some(d => /var|api|tmp/.test(d.name)));

  // Fix 3: Mentioned in session collects paths across ALL project tasks + subagent outcomes sorted newest-first
  const tasks = [
    { id: 1, agent_id: 10, project: 'demo', title: 'Old export', status: 'done', updated: now - 60_000, outcome: 'Built /var/lib/hive/work/4407/v34/demo-v3.4.mp4 and README.md' },
    { id: 2, agent_id: 11, project: 'demo', parent_task_id: 1, is_subagent: true, title: 'Render v3.5', status: 'done', updated: now - 5_000, outcome: 'Delivered /var/lib/hive/work/4407/v35/demo-v3.5.mp4' },
  ];
  const subagents = [
    { id: 'sub-9', name: 'Final muxer', status: 'done', updated: now - 1_000, summary: 'Uploaded /api/files/912-preview.mp4 and /var/lib/hive/work/4407/v35/demo-v3.5.mp4' },
  ];
  const mentioned = extractSessionMentionedFiles(tasks, subagents);
  assert.equal(mentioned[0].name, '912-preview.mp4');
  assert.equal(mentioned[1].name, 'demo-v3.5.mp4', 'newest subagent deliverable must sort ahead of older v3.4');
  assert.ok(mentioned.findIndex(f => f.name === 'demo-v3.5.mp4') < mentioned.findIndex(f => f.name === 'demo-v3.4.mp4'));
  const filesPaneHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'demo', projectFiles: [...mixedFiles, { path: '/repo/src/changed.js', rel_path: 'src/changed.js', git_status: 'modified', added: 4, removed: 2 }], mentionedFiles: mentioned, esc });
  assert.ok(!filesPaneHtml.includes('Mentioned in session') && !filesPaneHtml.includes('Artifacts') && filesPaneHtml.includes('packages/core/src') && filesPaneHtml.includes('Changed since last commit') && filesPaneHtml.includes('+4') && filesPaneHtml.includes('-2'));
  assert.ok(!filesPaneHtml.includes('data-v5-dir-toggle="var"'), 'var/lib/hive 7-level pyramid must never appear in Project files');

  // Fix 1: Switching projects clears/scopes open file tab so Project A file breadcrumb never leaks into Project B
  const store = new Map(), listeners = new Map();
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false, get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (listeners.get(t) || listeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location, origLS = globalThis.localStorage;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
  try {
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [
        { slug: 'proj-a', name: 'Proj A', path: '/Users/you/proj-a', has_folder: true, lead_agent_id: 10, lead_task_id: 1 },
        { slug: 'proj-b', name: 'Proj B', path: '/Users/you/proj-b', has_folder: true, lead_agent_id: 20, lead_task_id: 3 },
      ],
      tasks: [
        ...tasks.map(t => ({ ...t, project: 'proj-a' })),
        { id: 3, agent_id: 20, project: 'proj-b', title: 'B work', status: 'working', updated: now - 2000 },
      ],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        if (url.startsWith('/api/file-preview')) return { path: '/var/lib/hive/work/4407/demo-v3.4.mp4', name: 'demo-v3.4.mp4', kind: 'video', raw_url: '/api/file-preview?raw=1' };
        if (url.includes('/files')) return { files: [{ path: '/Users/you/proj-b/app.js', rel_path: 'app.js', size: 50 }] };
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('proj-a');
    ctl.openFile('/var/lib/hive/work/4407/demo-v3.4.mp4');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('demo-v3.4.mp4') && ctl.getRightPanelTabs().some(t => t.kind === 'file' && t.title === 'demo-v3.4.mp4'));
    ctl.openSubagent('sub-a1');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(ctl.getRightPanelTabs().some(t => t.kind === 'subagent' && t.subId === 'sub-a1'));
    ctl.openProject('proj-b');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(!ctl.getRightPanelTabs().some(t => t.kind === 'file' || t.kind === 'subagent'), 'switching to proj-b must not inherit proj-a open file or subagent tabs');
    assert.ok(!htmlNow.includes('demo-v3.4.mp4') && !htmlNow.includes('sub-a1') && !htmlNow.includes('id="v5-rpanel"'), 'proj-a file/subagent and open state must NEVER leak into proj-b');
    ctl.openProject('proj-a');
    assert.ok(ctl.getRightPanelTabs().some(t => t.kind === 'file' && t.title === 'demo-v3.4.mp4') && ctl.getRightPanelTabs().some(t => t.kind === 'subagent' && t.subId === 'sub-a1') && htmlNow.includes('id="v5-rpanel"'), 'returning to proj-a restores its own independent open right sidebar and tabs');
    // Home page must have ZERO right sidebar and ZERO toggle button
    ctl.openRoute('home');
    assert.ok(!htmlNow.includes('id="v5-rpanel"') && !htmlNow.includes('rpanel-open') && !htmlNow.includes('data-v5-rpanel-toggle="1"'), 'Home route must render zero right sidebar and zero toggle button');
    const homeWithOpenProp = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects: deriveProjects(st), views: [], market: [], rightPanel: { open: true, tab: 'files' }, esc });
    assert.ok(!homeWithOpenProp.includes('id="v5-rpanel"') && !homeWithOpenProp.includes('rpanel-open') && !homeWithOpenProp.includes('data-v5-rpanel-toggle="1"'), 'Home must suppress right sidebar even if rightPanel.open is true');
  } finally { globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; globalThis.localStorage = origLS; }
});

test('Subagents right panel displays +added/-removed on Edited output/build_demo.py and opens inline diff on click', async () => {
  const { stepGroupHtml } = await import('./panels.js');
  const rows = [
    { id: 1, who: 'command', text: '$ rm -f /tmp/work/blk_08.mp4' },
    { id: 2, who: 'tool-item', text: JSON.stringify({ tool: 'edit_file', arguments: { Path: 'output/build_demo.py', Target: 'fps = 24\nbitrate = "4M"', Replacement: 'fps = 30\nbitrate = "8M"\naudio = "aac"' } }) },
  ];
  const folded = foldLogBlocks(rows, { steps: new Set(['command', 'tool-item', 'files']), rawSub: true });
  const subHtml = folded.map(b => stepGroupHtml(b, { isOpen: true, esc })).join('');
  const panelHtml = renderRightPanelHtml({
    open: true, tab: 'subagent', projectSlug: 'demo',
    subagents: [{ id: 'sub-demo', task_id: 90, name: 'Build Demo', status: 'working' }],
    openSubId: 'sub-demo', openSubTranscript: { loading: false, name: 'Build Demo', rows, html: subHtml, subagent: { id: 'sub-demo', task_id: 90, status: 'working' } },
    esc,
  });
  assert.ok(panelHtml.includes('Edited 1 file (+3 -2), ran 1 command') && panelHtml.includes('Edited output/build_demo.py'), 'Subagent step summary and row must include file name and +3 -2');
  assert.ok(panelHtml.includes('v5-diff-stat-add">+3</span>') && panelHtml.includes('v5-diff-stat-del">-2</span>') && panelHtml.includes('data-v5-open-diff="output/build_demo.py"'));
});

test('Right panel New-Tab-only Back button across Files, Terminal, Subagents, Subagent, and Browser + single Files search input', async () => {
  const subs = [{ id: 'sub-7', task_id: 70, name: 'Helper', status: 'working' }];
  const rp = createRightPanelController({
    api: async () => ({ files: [{ path: 'README.md', rel_path: 'README.md', size: 42 }], saved: [], discovered: [] }),
    getProjectSlug: () => 'demo',
    getSessionSubagents: () => subs,
    onRender: () => {},
  });
  const click = dataset => rp.handleClick({ target: { closest: () => ({ dataset }) } });
  const render = (extra = {}) => renderRightPanelHtml({ ...rp.getRenderProps(), subagents: subs, esc, ...extra });

  // 1. Files launched from New Tab shows Back to New Tab and single filter input (zero duplicate ⌘P button); clicking Back returns to New Tab
  rp.openEmptyTab();
  await click({ v5LauncherAct: 'files', v5LauncherTab: rp.getActiveTabId() });
  const filesFromNew = render();
  assert.ok(filesFromNew.includes('data-v5-rp-back-new="files"') && filesFromNew.includes('title="Back to New Tab"'), 'Files from New Tab must render Back to New Tab button');
  assert.ok(filesFromNew.includes('id="v5-files-q"') && !filesFromNew.includes('data-v5-qopen-open'), 'Files pane must render single search input without duplicate ⌘P button');
  await click({ v5RpBackNew: 'files' });
  assert.equal(rp.getTab(), 'empty');

  // 2. Terminal, Subagents list, and Subagent detail launched from New Tab each show Back to New Tab and return cleanly
  await click({ v5LauncherAct: 'terminal', v5LauncherTab: rp.getActiveTabId() });
  const termId = rp.getActiveTabId();
  assert.ok(render().includes(`data-v5-rp-back-new="${termId}"`), 'Terminal from New Tab must render Back to New Tab');
  await click({ v5RpBackNew: termId });
  assert.equal(rp.getTab(), 'empty');

  await click({ v5RpLaunch: 'subagents', v5LauncherTab: rp.getActiveTabId() });
  assert.ok(render().includes('data-v5-rp-back-new="subagents"'), 'Subagents list from New Tab must render Back to New Tab');
  await click({ v5RpBackNew: 'subagents' });
  assert.equal(rp.getTab(), 'empty');

  await click({ v5LauncherSub: 'sub-7', v5LauncherTab: rp.getActiveTabId() });
  assert.ok(render({ openSubTranscript: { loading: false, name: 'Helper', html: '<div>ok</div>', subagent: subs[0] } }).includes('data-v5-rp-back-new="subagent:sub-7"'), 'Subagent detail from New Tab must render Back to New Tab');
  await click({ v5RpBackNew: 'subagent:sub-7' });
  assert.equal(rp.getTab(), 'empty');

  // 3. Browser from New Tab enables Back to New Tab when history empty, navigates browser history first, then returns to New Tab
  await click({ v5LauncherAct: 'browser', v5LauncherTab: rp.getActiveTabId() });
  const brEmpty = render();
  assert.ok(brEmpty.includes('data-v5-browser-back="1"') && brEmpty.includes('title="Back to New Tab"') && !brEmpty.includes('data-v5-browser-back="1" disabled'), 'Browser from New Tab must enable Back to New Tab when history is empty');
  rp.navigateBrowser('https://example.com/1');
  rp.navigateBrowser('https://example.com/2');
  assert.ok(render().includes('title="Back"'), 'Browser with history must show Back tooltip');
  await click({ v5BrowserBack: '1' });
  assert.equal(rp.getTab(), 'browser');
  assert.equal(rp.getRenderProps().browserState.url, 'https://example.com/1');
  await click({ v5BrowserBack: '1' });
  assert.equal(rp.getTab(), 'empty', 'Browser Back at start of history must return to New Tab');

  // 4. Direct opens (not from New Tab) must NEVER show Back to New Tab
  rp.addTab({ kind: 'files' });
  assert.ok(!render().includes('data-v5-rp-back-new='), 'Direct Files tab must omit Back to New Tab');
  rp.addTab({ kind: 'terminal', forceNew: true });
  assert.ok(!render().includes('data-v5-rp-back-new='), 'Direct Terminal tab must omit Back to New Tab');
  rp.openSubagentTab('sub-7', 'Helper');
  assert.ok(!render({ openSubTranscript: { loading: false, name: 'Helper', html: '<div>ok</div>', subagent: subs[0] } }).includes('data-v5-rp-back-new='), 'Direct Subagent tab must omit Back to New Tab');
  rp.addTab({ kind: 'browser', url: 'https://example.com', forceNew: true });
  const directBr = render();
  assert.ok(directBr.includes('data-v5-browser-back="1" disabled') && !directBr.includes('Back to New Tab'), 'Direct Browser tab must keep Back disabled with no Back to New Tab');
});
