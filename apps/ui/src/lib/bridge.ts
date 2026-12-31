export type Platform = 'mac' | 'windows' | 'ios' | 'web';
export interface NativeCapabilities {
  fnDictation: boolean; quickBar: boolean; localTts: boolean; localGitDiff: boolean;
  fileReveal: boolean; folderPicker: boolean; autoUpdater: boolean; autopilotProfile: boolean;
  tccCheck: boolean; antigravityDeliver: boolean; localServerFallback: boolean; nativeNotifications: boolean;
}
export interface NativeHostStatus {
  connected: boolean; mode?: 'cloud' | 'local' | 'offline'; baseUrl?: string; appVersion?: string;
  gitSha?: string; updateAvailable?: boolean; updateVersion?: string; updateInstalling?: boolean; updateDetail?: string; tccMissing?: string[]; notice?: string;
}
export interface ExternalHarnessItem { id: string; name: string; installed: boolean; mcp: boolean; hooks: boolean; disabled?: boolean; }
export interface ExternalHarnessStatus { supported: boolean; autoConnect: boolean; harnesses: ExternalHarnessItem[]; }
export interface NativeTtsStatus { speaking: boolean; label: string; localInstalled: boolean; installing: boolean; }
export interface NativeEventMap {
  'voice:state': { target: string; phase: 'idle' | 'listening' | 'transcribing' | 'error'; micLevel: number; startedAt?: number; escArmed?: boolean; notice?: string; localReady: boolean };
  'voice:transcript': { target: 'composer' | 'dictate'; text: string; draftKey?: string };
  'tts:state': NativeTtsStatus;
  'host:status': NativeHostStatus;
  'nav:open': { route?: string; project?: string; taskId?: number; subagentId?: number; logId?: number; focusComposer?: boolean; url?: string };
  'app:flushDrafts': { reason: 'hide' | 'quit' };
}
export interface HiveNativeBridge {
  readonly platform: Platform;
  readonly capabilities: NativeCapabilities;
  host: {
    info(): Promise<{ platform: Platform; appVersion: string; gitSha: string; capabilities: NativeCapabilities }>;
    status(): Promise<NativeHostStatus>;
    retryConnection(): Promise<void>; runLocally(): Promise<void>; reconnectToCloudVm(): Promise<void>;
    openPrivacySettings(): Promise<void>; dismissTcc(): Promise<void>; restartApp(): Promise<void>;
  };
  update: { check(): Promise<void>; install(): Promise<void>; buildLocalFast(): Promise<void>; restartToApply(): Promise<void>; };
  voice: {
    toggle(target: 'composer' | 'dictate' | 'quickBar'): Promise<void>; cancel(): Promise<void>;
    installLocal(): Promise<void>; openMicSettings(): Promise<void>; openInputSettings(): Promise<void>; setWakeWord(enabled: boolean): Promise<void>;
  };
  tts: { speak(text: string, label: string, forceSystem?: boolean): Promise<void>; stop(): Promise<void>; installLocal(): Promise<void>; status(): Promise<NativeTtsStatus>; };
  fs: {
    pickFolder(prompt?: string): Promise<string | null>; revealInFileManager(path: string): Promise<void>;
    openInEditor(path: string, line?: number): Promise<void>; openExternal(url: string): Promise<void>;
    localGitDiff(path: string, projectSlug?: string, baseDir?: string): Promise<{ diff: string } | null>;
    localFileRead(path: string, projectSlug?: string, baseDir?: string): Promise<{ content: string; truncated: boolean } | null>;
    downloadAutopilotProfile(kind: 'macos' | 'ios' | 'windows', filename: string, openAfter?: boolean): Promise<void>;
    exportSetup(): Promise<void>; importSetup(): Promise<void>;
  };
  app: {
    setDockBadge(count: number): Promise<void>;
    notify(opts: { key: string; title: string; body: string; taskId?: number; subagentId?: number }): Promise<void>;
    deliverExternalPrompt(opts: { agentName: string; text: string; fallbackTitles?: string[]; agentRole?: string; localFiles?: string[] }): Promise<{ ok: boolean; detail?: string }>;
    captureScreenshot(): Promise<{ fileId?: string; dataUrl?: string; name?: string } | null>;
  };
  harnesses: {
    status(): Promise<ExternalHarnessStatus>;
    connect(target?: string): Promise<ExternalHarnessStatus>;
    disconnect(target?: string): Promise<ExternalHarnessStatus>;
    setAutoConnect(enabled: boolean): Promise<ExternalHarnessStatus>;
  };
  clipboard: { writeText(text: string): Promise<void>; };
  on<K extends keyof NativeEventMap>(event: K, fn: (payload: NativeEventMap[K]) => void): () => void;
}
interface PostHandler { postMessage(msg: unknown): void; }
interface WebView2Host extends PostHandler { addEventListener?: (type: 'message', fn: (ev: { data: unknown }) => void) => void; }
export interface BridgeHostWindow {
  webkit?: { messageHandlers?: { hiveBridge?: PostHandler; hiveApp?: PostHandler; hiveVoice?: PostHandler } };
  chrome?: { webview?: WebView2Host };
  navigator?: { userAgent?: string; onLine?: boolean; clipboard?: { writeText(text: string): Promise<void> } };
  open?: (url: string, target?: string, features?: string) => unknown;
  hiveNative?: HiveNativeBridge;
  __hiveNativePlatform?: Platform;
  __hiveNativeCapabilities?: Partial<NativeCapabilities>;
  __hiveNativeResolve?: (id: number, ok: boolean, resultOrError?: unknown) => void;
  __hiveNativeEvent?: <K extends keyof NativeEventMap>(event: K, payload: NativeEventMap[K]) => void;
  __hiveSetIOSApp?: (info: Record<string, unknown> | null) => void;
  __hiveSetNativeVoice?: (info: Record<string, unknown> | null) => void;
}
declare global {
  interface Window {
    hiveNative?: HiveNativeBridge;
    __hiveNativeResolve?: (id: number, ok: boolean, resultOrError?: unknown) => void;
    __hiveNativeEvent?: <K extends keyof NativeEventMap>(event: K, payload: NativeEventMap[K]) => void;
  }
}

