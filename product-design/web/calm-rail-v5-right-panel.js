// Unified right-side inspector panel for Hive Web/Mobile: Subagents, Files/Docs, and Machine Browser.
import { cleanLabel, isSubWorking, isSubError } from './calm-rail-v5-model.js';

const ico = (b, sz = 14, sw = 1.7) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV = ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8);
const RP_IC = {
  close: ico('<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>', 14, 1.8),
  back: ico('<polyline points="15 18 9 12 15 6"/>', 14, 1.8),
  fwd: ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8),
  reload: ico('<polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/>', 13, 1.8),
  bookmark: ico('<path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>', 13, 1.8),
  crosshair: ico('<circle cx="12" cy="12" r="7"/><line x1="12" y1="2" x2="12" y2="6"/><line x1="12" y1="18" x2="12" y2="22"/><line x1="2" y1="12" x2="6" y2="12"/><line x1="18" y1="12" x2="22" y2="12"/>', 14, 1.8),
  file: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>', 14, 1.6),
  md: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="8" y1="13" x2="16" y2="13"/><line x1="8" y1="17" x2="13" y2="17"/>', 14, 1.6),
  folder: ico('<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>', 14, 1.6),
  chevRight: ico('<polyline points="9 18 15 12 9 6"/>', 13, 1.8),
  chevDown: ico('<polyline points="6 9 12 15 18 9"/>', 13, 1.8),
};

const agoShort = (now, at) => {
  if (!at) return '';
  const m = Math.max(0, (now - at) / 60000);
  return m < 1 ? 'now' : m < 60 ? `${m | 0}m` : m < 1440 ? `${m / 60 | 0}h` : `${m / 1440 | 0}d`;
};

const fmtBytes = n => {
  const b = Number(n) || 0;
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1).replace(/\.0$/, '')} KB`;
  return `${(b / (1024 * 1024)).toFixed(1).replace(/\.0$/, '')} MB`;
};

const isMarkdownPath = p => /\.(?:md|markdown|mdx)$/i.test(String(p || ''));

export function normalizeBrowserUrl(raw) {
  const s = String(raw || '').trim();
  if (!s) return '';
  if (/^\/(?:app|api)\//i.test(s)) return s;
  if (/^https?:\/\//i.test(s)) return s;
  if (/^(?:localhost|127\.0\.0\.1|\d+\.\d+\.\d+\.\d+)(?::\d+)?(?:\/|$)/i.test(s)) return `http://${s}`;
  return `https://${s}`;
}

