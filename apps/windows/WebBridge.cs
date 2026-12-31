using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Threading;
using Microsoft.Web.WebView2.Core;

namespace HiveIDE;

/// Native Windows JSON-RPC & push-event bridge matching `apps/ui/src/lib/bridge.ts`
/// over `window.chrome.webview.postMessage` / `CoreWebView2.PostWebMessageAsJson`.
public sealed class WebBridge {
    public static readonly IReadOnlyDictionary<string, bool> WinCapabilities = new Dictionary<string, bool> {
        ["fnDictation"] = false,
        ["quickBar"] = false,
        ["localTts"] = false,
        ["localGitDiff"] = true,
        ["localFileRead"] = true,
        ["fileReveal"] = true,
        ["folderPicker"] = true,
        ["autoUpdater"] = true,
        ["autopilotProfile"] = false,
        ["tccCheck"] = false,
        ["antigravityDeliver"] = false,
        ["localServerFallback"] = true,
        ["nativeNotifications"] = true,
    };

    public static readonly IReadOnlySet<string> SupportedMethods = new HashSet<string>(StringComparer.Ordinal) {
        "host.info", "host.status", "host.retryConnection", "host.runLocally", "host.reconnectToCloudVm",
        "host.openPrivacySettings", "host.dismissTcc", "host.restartApp",
        "update.check", "update.install", "update.buildLocalFast", "update.restartToApply",
        "voice.toggle", "voice.cancel", "voice.installLocal", "voice.openMicSettings", "voice.openInputSettings", "voice.setWakeWord",
        "tts.speak", "tts.stop", "tts.installLocal", "tts.status",
        "fs.pickFolder", "fs.revealInFileManager", "fs.openInEditor", "fs.openExternal",
        "fs.localGitDiff", "fs.localFileRead", "fs.downloadAutopilotProfile", "fs.exportSetup", "fs.importSetup",
        "app.setDockBadge", "app.notify", "app.deliverExternalPrompt", "app.captureScreenshot",
        "harnesses.status", "harnesses.connect", "harnesses.disconnect", "harnesses.setAutoConnect",
        "clipboard.writeText",
    };

    private readonly HiveHost _host;
    private readonly Dispatcher _dispatcher;
    private readonly Window _owner;
    private readonly Action<int> _onBadge;
    private readonly Action<string, string, int, int> _onNotify;
    private readonly Action _onRestart;
    private CoreWebView2? _core;
    private bool _subscribed;

    public WebBridge(
        HiveHost host, Dispatcher dispatcher, Window owner,
        Action<int> onBadge, Action<string, string, int, int> onNotify, Action onRestart) {
        _host = host; _dispatcher = dispatcher; _owner = owner;
        _onBadge = onBadge; _onNotify = onNotify; _onRestart = onRestart;
    }

    public static string BootstrapScript() =>
        $"window.__hiveNativePlatform = \"windows\"; window.__hiveNativeCapabilities = {JsonSerializer.Serialize(WinCapabilities)};";

    public void Attach(CoreWebView2 core) {
        _core = core;
        if (_subscribed) return;
        _subscribed = true;
        _host.StatusChanged += snap => PushEvent("host:status", HostStatusPayload(snap));
    }

    public void Detach() { _core = null; }

    public void PushEvent(string eventName, object payload) =>
        PostJson(JsonSerializer.Serialize(new { @event = eventName, payload }));

    private void Resolve(int id, bool ok, object? value) {
        var json = ok
            ? JsonSerializer.Serialize(new { id, ok = true, result = value })
            : JsonSerializer.Serialize(new { id, ok = false, error = value?.ToString() ?? "Native RPC failed" });
        PostJson(json);
    }

    private void PostJson(string json) {
        if (_core == null) return;
        if (_dispatcher.CheckAccess()) {
            try { _core?.PostWebMessageAsJson(json); } catch { }
        } else {
            _ = _dispatcher.InvokeAsync(() => { try { _core?.PostWebMessageAsJson(json); } catch { } });
        }
    }

    public void HandleMessageJson(string rawJson) {
        try {
            if (JsonNode.Parse(rawJson) is not JsonObject obj) return;
            var id = (int)Num(obj, "id");
            var method = Str(obj, "method");
            if (id <= 0 || string.IsNullOrEmpty(method)) return;
            var p = obj["params"] as JsonObject ?? new JsonObject();
            _ = DispatchAsync(id, method, p);
        } catch { }
    }

