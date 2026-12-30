using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Shell;
using System.Windows.Threading;
using Microsoft.Web.WebView2.Wpf;

namespace HiveIDE;

public static class Program {
    [STAThread]
    public static void Main(string[] args) {
        var bg = args.Any(a => a.Equals("--background", StringComparison.OrdinalIgnoreCase));
        var replace = args.Any(a => a.Equals("--replace", StringComparison.OrdinalIgnoreCase));
        var deepLink = args.FirstOrDefault(a => a.StartsWith("hive://", StringComparison.OrdinalIgnoreCase));

        Mutex? instanceMutex = null;
        var acquired = false;
        for (int attempt = 0; attempt < (replace ? 30 : 1); attempt++) {
            instanceMutex = new Mutex(true, HiveHost.MutexName, out acquired);
            if (acquired) break;
            instanceMutex.Dispose();
            instanceMutex = null;
            if (replace) Thread.Sleep(100);
        }
        if (!acquired) {
            HiveHost.TryNotifyExistingInstance(deepLink ?? "SHOW");
            return;
        }

        void ReleaseMutex() {
            if (instanceMutex == null) return;
            try { instanceMutex.ReleaseMutex(); } catch { }
            try { instanceMutex.Dispose(); } catch { }
            instanceMutex = null;
        }

        try {
            var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            var win = new MainWindow(bg, deepLink, ReleaseMutex);
            if (bg) app.Run(); else app.Run(win);
        } finally {
            ReleaseMutex();
        }
    }
}

