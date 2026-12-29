import { describe, expect, it, vi } from 'vitest';
import { createHiveNativeBridge, type BridgeHostWindow, type NativeEventMap } from './bridge.js';

describe('window.hiveNative unified bridge', () => {
  it('web mode degrades gracefully with all capabilities false and supports clipboard/external/events', async () => {
    const opened: unknown[][] = [], copied: string[] = [], navEvs: NativeEventMap['nav:open'][] = [];
    const win: BridgeHostWindow = { navigator: { onLine: true, clipboard: { writeText: async (t) => { copied.push(t); } } }, open: (...a) => { opened.push(a); } };
    const b = createHiveNativeBridge(win);
    expect([win.hiveNative === b, b.platform, Object.values(b.capabilities).every((v) => !v)]).toEqual([true, 'web', true]);
    expect([(await b.host.info()).platform, (await b.host.status()).connected, (await b.tts.status()).speaking]).toEqual(['web', true, false]);
    expect([await b.fs.pickFolder('Pick'), await b.fs.localGitDiff('a.ts'), await b.fs.localFileRead('a.ts'), await b.app.captureScreenshot()]).toEqual([null, null, null, null]);
    expect((await b.app.deliverExternalPrompt({ agentName: 'worker', text: 'hi' })).ok).toBe(false);
    await b.fs.openExternal('https://example.com'); await b.clipboard.writeText('hello');
    expect([opened, copied]).toEqual([[['https://example.com', '_blank', 'noopener']], ['hello']]);
    const off = b.on('nav:open', (p) => navEvs.push(p));
    win.__hiveNativeEvent?.('nav:open', { taskId: 42, focusComposer: true }); off();
    win.__hiveNativeEvent?.('nav:open', { taskId: 99 });
    expect(navEvs).toEqual([{ taskId: 42, focusComposer: true }]);
  });

  it('mac mode sends id-correlated RPC over webkit.messageHandlers.hiveBridge and handles resolve/reject/events', async () => {
    const sent: unknown[] = [], transcripts: NativeEventMap['voice:transcript'][] = [];
    const win: BridgeHostWindow = { webkit: { messageHandlers: { hiveBridge: { postMessage: (m) => sent.push(m) } } } };
    const b = createHiveNativeBridge(win);
    expect([b.platform, b.capabilities.fnDictation, b.capabilities.quickBar, b.capabilities.localTts]).toEqual(['mac', true, true, true]);
    const p1 = b.fs.pickFolder('Workspace'), p2 = b.voice.toggle('composer');
    expect(sent).toEqual([{ id: 1, method: 'fs.pickFolder', params: { prompt: 'Workspace' } }, { id: 2, method: 'voice.toggle', params: { target: 'composer' } }]);
    win.__hiveNativeResolve?.(1, true, '/Users/you/demo'); win.__hiveNativeResolve?.(2, false, 'Mic denied');
    await expect(p1).resolves.toBe('/Users/you/demo'); await expect(p2).rejects.toThrow('Mic denied');
    b.on('voice:transcript', (p) => transcripts.push(p));
    win.__hiveNativeEvent?.('voice:transcript', { target: 'composer', text: 'ship it' });
    expect(transcripts).toEqual([{ target: 'composer', text: 'ship it' }]);
  });

  it('windows mode bridges chrome.webview postMessage and message listener resolve/events', async () => {
    const sent: unknown[] = [], flushed: NativeEventMap['app:flushDrafts'][] = [];
    const msgFns: Array<(ev: { data: unknown }) => void> = [];
    const win: BridgeHostWindow = { chrome: { webview: { postMessage: (m) => sent.push(m), addEventListener: (_t, fn) => { msgFns.push(fn); } } } };
    const b = createHiveNativeBridge(win);
    expect([b.platform, b.capabilities.localGitDiff, b.capabilities.fileReveal, b.capabilities.fnDictation]).toEqual(['windows', true, true, false]);
    const diffP = b.fs.localGitDiff('src/app.ts', 'demo');
    expect(sent[0]).toEqual({ id: 1, method: 'fs.localGitDiff', params: { path: 'src/app.ts', projectSlug: 'demo', baseDir: undefined } });
    for (const fn of msgFns) fn({ data: JSON.stringify({ id: 1, ok: true, result: { diff: '+ok' } }) });
    await expect(diffP).resolves.toEqual({ diff: '+ok' });
    b.on('app:flushDrafts', (p) => flushed.push(p));
    for (const fn of msgFns) fn({ data: { event: 'app:flushDrafts', payload: { reason: 'hide' } } });
    expect(flushed).toEqual([{ reason: 'hide' }]);
  });

  it('ios compat shim maps hiveApp/hiveVoice calls and translates legacy native push callbacks', async () => {
    const appMsgs: unknown[] = [], voiceMsgs: unknown[] = [], hostEvs: NativeEventMap['host:status'][] = [], voiceEvs: NativeEventMap['voice:state'][] = [];
    const prevApp = vi.fn();
    const win: BridgeHostWindow = { webkit: { messageHandlers: { hiveApp: { postMessage: (m) => appMsgs.push(m) }, hiveVoice: { postMessage: (m) => voiceMsgs.push(m) } } }, __hiveSetIOSApp: prevApp };
    const b = createHiveNativeBridge(win);
    expect([b.platform, b.capabilities.autoUpdater, b.capabilities.nativeNotifications, b.capabilities.fnDictation]).toEqual(['ios', true, true, false]);
    b.on('host:status', (p) => hostEvs.push(p)); b.on('voice:state', (p) => voiceEvs.push(p));
    win.__hiveSetIOSApp?.({ version: '1.0.42', build: 'abc123', updateAvailable: true });
    win.__hiveSetNativeVoice?.({ status: 'installed', progress: 1, error: '' });
    await b.update.install(); await b.host.retryConnection(); await b.voice.installLocal(); await b.voice.toggle('composer');
    expect([prevApp.mock.calls.length, appMsgs, voiceMsgs]).toEqual([1, [{ action: 'reinstall' }, { action: 'reconnect' }], [{ action: 'download' }, { action: 'status' }]]);
    expect(hostEvs).toEqual([{ connected: true, mode: 'cloud', appVersion: '1.0.42', gitSha: 'abc123', updateAvailable: true }]);
    expect(voiceEvs).toEqual([{ target: 'composer', phase: 'idle', micLevel: 0, notice: undefined, localReady: true }]);
    expect(await b.host.info()).toMatchObject({ platform: 'ios', appVersion: '1.0.42', gitSha: 'abc123' });
  });
});
