#!/usr/bin/env bash
# Event-driven, zero-busy-wait GitHub Actions CI waiter (`gh run watch --exit-status`
# with exponential-backoff fallback). Replaces manual `schedule` / `sleep` polling loops.
# Exit codes: 0=passed, 1=failed (with failed-job log tail), 2=cancelled, 3=timeout, 4=error.
set -euo pipefail

GH_BIN="${HIVE_GH_BIN:-gh}"
MIN_INTERVAL="${HIVE_CI_WAIT_MIN_INTERVAL:-5}"
RUN_ID=""; SHA=""; BRANCH=""; WORKFLOW=""; REPO=""
INTERVAL=10; MAX_INTERVAL=60; DISCOVER_TIMEOUT=90; TIMEOUT=1800; TAIL_LINES=120
MODE="auto"; JSON_OUT=0

usage() {
  cat <<'EOF'
Usage: scripts/ci-wait.sh [<run-id>] [options]
  --run <id>               Watch specific GitHub Actions workflow run ID
  --sha <sha>              Watch all runs for commit SHA (default: HEAD if no --run)
  --branch <name>          Filter discovered runs by branch
  --workflow <name>        Filter discovered runs by workflow (e.g. check.yml)
  --repo, -R <owner/repo>  Override GitHub repository
  --interval, -i <sec>     Initial watch/poll interval in seconds (default: 10, min: 5)
  --max-interval <sec>     Max exponential-backoff interval in seconds (default: 60)
  --discover-timeout <sec> Max seconds to wait for commit runs to register (default: 90)
  --timeout <sec>          Overall timeout in seconds, 0=unlimited (default: 1800)
  --tail <lines>           Failed log tail lines printed on failure (default: 120)
  --mode <auto|watch|poll> Strategy: auto (gh run watch + backoff fallback), watch, poll
  --json                   Emit machine-readable JSON summary to stdout
Exit codes: 0=passed, 1=failed, 2=cancelled/stale, 3=timeout, 4=usage/gh error
EOF
}

die() { printf '[ci-wait] error: %s\n' "$*" >&2; exit 4; }

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --run) [ "$#" -ge 2 ] || die "--run needs value"; RUN_ID="$2"; shift 2 ;;
    --sha) [ "$#" -ge 2 ] || die "--sha needs value"; SHA="$2"; shift 2 ;;
    --branch) [ "$#" -ge 2 ] || die "--branch needs value"; BRANCH="$2"; shift 2 ;;
    --workflow) [ "$#" -ge 2 ] || die "--workflow needs value"; WORKFLOW="$2"; shift 2 ;;
    --repo|-R) [ "$#" -ge 2 ] || die "--repo needs value"; REPO="$2"; shift 2 ;;
    --interval|-i) [ "$#" -ge 2 ] || die "--interval needs value"; INTERVAL="$2"; shift 2 ;;
    --max-interval) [ "$#" -ge 2 ] || die "--max-interval needs value"; MAX_INTERVAL="$2"; shift 2 ;;
    --discover-timeout) [ "$#" -ge 2 ] || die "--discover-timeout needs value"; DISCOVER_TIMEOUT="$2"; shift 2 ;;
    --timeout) [ "$#" -ge 2 ] || die "--timeout needs value"; TIMEOUT="$2"; shift 2 ;;
    --tail) [ "$#" -ge 2 ] || die "--tail needs value"; TAIL_LINES="$2"; shift 2 ;;
    --mode) [ "$#" -ge 2 ] || die "--mode needs value"; MODE="$2"; shift 2 ;;
    --json) JSON_OUT=1; shift ;;
    -*) die "unknown option: $1" ;;
    *)
      if [ -z "$RUN_ID" ] && [[ "$1" =~ ^[0-9]+$ ]]; then RUN_ID="$1"; shift
      else die "unexpected argument: $1"; fi ;;
  esac
done

case "$MODE" in auto|watch|poll) ;; *) die "invalid --mode '$MODE'" ;; esac
for v in INTERVAL MAX_INTERVAL DISCOVER_TIMEOUT TIMEOUT TAIL_LINES MIN_INTERVAL; do
  eval "n=\${$v}"; case "$n" in ''|*[!0-9]*) die "$v must be a non-negative integer" ;; esac
