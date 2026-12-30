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
    expect(row42.textContent).toContain('Global');

    // Clicking Edit on row 99 opens inline editor and Cancel restores display row.
    host.querySelector<HTMLButtonElement>('[data-rule-edit="99"]')!.click();
    flushSync();
    expect(host.querySelector('[data-editing-rule="99"]')).not.toBeNull();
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
});
