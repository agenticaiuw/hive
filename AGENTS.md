# Hive — Agent Harness Instructions

Hive is an open-source, self-evolving personal agent system organized by club team:
- `cloud/` — Cloud Team (`server/` Rust crate `hive-server`, `tailnet/` Go module, `vm/` systemd & headless screen)
- `automation/` — Automation Team (`desktop/` Rust crate `hive` + `hive mcp`/`hive hook`, `phone/` Rust crate `hive-phone` + iOS driver, `browser/` WebExtension worker/content scripts)
- `product-design/` — Product Design Team (all user-facing UIs & assets: `web/` dashboard & onboarding, `desktop/mac/` native macOS SwiftUI + `desktop/windows/` native Windows WPF, `mobile/iphone/` iOS SwiftUI + `mobile/android/` Android app (Kotlin; also the phone's node, via its accessibility service), `browser/` extension popup & icon)
- `research/` — Research Team (`orchestrator.md`, `worker.md`)
- `hardware/` — Hardware Team (wearable/pendant BLE interface; `/wearable/` stays local & gitignored)
- `protocol/` — Shared wire protocol (`hive-protocol`)

## Architecture & Invariants
- **Control vs. execution planes:** The orchestrator agent holds the big picture (projects, scoped rules, routing, owner communication) with read-only context; worker agents execute scoped tasks in isolation with strictly their task's granted device tools.
- **Keep tool count lean (<15 flat tools):** Consolidate primitives with action enums (`mac_input`, `mac_apple`, `memory`, `sim`); spill large tool outputs (>6,000 chars) to disk instead of flooding context.
- **Three-tier memory:**
  - **Tier 0** (`cloud/server/vm.rs`, `systemd-creds`): encrypted logins and payment cards. Never read or print secrets in plain text; payment card entry is a one-way door requiring explicit owner confirmation (`confirmed=true`).
  - **Tier 1** (`info`, `contacts`) & **Tier 2** (`playbooks`): backed by SQLite FTS5 BM25 (`cloud/server/db.rs`) with a secret firewall. Store only stable CSS/ARIA/URL patterns in playbooks (never transient `data-hive` indices).
- **Apple Reminders & Calendar SSOT:** Use `mac_apple` (EventKit read-through/write-through) directly; never build a 2-way reminder/calendar mirror in SQLite (store only sidecar `external_id` links in `apple_links`).
- **Build-to-Delete:** Prefer deleting dead/duplicate code and simplifying over adding layers. Never edit `SPECS.md` and never delete or weaken tests.
- **Privacy gate:** Never commit owner personal details, real non-example emails, tokens, or `wearable/` local hardware experiments.

## Shared Harness Integration (`hive mcp` + `hive hook`)
- Connect Claude Code, Codex, and Antigravity to one shared Hive backend with `hive connect` (wires `hive mcp` for `memory`, `get_rules`, `add_rule`, `add_task`, `hand_off`, `end_task`, `task_status`, plus lifecycle hooks for `SessionStart`, `UserPromptSubmit`, `PostToolUse`, `PreCompact`).
- Never copy raw chat transcripts across harnesses; share only structured rules, Tier 1–2 memory, and explicit handoffs.

## Verify Before Finishing
```bash
cargo test --workspace
node --test .github/privacy.test.mjs
node --test automation/browser/browser.test.cjs
```

## Club Collaboration & Governance
- Keep owner-specific edits local (SQLite rules/memory, `<state>/*.md`, or a local branch + `reinstall`).
- For generalizable club fixes, push directly to `main` when your GitHub account has direct push access; otherwise push a feature branch (`hive/<slug>`) and open a draft PR (`gh pr create --draft`).