const WEB_CAPS: NativeCapabilities = { fnDictation: false, quickBar: false, localTts: false, localGitDiff: false, fileReveal: false, folderPicker: false, autoUpdater: false, autopilotProfile: false, tccCheck: false, antigravityDeliver: false, localServerFallback: false, nativeNotifications: false };
const MAC_CAPS: NativeCapabilities = { fnDictation: true, quickBar: true, localTts: true, localGitDiff: true, fileReveal: true, folderPicker: true, autoUpdater: true, autopilotProfile: true, tccCheck: true, antigravityDeliver: true, localServerFallback: true, nativeNotifications: true };
const WIN_CAPS: NativeCapabilities = { ...WEB_CAPS, localGitDiff: true, fileReveal: true, folderPicker: true, autoUpdater: true, localServerFallback: true, nativeNotifications: true };
const IOS_CAPS: NativeCapabilities = { ...WEB_CAPS, autoUpdater: true, nativeNotifications: true };

export function createHiveNativeBridge(hostWin?: BridgeHostWindow): HiveNativeBridge {
  const win: BridgeHostWindow = hostWin ?? (typeof window !== 'undefined' ? (window as unknown as BridgeHostWindow) : {});
  const handlers = win.webkit?.messageHandlers, wk = handlers?.hiveBridge, wv = win.chrome?.webview;
  const iosLegacy = !wk && Boolean(handlers?.hiveApp || handlers?.hiveVoice);
  const platform: Platform = win.__hiveNativePlatform ?? (wk ? (/iPhone|iPad|iPod/i.test(win.navigator?.userAgent ?? '') ? 'ios' : 'mac') : wv ? 'windows' : iosLegacy ? 'ios' : 'web');
  const capabilities: NativeCapabilities = Object.freeze({ ...(platform === 'mac' ? MAC_CAPS : platform === 'windows' ? WIN_CAPS : platform === 'ios' ? IOS_CAPS : WEB_CAPS), ...(win.__hiveNativeCapabilities ?? {}) });
  const post = wk ? (m: unknown) => wk.postMessage(m) : wv ? (m: unknown) => wv.postMessage(m) : null;
  const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
  const listeners = new Map<keyof NativeEventMap, Set<(p: never) => void>>();
  let seq = 0, iosInfo: Record<string, unknown> | null = null;
  const emit = <K extends keyof NativeEventMap>(ev: K, p: NativeEventMap[K]): void => { for (const fn of listeners.get(ev) ?? []) (fn as (x: NativeEventMap[K]) => void)(p); };
  const resolveRpc = (id: number, ok: boolean, val?: unknown): void => { const p = pending.get(id); if (!p) return; pending.delete(id); if (ok) p.resolve(val); else p.reject(val instanceof Error ? val : new Error(String(val ?? 'Native RPC failed'))); };
  win.__hiveNativeResolve = resolveRpc; win.__hiveNativeEvent = emit;
  wv?.addEventListener?.('message', (ev) => {
    let d: Record<string, unknown> | null = null;
    try { d = (typeof ev.data === 'string' ? JSON.parse(ev.data) : ev.data) as Record<string, unknown> | null; } catch { return; }
    if (!d || typeof d !== 'object') return;
    if (typeof d.id === 'number' && typeof d.ok === 'boolean') resolveRpc(d.id, d.ok, d.ok ? d.result : d.error ?? d.result);
    else if (typeof d.event === 'string') emit(d.event as keyof NativeEventMap, d.payload as never);
  });
  if (iosLegacy) {
    const prevApp = win.__hiveSetIOSApp, prevVoice = win.__hiveSetNativeVoice;
    win.__hiveSetIOSApp = (info) => { iosInfo = info; prevApp?.(info); if (info) emit('host:status', { connected: true, mode: 'cloud', appVersion: String(info.version ?? ''), gitSha: String(info.build ?? ''), updateAvailable: Boolean(info.updateAvailable) }); };
    win.__hiveSetNativeVoice = (info) => { prevVoice?.(info); if (info) emit('voice:state', { target: 'composer', phase: info.error ? 'error' : 'idle', micLevel: 0, notice: info.error ? String(info.error) : undefined, localReady: info.status === 'installed' }); };
  }
  const rpc = <T>(method: string, params?: unknown, fb?: () => T | Promise<T>): Promise<T> => post
    ? new Promise<T>((resolve, reject) => { const id = ++seq; pending.set(id, { resolve: resolve as (v: unknown) => void, reject }); try { post(params === undefined ? { id, method } : { id, method, params }); } catch (e) { pending.delete(id); reject(e instanceof Error ? e : new Error(String(e))); } })
    : Promise.resolve(fb ? fb() : (undefined as T));
  const ios = (ch: 'hiveApp' | 'hiveVoice', action: string): void => { if (iosLegacy) handlers?.[ch]?.postMessage({ action }); };
  const bridge: HiveNativeBridge = {
    platform, capabilities,
    host: {
      info: () => rpc('host.info', undefined, () => { ios('hiveApp', 'status'); return { platform, appVersion: iosLegacy ? String(iosInfo?.version ?? '1.0') : 'web', gitSha: iosLegacy ? String(iosInfo?.build ?? '') : '', capabilities }; }),
      status: () => rpc('host.status', undefined, () => { ios('hiveApp', 'status'); return { connected: win.navigator?.onLine !== false, mode: 'cloud', ...(iosLegacy ? { appVersion: String(iosInfo?.version ?? ''), gitSha: String(iosInfo?.build ?? ''), updateAvailable: Boolean(iosInfo?.updateAvailable) } : {}) }; }),
      retryConnection: () => rpc('host.retryConnection', undefined, () => ios('hiveApp', 'reconnect')),
      runLocally: () => rpc('host.runLocally'), reconnectToCloudVm: () => rpc('host.reconnectToCloudVm', undefined, () => ios('hiveApp', 'reconnect')),
      openPrivacySettings: () => rpc('host.openPrivacySettings'), dismissTcc: () => rpc('host.dismissTcc'), restartApp: () => rpc('host.restartApp'),
    },
    update: { check: () => rpc('update.check', undefined, () => ios('hiveApp', 'status')), install: () => rpc('update.install', undefined, () => ios('hiveApp', 'reinstall')), buildLocalFast: () => rpc('update.buildLocalFast'), restartToApply: () => rpc('update.restartToApply', undefined, () => ios('hiveApp', 'reinstall')) },
    voice: { toggle: (target) => rpc('voice.toggle', { target }, () => ios('hiveVoice', 'status')), cancel: () => rpc('voice.cancel', undefined, () => ios('hiveVoice', 'status')), installLocal: () => rpc('voice.installLocal', undefined, () => ios('hiveVoice', 'download')), openMicSettings: () => rpc('voice.openMicSettings'), openInputSettings: () => rpc('voice.openInputSettings'), setWakeWord: (enabled) => rpc('voice.setWakeWord', { enabled }) },
    tts: { speak: (text, label, forceSystem) => rpc('tts.speak', { text, label, forceSystem }), stop: () => rpc('tts.stop'), installLocal: () => rpc('tts.installLocal'), status: () => rpc('tts.status', undefined, () => ({ speaking: false, label: '', localInstalled: false, installing: false })) },
    fs: {
      pickFolder: (prompt) => rpc('fs.pickFolder', { prompt }, () => null), revealInFileManager: (path) => rpc('fs.revealInFileManager', { path }), openInEditor: (path, line) => rpc('fs.openInEditor', { path, line }),
      openExternal: (url) => rpc('fs.openExternal', { url }, () => { win.open?.(url, '_blank', 'noopener'); }),
      localGitDiff: (path, projectSlug, baseDir) => rpc('fs.localGitDiff', { path, projectSlug, baseDir }, () => null),
      localFileRead: (path, projectSlug, baseDir) => rpc('fs.localFileRead', { path, projectSlug, baseDir }, () => null),
      downloadAutopilotProfile: (kind, filename, openAfter) => rpc('fs.downloadAutopilotProfile', { kind, filename, openAfter }), exportSetup: () => rpc('fs.exportSetup'), importSetup: () => rpc('fs.importSetup'),
    },
    app: { setDockBadge: (count) => rpc('app.setDockBadge', { count }), notify: (opts) => rpc('app.notify', opts), deliverExternalPrompt: (opts) => rpc('app.deliverExternalPrompt', opts, () => ({ ok: false, detail: 'Native bridge unavailable' })), captureScreenshot: () => rpc('app.captureScreenshot', undefined, () => null) },
    harnesses: {
      status: () => rpc('harnesses.status', undefined, () => ({ supported: false, autoConnect: true, harnesses: [] })),
      connect: (target = 'all') => rpc('harnesses.connect', { target }, () => ({ supported: false, autoConnect: true, harnesses: [] })),
      disconnect: (target = 'all') => rpc('harnesses.disconnect', { target }, () => ({ supported: false, autoConnect: true, harnesses: [] })),
      setAutoConnect: (enabled) => rpc('harnesses.setAutoConnect', { enabled }, () => ({ supported: false, autoConnect: enabled, harnesses: [] })),
    },
    clipboard: { writeText: (text) => rpc('clipboard.writeText', { text }, () => win.navigator?.clipboard?.writeText(text)) },
    on(ev, fn) { let s = listeners.get(ev); if (!s) { s = new Set(); listeners.set(ev, s); } s.add(fn as (p: never) => void); return () => { s?.delete(fn as (p: never) => void); }; },
  };
  win.hiveNative = bridge;
  return bridge;
}
export const hiveNative: HiveNativeBridge = createHiveNativeBridge();
