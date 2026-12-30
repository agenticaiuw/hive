# Hive

Open-source personal agents across your computer, phone, and browser—local-first by default (`127.0.0.1:8790`), connecting devices directly over HTTPS/WSS via Cloudflare Edge or your local network with zero VPNs.

## Download

- **Mac:** [Hive-Mac.dmg](https://hive-releases.pages.dev/latest/Hive-Mac.dmg) — drag to Applications and open (**fn** for Parakeet dictation, **fn+Shift** for Quick Bar & 1-click Screenshot; Safari extension bundled).
- **Windows:** [hive-windows.exe](https://hive-releases.pages.dev/latest/hive-windows.exe)
- **Browser (Chrome/Edge/Brave):** [Hive-Browser.zip](https://hive-releases.pages.dev/latest/Hive-Browser.zip) (unzip → Load unpacked)
- **Android (11+):** [Hive-Android.apk](https://hive-releases.pages.dev/latest/Hive-Android.apk)
- **iPhone:** [Hive-Unsigned.ipa](https://hive-releases.pages.dev/latest/Hive-Unsigned.ipa) via [SideStore](https://sidestore.io/) (`https://hive-releases.pages.dev/source.json`)

## Repository Layout

See [ARCHITECTURE.md](ARCHITECTURE.md) for strict acyclic dependency rules and file-size budgets.

- **`contracts/`** — Shared protocol (`contracts/protocol`), typed DTO schemas + TS codegen (`contracts/schemas`), and standalone zero-IO rule compiler/verifiers (`contracts/rules`).
- **`system/`** — Always-on server (`system/server`), prompts (`system/prompts`), warm CI/release builder (`system/builder`), VM scripts (`system/vm`), and Cloudflare Edge/Releases workers (`system/edge`).
- **`harness/`** — Local CLI, hooks & MCP daemon (`harness/cli`), MV3 browser extension (`harness/browser`), and phone driver/iOS launcher crates (`harness/phone`).
- **`apps/`** — One shared Svelte 5 + TypeScript UI (`apps/ui`) hosted inside thin native OS shells (`apps/mac`, `apps/windows`, `apps/ios`, `apps/android`) plus IDE plugins (`apps/plugins`).

## Connect AI Subscriptions

- Sign in with your existing AI subscription (Claude, Codex / ChatGPT, Gemini, or Antigravity) and connect Hive: `/Applications/Hive.app/Contents/MacOS/hive connect`

## Optional

- **24/7 always-on server** (spare laptop or Linux VM): `curl -fLo hive-server https://hive-releases.pages.dev/latest/hive-server-linux-$(uname -m) && chmod +x hive-server && sudo ./hive-server` (or `sudo system/vm/install.sh`; standalone [Mac](https://hive-releases.pages.dev/latest/Hive-Server.dmg) / [Windows](https://hive-releases.pages.dev/latest/hive-server-windows.exe))

## Verify

```bash
bash scripts/dev-setup.sh --check
bash scripts/verify-ci.sh
```