done
[ "$INTERVAL" -lt "$MIN_INTERVAL" ] && INTERVAL="$MIN_INTERVAL"
[ "$MAX_INTERVAL" -lt "$INTERVAL" ] && MAX_INTERVAL="$INTERVAL"
command -v "$GH_BIN" >/dev/null 2>&1 || die "'$GH_BIN' CLI not found on PATH"
command -v python3 >/dev/null 2>&1 || die "'python3' is required"
if [ -z "$RUN_ID" ] && [ -z "$SHA" ]; then
  SHA="$(git rev-parse HEAD 2>/dev/null || true)"
  [ -n "$SHA" ] || die "specify <run-id> or --sha <commit> (not inside a git repo)"
fi

exec python3 - "$GH_BIN" "$RUN_ID" "$SHA" "$BRANCH" "$WORKFLOW" "$REPO" \
  "$INTERVAL" "$MAX_INTERVAL" "$DISCOVER_TIMEOUT" "$TIMEOUT" "$TAIL_LINES" "$MODE" "$JSON_OUT" "$MIN_INTERVAL" <<'PY'
import json, subprocess, sys, time

gh, run_arg, sha, branch, workflow, repo = sys.argv[1:7]
interval, max_iv, disc_to, all_to, tail_n = map(int, sys.argv[7:12])
mode, json_out, min_iv = sys.argv[12], sys.argv[13] == "1", max(int(sys.argv[14]), 1)
interval, max_iv = max(interval, min_iv), max(max_iv, max(interval, min_iv))
t0 = time.monotonic()
PASS, CANCEL = {"success", "neutral", "skipped"}, {"cancelled", "stale"}
rflag = ["-R", repo] if repo else []

def log(m): sys.stderr.write(f"[ci-wait] {m}\n"); sys.stderr.flush()
def rem(): return None if all_to <= 0 else max(0.0, all_to - (time.monotonic() - t0))

def gh_json(args):
    cmd = [gh, *args, *rflag]
    b = rem()
    try: p = subprocess.run(cmd, capture_output=True, text=True, timeout=min(60.0, b) if b and b > 0 else 60.0)
    except subprocess.TimeoutExpired: raise TimeoutError(f"gh timed out: {' '.join(cmd)}")
    if p.returncode != 0: raise RuntimeError(f"gh failed ({p.returncode}): {(p.stderr or p.stdout).strip()}")
    return json.loads(p.stdout) if p.stdout.strip() else {}

def view_run(rid):
    d = gh_json(["run", "view", str(rid), "--json", "databaseId,workflowName,status,conclusion,url,jobs,headSha"])
    if not isinstance(d, dict): raise RuntimeError(f"bad gh run view payload for {rid}")
    return d

def discover():
    if run_arg: return [run_arg]
    dl, delay, n = t0 + disc_to, min(interval, max(min_iv, 5)), 0
    while True:
        n += 1
        args = ["run", "list", "--commit", sha, "--limit", "20", "--json", "databaseId,workflowName,status,conclusion,url"]
        if branch: args += ["--branch", branch]
        if workflow: args += ["--workflow", workflow]
        runs = gh_json(args)
        ids = [str(r["databaseId"]) for r in runs if isinstance(r, dict) and r.get("databaseId")] if isinstance(runs, list) else []
        if ids: return ids
        now, b = time.monotonic(), rem()
        if now >= dl or (b is not None and b <= 0):
            raise TimeoutError(f"no CI runs appeared for {sha[:12]} within {disc_to}s")
        slp = min(delay, max(0.0, dl - now), b) if b is not None else min(delay, max(0.0, dl - now))
        log(f"waiting for runs on {sha[:12]} (attempt {n}, backoff {slp:.0f}s)...")
        time.sleep(slp)
        delay = min(delay * 2, max_iv)

