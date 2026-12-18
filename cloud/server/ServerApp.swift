// Hive Server.app setup window: moves to /Applications on first run, launches `hive-server ui`.
import Cocoa
import WebKit

@main
final class App: NSObject, NSApplicationDelegate, NSWindowDelegate, WKUIDelegate {
    var window: NSWindow?
    var server: Process?

    static func main() {
        let app = NSApplication.shared, d = App()
        app.delegate = d; app.setActivationPolicy(.regular); app.run()
    }

    func applicationDidFinishLaunching(_ note: Notification) {
        NSApp.mainMenu = menu(); NSApp.appearance = NSAppearance(named: .darkAqua); NSApp.activate(ignoringOtherApps: true)
        if moveToApplications() { return }
        let p = Process(), out = Pipe()
        p.executableURL = Bundle.main.url(forAuxiliaryExecutable: "hive-server")
        p.arguments = ["ui"]; p.standardOutput = out
        do { try p.run() } catch { fail("Hive Server couldn't start: \(error.localizedDescription)"); return }
        server = p
        DispatchQueue.global().async {
            var line = Data()
            while let c = try? out.fileHandleForReading.read(upToCount: 1), let b = c.first, b != 10 { line.append(b) }
            let url = URL(string: String(decoding: line, as: UTF8.self))
            DispatchQueue.main.async { if let url { self.show(url) } else { self.fail("Hive Server stopped before its window opened.") } }
        }
    }

    func show(_ url: URL) {
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 560, height: 680), styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        // One dark sheet, as in the page it shows: the title bar takes the page's colour.
        w.title = "Hive"; w.titleVisibility = .hidden; w.titlebarAppearsTransparent = true; w.backgroundColor = NSColor(srgbRed: 0x14 / 255, green: 0x11 / 255, blue: 0x0F / 255, alpha: 1)
        let web = WKWebView(frame: w.contentView!.bounds)
        web.autoresizingMask = [.width, .height]; web.uiDelegate = self; web.setValue(false, forKey: "drawsBackground")
        w.contentView = web; w.delegate = self; w.center(); w.makeKeyAndOrderFront(nil); web.load(URLRequest(url: url)); window = w
    }

    func webView(_ web: WKWebView, createWebViewWith c: WKWebViewConfiguration, for a: WKNavigationAction, windowFeatures f: WKWindowFeatures) -> WKWebView? {
        if let u = a.request.url { NSWorkspace.shared.open(u) }; return nil
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ app: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ note: Notification) { server?.terminate() }
    func fail(_ text: String) { let a = NSAlert(); a.messageText = text; a.runModal(); NSApp.terminate(nil) }

    func menu() -> NSMenu {
        let bar = NSMenu(), item = NSMenuItem(), m = NSMenu(), edit = NSMenuItem(), e = NSMenu(title: "Edit")
        m.addItem(withTitle: "Quit Hive Server", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"); item.submenu = m; bar.addItem(item)
        for (t, a, k) in [("Copy", #selector(NSText.copy(_:)), "c"), ("Paste", #selector(NSText.paste(_:)), "v"), ("Select All", #selector(NSText.selectAll(_:)), "a")] { e.addItem(withTitle: t, action: a, keyEquivalent: k) }
        edit.submenu = e; bar.addItem(edit); return bar
    }

    func moveToApplications() -> Bool {
        let here = Bundle.main.bundleURL, orig = originalLocation(of: here) ?? here, home = FileManager.default.homeDirectoryForCurrentUser.path
        if orig.path.hasPrefix("/Applications/") || orig.path.hasPrefix(home + "/Applications/") { return false }
        let image = orig.path.hasPrefix("/Volumes/") ? orig.deletingLastPathComponent() : nil
        if image == nil {
            let a = NSAlert(); a.messageText = "Move Hive Server to Applications?"
            a.informativeText = "Keeps Hive Server installed if Downloads is cleaned up."
            a.addButton(withTitle: "Move to Applications"); a.addButton(withTitle: "Not Now")
            guard a.runModal() == .alertFirstButtonReturn else { return false }
        }
        let fm = FileManager.default
        for dir in [URL(fileURLWithPath: "/Applications"), URL(fileURLWithPath: home + "/Applications")] where fm.isWritableFile(atPath: dir.path) || (!fm.fileExists(atPath: dir.path) && dir.path.hasPrefix(home)) {
            let dest = dir.appendingPathComponent("Hive Server.app")
            do {
                try fm.createDirectory(at: dir, withIntermediateDirectories: true)
                if fm.fileExists(atPath: dest.path) { try fm.trashItem(at: dest, resultingItemURL: nil) }
                try fm.copyItem(at: here, to: dest)
            } catch { continue }
            run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", dest.path])
            if orig != dest && image == nil { try? fm.trashItem(at: orig, resultingItemURL: nil) }
            run("/usr/bin/open", ["-n", dest.path])
            if let image { let p = Process(); p.executableURL = URL(fileURLWithPath: "/bin/sh"); p.arguments = ["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet", image.path]; try? p.run() }
            NSApp.terminate(nil); return true
        }
        let f = NSAlert(); f.messageText = "Couldn't move Hive Server to Applications."; f.runModal(); return false
    }

    func run(_ cmd: String, _ args: [String]) { let p = Process(); p.executableURL = URL(fileURLWithPath: cmd); p.arguments = args; try? p.run(); p.waitUntilExit() }

    func originalLocation(of url: URL) -> URL? {
        guard let sec = dlopen("/System/Library/Frameworks/Security.framework/Security", RTLD_LAZY),
              let isT = dlsym(sec, "SecTranslocateIsTranslocatedURL"), let orig = dlsym(sec, "SecTranslocateCreateOriginalPathForURL") else { return nil }
        typealias IsT = @convention(c) (CFURL, UnsafeMutablePointer<DarwinBoolean>, UnsafeMutablePointer<Unmanaged<CFError>?>?) -> DarwinBoolean
        typealias Orig = @convention(c) (CFURL, UnsafeMutablePointer<Unmanaged<CFError>?>?) -> Unmanaged<CFURL>?
        var t: DarwinBoolean = false
        guard unsafeBitCast(isT, to: IsT.self)(url as CFURL, &t, nil).boolValue, t.boolValue else { return nil }
        return unsafeBitCast(orig, to: Orig.self)(url as CFURL, nil)?.takeRetainedValue() as URL?
    }
}
