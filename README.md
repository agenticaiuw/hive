# Hive

Open-source personal agents that use your computer, phone, and browser the way you do—self-hosted on your own devices over encrypted peer-to-peer Iroh QUIC.

## Download & Start

- **Mac:** Download [Hive-Mac.dmg](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.dmg), open it, and double-click **Hive**. Sign in with your Claude or ChatGPT account, allow Accessibility when prompted, press **fn** for the floating bar & Point-at-Screen, or **fn+Shift** for Superwhisper-style Parakeet dictation anywhere.
- **Windows:** Download [hive-windows.exe](https://github.com/agenticaiuw/hive/releases/download/latest/hive-windows.exe), open it, and press **Ctrl+Alt+Space** to point at anything on your screen.
- **Browser extension:** Download [Hive-Browser.zip](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip), unzip, and load unpacked in Chrome, Edge, or Brave (`Safari` comes inside the Mac app — enable it in **Safari → Settings → Extensions**).
- **Android (11+):** Download [Hive-Android.apk](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Android.apk) and paste your pairing link from **Devices**.
- **iPhone:** Self-sign [Hive-Unsigned.ipa](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Unsigned.ipa) with your free Apple ID via [SideStore](https://sidestore.io/) (`https://agenticaiuw.github.io/hive/source.json`) — no device registration required, and the mobile Safari extension is bundled inside.

Everything runs locally on your computer by default—no cloud hosting, third-party VPN accounts, or router setup. Pair additional devices anytime using the `hive://…` link under **Devices**.

## Optional

**Connect your coding agents** (Claude Code, Codex, Gemini CLI, Antigravity) so they share your Hive rules, memory, and tasks:

```bash
/Applications/Hive.app/Contents/MacOS/hive connect
```

**Run 24/7 on an always-on machine** (an old laptop plugged into home Wi-Fi gives you 24/7 background agents on your real residential IP without datacenter anti-bot blocks):

```bash
curl -fLo hive-server https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-linux-$(uname -m) && chmod +x hive-server && sudo ./hive-server
```

Standalone server installers are also available for [Mac](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Server.dmg) and [Windows](https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-windows.exe). Move your Hive to another computer anytime via **Devices → Backup**.

## Repo Layout & Contributing

| Folder | What it is | Team |
|---|---|---|
| `cloud/` | Server (`hive-server`), prompts, shared `hive-protocol`, Iroh P2P (`p2p.rs`), browser WASM (`p2p-wasm/`), Linux installer (`vm/`) | Cloud |
| `automation/desktop/` | macOS/Windows desktop node (`hive`), Accessibility/input drivers, `hive mcp`/`hive hook`, native SwiftUI & WPF UIs | Automation + Product Design |
| `automation/browser/` | Chrome/Edge/Brave/Safari WebExtension (`browser_*` tools, Iroh WASM client, popup UI) | Automation + Product Design |
| `automation/phone/` | iPhone driver (`hive-phone`) + XCUITest/Swift UI (`ios/`) and Android Kotlin AccessibilityService node (`android/`) | Automation + Product Design |
| `product-design/` | Shared web dashboard/setup UI (`web/`) and brand assets | Product Design |
| `marketplace/` | Community interfaces and add-ons (`index.json` + self-contained HTML), hosted on their own and never compiled into Hive | Everyone |

Research works on experiment branches and benchmarks, merging validated improvements into `main`.

```bash
cargo test --workspace
node --test .github/privacy.test.mjs
node --test automation/browser/browser.test.cjs
```
