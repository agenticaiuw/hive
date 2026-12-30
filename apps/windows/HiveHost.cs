using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Reflection;
using System.Text;
using System.Text.Json;

namespace HiveIDE;

public sealed record NodeConfig(string BaseUrl, string Token);

public sealed record HostStatusSnapshot(
    bool Connected, string Mode, string BaseUrl, string AppVersion,
    string GitSha, bool UpdateAvailable, string UpdateVersion, string Notice);

/// Native Windows host services: node config, daemon lifecycle, local/VM fallback, IPC pipe, and deep-link parsing.
public sealed class HiveHost : IDisposable {
    public const string UserAgent = "HiveWin/1.0";
    public const string MutexName = @"Local\Hive.Desktop.SingleInstance";
    public const string PipeName = "Hive.Desktop.SingleInstance.IPC";

    private static readonly object NodeConfLock = new();
    private static (DateTime Mtime, long Len, NodeConfig? Conf)? _nodeConfCache;

    private readonly CancellationTokenSource _cts = new();
    private readonly HttpClient _http = new() { Timeout = TimeSpan.FromSeconds(120) };
    private readonly HiveUpdater _updater;
    private Process? _daemon;
    private bool _busy, _connected = true;
    private int _misses;
    private string _notice = "", _lastStatusSig = "";

    public string AppVersion { get; }
    public string GitSha { get; }
    public HttpClient Http => _http;
    public event Action<HostStatusSnapshot>? StatusChanged;
    public event Action<string>? PipeMessageReceived;

    public HiveHost() {
        var asm = Assembly.GetExecutingAssembly();
        var infoVer = asm.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion ?? "";
        var plus = infoVer.IndexOf('+');
        AppVersion = plus >= 0 ? infoVer[..plus] : (!string.IsNullOrWhiteSpace(infoVer) ? infoVer : (asm.GetName().Version?.ToString(3) ?? "1.0.0"));
        GitSha = plus >= 0 ? infoVer[(plus + 1)..] : "";
        _updater = new HiveUpdater(_http, GitSha, SetNotice, () => EmitStatus(true));
    }

    public static string HomeDir => Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    public static string HiveConfigDir => Path.Combine(HomeDir, ".config", "hive");
    public static string GetIanaTimeZone() => TimeZoneInfo.TryConvertWindowsIdToIanaId(TimeZoneInfo.Local.Id, out var iana) ? iana : TimeZoneInfo.Local.Id;
    public static int GetTzOffsetMinutes() => (int)TimeZoneInfo.Local.GetUtcOffset(DateTimeOffset.Now).TotalMinutes;
    public static void InvalidateNodeConf() { lock (NodeConfLock) _nodeConfCache = null; }

    public static NodeConfig? LoadNodeConf() {
        try {
            var info = new FileInfo(Path.Combine(HiveConfigDir, "node.json"));
            if (!info.Exists) { InvalidateNodeConf(); return null; }
            var (mtime, len) = (info.LastWriteTimeUtc, info.Length);
            lock (NodeConfLock) if (_nodeConfCache is { } c && c.Mtime == mtime && c.Len == len) return c.Conf;
            using var doc = JsonDocument.Parse(File.ReadAllText(info.FullName));
            var srv = (doc.RootElement.TryGetProperty("server", out var sp) ? sp.GetString() ?? "" : "").Trim().TrimEnd('/');
            var tok = doc.RootElement.TryGetProperty("token", out var tp) ? tp.GetString() ?? "" : "";
            var ok = (srv.StartsWith("https://", StringComparison.OrdinalIgnoreCase) || srv.StartsWith("http://", StringComparison.OrdinalIgnoreCase)) && tok.Length > 0;
            var conf = ok ? new NodeConfig(srv, tok) : null;
            lock (NodeConfLock) _nodeConfCache = (mtime, len, conf);
            return conf;
        } catch { return null; }
    }

    public static bool IsRemoteServer(string? url) =>
        (url ?? "").Trim() is { Length: > 0 } u
        && !u.StartsWith("http://127.0.0.1:8790", StringComparison.OrdinalIgnoreCase)
        && !u.StartsWith("http://localhost:8790", StringComparison.OrdinalIgnoreCase);

    public bool IsRemoteNode => IsRemoteServer(LoadNodeConf()?.BaseUrl);
    public bool HasSavedVmBackup => !IsRemoteNode && File.Exists(Path.Combine(HiveConfigDir, "node-vm-backup.json"));
    public bool IsConnected => _connected && LoadNodeConf() != null;

    public static string? HiveExe => new[] {
        Path.Combine(AppContext.BaseDirectory, "hive.exe"),
        Path.Combine(AppContext.BaseDirectory, "hive-windows.exe"),
        NativeFs.FindCli("hive"),
    }.FirstOrDefault(x => !string.IsNullOrEmpty(x) && File.Exists(x));