export function extractInteractiveDeliverables(task, outcomeText = '') {
  const out = [], seen = new Set(), text = String(outcomeText || '');
  const appRe = /(?<![A-Za-z0-9_@:/-])(?:hive:\/\/app\/|\/app\/)([a-z0-9][a-z0-9._-]{0,95})(?![A-Za-z0-9_/-])/gi;
  let m, hasApp = false;
  while ((m = appRe.exec(text))) {
    const slug = m[1].replace(/\.+$/, '');
    const target = `/app/${slug}`;
    if (slug && !seen.has(target.toLowerCase())) {
      seen.add(target.toLowerCase()); hasApp = true;
      out.push({ kind: 'app', label: `Open /app/${slug}`, target, externalUrl: target });
    }
  }
  if (task && (task.has_view || task.has_custom_view) && Number(task.id) > 0) {
    const target = `/api/tasks/${Number(task.id)}/view`;
    if (!seen.has(target.toLowerCase())) {
      seen.add(target.toLowerCase());
      out.push({ kind: 'task_view', label: hasApp ? 'Open Workspace view' : 'Open interactive dashboard', target, externalUrl: target });
    }
  }
  const htmlRe = /(?<![A-Za-z0-9_@/.:-])((?:~\/|\.\.?\/|\/)?(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+\.html?)(?![A-Za-z0-9_/-]|\.[A-Za-z0-9])/gi;
  while ((m = htmlRe.exec(text))) {
    const p = m[1].replace(/^\.\//, '');
    if (p && !seen.has('file:' + p.toLowerCase())) {
      seen.add('file:' + p.toLowerCase());
      const name = p.split('/').pop() || p;
      out.push({ kind: 'html_file', label: `View ${name}`, target: p, externalUrl: '' });
    }
  }
  return out.slice(0, 4);
}

export function renderInteractiveDeliverablesHtml(task, outcomeText, esc) {
  const items = extractInteractiveDeliverables(task, outcomeText);
  if (!items.length) return '';
  const btns = items.map(it => {
    const openBtn = it.kind === 'html_file'
      ? `<button type="button" class="v5-qbtn" data-v5-open-file="${esc(it.target)}" style="border-color:rgba(91,155,248,.45);background:rgba(19,32,54,.65);color:var(--fg)">${esc(it.label)}</button>`
      : `<button type="button" class="v5-qbtn" data-v5-browser-open-url="${esc(it.target)}" style="border-color:rgba(91,155,248,.45);background:rgba(19,32,54,.65);color:var(--fg)">${esc(it.label)}</button>`;
    const pop = it.externalUrl ? `<a class="v5-qbtn" href="${esc(it.externalUrl)}" target="_blank" rel="noopener" title="Open in new tab" style="padding:0 7px">↗</a>` : '';
    return `<span style="display:inline-flex;gap:3px;align-items:center">${openBtn}${pop}</span>`;
  }).join('');
  return `<div class="v5-acts v5-deliv-bar" style="margin:6px 0 10px;gap:8px">${btns}</div>`;
}

export function sortProjectFiles(rawList = []) {
  const items = (Array.isArray(rawList) ? rawList : [])
    .map(item => {
      if (typeof item === 'string') {
        const clean = item.trim();
        return clean ? { path: clean, relPath: clean, name: clean.split(/[\\/]/).pop() || clean, size: 0 } : null;
      }
      if (!item || typeof item !== 'object' || item.is_dir || item.type === 'dir') return null;
      const p = String(item.path || item.full_path || item.rel_path || item.name || '').trim();
      if (!p) return null;
      const rel = String(item.relPath || item.rel_path || item.relative_path || item.name || p).trim();
      const name = String(item.name || rel.split(/[\\/]/).pop() || p).trim();
      return { path: p, relPath: rel, name, size: Number(item.size || 0) };
    })
    .filter(Boolean);
  return items.sort((a, b) => {
    const am = isMarkdownPath(a.name || a.relPath) ? 0 : 1;
    const bm = isMarkdownPath(b.name || b.relPath) ? 0 : 1;
    if (am !== bm) return am - bm;
    return a.relPath.localeCompare(b.relPath);
  });
}

export function buildProjectFileTree(files = []) {
  const sorted = sortProjectFiles(files);
  const mkNode = (name, dirPath) => ({ name, path: dirPath, dirs: [], files: [], fileCount: 0, _dirMap: new Map() });
  const root = mkNode('', '');
  for (const f of sorted) {
    const norm = String(f.relPath || f.name || f.path || '').replace(/\\/g, '/').replace(/^(?:\.\/|\/)+/, '');
    const parts = norm.split('/').filter(Boolean);
    if (!parts.length) continue;
    let cur = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const seg = parts[i], nextPath = cur.path ? `${cur.path}/${seg}` : seg;
      let child = cur._dirMap.get(seg);
      if (!child) { child = mkNode(seg, nextPath); cur._dirMap.set(seg, child); cur.dirs.push(child); }
      cur = child;
    }
    cur.files.push({ ...f, name: parts[parts.length - 1] || f.name, relPath: norm });
  }
  const finalize = node => {
    delete node._dirMap;
    node.dirs.sort((a, b) => a.name.localeCompare(b.name));
    node.files.sort((a, b) => {
      const am = isMarkdownPath(a.name) ? 0 : 1, bm = isMarkdownPath(b.name) ? 0 : 1;
      return am !== bm ? am - bm : a.name.localeCompare(b.name);
    });
    let count = node.files.length;
    for (const d of node.dirs) count += finalize(d);
    node.fileCount = count;
    return count;
  };
  finalize(root);
  return root;
}

export function normalizeProjectLinks(raw) {
  const saved = [], discovered = [];
  const seenSaved = new Set(), seenDisc = new Set();
  const pushItem = (list, seen, rawItem, isSaved) => {
    if (!rawItem) return;
    const obj = typeof rawItem === 'string' ? { url: rawItem } : rawItem;
    const url = String(obj.url || obj.href || '').trim();
    if (!url) return;
    const key = url.replace(/\/+$/, '').toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    let fallback = url.replace(/^https?:\/\/(?:www\.)?/i, '').replace(/\/$/, '');
    if (fallback.length > 34) fallback = `${fallback.slice(0, 31)}…`;
    list.push({
      id: obj.id || '',
      url,
      title: String(obj.title || obj.label || '').trim() || fallback,
      saved: isSaved,
    });
  };
  if (Array.isArray(raw?.saved)) for (const x of raw.saved) pushItem(saved, seenSaved, x, true);
  if (Array.isArray(raw?.discovered)) for (const x of raw.discovered) if (!seenSaved.has(String(x?.url || x || '').trim().replace(/\/+$/, '').toLowerCase())) pushItem(discovered, seenDisc, x, false);
  const flat = Array.isArray(raw) ? raw : (Array.isArray(raw?.links) ? raw.links : []);
  for (const x of flat) {
    const isSaved = x?.saved === true || x?.pinned === true || x?.source === 'saved' || x?.kind === 'saved';
    if (isSaved) pushItem(saved, seenSaved, x, true);
    else if (!seenSaved.has(String(x?.url || x || '').trim().replace(/\/+$/, '').toLowerCase())) pushItem(discovered, seenDisc, x, false);
  }
  return { saved, discovered };
}

export function formatPickedElementChip(raw = {}) {
  const el = raw?.element && typeof raw.element === 'object' ? raw.element : raw;
  const tag = String(el?.tag || el?.tagName || '').trim().toLowerCase();
  const id = String(el?.id || '').trim().replace(/^#/, '');
  const clsArr = Array.isArray(el?.classes)
    ? el.classes
    : String(el?.className || el?.classes || '').trim().split(/\s+/).filter(Boolean);
  const cls = clsArr.slice(0, 2).map(c => c.replace(/^\./, '')).filter(Boolean);
  if (tag) return `<${tag}${id ? `#${id}` : ''}${cls.length ? `.${cls.join('.')}` : ''}>`;
  const sel = String(el?.selector || '').trim();
  return sel ? `<${sel.slice(0, 36)}>` : '<element>';
}

export function formatPickedElementPrompt(el = {}) {
  const chip = el.chip || formatPickedElementChip(el);
  const selector = String(el.selector || '').trim();
  const url = String(el.url || '').trim();
  const text = String(el.text || '').replace(/\s+/g, ' ').trim().slice(0, 160);
  const meta = [selector ? `selector: \`${selector}\`` : '', url ? `url: ${url}` : ''].filter(Boolean).join(', ');
  return `> Selected element: \`${chip}\`${meta ? ` (${meta})` : ''}${text ? ` — “${text}”` : ''}`;
}

function renderSubagentsPane({ subagents = [], openSubId = '', openSubTranscript = null, now = Date.now(), esc }) {
  if (openSubId) {
    const cur = subagents.find(s => String(s.id) === String(openSubId));
    const name = openSubTranscript?.name || cur?.name || 'Subagent';
    const st = cur ? (isSubWorking(cur) ? 'Running' : (isSubError(cur) ? 'Error' : (agoShort(now, cur.updated) || 'Done'))) : '';
    const body = openSubTranscript?.loading
      ? '<div class="v5-rp-empty">Loading subagent transcript…</div>'
      : (openSubTranscript?.html || '<div class="v5-rp-empty">No recorded messages for this subagent yet.</div>');
    return `<div class="v5-rp-subhead"><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-sub-back="1">← Subagents</button><span class="v5-rp-stitle" title="${esc(cleanLabel(name))}">${esc(cleanLabel(name))}</span>${st ? `<span class="v5-meta">${esc(st)}</span>` : ''}</div><button type="button" class="v5-qbtn" data-v5-sub-refresh="1">Refresh</button></div><div class="v5-rp-scroll"><div class="v5-rp-pad v5-logs-wrap">${body}</div></div>`;
  }
  if (!subagents.length) return '<div class="v5-rp-scroll"><div class="v5-rp-empty">No subagents for this session yet.</div></div>';
  const rows = subagents.map(s => {
    const meta = [s.model, s.effort].map(x => String(x || '').trim()).filter(Boolean).join(', ');
    const isWait = !isSubError(s) && s?.status === 'needs';
    const stHtml = isSubWorking(s)
      ? '<span class="v5-meta">Running</span>'
      : (isSubError(s) ? '<span class="v5-exc alert">Error</span>' : (isWait ? '<span class="v5-exc">Waiting</span>' : `<span class="v5-meta">${esc(agoShort(now, s.updated) || 'Done')}</span>`));
    const lead = isSubWorking(s) ? '<i class="spin" aria-hidden="true"></i>' : `<span class="v5-dot${isSubError(s) ? ' alert' : (isWait ? ' cobalt' : '')}"></span>`;
    const tip = [s.name || 'Subagent', s.activity || s.summary || s.prompt || ''].filter(Boolean).join(' — ');
    return `<button type="button" class="v5-srow" data-v5-sub-id="${esc(s.id)}" title="${esc(tip)}">${lead}<span class="v5-trunc">${esc(cleanLabel(s.name || 'Subagent'))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${meta ? `<span class="v5-meta">${esc(meta)}</span>` : ''}${stHtml}<span class="v5-chev">${CHEV}</span></span></button>`;
  }).join('');
  return `<div class="v5-rp-scroll"><div class="v5-rp-list">${rows}</div></div>`;
}

function renderFilesPane({ fileState = {}, projectFiles = [], filesLoading = false, filesError = '', fileFilter = '', expandedDirs = null, projectSlug = '', renderMd, esc }) {
  const { path = '', loading = false, error = '', data = null, mode = 'rendered', copied = false } = fileState;
  if (path) {
    const cleanPath = String(data?.path || path).split('#')[0];
    const name = data?.name || cleanPath.split(/[\\/]/).filter(Boolean).pop() || 'File';
    const hasToggle = Boolean(data && (data.kind === 'markdown' || (data.kind === 'html' && typeof data.content === 'string')));
    const srcLbl = data?.source === 'mac' ? 'Mac' : data?.source === 'windows' ? 'Windows' : (data?.source === 'vm' || data?.source === 'server' ? 'Cloud' : '');
    const dlHref = data?.raw_url ? `${data.raw_url}${String(data.raw_url).includes('?') ? '&' : '?'}download=1` : '';
    const toggleHtml = hasToggle
      ? `<div class="v5-tabs" role="group" aria-label="View mode"><button type="button" class="v5-tbtn${mode !== 'raw' ? ' on' : ''}" data-v5-file-mode="rendered">Rendered</button><button type="button" class="v5-tbtn${mode === 'raw' ? ' on' : ''}" data-v5-file-mode="raw">Raw</button></div>`
      : '';
    const metaBits = [
      `<span class="v5-rp-fpath" title="${esc(cleanPath)}">${esc(cleanPath)}</span>`,
      data && Number.isFinite(Number(data.size)) ? `<span class="v5-meta">${esc(fmtBytes(data.size))}</span>` : '',
      srcLbl ? `<span class="v5-meta">${esc(srcLbl)}</span>` : '',
      data?.truncated ? '<span class="v5-exc alert">Truncated</span>' : '',
    ].filter(Boolean).join('');
    let body = '';
    if (loading && !data) {
      body = '<div class="v5-rp-empty">Loading file…</div>';
    } else if (error) {
      body = `<div class="v5-rp-pad"><div class="fv-err"><div class="fv-err-msg">${esc(error)}</div><code class="fv-err-path">${esc(cleanPath)}</code><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button><button type="button" class="v5-qbtn" data-v5-file-browse="1">Browse project files</button></div></div></div>`;
    } else if (data) {
      const baseDir = cleanPath.startsWith('/') && !cleanPath.startsWith('/api/files/') && cleanPath.includes('/')
        ? (cleanPath.slice(0, cleanPath.lastIndexOf('/')) || '/')
        : '';
      if (data.kind === 'markdown') {
        body = mode === 'raw'
          ? `<div class="v5-rp-pad"><pre class="fv-code"><code>${esc(data.content || '')}</code></pre></div>`
          : `<div class="v5-rp-pad fv-md">${renderMd ? renderMd(data.content || '', esc, { baseDir, project: projectSlug }) : `<pre class="fv-code"><code>${esc(data.content || '')}</code></pre>`}</div>`;
      } else if (data.kind === 'code' || data.kind === 'text') {
        const langCls = data.language ? ` class="language-${esc(data.language)}"` : '';
        body = `<div class="v5-rp-pad"><pre class="fv-code"><code${langCls}>${esc(data.content || '')}</code></pre></div>`;
      } else if (data.kind === 'image' && data.raw_url) {
        body = `<div class="v5-rp-pad"><button type="button" class="ev-shot" data-v5-file-lightbox="1" style="width:100%"><img src="${esc(data.raw_url)}" alt="${esc(name)}" style="width:100%;max-height:480px;object-fit:contain;background:var(--bg)"><span>${esc(name)}</span></button></div>`;
      } else if (data.kind === 'pdf') {
        body = `<iframe class="v5-rp-frame" src="${esc(data.raw_url)}" title="${esc(name)}"></iframe>`;
      } else if (data.kind === 'html') {
        body = mode === 'raw' && typeof data.content === 'string'
          ? `<div class="v5-rp-pad"><pre class="fv-code"><code class="language-html">${esc(data.content)}</code></pre></div>`
          : `<iframe class="v5-rp-frame" sandbox="allow-scripts allow-popups" src="${esc(data.raw_url)}" title="${esc(name)}"></iframe>`;
      } else {
        body = `<div class="v5-rp-empty"><p style="margin:0 0 10px">Binary file preview is not supported inline.</p>${dlHref ? `<a class="v5-pbtn" href="${esc(dlHref)}" download="${esc(name)}">Download file</a>` : ''}</div>`;
      }
    }
    const isFrame = Boolean(data && (data.kind === 'pdf' || (data.kind === 'html' && mode !== 'raw')));
    return `<div class="v5-rp-fhead"><div class="v5-flex-sb" style="gap:6px"><div class="v5-acts" style="min-width:0;flex:1;flex-wrap:nowrap"><button type="button" class="v5-qbtn" data-v5-file-browse="1" title="Browse project files">← Files</button><span class="v5-rp-stitle" title="${esc(name)}">${esc(name)}</span></div>${toggleHtml}</div><div class="v5-rp-fmeta">${metaBits}</div><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button>${dlHref ? `<a class="v5-qbtn" href="${esc(dlHref)}" download="${esc(name)}">Download</a>` : ''}<button type="button" class="v5-qbtn" data-v5-file-browse="1">Project files</button></div></div><div class="v5-rp-scroll${isFrame ? ' is-frame' : ''}">${body}</div>`;
  }
  const sorted = sortProjectFiles(projectFiles);
  const q = String(fileFilter || '').trim().toLowerCase();
  const filtered = q ? sorted.filter(f => `${f.name} ${f.relPath}`.toLowerCase().includes(q)) : sorted;
  const tree = buildProjectFileTree(filtered);
  const forceExpand = Boolean(q), smartExpand = filtered.length <= 12, hasAnyDirs = tree.dirs.length > 0;
  const isDirOpen = dirPath => {
    if (forceExpand) return true;
    if (expandedDirs instanceof Map) return expandedDirs.has(dirPath) ? Boolean(expandedDirs.get(dirPath)) : smartExpand;
    if (expandedDirs instanceof Set) return expandedDirs.has(dirPath);
    if (Array.isArray(expandedDirs)) return expandedDirs.includes(dirPath);
    if (expandedDirs && typeof expandedDirs === 'object' && Object.prototype.hasOwnProperty.call(expandedDirs, dirPath)) return Boolean(expandedDirs[dirPath]);
    return smartExpand;
  };
  const MAX_ROWS = 300;
  const rowsArr = [];
  const walkTree = (node, depth) => {
    for (const dir of node.dirs) {
      if (rowsArr.length >= MAX_ROWS) return;
      const openDir = isDirOpen(dir.path), pad = 12 + depth * 14;
      rowsArr.push(`<button type="button" class="v5-srow v5-tree-dir${openDir ? ' is-open' : ''}" data-v5-dir-toggle="${esc(dir.path)}" aria-expanded="${openDir}" style="padding-left:${pad}px" title="${esc(dir.path)}"><span class="v5-tree-chev">${openDir ? RP_IC.chevDown : RP_IC.chevRight}</span>${RP_IC.folder}<span class="v5-trunc">${esc(dir.name)}</span><span class="v5-meta">${dir.fileCount}</span></button>`);
      if (openDir) walkTree(dir, depth + 1);
    }
    for (const f of node.files) {
      if (rowsArr.length >= MAX_ROWS) return;
      const fPad = 12 + depth * 14 + (hasAnyDirs ? 14 : 0);
      rowsArr.push(`<button type="button" class="v5-srow v5-tree-file" data-v5-open-file="${esc(f.path)}" style="padding-left:${fPad}px" title="${esc(f.relPath)}">${isMarkdownPath(f.name) ? RP_IC.md : RP_IC.file}<span class="v5-trunc">${esc(f.name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${f.size ? `<span class="v5-meta">${esc(fmtBytes(f.size))}</span>` : ''}<span class="v5-chev">${CHEV}</span></span></button>`);
    }
  };
  walkTree(tree, 0);
  const rows = rowsArr.join('');
  const listBody = filesLoading && !sorted.length
    ? '<div class="v5-rp-empty">Loading project files…</div>'
    : (filesError && !sorted.length ? `<div class="v5-rp-empty">${esc(filesError)}</div>` : (rows ? `<div class="v5-rp-list v5-file-tree" role="tree" aria-label="Project files">${rows}</div>` : `<div class="v5-rp-empty">${projectSlug ? 'No project files found.' : 'Select a project or click any file path in an outcome to open it here.'}</div>`));
  return `<div class="v5-rp-subhead"><input id="v5-files-q" class="v5-in" style="flex:1;height:30px" type="search" value="${esc(fileFilter)}" placeholder="Filter project files…" aria-label="Filter project files"><button type="button" class="v5-qbtn" data-v5-files-refresh="1">Refresh</button></div><div class="v5-rp-scroll">${listBody}</div>`;
}

function renderBrowserPane({ browserState = {}, esc }) {
  const {
    url = '', draftUrl = '', mode = 'interactive', pickMode = false,
    history = [], historyIdx = -1, reloadSeq = 0,
    links = { saved: [], discovered: [] }, linksLoading = false,
    machine = null, machineLoading = false, machineError = '',
  } = browserState;
  const canBack = historyIdx > 0, canFwd = historyIdx >= 0 && historyIdx < history.length - 1;
  const inputVal = draftUrl || url;
  const isSaved = url && (links.saved || []).some(l => l.url.replace(/\/+$/, '').toLowerCase() === url.replace(/\/+$/, '').toLowerCase());
  const toolbar = `<div class="v5-br-bar"><div class="v5-br-nav"><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-back="1" ${canBack ? '' : 'disabled'} aria-label="Back" title="Back">${RP_IC.back}</button><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-fwd="1" ${canFwd ? '' : 'disabled'} aria-label="Forward" title="Forward">${RP_IC.fwd}</button><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-reload="1" ${url ? '' : 'disabled'} aria-label="Reload" title="Reload">${RP_IC.reload}</button><form id="v5-browser-form" class="v5-br-form"><input id="v5-browser-url" class="v5-in v5-br-url" type="text" value="${esc(inputVal)}" placeholder="Enter URL (https://…)" aria-label="Browser URL" autocomplete="off" spellcheck="false"></form><button type="button" class="v5-qbtn v5-br-ibtn${isSaved ? ' on' : ''}" data-v5-browser-save="1" ${url ? '' : 'disabled'} aria-label="Bookmark link" title="Bookmark link">${RP_IC.bookmark}</button></div><div class="v5-br-mode-row"><button type="button" class="v5-qbtn${pickMode ? ' on' : ''}" data-v5-browser-pick="1" aria-pressed="${pickMode}" ${url && mode !== 'machine' ? '' : 'disabled'} title="Pick an element to attach to composer">${RP_IC.crosshair}<span>${pickMode ? 'Picking…' : 'Pick element'}</span></button><div class="v5-tabs" role="group" aria-label="Browser render mode"><button type="button" class="v5-tbtn${mode !== 'machine' ? ' on' : ''}" data-v5-browser-mode="interactive">Interactive</button><button type="button" class="v5-tbtn${mode === 'machine' ? ' on' : ''}" data-v5-browser-mode="machine">Machine Code</button></div></div></div>`;

  const savedChips = (links.saved || []).map(l => `<span class="v5-br-chip on"><button type="button" data-v5-browser-open-url="${esc(l.url)}" title="${esc(l.url)}">${esc(l.title)}</button><button type="button" class="v5-br-chip-x" data-v5-browser-rm-link="${esc(l.url)}" data-v5-browser-rm-id="${esc(l.id)}" aria-label="Remove bookmark">×</button></span>`).join('');
  const discChips = (links.discovered || []).map(l => `<span class="v5-br-chip"><button type="button" data-v5-browser-open-url="${esc(l.url)}" title="${esc(l.url)}">${esc(l.title)}</button><button type="button" class="v5-br-chip-pin" data-v5-browser-pin-link="${esc(l.url)}" data-v5-browser-pin-title="${esc(l.title)}" title="Pin link">Pin</button></span>`).join('');
  const linksBar = (savedChips || discChips || linksLoading)
    ? `<div class="v5-br-links">${savedChips}${discChips}${linksLoading && !savedChips && !discChips ? '<span class="v5-meta">Loading links…</span>' : ''}</div>`
    : '';

  let viewHtml = '';
  if (!url) {
    viewHtml = '<div class="v5-rp-empty">Enter a URL above or open a saved project link.</div>';
  } else if (mode === 'machine') {
    if (machineLoading && !machine) {
      viewHtml = '<div class="v5-rp-empty">Rendering in Machine Browser…</div>';
    } else if (machineError) {
      viewHtml = `<div class="v5-rp-pad"><div class="fv-err"><div class="fv-err-msg">${esc(machineError)}</div><button type="button" class="v5-qbtn" data-v5-browser-reload="1">Retry render</button></div></div>`;
    } else if (machine) {
      const imgSrc = machine.image_url || machine.screenshot_url || machine.image_data_url
        || (machine.png_base64 ? `data:image/png;base64,${machine.png_base64}` : '')
        || (machine.image_base64 ? `data:image/png;base64,${machine.image_base64}` : '')
        || (machine.framebuffer_base64 ? `data:image/png;base64,${machine.framebuffer_base64}` : '');
      const layoutTxt = String(machine.layout_text || machine.layout || machine.dom_text || machine.text || '').trim();
      viewHtml = `<div class="v5-rp-scroll"><div class="v5-rp-pad v5-col" style="gap:12px">${imgSrc ? `<button type="button" class="ev-shot" data-v5-machine-img="${esc(imgSrc)}" style="width:100%"><img src="${esc(imgSrc)}" alt="Machine Browser framebuffer" style="width:100%;display:block;background:var(--bg)"><span>Framebuffer preview</span></button>` : ''}${layoutTxt ? `<pre class="fv-code v5-br-layout"><code>${esc(layoutTxt)}</code></pre>` : (!imgSrc ? '<div class="v5-muted">No framebuffer or layout output returned.</div>' : '')}</div></div>`;
    } else {
      viewHtml = '<div class="v5-rp-empty">Rendering in Machine Browser…</div>';
    }
  } else {
    const isInternal = /^\/(?:app|api)\//i.test(url);
    const frameSrc = isInternal
      ? `${url}${reloadSeq ? `${url.includes('?') ? '&' : '?'}_r=${reloadSeq}` : ''}`
      : `/api/browser/proxy?url=${encodeURIComponent(url)}${reloadSeq ? `&_r=${reloadSeq}` : ''}`;
    viewHtml = `<div class="v5-br-stage"><iframe id="v5-browser-frame" class="v5-br-frame" src="${esc(frameSrc)}" sandbox="allow-scripts allow-forms allow-same-origin allow-popups" title="Machine Browser"></iframe></div>`;
  }
  return `${toolbar}${linksBar}${viewHtml}`;
}

export function renderRightPanelHtml({
  open = false, tab = 'subagents', subagents = [], openSubId = '', openSubTranscript = null,
  fileState = {}, projectFiles = [], filesLoading = false, filesError = '', fileFilter = '', expandedDirs = null,
  browserState = {}, projectSlug = '', now = Date.now(), renderMd = null, esc,
}) {
  if (!open) return '';
  const activeTab = ['subagents', 'files', 'browser'].includes(tab) ? tab : 'subagents';
  const tabs = [
    ['subagents', subagents.length ? `Subagents (${subagents.length})` : 'Subagents'],
    ['files', 'Files'],
    ['browser', 'Browser'],
  ];
  const tabsHtml = `<div class="v5-tabs" role="tablist">${tabs.map(([id, lbl]) => `<button type="button" class="v5-tbtn${activeTab === id ? ' on' : ''}" data-v5-rptab="${id}" role="tab" aria-selected="${activeTab === id}">${esc(lbl)}</button>`).join('')}</div>`;
  let body = '';
  if (activeTab === 'subagents') body = renderSubagentsPane({ subagents, openSubId, openSubTranscript, now, esc });
  else if (activeTab === 'files') body = renderFilesPane({ fileState, projectFiles, filesLoading, filesError, fileFilter, expandedDirs, projectSlug, renderMd, esc });
  else body = renderBrowserPane({ browserState, esc });
  return `<div class="v5-rp-scrim" data-v5-rpanel-close="backdrop"></div><aside id="v5-rpanel" class="v5-rpanel" aria-label="Inspector panel"><header class="v5-rp-head">${tabsHtml}<button type="button" class="v5-qbtn v5-rp-x" data-v5-rpanel-close="btn" aria-label="Close panel" title="Close panel">${RP_IC.close}</button></header><div class="v5-rp-body">${body}</div></aside>`;
}

export function createRightPanelController({
  api, getProjectSlug, getBaseDir, openLightbox, onElementPicked, onOpenInteractive, onRender, onToast,
}) {
  let open = false, tab = 'subagents';
  let fileSeq = 0, copyTimer = 0;
  let lastFilesSlug = '', filesLoading = false, filesError = '', fileFilter = '';
  const filesCache = new Map(), dirStateBySlug = new Map();
  const fileState = { path: '', project: '', loading: false, error: '', data: null, mode: 'rendered', copied: false };

  let lastLinksSlug = '', linksLoading = false, machineSeq = 0;
  const linksCache = new Map();
  const browserState = {
    url: '', draftUrl: '', mode: 'interactive', pickMode: false,
    history: [], historyIdx: -1, reloadSeq: 0,
    links: { saved: [], discovered: [] }, linksLoading: false,
    machine: null, machineLoading: false, machineError: '',
  };

  const currentSlug = () => String(getProjectSlug?.() || '').trim();
  const sendPickMessage = enabled => {
    try {
      const frame = globalThis.document?.getElementById?.('v5-browser-frame');
      frame?.contentWindow?.postMessage({ type: 'hive-browser-pick', enabled: Boolean(enabled) }, '*');
    } catch {}
  };

  const loadProjectFiles = (force = false) => {
    const slug = currentSlug();
    if (!slug) { lastFilesSlug = ''; filesLoading = false; filesError = ''; return; }
    if (!force && filesCache.has(slug) && lastFilesSlug === slug) return;
    lastFilesSlug = slug;
    filesLoading = true; filesError = '';
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/files`).then(r => {
      const list = Array.isArray(r) ? r : (Array.isArray(r?.files) ? r.files : []);
      filesCache.set(slug, sortProjectFiles(list));
      filesLoading = false; filesError = '';
      onRender?.(true);
    }).catch(e => {
      filesLoading = false;
      filesError = e?.message || 'Could not load project files.';
      onRender?.(true);
    });
  };

  const openFile = (rawPath, opts = {}) => {
    const clean = String(rawPath || '').trim();
    if (!clean) return;
    const seq = ++fileSeq;
    const project = String(opts?.project || currentSlug() || '').trim();
    const baseDir = String(opts?.baseDir || getBaseDir?.(project) || '').trim();
    open = true; tab = 'files';
    Object.assign(fileState, { path: clean, project, loading: true, error: '', data: null, mode: 'rendered', copied: false });
    onRender?.(true);
    const qs = new URLSearchParams({ path: clean });
    if (project) qs.set('project', project);
    if (baseDir) qs.set('base_dir', baseDir);
    api(`/api/file-preview?${qs.toString()}`).then(data => {
      if (seq !== fileSeq) return;
      fileState.loading = false;
      fileState.data = data;
      fileState.path = data?.path || clean;
      onRender?.(true);
    }).catch(err => {
      if (seq !== fileSeq) return;
      fileState.loading = false;
      fileState.error = err?.message || 'File not found on Hive server or connected devices.';
      onRender?.(true);
    });
  };

  const loadBrowserLinks = (force = false) => {
    const slug = currentSlug();
    if (!slug) { browserState.links = { saved: [], discovered: [] }; browserState.linksLoading = false; lastLinksSlug = ''; return; }
    if (!force && linksCache.has(slug) && lastLinksSlug === slug) {
      browserState.links = linksCache.get(slug);
      return;
    }
    lastLinksSlug = slug;
    linksLoading = true; browserState.linksLoading = true;
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/links`).then(r => {
      const norm = normalizeProjectLinks(r);
      linksCache.set(slug, norm);
      if (currentSlug() === slug) browserState.links = norm;
      linksLoading = false; browserState.linksLoading = false;
      onRender?.(true);
    }).catch(() => {
      linksLoading = false; browserState.linksLoading = false;
      onRender?.(true);
    });
  };

  const renderMachineCode = targetUrl => {
    const u = String(targetUrl || browserState.url || '').trim();
    if (!u) return;
    const seq = ++machineSeq;
    browserState.machineLoading = true; browserState.machineError = '';
    onRender?.(true);
    api('/api/browser/machine-render', { url: u }).then(r => {
      if (seq !== machineSeq) return;
      browserState.machineLoading = false;
      if (r && r.ok === false && r.error) { browserState.machineError = String(r.error); browserState.machine = null; }
      else browserState.machine = r || {};
      onRender?.(true);
    }).catch(err => {
      if (seq !== machineSeq) return;
      browserState.machineLoading = false;
      browserState.machineError = err?.message || 'Machine render failed.';
      onRender?.(true);
    });
  };

  const navigateBrowser = (rawUrl, { pushHistory = true } = {}) => {
    const u = normalizeBrowserUrl(rawUrl);
    if (!u) return;
    browserState.url = u;
    browserState.draftUrl = u;
    browserState.pickMode = false;
    browserState.machine = null;
    browserState.machineError = '';
    if (pushHistory) {
      const trimmed = browserState.history.slice(0, browserState.historyIdx + 1);
      if (trimmed.at(-1) !== u) { trimmed.push(u); browserState.history = trimmed; browserState.historyIdx = trimmed.length - 1; }
    }
    if (browserState.mode === 'machine') renderMachineCode(u);
    else onRender?.(true);
  };

  const setOpen = (nextOpen, nextTab = '') => {
    open = Boolean(nextOpen);
    if (nextTab && ['subagents', 'files', 'browser'].includes(nextTab)) tab = nextTab;
    if (open) {
      if (tab === 'files' && !fileState.path) loadProjectFiles(false);
      if (tab === 'browser') loadBrowserLinks(false);
    } else if (browserState.pickMode) {
      browserState.pickMode = false;
      sendPickMessage(false);
    }
    onRender?.(true);
  };

  const handleMessage = e => {
    const d = e?.data;
    if (!d || typeof d !== 'object') return;
    if (d.type === 'hive-element-picked') {
      const el = d.element && typeof d.element === 'object' ? d.element : d;
      const chip = formatPickedElementChip(el);
      const picked = {
        chip,
        selector: String(el.selector || '').trim(),
        tag: String(el.tag || el.tagName || '').trim().toLowerCase(),
        url: String(el.url || browserState.url || '').trim(),
        text: String(el.text || el.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 180),
      };
      browserState.pickMode = false;
      sendPickMessage(false);
      onElementPicked?.(picked);
      onRender?.(true);
    }
  };

  const handleClick = async (e, ctx = {}) => {
    const b = e.target?.closest?.('[data-v5-rpanel-toggle],[data-v5-rpanel-close],[data-v5-rptab],[data-v5-dir-toggle],[data-v5-file-browse],[data-v5-file-mode],[data-v5-file-copy],[data-v5-file-lightbox],[data-v5-open-file],[data-v5-files-refresh],[data-v5-browser-back],[data-v5-browser-fwd],[data-v5-browser-reload],[data-v5-browser-save],[data-v5-browser-pick],[data-v5-browser-mode],[data-v5-browser-open-url],[data-v5-browser-pin-link],[data-v5-browser-rm-link],[data-v5-machine-img]');
    if (!b) return false;
    const d = b.dataset;
    if (d.v5RpanelToggle) { setOpen(!open); return true; }
    if (d.v5RpanelClose) {
      if (d.v5RpanelClose === 'backdrop' && e.target !== b) return true;
      setOpen(false); return true;
    }
    if (d.v5Rptab) { setOpen(true, d.v5Rptab); return true; }
    if (d.v5DirToggle !== undefined) {
      const slug = currentSlug(), dirPath = d.v5DirToggle;
      if (!dirStateBySlug.has(slug)) dirStateBySlug.set(slug, new Map());
      const dm = dirStateBySlug.get(slug), total = (filesCache.get(slug) || []).length;
      const cur = dm.has(dirPath) ? dm.get(dirPath) : (total <= 12);
      dm.set(dirPath, !cur);
      onRender?.(true);
      return true;
    }
    if (d.v5FileBrowse) { fileState.path = ''; fileState.data = null; fileState.error = ''; loadProjectFiles(false); onRender?.(true); return true; }
    if (d.v5FileMode) { fileState.mode = d.v5FileMode === 'raw' ? 'raw' : 'rendered'; onRender?.(true); return true; }
    if (d.v5FileCopy) {
      const val = fileState.data?.path || fileState.path;
      if (val) globalThis.navigator?.clipboard?.writeText?.(val)?.catch?.(() => {});
      fileState.copied = true; onRender?.(true);
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => { fileState.copied = false; onRender?.(true); }, 1400);
      return true;
    }
    if (d.v5FileLightbox && fileState.data?.raw_url) { openLightbox?.(fileState.data.raw_url, fileState.data.name || 'Image'); return true; }
    if (d.v5OpenFile) { onOpenInteractive?.(); openFile(d.v5OpenFile); return true; }
    if (d.v5FilesRefresh) { loadProjectFiles(true); return true; }
    if (d.v5BrowserBack && browserState.historyIdx > 0) { browserState.historyIdx -= 1; navigateBrowser(browserState.history[browserState.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserFwd && browserState.historyIdx < browserState.history.length - 1) { browserState.historyIdx += 1; navigateBrowser(browserState.history[browserState.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserReload && browserState.url) {
      if (browserState.mode === 'machine') renderMachineCode(browserState.url);
      else { browserState.reloadSeq += 1; onRender?.(true); }
      return true;
    }
    if (d.v5BrowserPick && browserState.url && browserState.mode !== 'machine') {
      browserState.pickMode = !browserState.pickMode;
      sendPickMessage(browserState.pickMode);
      onRender?.(true);
      return true;
    }
    if (d.v5BrowserMode) {
      const next = d.v5BrowserMode === 'machine' ? 'machine' : 'interactive';
      if (next !== browserState.mode) {
        browserState.mode = next;
        if (next === 'machine') { browserState.pickMode = false; sendPickMessage(false); if (browserState.url) renderMachineCode(browserState.url); else onRender?.(true); }
        else onRender?.(true);
      }
      return true;
    }
    if (d.v5BrowserOpenUrl) { onOpenInteractive?.(); setOpen(true, 'browser'); navigateBrowser(d.v5BrowserOpenUrl); return true; }
    if (d.v5BrowserSave || d.v5BrowserPinLink) {
      const slug = currentSlug(), targetUrl = d.v5BrowserPinLink || browserState.url;
      if (!slug || !targetUrl) return true;
      try {
        await api(`/api/projects/${encodeURIComponent(slug)}/links`, { url: targetUrl, title: d.v5BrowserPinTitle || '' }, 'POST');
        loadBrowserLinks(true);
      } catch (err) { onToast?.({ title: 'Could not save link', detail: err?.message || 'Request failed' }); }
      return true;
    }
    if (d.v5BrowserRmLink) {
      const slug = currentSlug(), lid = String(d.v5BrowserRmId || '').trim();
      if (!slug) return true;
      try {
        if (lid) await api(`/api/projects/${encodeURIComponent(slug)}/links/${encodeURIComponent(lid)}`, undefined, 'DELETE');
        else await api(`/api/projects/${encodeURIComponent(slug)}/links`, { url: d.v5BrowserRmLink }, 'DELETE');
        loadBrowserLinks(true);
      } catch (err) { onToast?.({ title: 'Could not remove link', detail: err?.message || 'Request failed' }); }
      return true;
    }
    if (d.v5MachineImg) { openLightbox?.(d.v5MachineImg, 'Machine Browser preview'); return true; }
    return false;
  };

  const handleInput = e => {
    if (e.target?.id === 'v5-files-q') { fileFilter = e.target.value; onRender?.(true); return true; }
    if (e.target?.id === 'v5-browser-url') { browserState.draftUrl = e.target.value; return true; }
    return false;
  };

  const handleSubmit = e => {
    if (e.target?.id === 'v5-browser-form') {
      e.preventDefault();
      const inp = e.target.querySelector?.('#v5-browser-url');
      navigateBrowser(inp?.value || browserState.draftUrl);
      return true;
    }
    return false;
  };

  const syncProject = slug => {
    const s = String(slug || '').trim();
    if (!open || !s) return;
    if (tab === 'files' && !fileState.path && lastFilesSlug !== s) loadProjectFiles(false);
    if (tab === 'browser' && lastLinksSlug !== s) loadBrowserLinks(false);
  };

  return {
    isOpen: () => open,
    getTab: () => tab,
    setOpen,
    openFile,
    navigateBrowser,
    syncProject,
    handleClick,
    handleInput,
    handleSubmit,
    handleMessage,
    getRenderProps: () => {
      const slug = currentSlug();
      return {
        open,
        tab,
        fileState: { ...fileState },
        projectFiles: filesCache.get(slug) || [],
        filesLoading,
        filesError,
        fileFilter,
        expandedDirs: dirStateBySlug.get(slug) || new Map(),
        browserState: { ...browserState, links: linksCache.get(slug) || browserState.links },
        projectSlug: slug,
      };
    },
  };
}
