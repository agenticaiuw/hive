#!/usr/bin/env bash
# Portable exclusive-locked Cargo wrapper for concurrent Hive agents.
# Serializes Cargo builds on `${HIVE_CARGO_LOCK:-/tmp/hive-cargo-build.lock}` using:
#   1. `flock` (Linux, FD closed in child so background `sccache` daemon never inherits lock)
#   2. `python3` `fcntl.flock` (macOS / Linux fallback, O_CLOEXEC + zero extra deps)
#   3. atomic `mkdir` lock fallback (if neither `flock` nor `python3` is available)
# Also auto-enables `sccache` (`RUSTC_WRAPPER` + `CARGO_INCREMENTAL=0`) when present
# and caps `CARGO_BUILD_JOBS` on low-core (<= 2 vCPU) Linux hosts unless overridden.
set -euo pipefail

LOCK_FILE="${HIVE_CARGO_LOCK:-/tmp/hive-cargo-build.lock}"
CARGO_BIN="${HIVE_CARGO_BIN:-cargo}"

# Guard live VM production binary: block unisolated `--release` builds targeting `/opt/hive/target`
# (which would trigger hive-server's mtime watcher to auto-restart onto an unverified binary).
if [ "${HIVE_ALLOW_LIVE_TARGET_BUILD:-0}" != "1" ]; then
  _is_release=0
  _prev=""
  for _a in "$@"; do
    case "$_a" in
      --release|--profile=release) _is_release=1 ;;
    esac
    if [ "$_prev" = "--profile" ] && [ "$_a" = "release" ]; then
      _is_release=1
    fi
    _prev="$_a"
  done
  if [ "$_is_release" -eq 1 ]; then
    _eff_target="${CARGO_TARGET_DIR:-}"
    if [ -z "$_eff_target" ]; then
      _top="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
      _eff_target="$_top/target"
    fi
    _norm_eff="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$_eff_target" 2>/dev/null || printf '%s' "$_eff_target")"
    _norm_live="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "/opt/hive/target" 2>/dev/null || printf '/opt/hive/target')"
    if [ "$_norm_eff" = "$_norm_live" ]; then
      echo "FAIL: refusing unisolated --release build into live /opt/hive/target (set CARGO_TARGET_DIR=/tmp/hive-target-<id>, or HIVE_ALLOW_LIVE_TARGET_BUILD=1 only for verified pushed origin/main deploys)." >&2
      exit 1
    fi
  fi
fi

# Auto-inject sccache when present and RUSTC_WRAPPER was not explicitly set (even empty).
if [ -z "${RUSTC_WRAPPER+set}" ]; then
  SCCACHE_BIN=""
  if command -v sccache >/dev/null 2>&1; then
    SCCACHE_BIN="$(command -v sccache)"
  else
    for cand in \
      /usr/local/bin/sccache \
      /opt/homebrew/bin/sccache \
      /usr/bin/sccache \
      /usr/local/cargo/bin/sccache \
      "${HOME:-}/.cargo/bin/sccache"; do
      if [ -f "$cand" ] && [ -x "$cand" ]; then
        SCCACHE_BIN="$cand"
        break
      fi
    done
  fi
  if [ -n "$SCCACHE_BIN" ]; then
    export RUSTC_WRAPPER="$SCCACHE_BIN"
    if [ -z "${SCCACHE_DIR:-}" ] && [ -d /var/cache/hive-sccache ] && [ -w /var/cache/hive-sccache ]; then
      export SCCACHE_DIR=/var/cache/hive-sccache
    fi
    if [ -z "${SCCACHE_CACHE_SIZE:-}" ]; then
      export SCCACHE_CACHE_SIZE=4G
    fi
    if [ -z "${CARGO_INCREMENTAL:-}" ]; then
      export CARGO_INCREMENTAL=0
    fi
  fi
fi

# Cap Cargo build parallelism on low-core Linux VMs when unset.
if [ -z "${CARGO_BUILD_JOBS:-}" ] && [ "$(uname -s)" = "Linux" ]; then
  _cpus="$(nproc 2>/dev/null || echo 0)"
  if [ "$_cpus" -gt 0 ] 2>/dev/null && [ "$_cpus" -le 2 ]; then
    export CARGO_BUILD_JOBS="$_cpus"
  fi
fi

mkdir -p "$(dirname "$LOCK_FILE")"