def watch_one(rid):
    info = view_run(rid)
    if info.get("status") == "completed": return info
    if mode in ("auto", "watch"):
        b = rem()
        if b is not None and b <= 0: raise TimeoutError(f"timeout ({all_to}s) before watching {rid}")
        log(f"watching run {rid} ({info.get('workflowName') or 'workflow'}) via gh run watch...")
        try:
            subprocess.run([gh, "run", "watch", str(rid), "--exit-status", "--compact", "--interval", str(interval), *rflag],
                           stdout=sys.stderr, stderr=sys.stderr, timeout=b)
        except subprocess.TimeoutExpired:
            raise TimeoutError(f"timed out after {all_to}s watching run {rid}")
        info = view_run(rid)
        if info.get("status") == "completed": return info
        if mode == "watch": raise RuntimeError(f"gh run watch exited early (status={info.get('status')})")
        log(f"gh run watch exited early (status={info.get('status')}); switching to exponential-backoff polling...")
    delay, prev = interval, (info.get("status"), len(info.get("jobs") or []))
    while info.get("status") != "completed":
        b = rem()
        if b is not None and b <= 0: raise TimeoutError(f"timed out after {all_to}s waiting for run {rid}")
        slp = min(delay, b) if b is not None else delay
        log(f"run {rid} status={info.get('status')} — sleeping {slp:.0f}s (backoff)...")
        time.sleep(slp)
        info = view_run(rid)
        cur = (info.get("status"), len(info.get("jobs") or []))
        delay, prev = (interval, cur) if cur != prev else (min(delay * 2, max_iv), prev)
    return info

def fail_tail(rid):
    try: p = subprocess.run([gh, "run", "view", str(rid), "--log-failed", *rflag], capture_output=True, text=True, timeout=60)
    except Exception as e: return f"(unable to fetch failed logs: {e})"
    lines = (p.stdout or p.stderr or "").splitlines()
    return "\n".join(lines[-tail_n:]) if lines else "(no failed step log output returned)"

def emit_err(verdict, code, err):
    if json_out: print(json.dumps({"verdict": verdict, "exit_code": code, "elapsed_sec": round(time.monotonic() - t0, 1), "error": str(err)}, indent=2))
    else: log(f"{verdict.upper()}: {err}")
    sys.exit(code)

try:
    results = [watch_one(rid) for rid in discover()]
    elapsed = round(time.monotonic() - t0, 1)
    any_fail = any_cancel = False
    runs_out = []
    for r in results:
        rid, wf = str(r.get("databaseId", "")), r.get("workflowName") or "workflow"
        concl, st, url = (r.get("conclusion") or "").lower(), (r.get("status") or "").lower(), r.get("url") or ""
        fjobs = [{"name": j.get("name", ""), "conclusion": j.get("conclusion", ""), "url": j.get("url", "")}
                 for j in (r.get("jobs") or []) if j.get("conclusion") and j["conclusion"].lower() not in PASS]
        ltail = ""
        if concl not in PASS:
            if concl in CANCEL: any_cancel = True
            else: any_fail, ltail = True, fail_tail(rid)
        runs_out.append({"id": rid, "workflow": wf, "status": st, "conclusion": concl, "url": url, "failed_jobs": fjobs, "failed_log_tail": ltail})
    code, verdict = (1, "failed") if any_fail else ((2, "cancelled") if any_cancel else (0, "passed"))
    if json_out:
        print(json.dumps({"verdict": verdict, "exit_code": code, "elapsed_sec": elapsed, "runs": runs_out}, indent=2))
    else:
        print(f"CI {verdict.upper()} in {elapsed}s ({len(runs_out)} run(s))")
        for r in runs_out:
            print(f"  - run {r['id']} [{r['workflow']}]: {r['conclusion'] or r['status']} {r['url']}".rstrip())
            for fj in r["failed_jobs"]: print(f"      failed job: {fj['name']} ({fj['conclusion']}) {fj['url']}".rstrip())
            if r["failed_log_tail"]:
                print(f"\n=== Failed log tail (run {r['id']}, last {tail_n} lines) ===\n{r['failed_log_tail']}\n=== End failed log tail ===")
    sys.exit(code)
except TimeoutError as e: emit_err("timeout", 3, e)
except Exception as e: emit_err("error", 4, e)
PY
