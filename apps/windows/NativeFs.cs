using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Text;
using System.Windows;
using Microsoft.Win32;

namespace HiveIDE;

/// Native Windows filesystem, git diff, editor, setup import/export, and screenshot helpers for WebBridge.
public static class NativeFs {
    public static string? PickFolder(Window owner, string prompt) {
        var dlg = new OpenFolderDialog {
            Title = string.IsNullOrWhiteSpace(prompt) ? "Choose a project folder" : prompt,
            Multiselect = false,
        };
        return dlg.ShowDialog(owner) == true ? dlg.FolderName : null;
    }

    public static string? ResolveLocalPath(string raw, string projectSlug = "", string baseDir = "") {
        var t = (raw ?? "").Trim();
        if (t.Length == 0) return null;
        if (t.StartsWith("~/", StringComparison.Ordinal) || t.StartsWith("~\\", StringComparison.Ordinal))
            t = Path.Combine(HiveHost.HomeDir, t[2..]);
        else if (t == "~") t = HiveHost.HomeDir;
        var norm = t.Replace('/', Path.DirectorySeparatorChar);
        if (Path.IsPathRooted(norm) && (File.Exists(norm) || Directory.Exists(norm))) return Path.GetFullPath(norm);

        var rel = norm.TrimStart('.', Path.DirectorySeparatorChar);
        var roots = new[] {
            baseDir.Trim(),
            string.IsNullOrWhiteSpace(projectSlug) ? "" : Path.Combine(HiveHost.HomeDir, projectSlug.Trim()),
            Directory.GetCurrentDirectory(),
            HiveHost.HomeDir,
        }.Where(r => !string.IsNullOrWhiteSpace(r));
        foreach (var r in roots) {
            try {
                var full = Path.GetFullPath(Path.Combine(r, rel));
                if (File.Exists(full) || Directory.Exists(full)) return full;
            } catch { }
        }
        return null;
    }

    public static void RevealInExplorer(string raw) {
        var loc = ResolveLocalPath(raw);
        if (string.IsNullOrEmpty(loc)) return;
        try {
            var args = Directory.Exists(loc) ? $"\"{loc}\"" : $"/select,\"{loc}\"";
            Process.Start(new ProcessStartInfo("explorer.exe", args) { UseShellExecute = true });
        } catch { }
    }

