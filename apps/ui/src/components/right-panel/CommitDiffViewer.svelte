<script lang="ts">
  import { hiveNative } from '../../lib/bridge.js';
  import { gitBadgeForStatus, highlightCodeLine, mergeFileWithInlineDiff, parseDiffFileSummaries } from '../../lib/utils/diff.js';
  import { linkifyPlainText } from '../../lib/utils/format.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  type CommitFile = { path: string; status: string; added: number; removed: number; binary?: boolean; diff: string };
  type CommitPayload = { sha: string; shortSha: string; subject: string; body: string; author: string; dateLabel: string; added: number; removed: number; files: CommitFile[] };
  let { projectSlug, sha, onopenfile, onopenhivelink }: { projectSlug: string; sha: string; onopenfile?: (opts: { path: string; commit?: string; diff?: string; line?: number }) => void; onopenhivelink?: (href: string) => void } = $props();
  let data = $state<CommitPayload | null>(null), loading = $state(false), error = $state(''), expanded = $state<string[]>([]), showBody = $state(false), copied = $state(false);
  const stChar = (r?: string): string => { const s = String(r || '').trim().toUpperCase(); return ['A', 'M', 'D', 'R'].includes(s) ? s : (gitBadgeForStatus(r) || (s.startsWith('C') ? 'A' : 'M')); };
  const stCls = (s: string): string => (s === 'A' ? 'good' : s === 'D' ? 'alert' : s === 'R' ? 'accent' : '');
  const fmtTime = (r: Record<string, unknown>): string => {
    const ts = r.authored_at ?? r.committed_at ?? r.timestamp ?? r.at ?? r.date; if (ts == null || ts === '') return '';
    const n = typeof ts === 'number' ? ts : (typeof ts === 'string' && ts.trim() && Number.isFinite(Number(ts)) ? Number(ts) : NaN);
    const ms = Number.isFinite(n) ? (n < 1e12 ? n * 1000 : n) : (typeof ts === 'string' ? Date.parse(ts) : NaN);
    if (!Number.isFinite(ms) || ms <= 0) return typeof ts === 'string' ? ts : '';
    try { return new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).format(new Date(ms)); } catch { return new Date(ms).toLocaleString(); }
  };
  function normCommit(r: Record<string, unknown>, fbSha: string): CommitPayload {
    const full = String(r.sha || r.hash || fbSha || '').trim(), shortSha = String(r.short_sha || full.slice(0, 8)), lines = String(r.message || '').replace(/\r\n/g, '\n').split('\n'), av = r.author_name ?? r.author;
    const author = typeof av === 'string' ? av.trim() : (av && typeof av === 'object' ? String((av as Record<string, unknown>).name || '').trim() : '');
    const byP = new Map(parseDiffFileSummaries(typeof r.diff === 'string' ? r.diff : '').map((d) => [d.path, d])), rf = Array.isArray(r.files) ? (r.files as Array<Record<string, unknown>>) : [];
    const files: CommitFile[] = rf.length ? rf.map((f) => { const p = String(f.path || f.new_path || f.old_path || '').trim(), d = byP.get(p); return { path: p, status: stChar(String(f.status || (f.deleted ? 'D' : 'M'))), added: Number(f.added ?? f.additions ?? d?.added ?? 0) || 0, removed: Number(f.removed ?? f.deletions ?? d?.removed ?? 0) || 0, binary: Boolean(f.binary), diff: String(f.diff || f.patch || d?.diff || '') }; }).filter((f) => f.path) : [...byP.values()].map((d) => ({ path: d.path, status: 'M', added: d.added, removed: d.removed, diff: d.diff }));
    const st = r.stats && typeof r.stats === 'object' ? (r.stats as Record<string, unknown>) : null;
    return { sha: full, shortSha, subject: String(r.subject || r.title || lines[0] || shortSha).trim(), body: String(r.body ?? lines.slice(1).join('\n')).trim(), author, dateLabel: fmtTime(r), added: Number(st?.added ?? st?.additions ?? r.added ?? files.reduce((a, f) => a + f.added, 0)) || 0, removed: Number(st?.removed ?? st?.deletions ?? r.removed ?? files.reduce((a, f) => a + f.removed, 0)) || 0, files };
  }
  $effect(() => {
    const sl = projectSlug.trim(), sh = sha.trim(), ctrl = new AbortController(), get = (u: string) => fetch(u, { credentials: 'same-origin', signal: ctrl.signal });
    data = null; error = ''; showBody = false; copied = false; expanded = [];
    if (!sh) { loading = false; error = 'Commit SHA is missing.'; return; }
    loading = true;
    (async () => {
      try {
        let res = sl ? await get(`/api/projects/${encodeURIComponent(sl)}/commits/${encodeURIComponent(sh)}`) : await get(`/api/commits/${encodeURIComponent(sh)}`);
        if (sl && res.status === 404) res = await get(`/api/commits/${encodeURIComponent(sh)}`);
        if (!res.ok) { let m = `Unable to load commit (${res.status})`; try { const e = (await res.json()) as { error?: string; message?: string }; m = e.error || e.message || m; } catch {} throw new Error(m); }
        const parsed = normCommit((await res.json()) as Record<string, unknown>, sh);
        if (!ctrl.signal.aborted) { data = parsed; expanded = parsed.files.length <= 4 ? parsed.files.map((f) => f.path) : (parsed.files[0] ? [parsed.files[0].path] : []); }
      } catch (e) { if (!ctrl.signal.aborted) error = e instanceof Error ? e.message : 'Unable to load commit.'; }
      finally { if (!ctrl.signal.aborted) loading = false; }
    })();
    return () => { ctrl.abort(); };
  });
  const splitPath = (p: string): [string, string] => { const i = p.lastIndexOf('/'); return i >= 0 ? [p.slice(i + 1), p.slice(0, i)] : [p, '']; };
  const toggleFile = (p: string): void => { expanded = expanded.includes(p) ? expanded.filter((x) => x !== p) : [...expanded, p]; };
  const fileViews = $derived((data?.files ?? []).map((f) => { const open = expanded.includes(f.path); return { f, open, lines: open && !f.binary && f.diff ? mergeFileWithInlineDiff('', f.diff).lines : [] }; }));
  const copySha = (): void => { const t = data?.sha || sha; if (!t) return; void hiveNative.clipboard.writeText(t); copied = true; setTimeout(() => { copied = false; }, 1400); };
  const onRichClick = (e: MouseEvent): void => { const a = (e.target as Element | null)?.closest?.<HTMLAnchorElement>('a[data-hive-href]'); if (!a || !onopenhivelink) return; e.preventDefault(); const h = a.dataset.hiveHref || a.getAttribute('href') || ''; if (h) onopenhivelink(h); };
