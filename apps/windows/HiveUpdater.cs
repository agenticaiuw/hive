using System.IO;
using System.IO.Compression;
using System.Net.Http;

namespace HiveIDE;

/// Windows auto-updater: checks latest release SHA, downloads & swaps Hive-Windows.zip
/// (HiveIDE.exe, hive.exe, hive-server.exe, web/), and supports silent idle relaunch.
public sealed class HiveUpdater {
    public const string ReleaseBaseUrl = "https://hive-releases.pages.dev/latest";

    private readonly HttpClient _http;
    private readonly string _gitSha;
    private readonly Action<string> _setNotice;
    private readonly Action _emitStatus;
    private readonly DateTime _exeMtimeUtc;
    private bool _busy;
    private bool _updateAvailable;
    private bool _updateNeedsRestart;
    private string _updateVersion = "";

    public bool UpdateAvailable => _updateAvailable || _updateNeedsRestart;
    public string UpdateVersion => _updateNeedsRestart ? "" : _updateVersion;

    public HiveUpdater(HttpClient http, string gitSha, Action<string> setNotice, Action emitStatus) {
        _http = http;
        _gitSha = gitSha;
        _setNotice = setNotice;
        _emitStatus = emitStatus;
        var exe = Environment.ProcessPath;
        _exeMtimeUtc = !string.IsNullOrEmpty(exe) && File.Exists(exe) ? File.GetLastWriteTimeUtc(exe) : DateTime.MinValue;
    }

    public static bool ShouldAutoRelaunch(DateTime launchedUtc, DateTime diskUtc, bool isActive) =>
        launchedUtc > DateTime.MinValue && diskUtc > launchedUtc && !isActive;

    public bool ShouldSilentIdleRelaunch(bool windowIsActive) {
        if (_updateNeedsRestart && !windowIsActive) return true;
        var exe = Environment.ProcessPath;
        return !string.IsNullOrEmpty(exe) && File.Exists(exe) && ShouldAutoRelaunch(_exeMtimeUtc, File.GetLastWriteTimeUtc(exe), windowIsActive);
    }

    public async Task CheckUpdateAsync(bool announce = false) {
        var exe = Environment.ProcessPath;
        if (!string.IsNullOrEmpty(exe) && File.Exists(exe) && File.GetLastWriteTimeUtc(exe) > _exeMtimeUtc) {
            _updateNeedsRestart = true;
            _updateAvailable = true;
            _updateVersion = "";
            if (announce) _setNotice("Update ready — restart Hive to apply.");
            else _emitStatus();
            return;
        }
        try {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            using var req = new HttpRequestMessage(HttpMethod.Get, $"{ReleaseBaseUrl}/version");
            req.Headers.TryAddWithoutValidation("User-Agent", HiveHost.UserAgent);
            using var resp = await _http.SendAsync(req, cts.Token);
            if (!resp.IsSuccessStatusCode) return;
            var latest = (await resp.Content.ReadAsStringAsync(cts.Token)).Trim();
            if (latest.Length > 0 && _gitSha.Length > 0
                && !latest.StartsWith(_gitSha, StringComparison.OrdinalIgnoreCase)
                && !_gitSha.StartsWith(latest, StringComparison.OrdinalIgnoreCase)) {
                _updateAvailable = true;
                _updateVersion = latest[..Math.Min(7, latest.Length)];
                if (announce) _setNotice($"Update {_updateVersion} available.");
                else _emitStatus();
            } else if (announce) {
                _setNotice("Hive is up to date.");
            }
        } catch {
            if (announce) _setNotice("Couldn't check for updates right now.");
        }
    }

    public async Task InstallUpdateAsync() {
        if (_busy) return;
        _busy = true;
        _setNotice("Downloading Windows update...");
        var tmpDir = Path.Combine(Path.GetTempPath(), $"hive-win-upd-{Guid.NewGuid():N}");
        try {
            Directory.CreateDirectory(tmpDir);
            var zipPath = Path.Combine(tmpDir, "Hive-Windows.zip");
            var extractDir = Path.Combine(tmpDir, "extract");
            using (var resp = await _http.GetAsync($"{ReleaseBaseUrl}/Hive-Windows.zip", HttpCompletionOption.ResponseHeadersRead)) {
                resp.EnsureSuccessStatusCode();
                await using var fs = File.Create(zipPath);
                await resp.Content.CopyToAsync(fs);
            }
            ZipFile.ExtractToDirectory(zipPath, extractDir, overwriteFiles: true);
            var newExe = Path.Combine(extractDir, "HiveIDE.exe");
            var newWeb = Path.Combine(extractDir, "web");
            if (!File.Exists(newExe) || !File.Exists(Path.Combine(newWeb, "index.html"))) {
                _setNotice("Downloaded update archive was incomplete.");
                return;
            }
            var appDir = AppContext.BaseDirectory;
            ReplaceDirectory(newWeb, Path.Combine(appDir, "web"));
            ReplaceExecutable(newExe, Path.Combine(appDir, "HiveIDE.exe"));
            foreach (var helper in new[] { "hive.exe", "hive-server.exe" }) {
                var src = Path.Combine(extractDir, helper);
                if (File.Exists(src)) try { ReplaceExecutable(src, Path.Combine(appDir, helper)); } catch { }
            }
            _updateAvailable = true;
            _updateNeedsRestart = true;
            _updateVersion = "";
            _setNotice("Update installed — restart Hive to apply.");
        } catch (UnauthorizedAccessException) {
            _setNotice("Install folder is read-only; download the latest update from Releases.");
        } catch (Exception ex) {
            _setNotice(HiveHost.TrimNote(ex.Message, "Update install failed."));
        } finally {
            _busy = false;
            try { if (Directory.Exists(tmpDir)) Directory.Delete(tmpDir, true); } catch { }
        }
    }

    private static void ReplaceExecutable(string src, string dest) {
        var old = dest + ".old";
        try { if (File.Exists(old)) File.Delete(old); } catch { }
        if (File.Exists(dest)) File.Move(dest, old, overwrite: true);
        File.Copy(src, dest, overwrite: true);
    }

    private static void ReplaceDirectory(string src, string dest) {
        var staged = dest + ".new";
        var old = dest + ".old";
        if (Directory.Exists(staged)) Directory.Delete(staged, true);
        CopyDir(src, staged);
        if (Directory.Exists(old)) try { Directory.Delete(old, true); } catch { }
        if (Directory.Exists(dest)) Directory.Move(dest, old);
        Directory.Move(staged, dest);
        if (Directory.Exists(old)) try { Directory.Delete(old, true); } catch { }
    }

    private static void CopyDir(string src, string dst) {
        Directory.CreateDirectory(dst);
        foreach (var f in Directory.GetFiles(src)) File.Copy(f, Path.Combine(dst, Path.GetFileName(f)), true);
        foreach (var d in Directory.GetDirectories(src)) CopyDir(d, Path.Combine(dst, Path.GetFileName(d)));
    }
}