/// Thin dark-mode WPF window hosting the shared Svelte 5 app inside WebView2,
/// preserving Windows tray lifecycle, single-instance bring-to-front, daemon, and hive:// deep links.
public sealed class MainWindow : Window {
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int val, int size);

    private static readonly SolidColorBrush Bg = new(Color.FromRgb(14, 15, 18));
    private static readonly SolidColorBrush Fg = new(Color.FromRgb(243, 244, 246));
    private static readonly SolidColorBrush Muted = new(Color.FromRgb(156, 163, 175));
    private static readonly SolidColorBrush Accent = new(Color.FromRgb(91, 155, 248));

    private readonly Grid _root = new() { Background = Bg };
    private readonly WebView2 _webView = new();
    private readonly HiveHost _host = new();
    private readonly HiveWebShell _shell = new();
    private readonly WebBridge _bridge;
    private readonly Action _releaseMutex;
    private readonly DispatcherTimer _statusTimer = new() { Interval = TimeSpan.FromSeconds(15) };
    private readonly DispatcherTimer _updateTimer = new() { Interval = TimeSpan.FromSeconds(60) };

    private System.Windows.Forms.NotifyIcon? _tray;
    private string? _pendingDeepLink;
    private (int TaskId, int SubagentId) _lastNotifTarget;
    private bool _webInitStarted;
    private bool _webReady;
    private bool _quitting;

    public MainWindow(bool startInBackground, string? initialDeepLink, Action releaseMutex) {
        _pendingDeepLink = initialDeepLink;
        _releaseMutex = releaseMutex;
        _bridge = new WebBridge(_host, Dispatcher, this, SetBadgeCount, ShowBalloonNotification, () => QuitApp(relaunch: true));

        Title = "Hive";
        Width = 1240;
        Height = 800;
        MinWidth = 900;
        MinHeight = 600;
        Background = Bg;
        Foreground = Fg;
        UseLayoutRounding = true;
        TaskbarItemInfo = new TaskbarItemInfo();

        _root.Children.Add(_webView);
        Content = _root;

        SourceInitialized += (_, _) => ApplyDarkTitleBar(this);
        Loaded += async (_, _) => await EnsureWebViewInitializedAsync();
        Deactivated += (_, _) => TrySilentIdleRelaunch();
        Closing += (_, e) => {
            if (_quitting) return;
            e.Cancel = true;
            _bridge.PushEvent("app:flushDrafts", new { reason = "hide" });
            Hide();
            TrySilentIdleRelaunch();
        };

        Application.Current.DispatcherUnhandledException += (_, a) => { a.Handled = true; };

        SetupTray();
        _host.PipeMessageReceived += OnPipeMessage;
        _host.StartDaemon();
        _host.StartPipeServer();

        _statusTimer.Tick += async (_, _) => {
            if (!_quitting && IsVisible) await _host.CheckStatusAsync();
        };
        _statusTimer.Start();

        _updateTimer.Tick += (_, _) => TrySilentIdleRelaunch();
        _updateTimer.Start();

        if (!startInBackground) {
            _ = _host.CheckStatusAsync();
            _ = _host.CheckUpdateAsync(announce: false);
        }
    }

    private async Task EnsureWebViewInitializedAsync() {
        if (_webInitStarted) return;
        _webInitStarted = true;
        try {
            await _shell.AttachAsync(_webView, _bridge, _host, DispatchDeepLink, OnWebReady);
        } catch (Exception ex) {
            ShowFallbackError(ex.Message);
        }
    }

    private void OnWebReady() {
        _webReady = true;
        _host.EmitStatus(force: true);
        if (!string.IsNullOrEmpty(_pendingDeepLink)) {
            var url = _pendingDeepLink;
            _pendingDeepLink = null;
            DispatchDeepLink(url);
        }
    }

    private void ShowFallbackError(string detail) {
        _root.Children.Clear();
        var stack = new StackPanel { VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center, MaxWidth = 460, Margin = new Thickness(24) };
        stack.Children.Add(new TextBlock { Text = "Microsoft Edge WebView2 Runtime is required", Foreground = Fg, FontSize = 18, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 0, 0, 8) });
        stack.Children.Add(new TextBlock { Text = $"Hive couldn't start the embedded WebView2 surface ({detail}). Install the WebView2 Runtime and reopen Hive.", Foreground = Muted, FontSize = 13.5, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 0, 0, 16) });
        var dl = new Button { Content = "Download WebView2 Runtime", Background = Accent, Foreground = Bg, Padding = new Thickness(14, 8, 14, 8), BorderThickness = new Thickness(0), HorizontalAlignment = HorizontalAlignment.Left };
        dl.Click += (_, _) => { try { Process.Start(new ProcessStartInfo("https://developer.microsoft.com/en-us/microsoft-edge/webview2/") { UseShellExecute = true }); } catch { } };
        stack.Children.Add(dl);
        _root.Children.Add(stack);
    }

    private void SetupTray() {
        var menu = new System.Windows.Forms.ContextMenuStrip();
        var runLocalItem = new System.Windows.Forms.ToolStripMenuItem("Run Locally", null, (_, _) => _ = _host.RunLocallyAsync());
        var reconnectVmItem = new System.Windows.Forms.ToolStripMenuItem("Reconnect to Cloud VM", null, (_, _) => _ = _host.ReconnectToCloudVmAsync());
        menu.Items.Add("Open Hive", null, (_, _) => Dispatcher.Invoke(() => {
            ShowHive();
            if (_webReady) _bridge.PushEvent("nav:open", new { route = "home" });
        }));
        menu.Items.Add(runLocalItem);
        menu.Items.Add(reconnectVmItem);
        menu.Items.Add(new System.Windows.Forms.ToolStripSeparator());
        menu.Items.Add("Quit Hive Completely", null, (_, _) => Dispatcher.Invoke(() => QuitApp()));
        menu.Opening += (_, _) => {
            runLocalItem.Visible = !_host.IsConnected;
            reconnectVmItem.Visible = _host.HasSavedVmBackup;
        };

        System.Drawing.Icon? own = null;
        try { own = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath ?? ""); } catch { }
        _tray = new System.Windows.Forms.NotifyIcon {
            Text = "Hive",
            Icon = own ?? System.Drawing.SystemIcons.Application,
            ContextMenuStrip = menu,
            Visible = true,
        };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(ShowHive);
        _tray.BalloonTipClicked += (_, _) => Dispatcher.Invoke(() => {
            ShowHive();
            if (_lastNotifTarget.TaskId > 0) {
                var payload = new Dictionary<string, object> { ["taskId"] = _lastNotifTarget.TaskId };
                if (_lastNotifTarget.SubagentId > 0) payload["subagentId"] = _lastNotifTarget.SubagentId;
                _bridge.PushEvent("nav:open", payload);
            }
        });
    }

    private void OnPipeMessage(string msg) {
        Dispatcher.Invoke(() => {
            ShowHive();
            if (msg.StartsWith("hive://", StringComparison.OrdinalIgnoreCase)) DispatchDeepLink(msg);
        });
    }

    private void DispatchDeepLink(string rawUrl) {
        if (!_webReady) { _pendingDeepLink = rawUrl; return; }
        if (HiveHost.ParseDeepLink(rawUrl) is { } payload) _bridge.PushEvent("nav:open", payload);
    }

    private void ShowHive() {
        if (_quitting) return;
        Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        Topmost = true;
        Topmost = false;
        Focus();
        _ = _host.CheckStatusAsync();
    }

    private void SetBadgeCount(int count) {
        Dispatcher.InvokeAsync(() => {
            if (_tray != null) _tray.Text = count > 0 ? $"Hive ({count})" : "Hive";
            TaskbarItemInfo.Description = count > 0 ? $"Hive ({count} waiting)" : "Hive";
        });
    }

    private void ShowBalloonNotification(string title, string body, int taskId, int subagentId) {
        Dispatcher.InvokeAsync(() => {
            if (_tray == null) return;
            _lastNotifTarget = (taskId, subagentId);
            var t = string.IsNullOrWhiteSpace(title) ? "Hive" : title.Trim();
            var b = string.IsNullOrWhiteSpace(body) ? "Needs your attention." : body.Trim();
            try { _tray.ShowBalloonTip(5000, t, b, System.Windows.Forms.ToolTipIcon.None); } catch { }
        });
    }

    private void TrySilentIdleRelaunch() {
        if (_quitting || !_host.ShouldSilentIdleRelaunch(IsActive)) return;
        QuitApp(relaunch: true, relaunchBackground: true);
    }

    private void QuitApp(bool relaunch = false, bool relaunchBackground = false) {
        if (_quitting) return;
        _quitting = true;
        _statusTimer.Stop();
        _updateTimer.Stop();
        _bridge.PushEvent("app:flushDrafts", new { reason = "quit" });
        _bridge.Detach();
        _host.Dispose();
        if (_tray != null) { _tray.Visible = false; _tray.Dispose(); _tray = null; }
        _releaseMutex();

        if (relaunch && Environment.ProcessPath is { Length: > 0 } exe) {
            try {
                var args = relaunchBackground ? "--replace --background" : "--replace";
                Process.Start(new ProcessStartInfo(exe, args) { UseShellExecute = false });
            } catch { }
        }
        Application.Current.Shutdown();
    }

    private static void ApplyDarkTitleBar(Window w) {
        var h = new WindowInteropHelper(w).Handle;
        int on = 1, ink = 0x00120F0E; // #0E0F12 in 0x00BBGGRR
        _ = DwmSetWindowAttribute(h, 20, ref on, sizeof(int));
        _ = DwmSetWindowAttribute(h, 35, ref ink, sizeof(int));
    }
}
