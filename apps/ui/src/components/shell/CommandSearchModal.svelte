<script lang="ts">
  import { fetchActiveRules, searchWorkspace } from '../../lib/api/client.js';
  import type { FullSettingsTab } from '../../lib/api/settings-api.js';
  import type { ActiveRuleItem, HiveProject, HiveTask, ProjectTab, SettingsTab, SidebarSessionSummary, WorkspaceSearchHit } from '../../lib/types/hive.js';

  type Row = Omit<WorkspaceSearchHit, 'kind'> & { kind: WorkspaceSearchHit['kind'] | 'project' | 'session' | 'settings' | 'nav'; settingsTab?: FullSettingsTab };
  const SETTINGS_SECTIONS: ReadonlyArray<{ tab: FullSettingsTab; title: string; keys: string }> = [
    { tab: 'general', title: 'General', keys: 'settings autonomy approvals developer updates' },
    { tab: 'devices', title: 'Devices', keys: 'settings mac cloud vm phone pair qr nodes' },
    { tab: 'ai', title: 'AI', keys: 'settings ai accounts quota codex claude gemini model' },
    { tab: 'voice', title: 'Voice', keys: 'settings voice dictation parakeet tts speech' },
    { tab: 'rules', title: 'Rules & Vault', keys: 'settings rules proposals vault passwords logins' },
    { tab: 'knowledge', title: 'Knowledge', keys: 'settings knowledge memory objects profile' },
    { tab: 'advanced', title: 'Advanced', keys: 'settings advanced mdm autopilot enterprise' },
  ];

  let { open, projects, tasks, sessions = [], activeProject = '', devMode = false, onclose, onopenhome, onopenaddons, onopenproject, onopentask, onopensettings }: {
    open: boolean; projects: HiveProject[]; tasks: HiveTask[]; sessions?: SidebarSessionSummary[]; activeProject?: string; devMode?: boolean;
    onclose: () => void; onopenhome: () => void; onopenaddons: () => void; onopenproject: (slug: string, tab?: ProjectTab) => void;
    onopentask: (id: number, hint?: Partial<HiveTask>) => void; onopensettings: (tab?: SettingsTab | FullSettingsTab, focus?: string) => void;
  } = $props();

  let query = $state(''), remote = $state<WorkspaceSearchHit[]>([]), rules = $state<ActiveRuleItem[]>([]), loading = $state(false), sel = $state(0), inputEl = $state<HTMLInputElement | null>(null), reqGen = 0;
  const labels: Record<Row['kind'], string> = { prompt: 'Prompt', task: 'Task', outcome: 'Outcome', rule: 'Rule', knowledge: 'Knowledge', project: 'Project', session: 'Session', settings: 'Settings', nav: 'Page' };
  const projLabel = (slug?: string): string => { if (!slug) return ''; const p = projects.find((x) => x.slug.toLowerCase() === slug.toLowerCase()); return p?.name || p?.title || slug; };
  const matchTokens = (hay: string, toks: string[]): boolean => { const low = hay.toLowerCase(); return toks.length > 0 && toks.every((t) => low.includes(t)); };
  const parseRules = (raw: unknown): ActiveRuleItem[] => Array.isArray(raw) ? raw : (raw && typeof raw === 'object' && Array.isArray((raw as { rules?: unknown }).rules) ? ((raw as { rules: ActiveRuleItem[] }).rules) : []);

  $effect(() => {
    if (!open) return;
    query = ''; remote = []; loading = false; sel = 0; queueMicrotask(() => inputEl?.focus());
    let alive = true;
    fetchActiveRules().then((r) => { if (alive) rules = parseRules(r); }).catch(() => {});
    return () => { alive = false; };
  });
  $effect(() => {
    const trimmed = query.trim(), gen = ++reqGen;
    if (!open || !trimmed) { remote = []; loading = false; return; }
    loading = true; const ac = new AbortController();
    const timer = setTimeout(() => { searchWorkspace(trimmed, activeProject || undefined, 40, ac.signal).then((res) => { if (gen === reqGen) { remote = Array.isArray(res.results) ? res.results : []; loading = false; } }).catch(() => { if (gen === reqGen) loading = false; }); }, 150);
    return () => { clearTimeout(timer); ac.abort(); };
  });

  const rows = $derived.by<Row[]>(() => {
    const trimmed = query.trim();
    const sessRows: Row[] = sessions.map((s): Row => ({ kind: 'session', id: `session:${s.taskId}`, task_id: s.taskId, project: s.projectSlug, title: s.title, snippet: (s.rep.outcome || s.rep.progress || '').slice(0, 120), status: s.rep.status, at: s.latest }));
    const setRows: Row[] = SETTINGS_SECTIONS.map((s): Row => ({ kind: 'settings', id: `settings:${s.tab}`, settingsTab: s.tab, title: s.title, snippet: '' }));
    const navs: Row[] = [{ kind: 'nav', id: 'nav:home', title: 'Home', snippet: 'Workspace overview' }, ...projects.map((p): Row => ({ kind: 'project', id: `proj:${p.slug}`, project: p.slug, title: p.name || p.title || p.slug, snippet: p.path || '' })), ...sessRows, { kind: 'nav', id: 'nav:addons', title: 'Add-ons', snippet: 'Marketplace and integrations' }, { kind: 'nav', id: 'nav:settings', title: 'Settings', snippet: 'Rules, memories, and preferences' }];
    if (!trimmed) return navs.slice(0, 14);
    const toks = trimmed.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean), seen = new Set<string>(), out: Row[] = [], push = (r: Row) => { if (!seen.has(r.id)) { seen.add(r.id); out.push(r); } };
    for (const h of remote) push(h);
    for (const r of rules) if (matchTokens(`r${r.id} rule ${r.id} ${r.text} ${r.scope ?? ''} ${r.quote ?? ''}`, toks)) push({ kind: 'rule', id: `rule:${r.id}`, title: r.text, snippet: r.scope || 'Global' });
    for (const s of setRows) { const meta = SETTINGS_SECTIONS.find((x) => x.tab === s.settingsTab); if (matchTokens(`${s.title} ${meta?.keys ?? ''}`, toks)) push(s); }
    for (const n of navs) if (matchTokens(`${n.title} ${n.project ?? ''} ${n.snippet ?? ''}`, toks)) push(n);
    for (const t of tasks) if (matchTokens(`${t.id} ${t.title} ${t.project ?? ''} ${t.quote ?? ''} ${t.progress ?? ''} ${t.outcome ?? ''}`, toks)) push({ kind: 'task', id: `task:${t.id}`, task_id: t.id, project: t.project ?? '', title: t.title || `Task #${t.id}`, snippet: (t.outcome || t.progress || t.quote || '').slice(0, 140), status: t.status, at: t.updated ?? t.at });
    return out.slice(0, 50);
  });
  $effect(() => { if (sel >= rows.length) sel = Math.max(0, rows.length - 1); });

  function activate(h: Row): void {
    onclose();
    if (h.kind === 'task' || h.kind === 'outcome' || h.kind === 'session') { if (h.task_id) onopentask(h.task_id, { title: h.title, project: h.project, status: h.status, updated: h.at }); }
    else if (h.kind === 'prompt') { if (h.project) onopenproject(h.project, 'prompts'); else if (h.task_id) onopentask(h.task_id, { title: h.title, project: h.project, updated: h.at }); }
    else if (h.kind === 'rule') { const m = h.id.match(/(\d+)$/); onopensettings('rules', m ? `r:${m[1]}` : h.id); }
    else if (h.kind === 'knowledge') onopensettings('knowledge', h.id);
    else if (h.kind === 'settings') onopensettings(h.settingsTab ?? 'general');
    else if (h.kind === 'project' && h.project) onopenproject(h.project, 'prompts');
    else if (h.id === 'nav:home') onopenhome();
    else if (h.id === 'nav:addons') onopenaddons();
    else if (h.id === 'nav:settings') onopensettings('general');
  }
  function onKey(e: KeyboardEvent): void { const cur = rows[sel]; if (e.key === 'Escape') { e.preventDefault(); onclose(); } else if (e.key === 'ArrowDown' && rows.length) { e.preventDefault(); sel = (sel + 1) % rows.length; } else if (e.key === 'ArrowUp' && rows.length) { e.preventDefault(); sel = (sel - 1 + rows.length) % rows.length; } else if (e.key === 'Enter' && cur) { e.preventDefault(); activate(cur); } }