    public static string? BuildServerFileUrl(string target, string baseUrl, string token) {
        var t = (target ?? "").Trim();
        var cleanBase = (baseUrl ?? "").Trim().TrimEnd('/');
        if (cleanBase.Length == 0 || (!t.StartsWith("/api/", StringComparison.Ordinal) && !t.StartsWith("/app/", StringComparison.Ordinal))) return null;
        var hashIdx = t.IndexOf('#');
        var noFrag = hashIdx >= 0 ? t[..hashIdx] : t;
        var frag = hashIdx >= 0 ? t[hashIdx..] : "";
        var key = string.IsNullOrEmpty(token) ? "" : $"{(noFrag.Contains('?') ? "&" : "?")}key={Uri.EscapeDataString(token)}";
        return $"{cleanBase}{noFrag}{key}{frag}";
    }

    public static Dictionary<string, object>? ParseDeepLink(string raw) {
        var trimmed = (raw ?? "").Trim();
        if (trimmed.Length == 0) return null;
        string host, query = "";
        string[] segs;
        if (Uri.TryCreate(trimmed, UriKind.Absolute, out var uri)) {
            if (!uri.Scheme.Equals("hive", StringComparison.OrdinalIgnoreCase)) return null;
            host = (uri.Host ?? "").ToLowerInvariant();
            segs = uri.AbsolutePath.Split('/', StringSplitOptions.RemoveEmptyEntries);
            query = uri.Query;
        } else if (trimmed.StartsWith("hive://", StringComparison.OrdinalIgnoreCase) && trimmed.Length > 7) {
            var rest = trimmed[7..];
            var hashIdx = rest.IndexOf('#');
            if (hashIdx >= 0) rest = rest[..hashIdx];
            var qIdx = rest.IndexOf('?');
            if (qIdx >= 0) { query = rest[qIdx..]; rest = rest[..qIdx]; }
            var slashIdx = rest.IndexOf('/');
            host = (slashIdx >= 0 ? rest[..slashIdx] : rest).ToLowerInvariant();
            segs = slashIdx >= 0 ? rest[(slashIdx + 1)..].Split('/', StringSplitOptions.RemoveEmptyEntries) : [];
        } else {
            return null;
        }
        var payload = new Dictionary<string, object> { ["url"] = trimmed };
        if (host is "task" or "tasks" or "task-view" && segs.Length > 0 && int.TryParse(segs[0], out var tid) && tid > 0) {
            payload["taskId"] = tid;
            foreach (var pair in query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries)) {
                var eq = pair.IndexOf('=');
                if (eq > 0 && pair[..eq].Equals("log", StringComparison.OrdinalIgnoreCase) && int.TryParse(pair[(eq + 1)..], out var lid) && lid > 0) payload["logId"] = lid;
            }
            return payload;
        }
        if (host is "project" or "projects" && segs.Length > 0) {
            payload["project"] = Uri.UnescapeDataString(segs[0]);
            return payload;
        }
        if (host is "subagent" or "subagents") {
            payload["route"] = "home";
            if (segs.Length > 0 && int.TryParse(segs[0], out var sid) && sid > 0) payload["subagentId"] = sid;
            return payload;
        }
        payload["route"] = host switch {
            "settings" or "rule" or "rules"
                or "memory" or "memories" or "object" or "objects" or "bug_class" or "bug-class"
                or "device" or "devices" or "node" or "nodes"
                or "vault" or "credential" or "credentials" => "settings",
            "knowledge" => "knowledge",
            "addons" or "addon" or "apps" or "app" => "addons",
            _ => "home",
        };
        return payload;
    }

    public static bool TryNotifyExistingInstance(string message) {
        try {
            using var client = new NamedPipeClientStream(".", PipeName, PipeDirection.Out);
            client.Connect(1200);
            using var writer = new StreamWriter(client, Encoding.UTF8);
            writer.WriteLine(string.IsNullOrWhiteSpace(message) ? "SHOW" : message);
            writer.Flush();
            return true;
        } catch { return false; }
    }

    public void StartPipeServer() => _ = Task.Run(async () => {
        while (!_cts.IsCancellationRequested) {
            try {
                using var server = new NamedPipeServerStream(PipeName, PipeDirection.In, 4, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
                await server.WaitForConnectionAsync(_cts.Token);
                using var reader = new StreamReader(server, Encoding.UTF8);
                if (await reader.ReadLineAsync(_cts.Token) is { Length: > 0 } line) PipeMessageReceived?.Invoke(line.Trim());
            } catch (OperationCanceledException) { break; }
            catch { try { await Task.Delay(250, _cts.Token); } catch { break; } }
        }
    }, _cts.Token);

    public void StartDaemon() {
        if (_daemon is { HasExited: false } || HiveExe is not { Length: > 0 } exe) return;
        try {
            var psi = new ProcessStartInfo(exe, "daemon") { UseShellExecute = false, CreateNoWindow = true };
            psi.Environment["HIVE_APP_PID"] = Environment.ProcessId.ToString();
            _daemon = Process.Start(psi);
        } catch { }
    }

    public void StopDaemon() { try { if (_daemon is { HasExited: false }) _daemon.Kill(true); } catch { } _daemon = null; }
    public bool ShouldSilentIdleRelaunch(bool windowIsActive) => _updater.ShouldSilentIdleRelaunch(windowIsActive);
    public Task CheckUpdateAsync(bool announce = false) => _updater.CheckUpdateAsync(announce);
    public Task InstallUpdateAsync() => _updater.InstallUpdateAsync();
    public void SetNotice(string text) { _notice = text; EmitStatus(true); }

    public HostStatusSnapshot Snapshot() {
        var conf = LoadNodeConf();
        var connected = _connected && conf != null;
        var mode = !connected ? "offline" : (IsRemoteServer(conf!.BaseUrl) ? "cloud" : "local");
        var notice = string.IsNullOrEmpty(_notice) && !connected && conf == null ? "This PC isn't connected to a Hive Server yet." : _notice;
        return new HostStatusSnapshot(connected, mode, conf?.BaseUrl ?? "", AppVersion, GitSha, _updater.UpdateAvailable, _updater.UpdateVersion, notice);
    }

    public void EmitStatus(bool force = false) {
        var s = Snapshot();
        var sig = $"{s.Connected}|{s.Mode}|{s.BaseUrl}|{s.UpdateAvailable}|{s.UpdateVersion}|{s.Notice}";
        if (!force && sig == _lastStatusSig) return;
        _lastStatusSig = sig;
        StatusChanged?.Invoke(s);
    }

    public async Task<byte[]?> ApiBytesAsync(string method, string path, HttpContent? content = null, int timeoutSec = 25) {
        if (LoadNodeConf() is not { } conf) return null;
        try {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(timeoutSec));
            using var req = new HttpRequestMessage(new HttpMethod(method), conf.BaseUrl + path);
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", conf.Token);
            req.Headers.TryAddWithoutValidation("User-Agent", UserAgent);
            req.Headers.TryAddWithoutValidation("X-Hive-Tz", GetIanaTimeZone());
            req.Headers.TryAddWithoutValidation("X-Hive-Tz-Offset", GetTzOffsetMinutes().ToString());
            if (content != null) req.Content = content;
            using var resp = await _http.SendAsync(req, cts.Token);
            return resp.IsSuccessStatusCode ? await resp.Content.ReadAsByteArrayAsync(cts.Token) : null;
        } catch { return null; }
    }

    public async Task CheckStatusAsync() {
        if (LoadNodeConf() == null) { _connected = false; _misses = 2; EmitStatus(); return; }
        _misses = (await ApiBytesAsync("GET", "/api/me", null, 10) != null) ? 0 : _misses + 1;
        _connected = _misses < 2;
        if (_connected && _notice.StartsWith("Unable to reach", StringComparison.Ordinal)) _notice = "";
        EmitStatus();
    }

    public async Task RetryConnectionAsync() {
        SetNotice("Reconnecting to Hive Server..."); InvalidateNodeConf(); StartDaemon(); await CheckStatusAsync();
        SetNotice(_connected ? "" : "Unable to reach Hive Server.");
    }

    public Task RunLocallyAsync() => RunHelperAsync(["local-start"], "Starting Hive on this PC...", "", "Couldn't start Hive locally.", 300_000);
    public Task ReconnectToCloudVmAsync() => RunHelperAsync(["reconnect-vm"], "Reconnecting to Cloud VM...", "Reconnected to Cloud VM.", "Couldn't reconnect to Cloud VM.", 60_000);

    private async Task RunHelperAsync(IReadOnlyList<string> args, string startNote, string okNote, string failNote, int timeoutMs) {
        if (_busy) return;
        if (HiveExe is not { } bin) { SetNotice("Hive helper is missing. Reinstall Hive."); return; }
        _busy = true; SetNotice(startNote);
        try {
            var (ok, outp) = await NativeFs.RunAsync(bin, args, HomeDir, timeoutMs);
            InvalidateNodeConf(); await CheckStatusAsync();
            SetNotice(ok ? okNote : TrimNote(outp, failNote));
        } finally { _busy = false; }
    }

    internal static string TrimNote(string raw, string fallback) =>
        (raw ?? "").Replace("\r", "").Replace('\n', ' ').Trim() is { Length: > 0 } c ? (c.Length > 120 ? c[..120] : c) : fallback;
    public void Dispose() { _cts.Cancel(); StopDaemon(); _http.Dispose(); _cts.Dispose(); }
}
