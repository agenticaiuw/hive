import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { hiveNative } from '../../lib/bridge.js';
import SettingsView from './SettingsView.svelte';
import AddonsView from '../views/AddonsView.svelte';

const jsonRes = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status });

describe('SettingsView 5-tab hub parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; vi.restoreAllMocks(); });

  it('renders General & Devices with custom policy popover, catalog toggles, pairing QR, and native bridge calls', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url === '/api/autonomy' && method === 'GET') return jsonRes({ autonomy_mode: 'standard', approval_policies: [{ tool: 'mac_shell', action: 'git_push', label: 'Git push', allow: false, configurable: true }] });
      if (url === '/api/settings/catalog') return jsonRes({ settings: [{ key: 'local_tz', title: 'Local timestamps', kind: 'toggle', current: false }] });
      if (url.startsWith('/api/state')) return jsonRes({ nodes: [{ id: 'mac-1', kind: 'mac', name: 'Studio Mac', online: true }] });
      if (url === '/api/pairing' || url === '/api/pair/ticket') return jsonRes({ ticket: 'https://example.com/#pair-demo-123' });
      return jsonRes({ ok: true });
    });
    const hostStatusSpy = vi.spyOn(hiveNative.host, 'status').mockResolvedValue({ connected: true, mode: 'cloud', tccMissing: ['Accessibility'] });
    const updateCheckSpy = vi.spyOn(hiveNative.update, 'check').mockResolvedValue();
    const exportSpy = vi.spyOn(hiveNative.fs, 'exportSetup').mockResolvedValue();
    const runLocalSpy = vi.spyOn(hiveNative.host, 'runLocally').mockResolvedValue();
    const reconnectSpy = vi.spyOn(hiveNative.host, 'reconnectToCloudVm').mockResolvedValue();
    const ondevmode = vi.fn();

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'general', devMode: false, ontab: () => {}, ondevmode } });
    expect(host.querySelectorAll('[role="tab"]').length).toBe(5);
    expect(host.querySelector('[data-settings-tab="design"]')).toBeNull();
    expect(host.querySelector('[data-settings-tab="devices"]')).toBeNull();
    expect(host.querySelector('[data-settings-tab="advanced"]')).toBeNull();
    expect(host.querySelector('[data-settings-section="advanced"]')).toBeNull();
    expect(host.querySelectorAll('select').length).toBe(0);
    expect(host.querySelectorAll('.btn.primary').length).toBeLessThanOrEqual(1);

    await vi.waitFor(() => { expect(host.querySelector('[data-policy-trigger="mac_shell:git_push"]')).not.toBeNull(); });
    host.querySelector<HTMLButtonElement>('[data-dev-mode-toggle="1"]')!.click();
    expect(ondevmode).toHaveBeenCalledWith(true);

    host.querySelector<HTMLButtonElement>('[data-policy-trigger="mac_shell:git_push"]')!.click();
    flushSync();
    expect(host.querySelector('[data-policy-menu="mac_shell:git_push"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-policy-opt="allow"]')!.click();
    await vi.waitFor(() => { expect(fetchSpy).toHaveBeenCalledWith('/api/approvals/policy', expect.objectContaining({ method: 'POST', body: JSON.stringify({ tool: 'mac_shell', action: 'git_push', allow: true }) })); });

    host.querySelector<HTMLButtonElement>('[data-setting-key="local_tz"] button')!.click();
    await vi.waitFor(() => { expect(fetchSpy).toHaveBeenCalledWith('/api/settings/apply', expect.objectContaining({ method: 'POST', body: JSON.stringify({ key: 'local_tz', value: true }) })); });

    host.querySelector<HTMLButtonElement>('[data-update-check="1"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-setup-export="1"]')!.click();
    expect(updateCheckSpy).toHaveBeenCalled();
    expect(exportSpy).toHaveBeenCalled();

    // Devices & Vitals renders directly inside General (no separate Devices tab)
    await vi.waitFor(() => { expect(host.querySelector('[data-device-node="mac-1"]')).not.toBeNull(); });
    expect(hostStatusSpy).toHaveBeenCalled();
    expect(host.querySelector('[data-tcc-banner="1"]')?.textContent).toContain('Accessibility');

    host.querySelector<HTMLButtonElement>('[data-pair-qr-btn="1"]')!.click();
    flushSync();
    expect(host.querySelector('[data-pairing-qr="1"] svg')).not.toBeNull();

    host.querySelector<HTMLButtonElement>('[data-run-locally="1"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-reconnect-vm="1"]')!.click();
    expect(runLocalSpy).toHaveBeenCalled();
    expect(reconnectSpy).toHaveBeenCalled();
    unmount(app);
  });

  it('renders AI quota, Voice controls/transcripts, Knowledge search/iframe, Rules & Vault CRUD, and Advanced MDM downloads', async () => {
    let vaultItems = [{ id: 'v1', site: 'example.com', username: 'alice@example.com' }];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url === '/api/accounts') return jsonRes({ accounts: [{ id: 'codex', label: 'Codex', signed_in: true, default: false }] });
      if (url.startsWith('/api/quota')) return jsonRes({ providers: { codex: { buckets: [{ label: '5h window', remaining_pct: 72 }] } } });
      if (url === '/api/voice/status') return jsonRes({ vm_installed: true, settings: { run_on: 'local', auto_paste: true, wake_word: false } });
      if (url === '/api/tts/status') return jsonRes({ vm_installed: true, size_mb: 310 });
      if (url === '/api/voice/transcripts') return jsonRes({ transcripts: [{ id: 1, text: 'Draft weekly summary', engine: 'parakeet' }] });
      if (url.startsWith('/api/memory')) return jsonRes({ items: [{ id: 'm1', title: 'Preferred editor', value: 'Neovim', tier: 'profile' }] });
      if (url.startsWith('/api/objects')) return jsonRes({ objects: [{ id: 'o1', title: 'Demo Spec', kind: 'doc' }] });
      if (url === '/api/mdm/status') return jsonRes({ enabled: true, rootd_installed: true, devices: [{ id: 'd1' }], crx: { ext_id: 'crx-demo' } });
      if (url === '/api/rules') return jsonRes([{ id: 7, text: 'Keep layout flat', scope: '' }]);
      if (url === '/api/rules?status=proposed') return jsonRes([]);
      if (url === '/api/rules/triage') return jsonRes({ clusters: [] });
      if (url.startsWith('/api/vault') && method === 'GET') return jsonRes({ credentials: vaultItems });
      if (url.startsWith('/api/vault') && method === 'POST') { const b = JSON.parse(String(init?.body || '{}')); vaultItems = [...vaultItems, { id: 'v2', site: b.site, username: b.username }]; return jsonRes({ ok: true }); }
      if (url.startsWith('/api/vault') && method === 'DELETE') { vaultItems = vaultItems.filter((x) => !url.endsWith(`/${x.id}`)); return jsonRes({ ok: true }); }
      return jsonRes({ ok: true });
    });
    const wakeSpy = vi.spyOn(hiveNative.voice, 'setWakeWord').mockResolvedValue();
    const micSpy = vi.spyOn(hiveNative.voice, 'openMicSettings').mockResolvedValue();
    const dlSpy = vi.spyOn(hiveNative.fs, 'downloadAutopilotProfile').mockResolvedValue();

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'ai', devMode: true, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host.textContent).toContain('72% left'); });

    host.querySelector<HTMLButtonElement>('[data-settings-tab="voice"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-voice-transcript="0"]')?.textContent).toContain('Draft weekly summary'); });
    host.querySelector<HTMLButtonElement>('[data-wake-word="1"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-mic-settings="1"]')!.click();
    expect(wakeSpy).toHaveBeenCalledWith(true);
    expect(micSpy).toHaveBeenCalled();

    host.querySelector<HTMLButtonElement>('[data-settings-tab="knowledge"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(host.textContent).toContain('Preferred editor'); });
    host.querySelector<HTMLButtonElement>('[data-knowledge-iframe-toggle="1"]')!.click();
    flushSync();
    expect(host.querySelector<HTMLIFrameElement>('[data-knowledge-iframe="1"]')?.src).toContain('/api/knowledge/view');

    host.querySelector<HTMLButtonElement>('[data-settings-tab="rules"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-vault-row="example.com"]')).not.toBeNull(); });
    host.querySelector<HTMLButtonElement>('[data-vault-add-toggle="1"]')!.click();
    flushSync();
    const siteEl = host.querySelector<HTMLInputElement>('[data-vault-site="1"]')!;
    const userEl = host.querySelector<HTMLInputElement>('[data-vault-user="1"]')!;
    const passEl = host.querySelector<HTMLInputElement>('[data-vault-pass="1"]')!;
    siteEl.value = 'demo-app.example.com'; siteEl.dispatchEvent(new Event('input', { bubbles: true }));
    userEl.value = 'dev@example.com'; userEl.dispatchEvent(new Event('input', { bubbles: true }));
    passEl.value = 'secret-pass'; passEl.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-vault-save="1"]')!.click();
    await vi.waitFor(() => { expect(host.querySelector('[data-vault-row="demo-app.example.com"]')).not.toBeNull(); });
    expect(host.querySelector('[data-vault-delete="example.com"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-vault-toggle="example.com"]')!.click();
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-vault-delete="example.com"]')!.click();
    await vi.waitFor(() => { expect(host.querySelector('[data-vault-row="example.com"]')).toBeNull(); });
    expect(fetchSpy).toHaveBeenCalledWith('/api/vault/v1', expect.objectContaining({ method: 'DELETE' }));

    host.querySelector<HTMLButtonElement>('[data-settings-tab="general"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(host.textContent).toContain('crx-demo'); });
    host.querySelector<HTMLButtonElement>('[data-dl-macos="1"]')!.click();
    expect(dlSpy).toHaveBeenCalledWith('macos', 'Hive-Autopilot-macOS.mobileconfig', true);
    unmount(app);
  });

  it('renders Design tab controls with zero raw JSON and saves toggles via PUT /api/settings/design-pack', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url === '/api/settings/design-pack' && method === 'GET') {
        return jsonRes({
          found: true,
          anti_slop_enabled: true,
          pack: {
            schema_version: '1.0.0',
            name: 'studio-pack',
            palette: { dark_mode_default: true, enforce_dark_canvas: false, primary_accent: '#5B9BF8', ban_yellow_accents: { enabled: true, h_min: 36 } },
            typography: { primary_font: 'Inter', max_font_sizes: 5, ban_uppercase_eyebrows: true, ban_mono_nav_controls: true, require_tabular_nums_on_numeric: true, text_wrap_balance_on_subtitles: true },
            borders_and_layout: { max_nested_border_depth: 1, ban_left_accent_bars: true, concentric_corner_radii: true, ban_nested_modals: true },
            controls_and_interaction: { max_primary_buttons_per_view: 1, ban_native_select: true, pointing_hand_cursor: true, ban_lightbox_chrome: true, ban_row_inline_delete_x: true },
            ornamentation_and_copy: { ban_middle_dot_separators: true, ban_pipe_separators: true, ban_sparkle_and_wand_icons: true, ban_emoji_ui_icons: true, ban_decorative_gradients: true, ban_grid_backgrounds: true, ban_pulsing_dots: true, ban_raw_json_or_epoch_dumps: true, ban_ai_buzzwords: true },
            project_overrides: { studio: { dark_mode_only: true, primary_font: 'Inter' } },
          },
          design_rules: [{ id: 41, text: 'Keep border depth at most 1', scope: 'project:studio' }],
        });
      }
      if (url === '/api/settings/design-pack' && method === 'PUT') return jsonRes({ ok: true, ...JSON.parse(String(init?.body || '{}')) });
      if (url === '/api/mdm/status') return jsonRes({ enabled: true, rootd_installed: true, devices: [], crx: { ext_id: 'crx-hidden' } });
      return jsonRes({ ok: true });
    });

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'design', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(host.querySelector('[data-design-override="studio"]')).not.toBeNull(); });

    expect(host.querySelector('[data-settings-tab="design"]')).toBeNull();
    expect(host.querySelector('[data-design-pack-name="1"]')?.textContent?.trim()).toBe('studio-pack');
    expect(host.querySelector<HTMLInputElement>('[data-design-accent="1"]')?.value).toBe('#5B9BF8');
    expect(host.querySelector<HTMLInputElement>('[data-design-font="1"]')?.value).toBe('Inter');
    expect(host.querySelector('[data-settings-tab="rules"]')?.getAttribute('aria-selected')).toBe('true');
    expect(host.querySelector('[data-rules-design-toggle="1"]')?.getAttribute('aria-expanded')).toBe('true');
    expect(host.querySelectorAll('textarea, select, details').length).toBe(0);
    expect(host.querySelectorAll('.btn.primary').length).toBe(0);
    expect(host.textContent).not.toContain('·');
    expect(host.textContent).not.toContain('|');
    expect(host.textContent).not.toContain('R41');
    expect(host.querySelector('[data-design-rule="41"]')?.textContent).toContain('studio');
    expect(host.querySelectorAll('[data-design-rule] .btn').length).toBe(0);
    host.querySelector<HTMLButtonElement>('[data-design-rule-edit="41"]')!.click();
    flushSync();
    expect(host.querySelector('[data-design-rule-remove="41"]')?.textContent?.trim()).toBe('Remove rule');
    host.querySelector<HTMLButtonElement>('[data-design-rule="41"] .btn.ghost:not([data-design-rule-remove])')!.click();
    flushSync();
    expect(host.querySelectorAll('textarea').length).toBe(0);

    host.querySelector<HTMLButtonElement>('[data-design-toggle="enforce_dark_canvas"]')!.click();
    await vi.waitFor(() => {
      expect(fetchSpy).toHaveBeenCalledWith('/api/settings/design-pack', expect.objectContaining({ method: 'PUT' }));
    });
    const packPut = fetchSpy.mock.calls.find(([u, i]) => u === '/api/settings/design-pack' && String(i?.method).toUpperCase() === 'PUT');
    expect(JSON.parse(String(packPut![1]?.body)).pack.palette.enforce_dark_canvas).toBe(true);

    host.querySelector<HTMLButtonElement>('[data-design-toggle="anti_slop_enabled"]')!.click();
    await vi.waitFor(() => {
      expect(fetchSpy).toHaveBeenCalledWith('/api/settings/design-pack', expect.objectContaining({
        method: 'PUT',
        body: JSON.stringify({ anti_slop_enabled: false }),
      }));
    });

    // Advanced deep-link still renders inside General while hiding CRX3 Extension ID in consumer mode.
    const hostAdv = document.createElement('div'); document.body.appendChild(hostAdv);
    const appAdv = mount(SettingsView, { target: hostAdv, props: { tab: 'advanced', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(hostAdv.querySelector('[data-settings-section="advanced"]')).not.toBeNull(); });
    expect(hostAdv.textContent).not.toContain('crx-hidden');
    expect(hostAdv.querySelector('[data-crx-ext-id]')).toBeNull();
    unmount(appAdv);
    unmount(app);

    // Neutral defaults when no user style pack is loaded (no hardcoded Inter/#5B9BF8 or taste bans enabled)
    fetchSpy.mockImplementation(async (input) => {
      if (String(input) === '/api/settings/design-pack') return jsonRes({ ok: true, found: false, anti_slop_enabled: true, pack: {}, design_rules: [] });
      return jsonRes({ ok: true });
    });
    const hostNeutral = document.createElement('div'); document.body.appendChild(hostNeutral);
    const appNeutral = mount(SettingsView, { target: hostNeutral, props: { tab: 'design', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(hostNeutral.querySelector('[data-design-pack-name="1"]')).not.toBeNull(); });
    expect(hostNeutral.querySelector('[data-design-pack-name="1"]')?.textContent?.trim()).toBe('None');
    expect(hostNeutral.querySelector<HTMLInputElement>('[data-design-accent="1"]')?.value).toBe('');
    expect(hostNeutral.querySelector<HTMLInputElement>('[data-design-font="1"]')?.value).toBe('system-ui');
    for (const id of ['ban_left_accent_bars', 'ban_ai_buzzwords', 'ban_decor', 'ban_icons']) {
      expect(hostNeutral.querySelector(`[data-design-toggle="${id}"]`)?.getAttribute('aria-checked')).toBe('false');
    }
    expect(hostNeutral.querySelector('[data-design-stepper="max_card_words"] .step-val')?.textContent?.trim()).toBe('Off');
    unmount(appNeutral);
  });
});