    private async Task DispatchAsync(int id, string method, JsonObject p) {
        void Done() => Resolve(id, true, null);
        try {
            switch (method) {
                case "host.info":
                    Resolve(id, true, new { platform = "windows", appVersion = _host.AppVersion, gitSha = _host.GitSha, capabilities = WinCapabilities });
                    break;
                case "host.status":
                    Resolve(id, true, HostStatusPayload(_host.Snapshot()));
                    break;
                case "host.retryConnection":
                    await _host.RetryConnectionAsync(); Done();
                    break;
                case "host.runLocally":
                    await _host.RunLocallyAsync(); Done();
                    break;
                case "host.reconnectToCloudVm":
                    await _host.ReconnectToCloudVmAsync(); Done();
                    break;
                case "host.openPrivacySettings":
                    NativeFs.OpenShellUri("ms-settings:privacy"); Done();
                    break;
                case "host.dismissTcc":
                case "update.buildLocalFast":
                case "voice.toggle":
                case "voice.cancel":
                case "voice.installLocal":
                case "voice.openInputSettings":
                case "voice.setWakeWord":
                case "tts.speak":
                case "tts.stop":
                case "tts.installLocal":
                    Done();
                    break;
                case "host.restartApp":
                case "update.restartToApply":
                    Done(); _onRestart();
                    break;
                case "update.check":
                    await _host.CheckUpdateAsync(announce: true); Done();
                    break;
                case "update.install":
                    await _host.InstallUpdateAsync(); Done();
                    break;
                case "voice.openMicSettings":
                    NativeFs.OpenShellUri("ms-settings:privacy-microphone"); Done();
                    break;
                case "tts.status":
                    Resolve(id, true, new { speaking = false, label = "", localInstalled = false, installing = false });
                    break;
                case "fs.pickFolder":
                    Resolve(id, true, NativeFs.PickFolder(_owner, Str(p, "prompt")));
                    break;
                case "fs.revealInFileManager":
                    NativeFs.RevealInExplorer(Str(p, "path")); Done();
                    break;
                case "fs.openInEditor":
                    NativeFs.OpenInEditor(Str(p, "path"), (int)Num(p, "line")); Done();
                    break;
                case "fs.openExternal":
                    NativeFs.OpenExternal(Str(p, "url")); Done();
                    break;
                case "fs.localGitDiff":
                    Resolve(id, true, await NativeFs.LocalGitDiffAsync(Str(p, "path"), Str(p, "projectSlug"), Str(p, "baseDir")));
                    break;
                case "fs.localFileRead":
                    Resolve(id, true, await NativeFs.LocalFileReadAsync(Str(p, "path"), Str(p, "projectSlug"), Str(p, "baseDir")));
                    break;
                case "fs.downloadAutopilotProfile":
                    await NativeFs.DownloadAutopilotProfileAsync(_host, Str(p, "kind"), Str(p, "filename"), Flag(p, "openAfter")); Done();
                    break;
                case "fs.exportSetup":
                    await NativeFs.ExportSetupAsync(_host, _owner); Done();
                    break;
                case "fs.importSetup":
                    await NativeFs.ImportSetupAsync(_host, _owner); Done();
                    break;
                case "app.setDockBadge":
                    _onBadge(Math.Max(0, (int)Num(p, "count"))); Done();
                    break;
                case "app.notify":
                    _onNotify(Str(p, "title"), Str(p, "body"), (int)Num(p, "taskId"), (int)Num(p, "subagentId")); Done();
                    break;
                case "app.deliverExternalPrompt":
                    Resolve(id, true, new { ok = false, detail = "External desktop prompt delivery is not supported on Windows" });
                    break;
                case "app.captureScreenshot":
                    Resolve(id, true, await NativeFs.CaptureScreenshotAsync());
                    break;
                case "harnesses.status":
                case "harnesses.connect":
                case "harnesses.disconnect":
                case "harnesses.setAutoConnect":
                    Resolve(id, true, new { supported = false, autoConnect = method == "harnesses.setAutoConnect" ? Flag(p, "enabled") : true, harnesses = Array.Empty<object>() });
                    break;
                case "clipboard.writeText":
                    var txt = Str(p, "text");
                    await _dispatcher.InvokeAsync(() => { try { Clipboard.SetText(txt); } catch { } });
                    Done();
                    break;
                default:
                    Resolve(id, false, $"Unknown native method: {method}");
                    break;
            }
        } catch (Exception ex) {
            Resolve(id, false, ex.Message);
        }
    }

    private static object HostStatusPayload(HostStatusSnapshot s) => new {
        connected = s.Connected, mode = s.Mode, baseUrl = s.BaseUrl,
        appVersion = s.AppVersion, gitSha = s.GitSha,
        updateAvailable = s.UpdateAvailable, updateVersion = s.UpdateVersion, notice = s.Notice,
    };

    private static string Str(JsonObject o, string key) { try { return o[key]?.GetValue<string>() ?? ""; } catch { return ""; } }
    private static bool Flag(JsonObject o, string key) { try { return o[key]?.GetValue<bool>() ?? false; } catch { return false; } }
    private static long Num(JsonObject o, string key) {
        try { return o[key] is JsonValue jv ? (jv.TryGetValue<long>(out var l) ? l : jv.TryGetValue<double>(out var d) ? (long)d : 0) : 0; } catch { return 0; }
    }
}
