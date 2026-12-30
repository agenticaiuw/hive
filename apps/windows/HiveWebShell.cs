using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.Wpf;

namespace HiveIDE;

/// Thin WebView2 shell serving bundled Svelte 5 assets under `https://hive-app.local/`
/// and proxying `/api/*` + `/app/*` with Bearer auth, timezone headers, ETag, and Range (206).
public sealed class HiveWebShell {
    public const string VirtualHost = "hive-app.local";
    public const string VirtualOrigin = "https://hive-app.local";
    public const string HomeUrl = "https://hive-app.local/";

    private static readonly HashSet<string> AllowedMethods = new(StringComparer.OrdinalIgnoreCase) {
        "GET", "HEAD", "POST", "PUT", "DELETE", "PATCH",
    };
    private static readonly string[] ForwardRequestHeaders = ["Accept", "If-None-Match", "Range"];
    private static readonly string[] PreservedResponseHeaders = [
        "Content-Type", "Content-Length", "Content-Range", "Accept-Ranges",
        "ETag", "Cache-Control", "Content-Disposition", "Vary",
    ];

    public string WebRoot { get; }
    public HiveWebShell(string? webRoot = null) { WebRoot = string.IsNullOrWhiteSpace(webRoot) ? DefaultWebRoot() : webRoot; }