</script>
<div class="rp-body" data-commit-diff-viewer={sha}>
  {#if loading}<div class="rp-scroll muted" data-commit-loading="1">Loading commit {sha.slice(0, 8)}…</div>
  {:else if error}<div class="rp-scroll diff-del" data-commit-error="1">{error}</div>
  {:else if data}
    <div class="cdv-head" data-commit-header={data.shortSha}>
      <div class="cdv-row"><div class="cdv-l"><code class="cdv-sha" title={data.sha} data-commit-sha={data.sha}>{data.shortSha}</code><button type="button" class="btn ghost cdv-mini" data-commit-copy-sha="1" onclick={copySha}>{copied ? 'Copied' : 'Copy SHA'}</button></div><span class="row-end tabular"><span>{data.files.length} {data.files.length === 1 ? 'file' : 'files'}</span>{#if data.added > 0}<span class="diff-add">+{data.added}</span>{/if}{#if data.removed > 0}<span class="diff-del">-{data.removed}</span>{/if}</span></div>
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions --><div class="cdv-subj" data-commit-subject="1" onclick={onRichClick}>{@html linkifyPlainText(data.subject)}</div>
      <div class="cdv-meta muted">{#if data.author}<span data-commit-author="1">{data.author}</span>{/if}{#if data.dateLabel}<span class="tabular" data-commit-date="1">{data.dateLabel}</span>{/if}{#if data.body}<button type="button" class="cdv-b-btn" data-commit-body-toggle="1" aria-expanded={showBody} onclick={() => { showBody = !showBody; }}><span>{showBody ? 'Hide details' : 'Commit message'}</span><ChevronIcon size={11} rotated={showBody} /></button>{/if}</div>
      {#if data.body && showBody}<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions --><div class="cdv-body" data-commit-body="1" onclick={onRichClick}>{@html linkifyPlainText(data.body)}</div>{/if}
    </div>
    {#if data.files.length === 0}<div class="rp-scroll muted" data-commit-empty="1">No changed files in this commit.</div>
    {:else}
      <div class="rp-scroll cdv-files" data-commit-files="1">
        {#each fileViews as { f, open, lines }, fi (`${f.path}:${fi}`)}
          <section class="cdv-file" data-commit-file={f.path}>
            <div class="cdv-fhd"><button type="button" class="cdv-ftog" data-commit-file-toggle={f.path} aria-expanded={open} onclick={() => toggleFile(f.path)}><ChevronIcon size={12} rotated={open} /><FileTypeIcon path={f.path} /><span class="cdv-fname" title={f.path}><code class="cdv-base">{splitPath(f.path)[0]}</code>{#if splitPath(f.path)[1]}<span class="cdv-dir trunc">{splitPath(f.path)[1]}</span>{/if}</span></button><span class="row-end tabular"><span class={['pill', stCls(f.status)]} data-commit-file-status={f.status}>{f.status}</span>{#if f.added > 0}<span class="diff-add">+{f.added}</span>{/if}{#if f.removed > 0}<span class="diff-del">-{f.removed}</span>{/if}<button type="button" class="btn ghost cdv-mini" data-commit-open-file={f.path} onclick={() => onopenfile?.({ path: f.path, commit: data!.sha || sha, diff: f.diff })}>Open file</button></span></div>
            {#if open}<div class="cdv-fdiff" data-commit-file-diff={f.path}>{#if f.binary}<div class="cdv-msg muted">Binary file changed.</div>{:else if lines.length > 0}<div class="code-scroll cdv-code">{#each lines as r, idx (idx)}{#if r.kind === 'sep'}<div class="cdv-sep" aria-hidden="true"></div>{:else}<div class={['code-line', r.kind === 'add' && 'is-add', r.kind === 'del' && 'is-del']} data-diff-kind={r.kind}><span class="code-ln tabular">{(r.kind === 'del' ? r.oldLn : r.newLn) ?? ''}</span><span class={['code-sig', r.kind === 'add' && 'diff-add', r.kind === 'del' && 'diff-del']}>{r.kind === 'add' ? '+' : r.kind === 'del' ? '-' : ''}</span><code class="code-txt">{@html highlightCodeLine(r.text, f.path)}</code></div>{/if}{/each}</div>{:else}<div class="cdv-msg muted">Diff preview unavailable for this file.</div>{/if}</div>{/if}
          </section>
        {/each}
      </div>
    {/if}
  {:else}<div class="rp-scroll muted" data-commit-empty="1">Commit unavailable.</div>{/if}
</div>
<style>
  .cdv-head{display:flex;flex-direction:column;gap:6px;padding:10px 12px;border-bottom:1px solid var(--line);background:var(--side);flex:none}
  .cdv-row,.cdv-fhd{display:flex;align-items:center;justify-content:space-between;gap:8px} .cdv-l,.cdv-ftog{display:inline-flex;align-items:center;gap:6px;min-width:0} .cdv-ftog{flex:1;text-align:left} .cdv-fname{display:inline-flex;align-items:baseline;gap:6px;min-width:0;overflow:hidden} .cdv-base{font-family:var(--mono);font-size:12px;color:var(--text);white-space:nowrap;flex:none} .cdv-dir{font-family:var(--mono);font-size:11px;color:var(--faint)}
  .cdv-sha{font-family:var(--mono);font-size:var(--t-meta);padding:2px 7px;border-radius:6px;background:var(--surface-2);color:var(--link)} .cdv-mini{padding:2px 7px;font-size:11px}
  .cdv-subj{font-size:var(--t-body);font-weight:600;color:var(--text);word-break:break-word} .cdv-meta{display:flex;align-items:center;flex-wrap:wrap;gap:10px}
  .cdv-b-btn{display:inline-flex;align-items:center;gap:4px;font-size:var(--t-meta);color:var(--muted)} .cdv-b-btn:hover{color:var(--text)}
  .cdv-body{margin-top:2px;padding:8px 10px;border-radius:8px;background:var(--surface);border:1px solid var(--line);font-size:var(--t-meta);color:var(--muted);white-space:pre-wrap;word-break:break-word}
  .cdv-files{display:flex;flex-direction:column;gap:10px;padding:10px 12px} .cdv-file{border:1px solid var(--line);border-radius:var(--r-control);background:var(--bg);overflow:hidden}
  .cdv-fhd{padding:6px 8px;background:var(--surface)} .cdv-fdiff{border-top:1px solid var(--line);background:var(--bg)} .cdv-code{max-height:420px} .cdv-sep{height:1px;margin:4px 0;background:var(--line)} .cdv-msg{padding:8px 10px}
</style>
