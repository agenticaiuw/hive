# Hive Architecture

Hive is a local-first personal agent and coding harness platform spanning desktop, mobile, browser, and self-hosted server nodes. This document defines the target **4-team architecture**, strict acyclic dependency boundaries, file-size budgets, and the non-breaking phased migration roadmap from the current repository layout.

---

## 1. Target 4-Team Layout & Current-to-Target Mapping

The workspace is partitioned into four ownership roots with a single shared UI and strict one-way dependencies into `contracts/`:

| Team Root | Responsibility | Current Repo Path(s) | Target Repo Path(s) |
|---|---|---|---|
| **`contracts/`** | Shared protocol, typed schemas, TS codegen, zero-IO rule compiler & stateless verifiers | `cloud/{lib,p2p,phone,sync,audit,embeddings,process,build}.rs` (`hive-protocol`)<br>*(Phase 1 new)* `hive-contracts` + TS codegen<br>`cloud/rules/` | `contracts/protocol/` (`hive-protocol`)<br>`contracts/schemas/` (`hive-contracts`) + `contracts/ts/generated/`<br>`contracts/rules/` (`hive-rules`) |
| **`system/`** | Always-on server, orchestrator/scheduler, SQLite state, built-in MDM/Santa/CRX3, prompts, edge workers, builder, VM | `cloud/server/` (`hive-server`)<br>`cloud/prompts/` (`worker.md`)<br>`cloud/cf-{edge,oauth-proxy,releases}/`<br>`cloud/builder/` (`hive-builder`)<br>`cloud/vm/` | `system/server/` (`hive-server`)<br>`system/prompts/`<br>`system/edge/`<br>`system/builder/`<br>`system/vm/` |
| **`harness/`** | Local CLI, coding-agent hooks, MCP daemon, OS/browser/phone automation bridges | `automation/desktop/` Rust crate (`hive`)<br>`automation/browser/` (MV3 extension)<br>`automation/phone/` (`hive-phone`, `hive-phone-launcher`) | `harness/cli/` (`hive`)<br>`harness/browser/`<br>`harness/phone/` |
| **`apps/`** | **One shared Svelte 5 + TypeScript UI** hosted inside thin native OS shells (Web, Mac, Windows, iOS, Android) + plugins | `product-design/app/` (+ `tokens.json`, `icon.png`, `inter.woff2`, `verify/`)<br>`automation/desktop/mac/` (+ `package.sh`, `ServerApp.swift`)<br>`automation/desktop/windows/`<br>`automation/phone/ios/` (Swift/Xcode)<br>`automation/phone/android/` (Kotlin)<br>`plugins/hive/` | `apps/ui/`<br>`apps/mac/`<br>`apps/windows/`<br>`apps/ios/`<br>`apps/android/`<br>`apps/plugins/` |

### Unified Shared UI Reality

Hive maintains **one canonical Svelte 5 + TypeScript application** (`product-design/app/`, moving to `apps/ui/` in Phase 6). Today's platform shells converge on that single UI bundle:

- **Web:** `cloud/server/api/assets.rs` serves the compiled Svelte 5 `dist/` bundle directly (legacy dashboard files have been removed).
- **macOS (`automation/desktop/mac/`):** Thin `WKWebView` + `hive-app://` scheme handler (`HiveWebShell.swift`, `WebBridge.swift`) hosting the shared Svelte 5 app; native Swift is reserved strictly for OS capabilities (`VoiceEngine`/`VoiceChunker` lossless WAV capture, `QuickBar` global hotkey, `DurableOutbox`, `RuntimeSync` atomic `replaceItemAt` updater, `AntigravityBridge`, Safari extension, menu bar).
- **Windows (`automation/desktop/windows/`):** Thin C# WebView2 shell hosting the same Svelte 5 bundle; native C# handles system tray, global hotkey, local daemon spawn, and MSIX/WinGet packaging.
- **iOS & Android (`automation/phone/{ios,android}/`):** Thin native WebView companion shells + OS bridge, pairing, and OTA updater.

---

## 2. Strict Acyclic Dependency Rules

