#!/usr/bin/env bash
# Mechanical local CI verification gate (R588 / #4226).
# Mirrors .github/workflows/check.yml so broken commits cannot be pushed to main.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"

BASE="${1:-origin/main}"
if ! git rev-parse --verify "$BASE" >/dev/null 2>&1; then
  BASE="HEAD~1"
fi

echo "==> [1/7] Web inline script syntax check"
node -e 'const html = require("fs").readFileSync("product-design/web/index.html", "utf8"), m = html.match(/<script>([\s\S]*?)<\/script>/); if (!m) throw new Error("missing inline script"); new Function(m[1]);'

echo "==> [2/7] Privacy, browser extension, headless browser & web unit tests"
node --test \
  .github/privacy.test.mjs \
  automation/browser/browser.test.cjs \
  automation/browser/chat.test.cjs \
  product-design/verify/headless-browser.test.mjs \
  product-design/web/*.test.mjs

echo "==> [3/7] rules.json verifier (base=$BASE)"
node .hive/verify-rules.mjs --ci --base "$BASE"

echo "==> [4/7] Mac static guards & package.sh syntax check"
bash automation/desktop/chat_static.test.sh
bash -n automation/desktop/package.sh

echo "==> [5/7] Windows CRLF prompt byte-cap check (<4500 bytes)"
node -e '
const fs = require("fs");
const raw = fs.readFileSync("cloud/prompts/worker.md", "utf8");
const crlfLen = Buffer.byteLength(raw.replace(/\r?\n/g, "\r\n"), "utf8");
if (crlfLen >= 4500) { console.error(`FAIL: cloud/prompts/worker.md CRLF length ${crlfLen} >= 4500`); process.exit(1); }
console.log(`PASS: cloud/prompts/worker.md CRLF length ${crlfLen} < 4500`);
'

echo "==> [6/7] Rust clippy (-D dead_code) & workspace tests"
cargo clippy --workspace --all-targets -- -D dead_code
cargo test --workspace

if [ "$(uname -s)" = "Darwin" ]; then
  echo "==> [7/7] macOS Swift compile + chat.test.sh + ServerApp typecheck"
  bash automation/desktop/chat.test.sh
  swiftc -parse-as-library -target "$(uname -m)-apple-macos13" -typecheck cloud/server/ServerApp.swift
else
  CHANGED_SWIFT="$(git diff --name-only "$BASE"..HEAD -- '*.swift' 2>/dev/null || true)"
  if [ -n "$CHANGED_SWIFT" ]; then
    echo "==> [7/7] Note: Swift files changed on Linux ($(printf '%s' "$CHANGED_SWIFT" | tr '\n' ' ')) — verify swiftc -typecheck on Mac before pushing."
  else
    echo "==> [7/7] No Swift changes in push range"
  fi
fi

echo "PASS: all local CI verification gates passed."
