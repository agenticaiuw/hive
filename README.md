# Hive

The club's one project: agents that use your computer, phone and browser the way you do.

## Install

**On a Mac, it's one download.** Get [Hive-Mac.dmg](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.dmg), open it and double-click **Hive**. It moves itself into Applications and opens a setup page in your browser:

1. **Pick the AI** Hive's agents use: Claude (Claude Code) or ChatGPT (Codex). If one is already signed in on this Mac, Hive uses it as it is.
2. **Sign in** to that account, if you aren't already. Hive downloads Claude Code or Codex for you.
3. **Sign in to Tailscale**, free and built into Hive. It's how your phone and other computers reach your Hive from anywhere, privately; nothing on this Mac needs it.
4. When macOS asks, allow Hive under **System Settings → Privacy & Security → Accessibility**, so agents can use the keyboard and mouse.

That's it. This Mac is now your **Hive Server**, where Hive's agents run, and one of its devices. It starts with the Mac, keeps itself updated, and your dashboard is at **http://127.0.0.1:8790**. Hive has no window: press **fn** anywhere to ask it something.

On Windows it's the same: download [hive-windows.exe](https://github.com/agenticaiuw/hive/releases/download/latest/hive-windows.exe) and open it.

### Browser extension (Chrome, Edge, Brave)

1. Download [Hive-Browser.zip](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip) and unzip it somewhere it can stay.
2. Open `chrome://extensions` (or `edge://extensions`, `brave://extensions`), turn on **Developer mode**, click **Load unpacked**, and pick the unzipped folder.

On the computer that runs your Hive, the extension connects by itself: no sign-in. On any other computer, click its icon and sign in to Tailscale.

**Safari:** Hive for Safari comes inside the Mac app. Turn it on in **Safari → Settings → Extensions**; **Control+Shift+H** opens it.

### Your phone and other computers

Install Hive there and sign in to **the same Tailscale account**: it finds your Hive Server by itself. On another Mac or PC, setup's first page asks you to pick an AI; choose **"Connect this computer to it instead"** at the bottom.

**iPhone:** builds currently go only to iPhones registered with the project's Apple developer account. Install the Hive app, then plug the iPhone into a Mac running Hive once to finish its setup.

### Connect your coding agents (optional)

If you use Claude Code, Codex or Antigravity, run this once, and they save your work as Hive tasks and follow your rules:

```bash
/Applications/Hive.app/Contents/MacOS/hive connect
```

It adds Hive's MCP tools and hooks to the settings of all three; add `claude`, `codex` or `antigravity` to set up just one. On Windows use the path of `hive-windows.exe`. See [Adding Hive to your agents](#adding-hive-to-your-agents) for what it sets up.

### A server that's always on (optional)

Hive runs wherever its server runs, so a laptop that sleeps pauses your agents. To keep them working around the clock, put Hive Server on a computer that stays on, such as an old laptop, a desktop or a cloud VM, and install Hive on your laptop as a device that connects to it instead. On Linux, one command fetches the build for its processor and walks you through the same setup in the terminal:

```bash
curl -fLo hive-server https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-linux-$(uname -m) && chmod +x hive-server && sudo ./hive-server
```

It runs as its own `hive` user, never root. A Mac or PC that's only a server can use [Hive-Server.dmg](https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Server.dmg) or [hive-server-windows.exe](https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-windows.exe).

### Move your Hive Server to another device

Start on your laptop, then move Hive to an old computer or cloud VM anytime without losing tasks, rules, memory, files or iPhone pairing:

- **Direct move over Tailscale (no file copying):** Install Hive Server on the new computer and sign in to the same Tailscale account. Setup (and **Dashboard → Nodes → Hive Server**) spots your running Hive and offers a one-click **Move from … here** button, which copies everything over Tailscale, turns off the old server, and points your devices to the new one automatically.
- **Backup file (works offline or across accounts):** In **Dashboard → Nodes → Hive Server**, click **Download backup** (`hive-backup.tar`) and **Turn off server here**, then click **Restore backup** on the new server's setup page or dashboard. On a headless server, `hive-server export backup.tar`, `hive-server import backup.tar`, and `hive-server retire` do the same thing.

### Updates

Hive Server updates itself to the latest build, and every app follows its server. You never reinstall.

## How it fits together