All architectural boundaries are enforced mechanically by `node .hive/check-boundaries.mjs --strict` (wired into `scripts/verify-ci.sh`).

### A. Workspace Crate DAG

```text
  apps/*      ──▶ contracts/ts/ (generated schemas + design tokens)
  harness/*   ──▶ contracts/*   (hive-protocol, hive-contracts, hive-rules)
  system/*    ──▶ contracts/*   (hive-protocol, hive-contracts, hive-rules)
  contracts/* ──▶ (zero workspace dependencies outside contracts/*)
```

- `contracts/*` (`hive-protocol`, `hive-contracts`, `hive-rules`) MUST NOT depend on `system/*`, `harness/*`, or `apps/*`.
- `harness/*` (`hive`, `hive-phone`, `hive-phone-launcher`) MUST NOT depend on `system/*` (`hive-server`, `hive-builder`).
- `system/*` (`hive-server`, `hive-builder`) MUST NOT depend on `harness/*`.
- **Zero tracked crate debt:** the legacy `hive-server -> hive-phone` exception is retired (phone wire/link/bootstrap/WDA protocol lives in `hive-protocol` behind the optional `phone` feature); `node .hive/check-boundaries.mjs --strict` passes with 0 tracked crate edges and any cross-team crate dependency fails CI immediately.

### B. Internal Server Layer DAG (`cloud/server/` → `system/server/`)

Server modules follow an 8-layer acyclic hierarchy where each layer may only import from layers above it (lower numbers):

```text
  1. util/, domain/     Pure leaves: crypto/hash/random, quota helpers, slugs, parsers (zero internal imports)
  2. db/                SQLite schema, queries, repositories, FTS/embeddings (no api/hive/mdm/vm/edge imports)
  3. mdm/               Built-in Apple MDM/DDM, Santa Sync, CRX3 packer, Windows policy (trait-based node dispatch)
  4. routing/           Model catalog, tier routing, project lead resolution, session naming, warm pool
  5. verifier/          Completion/evidence/instruction gates, outcome gate, acceptance & bug-class checks
  6. scheduler/         Tick loop, reconciliation, deps, lifecycle, subagent parity, runner, tool dispatch
  7. runtime/           HTTP transport, pairing, edge tunnel, credentials, vitals, VM provisioning
  8. api/               Thin HTTP/WS routes, state projection, assets, preview (strict leaf consumer)
```

- **`api/` is a strict leaf consumer:** no other server module may import `crate::api`.
- **`db/` is persistence-only:** no imports from `api`, `hive`/`scheduler`, `routing`, `verifier`, `mdm`, `vm`, `edge`, `vitals`, `cred`, `http`, or `pairing`.
- **Ratchet enforcement:** `.hive/check-boundaries.mjs` catalogs existing legacy circular references in an explicit allowlist. Existing debt can only shrink (down to zero in Phase 2); any **new** forbidden import fails CI immediately. Run with `--strict` to fail on all remaining legacy edges.

### C. Frontend Boundary (`product-design/app/src/` → `apps/ui/src/`)

- Code inside `product-design/app/src/` MUST NOT import from `product-design/web/` or traverse outside `product-design/app/`.
- The only allowed external relative targets are `product-design/tokens.json` (until moved into `apps/ui/` in Phase 6) and generated contract bindings under `contracts/ts/`.

---

## 3. File-Size Budgets & Core Purity

| Policy | Current Enforcement | Target Ratchet (Phase 6) |
|---|---|---|
| Production file length | `<= 1,500` LOC hard cap (`> 1,000` LOC warn) via `rules.json` | **`<= 500` LOC** hard cap (`> 400` LOC warn) for all new files and completed monolith splits |
| Inline tests | Large `#[cfg(test)]` suites (`> 150` LOC) split into sibling `*_tests.rs` or `tests/` | Keeps production modules focused and fast to audit |
| Lint suppressions | Banned: `#[allow(dead_code)]`, `eslint-disable`, `@ts-ignore`, `@ts-nocheck`, `# type: ignore`, `# noqa` | Unchanged (strictly blocked) |
| Prompt CRLF cap | `cloud/prompts/worker.md` `< 4,500` CRLF bytes | Same cap at `system/prompts/worker.md` |
| Open-source core purity | Zero personal emails, home paths, private domains, org/project slugs, personal rule/task IDs, or maintainer taste defaults in core code/docs/`rules.json` | Enforced continuously by `.github/privacy.test.mjs` and `.hive/verify-rules.mjs` |

