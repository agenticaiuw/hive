#!/bin/sh
# Builds Hive's Rust Iroh P2P browser client into automation/browser/p2p/ (hive_p2p.js + hive_p2p_bg.wasm).
set -e
cd "$(dirname "$0")"

# Older Apple Clang (e.g. Xcode 16 on GitHub macos-latest) lacks the wasm32 target needed by `ring`.
# Prefer default clang if it supports wasm32-unknown-unknown, otherwise fall back to Homebrew LLVM / Emscripten.
cc_supports_wasm() {
  [ -n "$1" ] && [ -x "$1" ] && "$1" --target=wasm32-unknown-unknown -c -x c /dev/null -o /dev/null >/dev/null 2>&1
}
WASM_CC="${CC_wasm32_unknown_unknown:-$(command -v clang || true)}"
if ! cc_supports_wasm "$WASM_CC"; then
  WASM_CC=""
  for p in /opt/homebrew/opt/llvm/bin/clang /usr/local/opt/llvm/bin/clang /opt/homebrew/Cellar/emscripten/*/libexec/llvm/bin/clang; do
    if cc_supports_wasm "$p"; then WASM_CC="$p"; break; fi
  done
fi
[ -n "$WASM_CC" ] || { echo "A clang with wasm32-unknown-unknown support is required (on macOS: brew install llvm)" >&2; exit 1; }
export CC_wasm32_unknown_unknown="$WASM_CC"

# macOS BSD `ar` cannot archive wasm32 .o files (producing empty libring_core*.a and broken `env` imports).
# Always use llvm-ar (paired with WASM_CC, on PATH, from rustup llvm-tools, or Homebrew LLVM/Emscripten).
LLVM_AR=""
CC_DIR=$(dirname "$WASM_CC")
if [ -x "$CC_DIR/llvm-ar" ]; then
  LLVM_AR="$CC_DIR/llvm-ar"
else
  LLVM_AR=$(command -v llvm-ar || true)
fi
if [ -z "$LLVM_AR" ]; then
  SYSROOT=$(rustc --print sysroot)
  HOST=$(rustc -vV | awk '/^host:/{print $2}')
  CAND="$SYSROOT/lib/rustlib/$HOST/bin/llvm-ar"
  if [ ! -x "$CAND" ] && command -v rustup >/dev/null 2>&1; then
    rustup component add llvm-tools >/dev/null 2>&1 || true
  fi
  for p in "$CAND" /opt/homebrew/opt/llvm/bin/llvm-ar /usr/local/opt/llvm/bin/llvm-ar /opt/homebrew/Cellar/emscripten/*/libexec/llvm/bin/llvm-ar; do
    if [ -x "$p" ]; then LLVM_AR="$p"; break; fi
  done
fi
[ -n "$LLVM_AR" ] || { echo "llvm-ar is required to build wasm32 ring crypto (run: rustup component add llvm-tools)" >&2; exit 1; }
export AR_wasm32_unknown_unknown="$LLVM_AR"

cargo build --release --target wasm32-unknown-unknown

VER=$(awk '/^name = "wasm-bindgen"$/{f=1;next} f&&/^version = "/{gsub(/"/,"",$3);print $3;exit}' Cargo.lock)
[ -n "$VER" ] || { echo "Couldn't determine wasm-bindgen version from Cargo.lock" >&2; exit 1; }

WB=$(command -v wasm-bindgen || true)
if [ -n "$WB" ] && "$WB" --version 2>/dev/null | grep -q " $VER$"; then
  :
else
  BIN_DIR="$PWD/target/wasm-bindgen-$VER"
  WB="$BIN_DIR/wasm-bindgen"
  if [ ! -x "$WB" ]; then
    OS=$(uname -s)
    ARCH=$(uname -m)
    case "$OS/$ARCH" in
      Darwin/arm64)  TRIPLE="aarch64-apple-darwin" ;;
      Darwin/x86_64) TRIPLE="x86_64-apple-darwin" ;;
      Linux/x86_64)  TRIPLE="x86_64-unknown-linux-musl" ;;
      Linux/aarch64) TRIPLE="aarch64-unknown-linux-musl" ;;
      *) echo "Unsupported platform $OS/$ARCH for prebuilt wasm-bindgen" >&2; exit 1 ;;
    esac
    mkdir -p "$BIN_DIR"
    URL="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${VER}/wasm-bindgen-${VER}-${TRIPLE}.tar.gz"
    curl -sfL "$URL" | tar -xz --strip-components=1 -C "$BIN_DIR"
  fi
fi

OUT="../../automation/browser/p2p"
mkdir -p "$OUT"
"$WB" --target web --no-typescript --out-dir "$OUT" --out-name hive_p2p target/wasm32-unknown-unknown/release/hive_p2p_wasm.wasm
if grep -q 'from "env"' "$OUT/hive_p2p.js"; then
  echo "ERROR: hive_p2p.js has unresolved 'env' imports (ring archive was not linked cleanly)" >&2
  exit 1
fi
ls -lh "$OUT/hive_p2p.js" "$OUT/hive_p2p_bg.wasm"