# Strategy 1: native util-linux `flock` (zero busy-wait; close FD 9 in child so daemons don't inherit lock).
if command -v flock >/dev/null 2>&1; then
  exec 9<>"$LOCK_FILE"
  if ! flock -n 9; then
    holder="$(head -n 1 "$LOCK_FILE" 2>/dev/null | tr -dc '0-9' || true)"
    start_ts="$(date +%s)"
    if [ -n "$holder" ]; then
      printf '[cargo-locked] waiting for build lock (%s held by pid %s)...\n' "$LOCK_FILE" "$holder" >&2
    else
      printf '[cargo-locked] waiting for build lock (%s)...\n' "$LOCK_FILE" >&2
    fi
    flock 9
    waited=$(( $(date +%s) - start_ts ))
    printf '[cargo-locked] acquired build lock after %ds (pid=%s)\n' "$waited" "$$" >&2
  fi
  printf '%s\n' "$$" >"$LOCK_FILE" 2>/dev/null || true
  rc=0
  "$CARGO_BIN" "$@" 9>&- || rc=$?
  exec 9>&-
  exit "$rc"
fi

# Strategy 2: Python 3 kernel `fcntl.flock` (macOS default, zero extra deps, O_CLOEXEC + close_fds).
if command -v python3 >/dev/null 2>&1; then
  exec python3 - "$LOCK_FILE" "$CARGO_BIN" "$@" <<'PY'
import fcntl
import os
import signal
import subprocess
import sys
import time

lock_path = sys.argv[1]
cmd = sys.argv[2:]
os.makedirs(os.path.dirname(os.path.abspath(lock_path)), exist_ok=True)
fd = os.open(lock_path, os.O_CREAT | os.O_RDWR, 0o666)
try:
    waited = False
    t0 = time.monotonic()
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        waited = True
        holder = ""
        try:
            os.lseek(fd, 0, os.SEEK_SET)
            holder = os.read(fd, 64).decode("utf-8", "ignore").strip()
        except OSError:
            pass
        suffix = f" held by pid {holder}" if holder.isdigit() else ""
        sys.stderr.write(f"[cargo-locked] waiting for build lock ({lock_path}{suffix})...\n")
        sys.stderr.flush()
        fcntl.flock(fd, fcntl.LOCK_EX)
    if waited:
        dt = time.monotonic() - t0
        sys.stderr.write(f"[cargo-locked] acquired build lock after {dt:.1f}s (pid={os.getpid()})\n")
        sys.stderr.flush()
    try:
        os.ftruncate(fd, 0)
        os.lseek(fd, 0, os.SEEK_SET)
        os.write(fd, f"{os.getpid()}\n".encode())
    except OSError:
        pass
    proc = subprocess.Popen(cmd, close_fds=True)

    def _forward(signum, _frame):
        try:
            proc.send_signal(signum)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGTERM, _forward)
    signal.signal(signal.SIGINT, _forward)
    sys.exit(proc.wait())
finally:
    try:
        os.close(fd)
    except OSError:
        pass
PY
fi

# Strategy 3: POSIX atomic mkdir lock fallback with stale-PID recovery.
LOCK_DIR="${LOCK_FILE}.d"
waited=0
start_ts="$(date +%s)"
while ! mkdir "$LOCK_DIR" 2>/dev/null; do
  holder="$(cat "$LOCK_DIR/pid" 2>/dev/null | tr -dc '0-9' || true)"
  if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then
    rm -rf "$LOCK_DIR" 2>/dev/null || true
    continue
  fi
  if [ "$waited" -eq 0 ]; then
    waited=1
    if [ -n "$holder" ]; then
      printf '[cargo-locked] waiting for build lock (%s held by pid %s)...\n' "$LOCK_DIR" "$holder" >&2
    else
      printf '[cargo-locked] waiting for build lock (%s)...\n' "$LOCK_DIR" >&2
    fi
  fi
  sleep 1
done
trap 'rm -rf "$LOCK_DIR" 2>/dev/null || true' EXIT INT TERM
printf '%s\n' "$$" >"$LOCK_DIR/pid" 2>/dev/null || true
if [ "$waited" -eq 1 ]; then
  printf '[cargo-locked] acquired build lock after %ds (pid=%s)\n' "$(( $(date +%s) - start_ts ))" "$$" >&2
fi
rc=0
"$CARGO_BIN" "$@" || rc=$?
exit "$rc"