    public static string DefaultWebRoot() {
        var candidates = new List<string> {
            Path.Combine(AppContext.BaseDirectory, "web"),
            Path.Combine(Directory.GetCurrentDirectory(), "product-design", "app", "dist"),
        };
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 6 && dir != null; i++, dir = dir.Parent)
            candidates.Add(Path.Combine(dir.FullName, "product-design", "app", "dist"));
        candidates.Add(Path.Combine(HiveHost.HomeDir, "hive", "product-design", "app", "dist"));
        return candidates.FirstOrDefault(d => File.Exists(Path.Combine(d, "index.html"))) ?? candidates[0];
    }

    public static string MimeTypeForPath(string path) => Path.GetExtension(path).ToLowerInvariant() switch {
        ".html" or ".htm" => "text/html; charset=utf-8",
        ".js" or ".mjs" or ".cjs" => "text/javascript; charset=utf-8",
        ".css" => "text/css; charset=utf-8",
        ".woff2" => "font/woff2", ".woff" => "font/woff", ".ttf" => "font/ttf",
        ".png" => "image/png", ".jpg" or ".jpeg" => "image/jpeg", ".webp" => "image/webp",
        ".svg" => "image/svg+xml", ".ico" => "image/x-icon",
        ".json" or ".webmanifest" => "application/json; charset=utf-8",
        ".wasm" => "application/wasm",
        _ => "application/octet-stream",
    };

    public static bool IsProxyPath(string path) {
        if (string.IsNullOrEmpty(path) || path.Contains("..", StringComparison.Ordinal) || path.Contains('\\')) return false;
        return path == "/api" || path.StartsWith("/api/", StringComparison.Ordinal)
            || path == "/app" || path.StartsWith("/app/", StringComparison.Ordinal);
    }

    public static bool HasTraversal(Uri uri) {
        var low = uri.OriginalString.ToLowerInvariant();
        if (low.Contains("..", StringComparison.Ordinal) || low.Contains("%2e", StringComparison.Ordinal)
            || low.Contains("%2f", StringComparison.Ordinal) || low.Contains("%5c", StringComparison.Ordinal)
            || low.Contains('\\') || low.Contains("%00", StringComparison.Ordinal)) return true;
        var decoded = Uri.UnescapeDataString(uri.AbsolutePath);
        return decoded.Contains('\\') || decoded.Contains('\0') || decoded.Split('/').Any(s => s == "..");
    }

    public static (string FilePath, string MimeType)? ResolveAssetPath(Uri uri, string webRoot) {
        if (!uri.Scheme.Equals("https", StringComparison.OrdinalIgnoreCase)
            || !uri.Host.Equals(VirtualHost, StringComparison.OrdinalIgnoreCase)
            || HasTraversal(uri) || IsProxyPath(uri.AbsolutePath)) return null;
        var rel = uri.AbsolutePath.Trim('/');
        if (string.IsNullOrEmpty(rel)) rel = "index.html";
        var rootFull = Path.GetFullPath(webRoot).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
        var prefix = rootFull + Path.DirectorySeparatorChar;
        var candidate = Path.GetFullPath(Path.Combine(rootFull, rel.Replace('/', Path.DirectorySeparatorChar)));
        if (!candidate.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) return null;
        if (rel.Equals("inter.woff2", StringComparison.OrdinalIgnoreCase) && !File.Exists(candidate)) {
            var alt = Path.GetFullPath(Path.Combine(rootFull, "assets", "inter.woff2"));
            if (alt.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) && File.Exists(alt)) candidate = alt;
        }
        return File.Exists(candidate) ? (candidate, MimeTypeForPath(candidate)) : null;
    }

    public async Task AttachAsync(WebView2 webView, WebBridge bridge, HiveHost host, Action<string> onDeepLink, Action onFirstLoaded) {
        webView.DefaultBackgroundColor = System.Drawing.Color.FromArgb(255, 14, 15, 18);
        var userDataDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Hive", "WebView2");
        Directory.CreateDirectory(userDataDir);
        var opts = new CoreWebView2EnvironmentOptions { AdditionalBrowserArguments = "--autoplay-policy=no-user-gesture-required" };
        var env = await CoreWebView2Environment.CreateAsync(null, userDataDir, opts);
        await webView.EnsureCoreWebView2Async(env);

        var core = webView.CoreWebView2;
        core.Settings.IsWebMessageEnabled = true;
        core.Settings.IsStatusBarEnabled = false;
        core.Settings.AreDefaultContextMenusEnabled = true;
        core.Settings.AreDevToolsEnabled = true;

        await core.AddScriptToExecuteOnDocumentCreatedAsync(WebBridge.BootstrapScript());
        core.AddWebResourceRequestedFilter($"{VirtualOrigin}/*", CoreWebView2WebResourceContext.All);
        core.WebResourceRequested += async (_, e) => {
            var deferral = e.GetDeferral();
            try {
                await HandleResourceRequestedAsync(core, host, e);
            } catch {
                try { e.Response = MakeResponse(core, 500, "Internal Server Error", "text/plain; charset=utf-8", Encoding.UTF8.GetBytes("Error")); } catch { }
            } finally {
                deferral.Complete();
            }
        };
        core.WebMessageReceived += (_, e) => bridge.HandleMessageJson(e.WebMessageAsJson);
        core.NavigationStarting += (_, e) => HandleNavigationStarting(e, onDeepLink);
        core.NewWindowRequested += (_, e) => HandleNewWindowRequested(e, onDeepLink);
        core.PermissionRequested += (_, e) => {
            e.State = e.Uri.StartsWith(VirtualOrigin, StringComparison.OrdinalIgnoreCase)
                ? CoreWebView2PermissionState.Allow
                : CoreWebView2PermissionState.Deny;
        };
        var loadedOnce = false;
        core.NavigationCompleted += (_, _) => { if (loadedOnce) return; loadedOnce = true; onFirstLoaded(); };

        bridge.Attach(core);
        core.Navigate(HomeUrl);
    }

    private static void HandleNavigationStarting(CoreWebView2NavigationStartingEventArgs e, Action<string> onDeepLink) {
        if (!Uri.TryCreate(e.Uri, UriKind.Absolute, out var uri)) { e.Cancel = true; return; }
        var scheme = uri.Scheme.ToLowerInvariant();
        if (scheme is "about" or "blob" or "data") return;
        if (scheme == "https" && uri.Host.Equals(VirtualHost, StringComparison.OrdinalIgnoreCase)) return;
        e.Cancel = true;
        if (scheme == "hive") onDeepLink(e.Uri);
        else if (scheme is "http" or "https" or "mailto") OpenExternalUrl(e.Uri);
    }

    private static void HandleNewWindowRequested(CoreWebView2NewWindowRequestedEventArgs e, Action<string> onDeepLink) {
        e.Handled = true;
        if (!Uri.TryCreate(e.Uri, UriKind.Absolute, out var uri)) return;
        var scheme = uri.Scheme.ToLowerInvariant();
        if (scheme == "hive") onDeepLink(e.Uri);
        else if (scheme is "http" or "https" or "mailto") OpenExternalUrl(e.Uri);
    }

    private static void OpenExternalUrl(string url) {
        try { Process.Start(new ProcessStartInfo(url) { UseShellExecute = true }); } catch { }
    }

    private async Task HandleResourceRequestedAsync(CoreWebView2 core, HiveHost host, CoreWebView2WebResourceRequestedEventArgs e) {
        if (!Uri.TryCreate(e.Request.Uri, UriKind.Absolute, out var uri) || HasTraversal(uri)) {
            e.Response = MakeResponse(core, 400, "Bad Request", "text/plain; charset=utf-8", Encoding.UTF8.GetBytes("Bad Request"));
            return;
        }
        if (IsProxyPath(uri.AbsolutePath)) { await ProxyRequestAsync(core, host, e, uri); return; }
        ServeStaticAsset(core, e, uri);
    }

    private void ServeStaticAsset(CoreWebView2 core, CoreWebView2WebResourceRequestedEventArgs e, Uri uri) {
        var resolved = ResolveAssetPath(uri, WebRoot);
        if (resolved == null) {
            e.Response = MakeResponse(core, 404, "Not Found", "text/plain; charset=utf-8", Encoding.UTF8.GetBytes("Not Found"));
            return;
        }
        try {
            var bytes = File.ReadAllBytes(resolved.Value.FilePath);
            var cache = Path.GetFileName(resolved.Value.FilePath).Equals("index.html", StringComparison.OrdinalIgnoreCase) ? "no-cache" : "public, max-age=3600";
            var headers = $"Content-Type: {resolved.Value.MimeType}\r\nContent-Length: {bytes.Length}\r\nCache-Control: {cache}";
            e.Response = core.Environment.CreateWebResourceResponse(new MemoryStream(bytes), 200, "OK", headers);
        } catch {
            e.Response = MakeResponse(core, 500, "Internal Server Error", "text/plain; charset=utf-8", Encoding.UTF8.GetBytes("Read Error"));
        }
    }

    private static async Task ProxyRequestAsync(CoreWebView2 core, HiveHost host, CoreWebView2WebResourceRequestedEventArgs e, Uri uri) {
        var method = (e.Request.Method ?? "GET").ToUpperInvariant();
        if (!AllowedMethods.Contains(method)) {
            e.Response = MakeResponse(core, 405, "Method Not Allowed", "text/plain; charset=utf-8", Encoding.UTF8.GetBytes("Method Not Allowed"));
            return;
        }
        var conf = HiveHost.LoadNodeConf();
        if (conf == null) {
            e.Response = MakeResponse(core, 503, "Service Unavailable", "application/json; charset=utf-8", Encoding.UTF8.GetBytes("{\"error\":\"Hive Server is unavailable.\"}"));
            return;
        }
        string? contentType = e.Request.Headers.Contains("Content-Type") ? e.Request.Headers.GetHeader("Content-Type") : null;
        var forwarded = new List<(string Name, string Value)>();
        foreach (var h in ForwardRequestHeaders) {
            if (e.Request.Headers.Contains(h) && e.Request.Headers.GetHeader(h) is { Length: > 0 } val) forwarded.Add((h, val));
        }
        byte[]? bodyBytes = null;
        if (method != "GET" && method != "HEAD" && e.Request.Content != null) {
            using var ms = new MemoryStream();
            e.Request.Content.CopyTo(ms);
            bodyBytes = ms.ToArray();
        }
        try {
            using var req = new HttpRequestMessage(new HttpMethod(method), conf.BaseUrl + uri.AbsolutePath + uri.Query);
            if (!string.IsNullOrEmpty(conf.Token)) req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", conf.Token);
            req.Headers.TryAddWithoutValidation("User-Agent", HiveHost.UserAgent);
            req.Headers.TryAddWithoutValidation("X-Hive-Tz", HiveHost.GetIanaTimeZone());
            req.Headers.TryAddWithoutValidation("X-Hive-Tz-Offset", HiveHost.GetTzOffsetMinutes().ToString());
            foreach (var (name, val) in forwarded) req.Headers.TryAddWithoutValidation(name, val);
            if (method != "GET" && method != "HEAD" && (bodyBytes != null || !string.IsNullOrEmpty(contentType))) {
                req.Content = new ByteArrayContent(bodyBytes ?? []);
                if (!string.IsNullOrEmpty(contentType)) req.Content.Headers.TryAddWithoutValidation("Content-Type", contentType);
            }
            using var resp = await host.Http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead);
            var status = (int)resp.StatusCode;
            var reason = string.IsNullOrWhiteSpace(resp.ReasonPhrase) ? resp.StatusCode.ToString() : resp.ReasonPhrase;
            byte[] respBytes = (status is (int)HttpStatusCode.NoContent or (int)HttpStatusCode.NotModified || method == "HEAD")
                ? [] : await resp.Content.ReadAsByteArrayAsync();
            e.Response = core.Environment.CreateWebResourceResponse(new MemoryStream(respBytes), status, reason, BuildResponseHeaders(resp));
        } catch {
            e.Response = MakeResponse(core, 502, "Bad Gateway", "application/json; charset=utf-8", Encoding.UTF8.GetBytes("{\"error\":\"Unable to reach Hive Server.\"}"));
        }
    }

    private static string BuildResponseHeaders(HttpResponseMessage resp) {
        var sb = new StringBuilder();
        foreach (var name in PreservedResponseHeaders) {
            if (!resp.Headers.TryGetValues(name, out var vals) && !resp.Content.Headers.TryGetValues(name, out vals)) continue;
            var joined = string.Join(", ", vals);
            if (!string.IsNullOrEmpty(joined)) sb.Append(name).Append(": ").Append(joined).Append("\r\n");
        }
        return sb.ToString().TrimEnd('\r', '\n');
    }

    private static CoreWebView2WebResourceResponse MakeResponse(CoreWebView2 core, int status, string reason, string contentType, byte[] body) =>
        core.Environment.CreateWebResourceResponse(new MemoryStream(body), status, reason, $"Content-Type: {contentType}\r\nContent-Length: {body.Length}");
}
