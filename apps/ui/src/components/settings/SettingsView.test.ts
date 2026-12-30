import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import SettingsView from './SettingsView.svelte';

describe('SettingsView active rule inline editing and deep-link focus', () => {
  beforeEach(() => { document.body.innerHTML = ''; vi.restoreAllMocks(); });

  it('opens focused rule in edit mode and saves via PUT /api/rules/:id', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url === '/api/rules' && method === 'GET') {
        return new Response(JSON.stringify([
          { id: 42, text: 'Keep spacing calm', scope: 'project:alpha' },
          { id: 99, text: 'Avoid clutter', scope: '' },
        ]), { status: 200 });
      }
      if (url === '/api/rules/42' && method === 'PUT') {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'rules', focus: 'r:42', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host.querySelector('[data-editing-rule="42"]')).not.toBeNull(); });

    const textEl = host.querySelector<HTMLTextAreaElement>('[data-rule-edit-text="42"]')!;
    const scopeEl = host.querySelector<HTMLInputElement>('[data-rule-edit-scope="42"]')!;
    expect(textEl.value).toBe('Keep spacing calm');
    expect(scopeEl.value).toBe('project:alpha');

    textEl.value = 'Keep spacing calm and scannable';
    textEl.dispatchEvent(new Event('input', { bubbles: true }));
    scopeEl.value = '';
    scopeEl.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    host.querySelector<HTMLButtonElement>('[data-rule-save="42"]')!.click();
    await vi.waitFor(() => { expect(host.querySelector('[data-editing-rule="42"]')).toBeNull(); });

    expect(fetchSpy).toHaveBeenCalledWith('/api/rules/42', expect.objectContaining({
      method: 'PUT',
      body: JSON.stringify({ text: 'Keep spacing calm and scannable', scope: '' }),
    }));
    const row42 = host.querySelector('[data-active-rule="42"]')!;
    expect(row42.textContent).toContain('Keep spacing calm and scannable');
    expect(row42.textContent).not.toContain('Global');

    // Idle row 99 shows clean text with zero repeated action buttons; clicking row opens inline editor with Remove rule inside.
    const idle99 = host.querySelector('[data-active-rule="99"]')!;
    expect(idle99.querySelectorAll('.btn').length).toBe(0);
    expect(idle99.textContent).not.toContain('Remove rule');
    host.querySelector<HTMLButtonElement>('[data-rule-edit="99"]')!.click();
    flushSync();
    const editRow99 = host.querySelector('[data-editing-rule="99"]')!;
    expect(editRow99).not.toBeNull();
    expect(editRow99.textContent).not.toContain('R99');
    expect(Array.from(editRow99.querySelectorAll('label')).map((l) => l.textContent)).toEqual(['Rule', 'Applies to']);
    expect(editRow99.querySelector('[data-rule-remove="99"]')?.textContent?.trim()).toBe('Remove rule');
    host.querySelector<HTMLButtonElement>('[data-rule-cancel="99"]')!.click();
    flushSync();
    expect(host.querySelector('[data-editing-rule="99"]')).toBeNull();
    unmount(app);

    // Also verifies focus="rule:<id>" format auto-opens inline edit mode.
    const host2 = document.createElement('div'); document.body.appendChild(host2);
    const app2 = mount(SettingsView, { target: host2, props: { tab: 'rules', focus: 'rule:99', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host2.querySelector('[data-editing-rule="99"]')).not.toBeNull(); });
    unmount(app2);
  });

  it('filters rules by search & dynamic scope chips, hides bug_class proposals outside devMode, and enforces <= 1 primary button', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url === '/api/rules') {
        return new Response(JSON.stringify([
          { id: 1, text: 'Keep headings concise', scope: '' },
          { id: 2, text: 'Use crisp dark surfaces', scope: 'project:alpha' },
          { id: 3, text: 'Keep charts uncluttered', scope: 'folder:/workspace/demo/beta' },
        ]), { status: 200 });
      }
      if (url === '/api/rules?status=proposed') {
        return new Response(JSON.stringify([
          { id: 11, text: 'Prefer plain dates over UTC', scope: '', source_kind: 'owner_prompt', dry_run: { clean: true, summary: 'Clean (check_cmd): 0 hits across 20 commits' } },
          { id: 12, text: 'Keep buttons calm', scope: 'project:alpha', source_kind: 'owner_prompt' },
          { id: 13, text: 'Guard internal EXIT_OOM=78', scope: 'project:alpha', source_kind: 'bug_class', dry_run: { clean: true, summary: 'Clean (check_cmd): 0 hits across 20 commits' } },
        ]), { status: 200 });
      }
      if (url === '/api/rules/triage') return new Response(JSON.stringify({ clusters: [] }), { status: 200 });
      if (url.startsWith('/api/vault') || url.startsWith('/api/credentials')) return new Response(JSON.stringify({ credentials: [] }), { status: 200 });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'rules', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host.querySelectorAll('[data-active-rule]').length).toBe(3); });

    expect(host.querySelectorAll('.btn.primary').length).toBeLessThanOrEqual(1);
    expect(host.querySelector('[data-proposed-rule="11"]')).not.toBeNull();
    expect(host.querySelector('[data-proposed-rule="13"]')).toBeNull();
    expect(host.textContent).not.toContain('check_cmd');
    expect(host.textContent).not.toContain('/workspace/demo/');

    // Idle Layer-1 rows never repeat action buttons; clicking one proposed rule reveals actions only for that row.
    expect(host.querySelectorAll('[data-proposed-actions], [data-triage-actions]').length).toBe(0);
    expect(host.querySelectorAll('[data-proposed-rule] .btn, [data-active-rule] .btn').length).toBe(0);
    host.querySelector<HTMLButtonElement>('[data-proposed-rule="11"] button')!.click();
    flushSync();
    expect(host.querySelectorAll('[data-proposed-actions]').length).toBe(1);
    expect(Array.from(host.querySelectorAll('[data-proposed-actions="11"] button')).map((b) => b.textContent?.trim())).toEqual(['Confirm rule', 'Dry run', 'Dismiss']);
    expect(host.querySelector('[data-proposed-actions="12"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-proposed-rule="11"] button')!.click();
    flushSync();
    expect(host.querySelector('[data-proposed-actions="11"]')).toBeNull();

    const chipLabels = Array.from(host.querySelectorAll('[data-rules-scope-chip]')).map((b) => b.textContent);
    expect(chipLabels).toEqual(['All', 'Global', 'alpha', 'beta']);

    host.querySelector<HTMLButtonElement>('[data-rules-scope-chip="alpha"]')!.click();
    flushSync();
    expect(host.querySelectorAll('[data-active-rule]').length).toBe(1);
    expect(host.querySelector('[data-active-rule="2"]')).not.toBeNull();

    host.querySelector<HTMLButtonElement>('[data-rules-scope-chip="all"]')!.click();
    const searchEl = host.querySelector<HTMLInputElement>('[data-rules-search="1"]')!;
    searchEl.value = 'charts';
    searchEl.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(host.querySelectorAll('[data-active-rule]').length).toBe(1);
    expect(host.querySelector('[data-active-rule="3"]')).not.toBeNull();
    unmount(app);

    const hostDev = document.createElement('div'); document.body.appendChild(hostDev);
    const appDev = mount(SettingsView, { target: hostDev, props: { tab: 'rules', devMode: true, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(hostDev.querySelector('[data-proposed-rule="13"]')).not.toBeNull(); });
    expect(hostDev.textContent).toContain('check_cmd');
    expect(hostDev.querySelectorAll('.btn.primary').length).toBeLessThanOrEqual(1);
    unmount(appDev);
  });

  it('removes raw JSON editors in Knowledge, labels every edit field, preserves _origin metadata, and gates internal objects behind devMode', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url.startsWith('/api/memory')) return new Response(JSON.stringify({ items: [{ id: 5, key: 'theme', value: 'Dark', category: 'ui', tier: 'profile' }] }), { status: 200 });
      if (url.startsWith('/api/objects') && method === 'GET') {
        return new Response(JSON.stringify({
          objects: [
            { id: 21, kind: 'doc', title: 'Launch Plan', scope: 'project:alpha', status: 'open', data: { _origin: { task_id: 99, source: 'Project: alpha' }, author: 'Studio Team', notes: 'Draft v1' } },
            { id: 22, kind: 'bug_class', title: 'Stale cache guard', scope: 'project:alpha', status: 'open', data: { _origin: { task_id: 100 }, invariant: 'Always flush etag', detection_pattern: 'etag_stale', prevention_guard: 'unit test' } },
            { id: 23, kind: 'hive_config', title: 'Internal toggle', scope: 'developer_mode', status: 'open', data: { enabled: false } },
          ],
        }), { status: 200 });
      }
      if (url === '/api/objects/21' && method === 'PUT') return new Response(init?.body ?? '{}', { status: 200 });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'knowledge', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host.querySelector('[data-memory-open="5"]')).not.toBeNull(); });

    host.querySelector<HTMLButtonElement>('[data-memory-open="5"]')!.click();
    flushSync();
    expect(Array.from(host.querySelectorAll('[data-editing-memory="5"] label')).map((l) => l.textContent)).toEqual(['Name', 'Category', 'Details']);

    host.querySelector<HTMLButtonElement>('[data-knowledge-view="objects"]')!.click();
    flushSync();
    expect(host.querySelector('[data-object-id="21"]')).not.toBeNull();
    expect(host.querySelector('[data-object-id="22"]')).toBeNull();
    expect(host.querySelector('[data-object-id="23"]')).toBeNull();
    expect(host.querySelector('[data-knowledge-internal-toggle="1"]')).toBeNull();

    host.querySelector<HTMLButtonElement>('[data-object-open="21"]')!.click();
    flushSync();
    expect(host.querySelector('[data-object-edit-data]')).toBeNull();
    const editObj = host.querySelector('[data-editing-object="21"]')!;
    expect(Array.from(editObj.querySelectorAll('label')).map((l) => l.textContent)).toEqual(['Title', 'Applies to', 'Notes']);
    expect(editObj.textContent).toContain('Studio Team');
    expect(editObj.textContent).not.toContain('_origin');

    const notesEl = host.querySelector<HTMLTextAreaElement>('[data-object-edit-notes="21"]')!;
    notesEl.value = 'Draft v2';
    notesEl.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-object-save="21"]')!.click();
    await vi.waitFor(() => { expect(host.querySelector('[data-editing-object="21"]')).toBeNull(); });

    const putCall = fetchSpy.mock.calls.find(([u, i]) => u === '/api/objects/21' && String(i?.method).toUpperCase() === 'PUT');
    expect(putCall).toBeTruthy();
    const sent = JSON.parse(String(putCall![1]?.body));
    expect(sent.data._origin).toEqual({ task_id: 99, source: 'Project: alpha' });
    expect(sent.data.author).toBe('Studio Team');
    expect(sent.data.notes).toBe('Draft v2');
    unmount(app);

    const hostDev = document.createElement('div'); document.body.appendChild(hostDev);
    const appDev = mount(SettingsView, { target: hostDev, props: { tab: 'knowledge', devMode: true, ontab: () => {}, ondevmode: () => {} } });
    hostDev.querySelector<HTMLButtonElement>('[data-knowledge-view="objects"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(hostDev.querySelector('[data-object-id="21"]')).not.toBeNull(); });
    expect(hostDev.querySelector('[data-object-id="22"]')).toBeNull();
    hostDev.querySelector<HTMLButtonElement>('[data-knowledge-internal-toggle="1"]')!.click();
    flushSync();
    expect(hostDev.querySelector('[data-object-id="22"]')).not.toBeNull();
    hostDev.querySelector<HTMLButtonElement>('[data-object-open="22"]')!.click();
    flushSync();
    expect(hostDev.querySelector('[data-object-edit-data]')).toBeNull();
    expect(Array.from(hostDev.querySelectorAll('[data-editing-object="22"] label')).map((l) => l.textContent)).toEqual([
      'Title', 'Applies to', 'What should always hold', 'Detection pattern', 'Guard / test',
    ]);
    unmount(appDev);
  });

  it('folds Design preferences collapsed inside Rules & Vault with no top-level Design tab', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url === '/api/settings/design-pack') return new Response(JSON.stringify({ ok: true, anti_slop_enabled: true, pack: {}, design_rules: [] }), { status: 200 });
      if (url === '/api/rules') return new Response(JSON.stringify([]), { status: 200 });
      if (url === '/api/rules?status=proposed') return new Response(JSON.stringify([]), { status: 200 });
      if (url === '/api/rules/triage') return new Response(JSON.stringify({ clusters: [] }), { status: 200 });
      if (url.startsWith('/api/vault') || url.startsWith('/api/credentials')) return new Response(JSON.stringify({ credentials: [] }), { status: 200 });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'rules', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    flushSync();
    expect(host.querySelector('[data-settings-tab="design"]')).toBeNull();
    const tog = host.querySelector<HTMLButtonElement>('[data-rules-design-toggle="1"]')!;
    expect(tog.getAttribute('aria-expanded')).toBe('false');
    expect(host.querySelector('[data-settings-section="design"]')).toBeNull();

    tog.click();
    flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-settings-section="design"]')).not.toBeNull(); });
    expect(tog.getAttribute('aria-expanded')).toBe('true');
    unmount(app);

    const host2 = document.createElement('div'); document.body.appendChild(host2);
    const app2 = mount(SettingsView, { target: host2, props: { tab: 'rules', focus: 'design', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host2.querySelector('[data-settings-section="design"]')).not.toBeNull(); });
    expect(host2.querySelector('[data-rules-design-toggle="1"]')?.getAttribute('aria-expanded')).toBe('true');
    unmount(app2);
  });
});