- **One brain.** The server is the only place agents run, on whichever computer the owner made their Hive; every computer starts it the same way. Hive on that computer, and its browser, reach it directly; the owner's other devices reach it through their own Tailscale network, built in. Your AI engine (Claude Code or Codex) is signed in there and nowhere else.
- **Every request goes to the orchestrator first**, which answers from available context and routes work to the agent already on that task, or to a new one. Agent progress, answers and requests for input return to the orchestrator chat, labeled with their task. The agent that takes it writes the rules (standing instructions, scoped to everywhere, a node, a site, an app or a folder) and any further tasks, since it has the context; an agent outside Hive (Claude Code, Codex, Cursor, …) does the same with Hive's MCP tools (below).
- **Agents can claim several tasks** and run them sequentially, with the tools each task needs. Related tasks reuse their project’s agent. A turn ends with done and the outcome, or exactly why it stopped and what the owner must do; there is no "stuck".
- **Nodes bring their own tools.** A Mac or Windows computer, the iPhone, a browser or a wearable says what agents can do with it when it connects. Tools that share a lock (the Mac's keyboard and mouse, the phone's screen) go to one agent at a time; everything else runs in parallel.
- **Context carries forward.** The orchestrator sees recent requests, and agents receive earlier work and owner corrections from the same project. Agents can retrieve original requests, outcomes and follow-ups with `history`. Historical context stays separate from explicit standing rules.
- **Everything is kept** in one database the dashboard shows: requests, tasks, rules, every agent's log and tool calls, files, and the owner's info catalogue.
- **Hive changes itself.** An agent on a "hive" task edits this repo on the VM, rebuilds and restarts Hive and pushes to GitHub, which builds and signs what every device downloads and updates to.

The desktop app streams Claude Code and Codex session messages and tool activity into separate dashboard chats for sessions that explicitly created Hive tasks. Transcript imports do not create tasks. It reads local session transcripts, imports recent context (up to 1 MiB per existing transcript), then follows new records every two seconds while connected. Restarting resumes from acknowledged offsets. Completion records clear the running indicator; silent sessions expire after two minutes. Provider-private reasoning is not imported.

## Adding Hive to your agents

On a Mac, download and open Hive, then click its menu bar icon → **Connect agents…** → **Connect**. Open a new provider session after setup. Ask your agent: “Ask Hive to find purchase links for these electronics and confirm the specifications.” It can use `hand_off` to send the request and `task_status` to read Hive's reply and completed results. Follow-ups can name a Hive task; all messages go through Hive's orchestrator. Only the explicit request and supplied context are shared by these tools.

The connector configures Claude Code, Codex, Gemini CLI and Antigravity. For T3 Code it also configures existing Antigravity provider directories under the default `.t3` home. T3 sessions using other providers depend on those providers loading their own MCP configuration; custom homes and provider versions that ignore it are not automatically covered. A newly added T3 provider requires connecting again. Other MCP clients can use Hive's stdio MCP interface. Signed Mac installation and the installed T3 provider's live reply flow must be verified before claiming support for that installation.

## Where things are

Folders follow the parts of Hive, not the club's teams: parts last longer than team lineups, and one team often looks after several parts.

| Folder | What it is | Looked after by |
|---|---|---|
| `protocol/` | The one agreement between the server and everything that connects to it, and the Rust library nodes use to speak it | Cloud, with every team that uses it |
| `server/` | The brain, its own download (`hive-server`): orchestrator, agents, database, API | Cloud |
| `vm/` | How the VM runs Hive: its services, installer and screen | Cloud |
| `dashboard/` | The dashboard the server shows at `/` | Product Design |
| `desktop/` | The Hive app for Mac and Windows (`hive`, no window; fn's type bar on a Mac): the computer as a node (screen, mouse, keyboard, shell, files); also every agent's way into Hive (`hive mcp`, `hive hook`) | Automation |
| `browser/` | The browser extension as a node: agents use the owner's browser, site rules apply on every page, any page can ask Hive; Tailscale built in (`tailnet/wasm.sh`) reaches the Hive Server on its owner's tailnet | Automation |
| `tailnet/` | Tailscale built into Hive (`hive-tailnet`, Go): how a Hive Server, on a laptop or a cloud VM, is reached by its owner's own devices, privately and encrypted, with nobody installing Tailscale; the browser extension's is the same module, built for the browser (`wasm.go`) | Cloud |
| `phone/` | The iPhone as a node: the Hive app (`ios/`) dials in to the server over a WebSocket and shows the dashboard (it reaches the Hive Server through Tailscale built in), and the server runs the phone's tools (this crate), on any computer | Automation |

A folder appears with its first code: a new device, like Hardware's wearable, is a new top-level folder that speaks `protocol/`, and the server doesn't change for it.

## Working together

- Change anything inside a part freely. Parts meet only at `protocol/`, so changes there follow its rules: add, never alter, in a pull request of its own.
- Keep pull requests small and merge them into `main` within a day or two; long-lived branches drift.
- Tests sit next to the code they test: `#[cfg(test)]` in the same file, or a `tests/` folder inside the part.
- `cargo build --release` builds everything and `cargo test` tests it. Every push and pull request runs both, plus a check that keeps personal details out of this public repo (`.github/`).