    public static string? FindCli(string name) {
        var dirs = (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries).Concat([
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "npm"),
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Microsoft VS Code", "bin"),
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "cursor", "resources", "app", "bin"),
            Path.Combine(HiveHost.HomeDir, ".local", "bin"), Path.Combine(HiveHost.HomeDir, ".claude", "local"),
        ]);
        return dirs.SelectMany(d => new[] { ".exe", ".cmd", ".bat", "" }.Select(e => Path.Combine(d, name + e))).FirstOrDefault(File.Exists);
    }

    public static ProcessStartInfo MakeCliStartInfo(string exe, IReadOnlyList<string> args, string cwd) {
        var script = exe.EndsWith(".cmd", StringComparison.OrdinalIgnoreCase) || exe.EndsWith(".bat", StringComparison.OrdinalIgnoreCase);
        var psi = new ProcessStartInfo {
            FileName = script ? "cmd.exe" : exe, WorkingDirectory = Directory.Exists(cwd) ? cwd : HiveHost.HomeDir,
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
        };
        if (script) { psi.ArgumentList.Add("/c"); psi.ArgumentList.Add(exe); }
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    public static (bool Ok, string Out) RunSync(string exe, IReadOnlyList<string> args, string cwd, bool mergeStderr = true, int timeoutMs = 30_000) {
        try {
            using var p = Process.Start(MakeCliStartInfo(exe, args, cwd));
            if (p == null) return (false, "Failed to start process.");
            p.StandardInput.Close();
            var oTask = p.StandardOutput.ReadToEndAsync();
            var eTask = p.StandardError.ReadToEndAsync();
            if (!p.WaitForExit(timeoutMs)) { try { p.Kill(true); } catch { } return (false, "Timed out."); }
            return (p.ExitCode == 0, mergeStderr ? oTask.GetAwaiter().GetResult() + eTask.GetAwaiter().GetResult() : oTask.GetAwaiter().GetResult());
        } catch (Exception ex) { return (false, ex.Message); }
    }

    public static async Task<(bool Ok, string Out)> RunAsync(string exe, IReadOnlyList<string> args, string cwd, int timeoutMs = 300_000) {
        try {
            using var p = Process.Start(MakeCliStartInfo(exe, args, cwd));
            if (p == null) return (false, "Failed to start process.");
            p.StandardInput.Close();
            var outTask = Task.WhenAll(p.StandardOutput.ReadToEndAsync(), p.StandardError.ReadToEndAsync());
            using var cts = new CancellationTokenSource(timeoutMs);
            await p.WaitForExitAsync(cts.Token);
            await Task.WhenAny(outTask, Task.Delay(1000));
            return (p.ExitCode == 0, outTask.IsCompletedSuccessfully ? string.Concat(outTask.Result).Trim() : "");
        } catch (OperationCanceledException) { return (false, "Operation timed out."); }
        catch (Exception ex) { return (false, ex.Message); }
    }

    public static void OpenInEditor(string raw, int line) {
        var loc = ResolveLocalPath(raw);
        if (string.IsNullOrEmpty(loc)) return;
        var target = line > 0 ? $"{loc}:{line}" : loc;
        foreach (var cli in new[] { "cursor", "code" }) {
            if (FindCli(cli) is not { } bin) continue;
            try {
                var psi = MakeCliStartInfo(bin, ["-g", target], Path.GetDirectoryName(loc) ?? HiveHost.HomeDir);
                psi.RedirectStandardInput = psi.RedirectStandardOutput = psi.RedirectStandardError = false;
                Process.Start(psi);
                return;
            } catch { }
        }
        OpenShellUri(loc);
    }

    public static void OpenExternal(string raw) {
        var t = (raw ?? "").Trim();
        if (t.Length == 0) return;
        if (t.StartsWith("/api/", StringComparison.Ordinal) || t.StartsWith("/app/", StringComparison.Ordinal)) {
            if (HiveHost.LoadNodeConf() is { } conf && HiveHost.BuildServerFileUrl(t, conf.BaseUrl, conf.Token) is { } u) OpenShellUri(u);
            return;
        }
        if (Uri.TryCreate(t, UriKind.Absolute, out var uri) && uri.Scheme.ToLowerInvariant() is "http" or "https" or "mailto")
            OpenShellUri(t);
    }

    public static void OpenShellUri(string uri) {
        try { Process.Start(new ProcessStartInfo(uri) { UseShellExecute = true }); } catch { }
    }

    public static async Task<object?> LocalFileReadAsync(string raw, string projectSlug, string baseDir) {
        var loc = ResolveLocalPath(raw, projectSlug, baseDir);
        if (string.IsNullOrEmpty(loc) || !File.Exists(loc)) return null;
        return await Task.Run<object?>(() => {
            try {
                const int maxBytes = 1_500_000;
                var info = new FileInfo(loc);
                using var fs = new FileStream(loc, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
                var toRead = (int)Math.Min(info.Length, maxBytes);
                var buf = new byte[toRead];
                int read = 0;
                while (read < toRead) {
                    int n = fs.Read(buf, read, toRead - read);
                    if (n <= 0) break;
                    read += n;
                }
                return new { content = Encoding.UTF8.GetString(buf, 0, read), truncated = info.Length > read };
            } catch { return null; }
        });
    }

    public static async Task<object?> LocalGitDiffAsync(string raw, string projectSlug, string baseDir) {
        var loc = ResolveLocalPath(raw, projectSlug, baseDir);
        if (string.IsNullOrEmpty(loc) || !File.Exists(loc)) return null;
        return await Task.Run<object?>(() => {
            var git = FindCli("git") ?? "git";
            var dir = Path.GetDirectoryName(loc) ?? HiveHost.HomeDir;
            var name = Path.GetFileName(loc);
            string[][] attempts = [
                ["diff", "HEAD", "--", name],
                ["diff", "--", name],
                ["diff", "--cached", "--", name],
                ["diff", "HEAD~1", "HEAD", "--", name],
            ];
            foreach (var args in attempts) {
                var (ok, outp) = RunSync(git, args, dir, mergeStderr: false, timeoutMs: 15_000);
                if (ok && !string.IsNullOrWhiteSpace(outp)) return new { diff = outp };
            }
            var (okP, porc) = RunSync(git, ["status", "--porcelain", "--", name], dir, mergeStderr: false, timeoutMs: 15_000);
            if (okP && porc.TrimStart().StartsWith("??", StringComparison.Ordinal)) {
                var (_, noIdx) = RunSync(git, ["diff", "--no-index", "--", "/dev/null", name], dir, mergeStderr: false, timeoutMs: 15_000);
                if (!string.IsNullOrWhiteSpace(noIdx)) return new { diff = noIdx };
            }
            return null;
        });
    }

    public static async Task DownloadAutopilotProfileAsync(HiveHost host, string kind, string filename, bool openAfter) {
        var safeKind = string.IsNullOrWhiteSpace(kind) ? "windows" : kind.Trim();
        var safeName = Path.GetFileName(string.IsNullOrWhiteSpace(filename) ? "Hive-Browser-Extension-Policy.ps1" : filename);
        var data = await host.ApiBytesAsync("GET", $"/api/autopilot/profile/{Uri.EscapeDataString(safeKind)}", null, 20);
        if (data == null || data.Length == 0) { host.SetNotice($"Couldn't download {safeName}."); return; }
        var downloads = Path.Combine(HiveHost.HomeDir, "Downloads");
        Directory.CreateDirectory(downloads);
        var dst = Path.Combine(downloads, safeName);
        await File.WriteAllBytesAsync(dst, data);
        if (openAfter) OpenShellUri(dst); else RevealInExplorer(dst);
        host.SetNotice($"Saved {safeName} to Downloads.");
    }

    public static async Task ExportSetupAsync(HiveHost host, Window owner) {
        var data = await host.ApiBytesAsync("GET", "/api/setup/export", null, 20);
        if (data == null || data.Length == 0) { host.SetNotice("Couldn't export Hive setup."); return; }
        var dlg = new SaveFileDialog {
            Title = "Export Shareable Hive Setup (PII Scrubbed)",
            FileName = "my-hive.hive-setup.json",
            Filter = "Hive Setup (*.json)|*.json|All Files (*.*)|*.*",
        };
        if (dlg.ShowDialog(owner) != true) return;
        await File.WriteAllBytesAsync(dlg.FileName, data);
        host.SetNotice($"Saved setup to {Path.GetFileName(dlg.FileName)}.");
    }

    public static async Task ImportSetupAsync(HiveHost host, Window owner) {
        var dlg = new OpenFileDialog {
            Title = "Import & Migrate Hive Setup (.hive-setup.json)",
            Filter = "Hive Setup (*.json)|*.json|All Files (*.*)|*.*",
            Multiselect = false,
        };
        if (dlg.ShowDialog(owner) != true) return;
        var raw = await File.ReadAllTextAsync(dlg.FileName);
        using var body = new StringContent(raw, Encoding.UTF8, "application/json");
        var res = await host.ApiBytesAsync("POST", "/api/setup/import", body, 30);
        host.SetNotice(res != null ? "Imported Hive setup." : "Couldn't import Hive setup.");
    }

    public static async Task<object?> CaptureScreenshotAsync() {
        var screen = System.Windows.Forms.Screen.PrimaryScreen;
        if (screen == null || screen.Bounds.Width <= 0 || screen.Bounds.Height <= 0) return null;
        var bounds = screen.Bounds;
        return await Task.Run<object?>(() => {
            try {
                using var bmp = new System.Drawing.Bitmap(bounds.Width, bounds.Height);
                using (var g = System.Drawing.Graphics.FromImage(bmp))
                    g.CopyFromScreen(bounds.Left, bounds.Top, 0, 0, bounds.Size, System.Drawing.CopyPixelOperation.SourceCopy);
                using var ms = new MemoryStream();
                bmp.Save(ms, System.Drawing.Imaging.ImageFormat.Png);
                return new {
                    dataUrl = "data:image/png;base64," + Convert.ToBase64String(ms.ToArray()),
                    name = $"screenshot-{DateTimeOffset.UtcNow.ToUnixTimeSeconds()}.png",
                };
            } catch { return null; }
        });
    }
}
