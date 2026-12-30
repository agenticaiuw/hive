import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../App.svelte';
import { resetStateEtag } from '../lib/api/client.js';
import { parseHiveLink } from '../lib/utils/hive-links.js';
import { linkifyPlainText, renderRichMarkdown } from '../lib/utils/format.js';

const okJson = (data: unknown, status = 200) =>
  new Response(JSON.stringify(data), { status, headers: { 'Content-Type': 'application/json' } });

const waitTick = () => new Promise((r) => setTimeout(r, 30));

describe('All 8 clickable hive:// data-object deep-links end-to-end', () => {
  beforeEach(() => {
    document.body.innerHTML = '';
    localStorage.clear();
    resetStateEtag();
    vi.restoreAllMocks();
    window.history.replaceState(null, '', '/');
  });

  it('parses and linkifies all 8 hive:// schemes in markdown, backticks, and plain text while stripping raw [M<id>]', () => {
    expect(parseHiveLink('hive://memory/12')).toEqual({ kind: 'memory', id: 12 });
    expect(parseHiveLink('hive://commit/a1b2c3d?project=alpha')).toEqual({ kind: 'commit', sha: 'a1b2c3d', project: 'alpha' });
    expect(parseHiveLink('hive://subagent/sub-uuid-99?task=5')).toEqual({ kind: 'subagent', id: 'sub-uuid-99', taskId: 5 });
    expect(parseHiveLink('hive://project/beta?tab=done')).toEqual({ kind: 'project', slug: 'beta', tab: 'done' });
    expect(parseHiveLink('hive://task/77?log=9')).toEqual({ kind: 'task', id: 77, logId: 9 });
    expect(parseHiveLink('hive://object/88')).toEqual({ kind: 'object', id: 88 });
    expect(parseHiveLink('hive://bug_class/88')).toEqual({ kind: 'object', id: 88 });
    expect(parseHiveLink('hive://device/mac-1')).toEqual({ kind: 'device', id: 'mac-1' });
    expect(parseHiveLink('hive://vault/github.com')).toEqual({ kind: 'vault', domain: 'github.com' });

    const md = renderRichMarkdown(
      'See [Pref](hive://memory/12) [M12], `hive://commit/a1b2c3d`, hive://subagent/sub-uuid-99, hive://project/beta, hive://task/77, hive://object/88, hive://device/mac-1, and hive://vault/github.com.'
    );
    expect(md).not.toContain('[M12]');
    for (const href of [
      'hive://memory/12',
      'hive://commit/a1b2c3d',
      'hive://subagent/sub-uuid-99',
      'hive://project/beta',
      'hive://task/77',
      'hive://object/88',
      'hive://device/mac-1',
      'hive://vault/github.com',
    ]) {
      expect(md).toContain(`data-hive-href="${href}"`);
    }

    const plain = linkifyPlainText('Handoff to [Task 77](hive://task/77) and hive://commit/deadbeef.');
    expect(plain).toContain('data-hive-href="hive://task/77"');
    expect(plain).toContain('data-hive-href="hive://commit/deadbeef"');
  });

  it('routes all 8 clickable hive:// deep-links across Task Detail, Right Panel, and Settings tabs', async () => {
    const calls: Array<{ method: string; url: string; body?: string }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input);
      const method = (init?.method || 'GET').toUpperCase();
      const body = typeof init?.body === 'string' ? init.body : undefined;
      calls.push({ method, url, body });

      if (url === '/api/me') return okJson({ ok: true });
      if (url === '/api/dev-mode') return okJson({ enabled: true, developer_mode: true });
      if (url === '/api/state?view=dashboard') {
        return okJson({
          projects: [
            { slug: 'alpha', name: 'Alpha', path: '/repo/alpha' },
            { slug: 'beta', name: 'Beta', path: '/repo/beta' },
          ],
          tasks: [
            {
              id: 50,
              project: 'alpha',
              title: 'Release audit',
              status: 'done',
              progress: 'Depends on [Dep Task](hive://task/77)',
              outcome_complete: true,
              outcome: [
                '[Memory 12](hive://memory/12)',
                '[Commit a1b2c3d](hive://commit/a1b2c3d)',
                '[Subagent 99](hive://subagent/sub-uuid-99)',
                '[Project Beta](hive://project/beta)',
                '[Task 77](hive://task/77)',
                '[Object 88](hive://object/88)',
                '[Device Mac](hive://device/mac-1)',
                '[Vault GitHub](hive://vault/github.com)',
              ].join(' '),
            },
            { id: 77, project: 'alpha', title: 'Downstream verification', status: 'done', outcome: 'Verified downstream.' },
          ],
          subagents: [],
          approvals: [],
          nodes: [{ id: 'mac-1', kind: 'mac', name: 'MacBook Pro', online: true, seen: Date.now() - 2000 }],
        });
      }
      if (url === '/api/tasks/50/outcome') {
        return okJson({
          id: 50,
          project: 'alpha',
          title: 'Release audit',
          status: 'done',
          progress: 'Depends on [Dep Task](hive://task/77)',
          outcome: [
            '[Memory 12](hive://memory/12)',
            '[Commit a1b2c3d](hive://commit/a1b2c3d)',
            '[Subagent 99](hive://subagent/sub-uuid-99)',
            '[Project Beta](hive://project/beta)',
            '[Task 77](hive://task/77)',
            '[Object 88](hive://object/88)',
            '[Device Mac](hive://device/mac-1)',
            '[Vault GitHub](hive://vault/github.com)',
          ].join(' '),
          influences: [{ kind: 'memory', id: 12, title: 'Timezone pref', default_action: 'Use UTC', changed_to: 'Use America/Chicago' }],
          log: [],
        });
      }
      if (url === '/api/tasks/77/outcome') {
        return okJson({ id: 77, project: 'alpha', title: 'Downstream verification', status: 'done', outcome: 'Verified downstream.', log: [] });
      }
      if (url === '/api/projects/alpha/commits/a1b2c3d' || url === '/api/commits/a1b2c3d') {
        return okJson({
          ok: true,
          project: 'alpha',
          sha: 'a1b2c3d4e5f6789012345678901234567890abcd',
          short_sha: 'a1b2c3d',
          subject: 'Add unified commit diff viewer',
          body: 'Detailed commit message body.',
          author: 'Dev Engineer',
          author_email: 'dev@example.com',
          authored_at: Date.now() - 60000,
          parents: ['0000001'],
          stats: { files: 1, added: 3, removed: 1 },
          files: [{ path: 'src/viewer.ts', status: 'M', added: 3, removed: 1, binary: false, truncated: false, diff: '@@ -1,2 +1,4 @@\n-const oldVal = 1;\n+const newVal = 2;\n+export { newVal };' }],
        });
      }
      if (url.startsWith('/api/subagents/sub-uuid-99')) {
        return okJson({
          id: 'sub-uuid-99',
          task_id: 50,
          parent_task_id: 50,
          project: 'alpha',
          subagent: { id: 'sub-uuid-99', name: 'Telemetry Auditor', status: 'done', model: 'gemini-helium' },
          log: [{ id: 1, at: Date.now() - 5000, who: 'agent', text: 'Finished audit — see [Task 77](hive://task/77)' }],
          cursor: 1,
          has_more: false,
        });
      }
      if (url === '/api/memory' || url.startsWith('/api/memory?')) {
        return okJson({
          profile: [{ id: 12, key: 'timezone', value: 'America/Chicago', category: 'preference', tier: 'profile' }],
          contacts: [],
          playbooks: [],
        });
      }
      if (url === '/api/memory/12' && method === 'GET') {
        return okJson({ ok: true, item: { id: 12, tier: 'profile', key: 'timezone', value: 'America/Chicago', category: 'preference' } });
      }
      if (url === '/api/memory/12' && method === 'PUT') {
        return okJson({ ok: true, item: { id: 12, tier: 'profile', key: 'timezone', value: 'America/New_York', category: 'preference' } });
      }
      if (url === '/api/objects' || url.startsWith('/api/objects?')) {
        return okJson([
          {
            id: 88,
            kind: 'bug_class',
            scope: 'project:alpha',
            status: 'open',
            title: 'Stale prompt replay',
            data: { invariant: 'Persist last prompt hash', detection_pattern: 'last_prompt:', prevention_guard: 'tests_inbox.rs' },
          },
        ]);
      }
      if (url === '/api/objects/88' && method === 'GET') {
        return okJson({
          id: 88,
          kind: 'bug_class',
          scope: 'project:alpha',
          status: 'open',
          title: 'Stale prompt replay',
          data: { invariant: 'Persist last prompt hash', detection_pattern: 'last_prompt:', prevention_guard: 'tests_inbox.rs' },
        });
      }
      if (url === '/api/objects/88' && method === 'PUT') {
        return okJson({ ok: true, id: 88 });
      }
      if (url.startsWith('/api/vitals')) {
        return okJson({
          pressure: 'ok',
          alerts: [{ id: 'mac_disk', severity: 'warn', summary: 'MacBook Pro disk low: 15GB free', scope: 'node:mac' }],
          vm: { active_workers: 2, disk: { free_gb: 30.3, total_gb: 95.8, used_pct: 69 }, ram: { avail_mb: 8200, total_mb: 12000, used_pct: 31 }, cpu: { cores: 2, load1: 1.1 } },
          nodes: [{ id: 'mac-1', kind: 'mac', name: 'MacBook Pro', online: true, battery_pct: 92, power_source: 'AC Power', disk: { free_gb: 28, total_gb: 500, used_pct: 94 }, ram: { avail_gb: 11, total_gb: 24, used_pct: 54 }, cpu: { cores: 8, load1: 1.4 } }],
        });
      }
      if (url === '/api/rules' || url.startsWith('/api/rules?')) return okJson([]);
      if (url === '/api/vault' || url === '/api/credentials') {
        return okJson({ credentials: [{ kind: 'login', site: 'github.com', url: 'https://github.com/login', username: 'octocat' }] });
      }
      if (url === '/api/nodes') return okJson([{ id: 'mac-1', kind: 'mac', name: 'MacBook Pro', online: true }]);
      return okJson({ ok: true, prompts: [], tasks: [], files: [], changes: [] });
    });

    window.history.replaceState(null, '', '/#task=50');
    const target = document.createElement('div');
    document.body.appendChild(target);
    const app = mount(App, { target });
    await waitTick();
    await waitTick();
    flushSync();

    // 1. Click hive://commit/a1b2c3d -> Right Panel Commit Diff Viewer opens with file & diff
    const clickLink = async (href: string) => {
      const a = target.querySelector(`a[data-hive-href="${href}"]`) as HTMLAnchorElement | null;
      expect(a, `Expected link ${href} to be rendered`).toBeTruthy();
      a!.click();
      flushSync();
      await waitTick();
      await waitTick();
      flushSync();
    };

    await clickLink('hive://commit/a1b2c3d');
    expect(target.textContent).toContain('Add unified commit diff viewer');
    expect(target.textContent).toContain('viewer.ts');
    expect(target.textContent).toContain('newVal');

    // 2. Click hive://subagent/sub-uuid-99 -> Right Panel Subagent tab loads archived/direct transcript
    await clickLink('hive://subagent/sub-uuid-99');
    expect(calls.some((c) => c.url.startsWith('/api/subagents/sub-uuid-99'))).toBe(true);
    expect(target.textContent).toContain('Telemetry Auditor');
    expect(target.textContent).toContain('Finished audit');

    // 3. Click hive://task/77 inside subagent transcript -> opens Task 77 directly
    const subTaskLink = target.querySelector('[data-right-panel] a[data-hive-href="hive://task/77"]') as HTMLAnchorElement | null;
    expect(subTaskLink).toBeTruthy();
    subTaskLink!.click();
    flushSync();
    await waitTick();
    flushSync();
    expect(target.textContent).toContain('Downstream verification');

    // Navigate back to Task 50 to test remaining links
    const backBtn = target.querySelector('a[data-hive-href="hive://task/50"]') as HTMLAnchorElement | null;
    if (!backBtn) {
      window.dispatchEvent(new CustomEvent('hive-test-noop'));
    }
    // Open Task 50 via hashchange
    window.location.hash = '#task=50';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await waitTick();
    await waitTick();
    flushSync();

    // 4. Click hive://memory/12 -> Settings -> Knowledge -> Facts focused in edit mode
    await clickLink('hive://memory/12');
    const memRow = target.querySelector('[data-memory-id="12"]') as HTMLElement | null;
    expect(memRow).toBeTruthy();
    expect(memRow?.classList.contains('is-hit')).toBe(true);
    const valInput = target.querySelector('[data-memory-edit-value]') as HTMLTextAreaElement | HTMLInputElement | null;
    expect(valInput?.value).toContain('America/Chicago');

    // Return to Task 50 and click hive://object/88 -> Settings -> Knowledge -> Objects in inspect/edit mode
    window.location.hash = '#task=50';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await waitTick();
    await waitTick();
    flushSync();
    await clickLink('hive://object/88');
    const objRow = target.querySelector('[data-object-id="88"]') as HTMLElement | null;
    expect(objRow).toBeTruthy();
    expect(objRow?.classList.contains('is-hit')).toBe(true);
    const invInput = target.querySelector('[data-object-edit-invariant="88"]') as HTMLInputElement | null;
    expect(invInput?.value).toBe('Persist last prompt hash');
    const objSave = target.querySelector('[data-object-save="88"]') as HTMLButtonElement | null;
    objSave?.click();
    flushSync();
    await waitTick();
    expect(calls.some((c) => c.method === 'PUT' && c.url === '/api/objects/88')).toBe(true);

    // Return to Task 50 and click hive://device/mac-1 -> Settings -> Devices focused with live vitals
    window.location.hash = '#task=50';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await waitTick();
    await waitTick();
    flushSync();
    await clickLink('hive://device/mac-1');
    const devCard = target.querySelector('[data-device-id="mac-1"]') as HTMLElement | null;
    expect(devCard).toBeTruthy();
    expect(devCard?.classList.contains('is-hit')).toBe(true);
    expect(devCard?.textContent).toContain('92%');
    const vmCard = target.querySelector('[data-device-id="vm"]') as HTMLElement | null;
    expect(vmCard?.textContent).not.toContain('1 alert');

    // Return to Task 50 and click hive://vault/github.com -> Settings -> Rules & Vault focused on github.com
    window.location.hash = '#task=50';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await waitTick();
    await waitTick();
    flushSync();
    await clickLink('hive://vault/github.com');
    const vaultRow = target.querySelector('[data-vault-row].is-hit') as HTMLElement | null;
    expect(vaultRow).toBeTruthy();
    expect(vaultRow?.textContent).toContain('github.com');

    // Return to Task 50 and click hive://project/beta -> navigates directly to project beta workspace
    window.location.hash = '#task=50';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await waitTick();
    await waitTick();
    flushSync();
    await clickLink('hive://project/beta');
    expect(window.location.hash).toContain('project=beta');

    unmount(app);
  });
});
