# Hive

Open-source, local-first control plane that gives your coding agents live device tools, multi-model handoffs, persistent memory, and deterministic rules.

## What Hive Adds

- **Multi-model & remote handoffs (`hand_off`)**: Delegate tasks directly to Claude, Codex/GPT, Antigravity, or an always-on VM/server with automatic workspace sync over peer-to-peer Iroh.
- **Live device & browser control (`device`)**: Inspect and drive your signed-in Safari or Chrome tabs, Mac desktop (Apple Calendar, Reminders, screen, UI), Windows desktop, and iPhone — with screenshots returned inline.
- **Shared tasks, memory & deterministic rules (`add_task`, `end_task`, `memory`, `add_rule`, `objects`)**: Track active tasks in a native side panel (`Hive Tasks`), remember durable preferences and workflows across sessions, and enforce scoped rules and verification checks.

## Setup

1. Install **Hive** for macOS (`Hive-Mac.dmg`) or Windows (`Hive-Windows.exe`) from [GitHub Releases](https://github.com/agenticaiuw/hive/releases/latest) and open it once (runs locally on your computer by default — no cloud account or VM required).
2. Enable the **Hive** plugin in Antigravity. It connects directly to your local `hive mcp` binary.
