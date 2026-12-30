#!/usr/bin/env bash
# One-command local developer onboarding script for Hive.
# Usage: bash scripts/dev-setup.sh [--check | --dry-run | --help]
set -euo pipefail

DRY_RUN=0
for arg in "$@"; do
  case "$arg" in
    --check|--dry-run) DRY_RUN=1 ;;
    -h|--help) echo "Usage: bash scripts/dev-setup.sh [--check | --dry-run | --help]"; exit 0 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || (cd "$(dirname "$0")/.." && pwd))"
cd "$ROOT"

run_or_plan() {
  if [ "$DRY_RUN" = "1" ]; then echo "==> [dry-run] would run: $*"; else "$@"; fi
}
run_cargo() {
  if [ -x "$ROOT/scripts/cargo-locked.sh" ]; then "$ROOT/scripts/cargo-locked.sh" "$@"; else cargo "$@"; fi
}

[ "$DRY_RUN" = "1" ] && echo "==> Hive dev-setup (dry-run in $ROOT)" || echo "==> Hive dev-setup ($ROOT)"

missing=()
for cmd in git cargo rustc node npm; do
  command -v "$cmd" >/dev/null 2>&1 || missing+=("$cmd")
done
if [ "${#missing[@]}" -gt 0 ]; then
  echo "FAIL: missing required tool(s): ${missing[*]} (install Rust via rustup.rs and Node >= 20)" >&2
  exit 1
fi
echo "  tools: $(git --version) | $(rustc --version) | node $(node --version) | npm v$(npm --version)"
[ "$(node -p 'Number(process.versions.node.split(".")[0])')" -lt 20 ] && echo "WARN: Node.js v20+ recommended" >&2
if [ "$(uname -s)" = "Darwin" ]; then
  command -v swiftc >/dev/null 2>&1 && echo "  swift: $(swiftc --version 2>&1 | head -n 1)" || echo "  swift: not installed (optional for macOS shell)"
fi

BARE_VAL="$(git config --bool core.bare 2>/dev/null || echo false)"
if [ "$BARE_VAL" != "false" ]; then
  [ "$DRY_RUN" = "1" ] && { echo "FAIL: git config core.bare=$BARE_VAL (expected false)" >&2; exit 1; }
  echo "==> Repairing git core.bare=$BARE_VAL -> false"
  git config core.bare false
else
  echo "==> [ok] git core.bare=false"
fi

[ -f "$ROOT/.githooks/pre-commit" ] && [ -f "$ROOT/.githooks/pre-push" ] || { echo "FAIL: missing .githooks" >&2; exit 1; }
HOOKS_PATH="$(git config core.hooksPath 2>/dev/null || true)"
if [ "$HOOKS_PATH" = ".githooks" ]; then
  echo "==> [ok] git core.hooksPath=.githooks"
else
  run_or_plan node .hive/verify-rules.mjs --install-hooks
fi

[ -f "$ROOT/product-design/app/package.json" ] || { echo "FAIL: missing product-design/app/package.json" >&2; exit 1; }
[ -d "$ROOT/product-design/app/node_modules" ] && echo "==> [ok] product-design/app/node_modules present" || run_or_plan npm --prefix product-design/app ci
run_or_plan npm --prefix product-design/app run build

[ -f "$ROOT/Cargo.toml" ] || { echo "FAIL: missing root Cargo.toml" >&2; exit 1; }
if [ "$DRY_RUN" = "1" ]; then
  echo "==> [dry-run] would run: cargo check --workspace"
  echo "==> [dry-run] would run: cargo build -p hive"
  echo "PASS: dev-setup check passed (dry-run, no changes made)."
else
  run_cargo check --workspace
  run_cargo build -p hive
  echo "PASS: Hive local development environment is ready."
fi
