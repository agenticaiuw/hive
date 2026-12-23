# Hive

Open-source personal agents across your computer, phone, and browser—local-first by default (`127.0.0.1:8790`), connecting devices directly over HTTPS/WSS via Cloudflare Edge or your local network with zero VPNs.

## Download

- **Mac:** [Hive-Mac.dmg](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.dmg) — drag to Applications and open (**fn** for Parakeet dictation, **fn+Shift** for Quick Bar & 1-click Screenshot; Safari extension bundled).
- **Windows:** [hive-windows.exe](https://github.com/agenticaiuw/hive/releases/download/latest/hive-windows.exe)
- **Browser (Chrome/Edge/Brave):** [Hive-Browser.zip](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip) (unzip → Load unpacked)
- **Android (11+):** [Hive-Android.apk](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Android.apk)
- **iPhone:** [Hive-Unsigned.ipa](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Unsigned.ipa) via [SideStore](https://sidestore.io/) (`https://agenticaiuw.github.io/hive/source.json`)

## Optional

- **Connect coding agents** (Claude Code, Codex, Gemini CLI, Antigravity): `/Applications/Hive.app/Contents/MacOS/hive connect`
- **24/7 always-on server** (spare laptop or Linux VM): `curl -fLo hive-server https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-linux-$(uname -m) && chmod +x hive-server && sudo ./hive-server` (or `sudo cloud/vm/install.sh`; standalone [Mac](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Server.dmg) / [Windows](https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-windows.exe))

## Verify

```bash
cargo clippy --workspace --all-targets -- -D dead_code
cargo test --workspace
node --test .github/privacy.test.mjs automation/browser/browser.test.cjs automation/browser/chat.test.cjs
```