describe('AddonsView interactive hub parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; vi.restoreAllMocks(); });

  it('switches Installed/Marketplace, installs, embeds /app/:slug iframe with Back, opens in browser, and removes', async () => {
    let installed = [{ slug: 'clip-kit', title: 'Clip Kit', kind: 'interface' }, { slug: 'site-helper', title: 'Site Helper', kind: 'extension' }];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), method = String(init?.method || 'GET').toUpperCase();
      if (url === '/api/apps' && method === 'GET') return jsonRes(installed);
      if (url.startsWith('/api/apps/market')) return jsonRes({ addons: [{ slug: 'board-pro', title: 'Board Pro', installed: false }] });
      if (url === '/api/apps/install' && method === 'POST') { installed = [...installed, { slug: 'board-pro', title: 'Board Pro', kind: 'addon' }]; return jsonRes({ ok: true }); }
      if (url === '/api/apps/clip-kit' && method === 'DELETE') { installed = installed.filter((x) => x.slug !== 'clip-kit'); return jsonRes({ ok: true }); }
      return jsonRes({ ok: true });
    });
    const openExtSpy = vi.spyOn(hiveNative.fs, 'openExternal').mockResolvedValue();

    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(AddonsView, { target: host });
    await vi.waitFor(() => { expect(host.querySelector('[data-addon-row="clip-kit"]')).not.toBeNull(); });
    expect(host.querySelector('[data-site-ext-row="site-helper"]')).not.toBeNull();

    host.querySelector<HTMLButtonElement>('[data-addon-browser="clip-kit"]')!.click();
    expect(openExtSpy).toHaveBeenCalledWith('/app/clip-kit');

    host.querySelector<HTMLButtonElement>('[data-addon-open="clip-kit"]')!.click();
    flushSync();
    expect(host.querySelector<HTMLIFrameElement>('[data-addon-iframe="clip-kit"]')?.src).toContain('/app/clip-kit');
    host.querySelector<HTMLButtonElement>('[data-addon-back="1"]')!.click();
    flushSync();
    expect(host.querySelector('[data-addon-iframe="clip-kit"]')).toBeNull();

    host.querySelector<HTMLButtonElement>('[data-addons-tab="marketplace"]')!.click();
    flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-addon-install="board-pro"]')).not.toBeNull(); });
    host.querySelector<HTMLButtonElement>('[data-addon-install="board-pro"]')!.click();
    await vi.waitFor(() => { expect(fetchSpy).toHaveBeenCalledWith('/api/apps/install', expect.objectContaining({ method: 'POST', body: JSON.stringify({ slug: 'board-pro' }) })); });

    host.querySelector<HTMLButtonElement>('[data-addons-tab="installed"]')!.click();
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-addon-remove="clip-kit"]')!.click();
    await vi.waitFor(() => { expect(host.querySelector('[data-addon-row="clip-kit"]')).toBeNull(); });
    unmount(app);
  });

  it('toggles external harnesses and auto-connect opt-out in AI Settings', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url === '/api/accounts') return jsonRes({ accounts: [] });
      if (url.startsWith('/api/quota')) return jsonRes({ providers: {} });
      return jsonRes({ ok: true });
    });
    let st = { supported: true, autoConnect: true, harnesses: [{ id: 'claude', name: 'Claude Code', installed: true, mcp: true, hooks: true }] };
    const statusSpy = vi.spyOn(hiveNative.harnesses, 'status').mockImplementation(async () => st);
    const discSpy = vi.spyOn(hiveNative.harnesses, 'disconnect').mockImplementation(async () => (st = { supported: true, autoConnect: false, harnesses: [{ id: 'claude', name: 'Claude Code', installed: true, mcp: false, hooks: false }] }));
    const autoSpy = vi.spyOn(hiveNative.harnesses, 'setAutoConnect').mockImplementation(async (enabled) => (st = { ...st, autoConnect: enabled }));
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(SettingsView, { target: host, props: { tab: 'ai', devMode: false, ontab: () => {}, ondevmode: () => {} } });
    await vi.waitFor(() => { expect(statusSpy).toHaveBeenCalled(); expect(host.querySelector('[data-harnesses-toggle="1"]')?.textContent).toBe('Disconnect all'); });
    host.querySelector<HTMLButtonElement>('[data-harnesses-toggle="1"]')!.click();
    await vi.waitFor(() => { expect(discSpy).toHaveBeenCalledWith('all'); expect(host.querySelector('[data-harnesses-toggle="1"]')?.textContent).toBe('Connect all'); });
    host.querySelector<HTMLButtonElement>('[data-harnesses-autoconnect="1"]')!.click();
    await vi.waitFor(() => { expect(autoSpy).toHaveBeenCalledWith(true); });
    unmount(app);
  });
});