---

## 4. Phased Non-Breaking Migration Roadmap

**Guiding rule:** Split monoliths **in-place first** (preserving public re-exports and keeping every commit green on `scripts/verify-ci.sh`), finish thin-shell convergence second, and perform top-level `git mv` directory renames last so git preserves 100% rename history with zero merge-conflict flag days.

| Phase | Scope | Exit Gate |
|---|---|---|
| **Phase 0** | **CI & Invariant Decoupling (zero file moves):** Add `ARCHITECTURE.md`, `scripts/dev-setup.sh`, `.hive/check-boundaries.mjs` (ratchet-locking crate, server-layer, and frontend boundaries), and decouple `.hive/verify-rules.mjs` to read Rust modules via directory globs (`<mod>.rs` + `<mod>/**/*.rs`). | `check-boundaries.mjs`, `verify-rules.mjs`, `dev-setup.sh --check`, and `verify-ci.sh` green. |
| **Phase 1** | **Typed Contracts + TS Codegen:** Add `contracts/schemas/` (`hive-contracts`) with canonical Rust DTOs and deterministic TS codegen (`contracts/ts/generated/` + `--check` drift guard). | `cargo test -p hive-contracts`, TS codegen parity, and Svelte `check` green. |
| **Phase 2** | **Break `cloud/server/` Circular Imports In-Place:** Extract `util/{crypto,quota}.rs` and `domain/` leaves; move VM/settings assembly out of `db/`; remove all allowlisted server circular edges. | `check-boundaries.mjs --strict` passes for server internal DAG; full workspace tests green. |
| **Phase 3** | **In-Place Server & Rules Monolith Splits:** Split `cloud/rules/`, `cloud/lib.rs`, `cloud/server/{db,api,hive,mdm}/` monoliths into `< 500` LOC submodules with parent `pub use` re-exports. | Every split Rust file `<= 500` LOC; all invariant & server test suites green. |
| **Phase 4** | **In-Place Harness & Phone Splits + Crate Decoupling:** Split `automation/desktop/harness/`, `main.rs`, `mac.rs`, `automation/browser/worker.js`, and `automation/phone/lib.rs`; move phone wire/link types into `hive-protocol` so `hive-server` drops its `hive-phone` dependency. | Every split file `<= 500` LOC; `check-boundaries.mjs --strict` exits 0 across the entire repo. |
| **Phase 5** | **Thin Native Shell Finalization:** Complete shared Svelte 5 cutover across all platforms (retaining native OS modules only: VoiceEngine, QuickBar, Outbox, atomic updater, Safari extension, tray/hotkeys, mobile pairing/OTA) and split retained large native files (`VoiceEngine.swift`, iOS `App.swift`). | Web, Mac, Windows, iOS, and Android render the identical Svelte 5 app; native tests green. |
| **Phase 6** | **Atomic Top-Level Directory Renames (`git mv`) & Ratchet Lock-In:** Move one team root per PR (`contracts/`, `system/`, `harness/`, `apps/`), update CI/builder path registries in lockstep, add 4-team `CODEOWNERS`, and ratchet `rules.json` `max_file_loc` to `500`. | Full `scripts/verify-ci.sh`, release builders, and cross-platform builds green. |

---

## 5. Local Onboarding & Verification

```bash
# One-command local environment check (read-only) or full setup
bash scripts/dev-setup.sh --check
bash scripts/dev-setup.sh

# Architecture boundary verification (crate DAG, server layers, frontend boundary)
node .hive/check-boundaries.mjs --strict
node .hive/check-boundaries.mjs --strict --json

# Full local CI gate (mirrors remote CI)
bash scripts/verify-ci.sh
```