</script>
{#if open}
  <div class="cmdk-backdrop" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}>
    <div class="cmdk-dialog" role="dialog" tabindex="-1" aria-modal="true" aria-label="Search workspace" data-command-search="1" onkeydown={onKey}>
      <div class="cmdk-head"><input bind:this={inputEl} class="cmdk-input" type="search" bind:value={query} placeholder="Search prompts, tasks, sessions, rules, and settings" autocomplete="off" spellcheck="false" />{#if loading}<span class="faint" data-search-loading="1">Searching…</span>{/if}</div>
      <div class="cmdk-list" role="listbox">
        {#each rows as h, i (h.id)}
          <button type="button" role="option" aria-selected={i === sel} class={['cmdk-row', i === sel && 'active']} data-search-hit={h.id} onmouseenter={() => { sel = i; }} onclick={() => activate(h)}>
            <div class="cmdk-meta"><span class="pill">{labels[h.kind]}</span>{#if h.project}<span class="cmdk-proj">{projLabel(h.project)}</span>{/if}{#if devMode && h.task_id}<span class="faint">#{h.task_id}</span>{/if}</div>
            <div class="cmdk-title trunc">{h.title}</div>
            {#if h.snippet && h.snippet.trim().toLowerCase() !== h.title.trim().toLowerCase()}<div class="cmdk-snip">{h.snippet}</div>{/if}
          </button>
        {:else}<div class="muted" style="padding:18px 14px">{loading ? 'Searching workspace…' : 'No matching prompts, tasks, sessions, rules, or settings.'}</div>{/each}
      </div>
    </div>
  </div>
{/if}
