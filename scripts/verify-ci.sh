#!/usr/bin/env bash
# Mechanical local CI verification gate (R588 / #4226 / #4456).
# Mirrors .github/workflows/check.yml + phone.yml standalone Rust crate & Apple-cfg guards so broken commits cannot be pushed to main.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"

# Systemic git hygiene guard: prevent worktree-induced core.bare=true corruption and stray linked worktrees.
if [ "$(git config --bool core.bare 2>/dev/null || echo false)" != "false" ]; then
  echo "FAIL: git config core.bare is not false in $ROOT (likely git worktree corruption). Run: git config core.bare false" >&2
  exit 1
fi
WT_COUNT="$(git worktree list --porcelain 2>/dev/null | grep -c '^worktree ' || true)"
if [ "${WT_COUNT:-1}" -gt 1 ]; then
  echo "FAIL: $WT_COUNT git worktrees attached to $ROOT (linked git worktrees are forbidden; remove stale worktrees and run git worktree prune)." >&2
  git worktree list >&2 || true
  exit 1
fi

# Never let CI/test builds clobber the live VM /opt/hive/target/release/hive-server binary.
_norm_target() { python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1" 2>/dev/null || printf '%s' "$1"; }
LIVE_OPT_TARGET=""
if [ -d "/opt/hive/target" ]; then
  LIVE_OPT_TARGET="$(_norm_target /opt/hive/target)"
fi
AUTO_ISOLATED_TARGET=""
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  if [ -n "$LIVE_OPT_TARGET" ] && [ "$(_norm_target "$CARGO_TARGET_DIR")" = "$LIVE_OPT_TARGET" ]; then
    echo "FAIL: refusing to run verify-ci.sh with CARGO_TARGET_DIR pointing at live /opt/hive/target; use an isolated directory (e.g. /tmp/hive-ci-target)." >&2
    exit 1
  fi
elif [ "$ROOT" = "/opt/hive" ] || [ -x "/opt/hive/target/release/hive-server" ]; then
  AUTO_ISOLATED_TARGET="$(mktemp -d "${TMPDIR:-/tmp}/hive-verify-target.XXXXXX")"
  export CARGO_TARGET_DIR="$AUTO_ISOLATED_TARGET"
  trap 'rm -rf "$AUTO_ISOLATED_TARGET"' EXIT INT TERM
  echo "==> Isolated CARGO_TARGET_DIR=$CARGO_TARGET_DIR (preserving live /opt/hive/target)"
fi

BASE="${1:-origin/main}"
if ! git rev-parse --verify "$BASE" >/dev/null 2>&1; then
  BASE="HEAD~1"
fi

run_cargo() {
  if [ -x "$ROOT/scripts/cargo-locked.sh" ]; then
    "$ROOT/scripts/cargo-locked.sh" "$@"
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import fcntl,subprocess,sys; f=open(sys.argv[1],"a"); fcntl.flock(f,fcntl.LOCK_EX); sys.exit(subprocess.call(sys.argv[2:]))' "${HIVE_CARGO_LOCK:-/tmp/hive-cargo-build.lock}" cargo "$@"
  else
    cargo "$@"
  fi
}

echo "==> [1/8] Web inline script syntax check"
node -e 'const html = require("fs").readFileSync("product-design/web/index.html", "utf8"), m = html.match(/<script>([\s\S]*?)<\/script>/); if (!m) throw new Error("missing inline script"); new Function(m[1]);'

echo "==> [2/8] Privacy, browser extension, headless browser, mockup & structural unit tests"
node --test \
  .github/privacy.test.mjs \
  automation/browser/browser.test.cjs \
  automation/browser/chat.test.cjs \
  product-design/verify/*.test.mjs \
  .hive/*.test.mjs \
  product-design/web/*.test.mjs \
  cloud/cf-releases/tests/*.test.mjs

echo "==> [3/8] rules.json verifier (base=$BASE)"
node .hive/verify-rules.mjs --ci --base "$BASE"
node .hive/verify-rules.mjs --check-subagent-parity
node .hive/verify-rules.mjs --check-tangible-outcomes
node .hive/verify-rules.mjs --check-say-it-once
node .hive/verify-rules.mjs --check-visual-clutter
node .hive/verify-rules.mjs --check-eval-suite
node .hive/verify-rules.mjs --check-core-gates
node .hive/verify-rules.mjs --check-core-purity

echo "==> [4/8] Mac static guards, workflow/CI tests & package.sh syntax check"
bash automation/desktop/chat_static.test.sh
bash -n automation/desktop/package.sh
bash scripts/verify-ci.test.sh

echo "==> [5/8] Windows CRLF prompt byte-cap check (<4500 bytes)"
node -e '
const fs = require("fs");
const raw = fs.readFileSync("cloud/prompts/worker.md", "utf8");
const crlfLen = Buffer.byteLength(raw.replace(/\r?\n/g, "\r\n"), "utf8");
if (crlfLen >= 4500) { console.error(`FAIL: cloud/prompts/worker.md CRLF length ${crlfLen} >= 4500`); process.exit(1); }
console.log(`PASS: cloud/prompts/worker.md CRLF length ${crlfLen} < 4500`);
'

echo "==> [6/8] Rust clippy (-D dead_code) & workspace tests"
run_cargo clippy --workspace --all-targets -- -D dead_code
run_cargo test --workspace

echo "==> [7/8] Nested/standalone Cargo manifests & iOS Apple-target (#[cfg(target_vendor = \"apple\")]) guard"
run_cargo clippy --manifest-path automation/phone/ios/Cargo.toml --all-targets -- -D dead_code
run_cargo check --manifest-path automation/phone/ios/Cargo.toml --all-targets
run_cargo test --manifest-path automation/phone/ios/Cargo.toml

# Mechanically sweep every tracked nested Cargo.toml so standalone crates omitted from root [workspace] members are never skipped.
WS_MANIFESTS="$(cargo metadata --format-version 1 --no-deps | node -e '
const fs = require("fs");
const meta = JSON.parse(fs.readFileSync(0, "utf8"));
for (const p of meta.packages || []) console.log(fs.realpathSync(p.manifest_path));
')"
while IFS= read -r rel_manifest; do
  [ -n "$rel_manifest" ] || continue
  [ "$rel_manifest" = "Cargo.toml" ] && continue
  abs_manifest="$(node -e 'console.log(require("fs").realpathSync(process.argv[1]))' "$rel_manifest")"
  if ! printf '%s\n' "$WS_MANIFESTS" | grep -Fxq "$abs_manifest"; then
    echo "Checking standalone nested Cargo manifest: $rel_manifest"
    run_cargo clippy --manifest-path "$rel_manifest" --all-targets -- -D dead_code
    run_cargo test --manifest-path "$rel_manifest"
  fi
done < <(git ls-files 'Cargo.toml' '**/Cargo.toml')

if [ "$(uname -s)" = "Darwin" ]; then
  if command -v rustup >/dev/null 2>&1 && rustup target list --installed 2>/dev/null | grep -qx 'aarch64-apple-ios'; then
    run_cargo check --target aarch64-apple-ios --manifest-path automation/phone/ios/Cargo.toml
  fi
else
  # Catch Apple-only #[cfg(target_vendor = "apple")] / #[cfg(target_os = "macos")] module & import drift on Linux/Windows before pushing.
  run_cargo rustc --profile=check --manifest-path automation/phone/ios/Cargo.toml --lib -- \
    -A explicit_builtin_cfgs_in_flags --cfg 'target_vendor="apple"'
  run_cargo rustc --profile=check --manifest-path automation/phone/ios/Cargo.toml --tests -- \
    -A explicit_builtin_cfgs_in_flags --cfg 'target_vendor="apple"' --cfg 'target_os="macos"'
fi

if [ "$(uname -s)" = "Darwin" ]; then
  echo "==> [8/8] macOS Swift compile + chat.test.sh + ServerApp typecheck"
  bash automation/desktop/chat.test.sh
  swiftc -parse-as-library -target "$(uname -m)-apple-macos13" -typecheck cloud/server/ServerApp.swift
else
  CHANGED_SWIFT="$(git diff --name-only "$BASE"..HEAD -- '*.swift' 2>/dev/null || true)"
  if [ -n "$CHANGED_SWIFT" ]; then
    echo "==> [8/8] Note: Swift files changed on Linux ($(printf '%s' "$CHANGED_SWIFT" | tr '\n' ' ')) — verify swiftc -typecheck on Mac before pushing."
  else
    echo "==> [8/8] No Swift changes in push range"
  fi
fi

echo "PASS: all local CI verification gates passed."
