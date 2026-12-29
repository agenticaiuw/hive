#!/usr/bin/env python3
"""Hive Harness Eval Runner (Evals 1-5 + VC Audit). Read-only against DB, transcripts, and git."""
from __future__ import annotations
import argparse, glob, json, math, os, re, subprocess, sys, time
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SUITE = ROOT / ".hive/evals/harness_eval_suite.json"
DEFAULT_OUT = ROOT / ".hive/evals/out"
DEFAULT_TRANSCRIPTS = str(Path.home() / ".gemini/antigravity/brain/*/.system_generated/logs/transcript_full.jsonl")

REPEAT_RX = [(re.compile(p, re.I), n) for p, n in [
    (r"\bagain\b", "again"), (r"\bstill\s+(?:not|doesn't|does not|isn't|is not|broken|showing|has|have|failing|buggy|missing|happening|stuck|wrong)\b", "still"),
    (r"\bwhy\s+(?:is|are|does|did)\b.{0,50}\bstill\b", "why_still"), (r"\b(?:i\s+told\s+you|i\s+already\s+(?:said|told)|how\s+many\s+times|cannot\s+let\s+this\s+keep)\b", "told_before"),
    (r"\b(?:keep|keeps|kept)\s+(?:happening|opening|reappearing|failing|breaking|crashing|dropping|duplicating)\b", "keeps_happening"),
    (r"\b(?:same\s+(?:bug|issue|problem)|regress(?:ed|ion)|stopped\s+working|broke\s+again|not\s+fixed)\b", "regression"),
]]
TOPICS = [(n, re.compile(rf"\b({p})\b", re.I)) for n, p in [
    ("ui_clutter_layout_gaps", r"gap|void|dot|dots|badge|clutter|header|sidebar|card|layout|scroll|chevron|dropdown|overflow|overlap|contrast"),
    ("subagent_tracking_parity", r"subagent|worker|spawn|parallel|dropped|stuck|stale|parity|silent"),
    ("browser_tabs_extension", r"browser|tab|tabs|safari|chrome|extension|playwright"),
    ("updater_reinstall_restart", r"update|updater|reinstall|restart|install to update|appupdater"),
    ("logs_latency_spam", r"log|logs|latency|slow|lag|spam|echo|duplicate|timeline"),
    ("task_tracking_drops", r"add_tasks|end_tasks|task|tasks|dropped|needs you|approval|ask_owner"),
    ("context_bloat_rules", r"token|tokens|compaction|compact|hook|rules|rule|context|bloat|system_message"),
    ("git_commit_deploy", r"git|commit|push|worktree|checkpoint|uncommitted|branch|deploy|ci"),
]]
AUTO_PRE = ("You are ", "You own Task", "Own and complete Task", "Quick check-in", "Watchdog", "Check-in", "Owner APPROVED", "Owner DENIED", "<SYSTEM_MESSAGE>", "[from ")
UI_RX = re.compile(r"\b(single-?row|header|subtitle|badge|pill|dot|sidebar|click|contrast|truncat|dark mode|layout shift|scroll|chevron|dropdown|<select|modal|gap|void|left-accent|glow|gradient|sparkle|pulsing|monospace|chart|card|button|overlap)\b", re.I)
CODE_RX = re.compile(r"\b(svelte|react|rust|typescript|swift|cargo|npm|pip|dependency|crate|route|api|sql|sqlite|schema|test|mock|stub|duplicate|setinputfiles|privacy|pii|secret|localhost)\b", re.I)
HOOK_RX = re.compile(r"\b(add_tasks|end_tasks|add_rule|ask_owner|subagent|parallel|handoff|commit|git|push|worktree|ci|deploy|browser|tab|needs you|approval|raw id|<details>|outcome|quote|timezone)\b", re.I)
PII_CHECKS = [
    (re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"), "IPv4", lambda m: m.group(0) in ("127.0.0.1", "0.0.0.0")),
    (re.compile(r"[A-Za-z0-9._%+-]+@(?:gmail|googlemail|icloud|me|mac|outlook|hotmail|yahoo|live|proton|protonmail)\.(?:com|me)\b", re.I), "email", lambda m: False),
    (re.compile(r"/Users/([A-Za-z0-9._-]+)"), "home path", lambda m: m.group(1).lower() in {"you", "me", "example", "owner", "someone", "test", "user", "name", "..."}),
    (re.compile(r"\b\d{3}[-.]\d{3}[-.]\d{4}\b"), "phone", lambda m: False),
]
norm_ts = lambda v: (float(v) / 1000.0 if float(v) > 1e10 else float(v)) if v else 0.0
pct = lambda n, d: round(100.0 * n / d, 2) if d else 0.0
quantile = lambda vs, q: (lambda s: (lambda i: round(s[int(i)] if int(i) == math.ceil(i) else s[int(i)] + (s[math.ceil(i)] - s[int(i)]) * (i - int(i)), 2))((len(s) - 1) * q))(sorted(vs)) if vs else 0.0

def validate_eval_suite(path: Path) -> tuple[bool, list[str]]:
    if not path.is_file(): return False, [f"missing suite file: {path}"]
    raw = path.read_text(encoding="utf-8")
    errs = [f"PII leak ({lbl}) in {path}" for rx, lbl, allow in PII_CHECKS if any(not allow(m) for m in rx.finditer(raw))]
    try: cases = json.loads(raw).get("cases")
    except Exception as exc: return False, [f"invalid JSON: {exc}"]
    if not isinstance(cases, list) or len(cases) < 15: return False, [f"expected >= 15 cases in {path}"]
    seen = set()
    for i, c in enumerate(cases):
        cid = str(c.get("case_id") or "").strip() if isinstance(c, dict) else ""
        if not cid or cid in seen or not isinstance(c, dict): errs.append(f"case[{i}] invalid case"); continue
        seen.add(cid)
        if c.get("project") not in ("hive", "demo-app"): errs.append(f"{cid}: invalid project")
        if any(not str(c.get(k) or "").strip() for k in ("failure_class", "input_scenario", "expected_harness_behavior", "deterministic_check")): errs.append(f"{cid}: empty required field")
        if not isinstance(c.get("token_budget_ceiling"), int) or c["token_budget_ceiling"] <= 0: errs.append(f"{cid}: invalid token_budget_ceiling")
    return len(errs) == 0, errs

SNAPSHOT_PY = r"""
import json, sqlite3, sys, time
conn = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True); conn.row_factory = sqlite3.Row
now = int(time.time()); cut = now - int(sys.argv[2]) * 86400
nts = lambda v: (float(v)/1000.0 if float(v)>1e10 else float(v)) if v else 0.0
q = lambda sql, p=(): [dict(r) for r in conn.execute(sql, p).fetchall()]
print(json.dumps({"now": now, "rules": q("SELECT id,text,scope,code,check_cmd,when_json,exposures,acks,verifier_kind FROM rules WHERE active=1"), "reqs": [r for r in q("SELECT id,at,node,text,context,status FROM requests") if nts(r["at"]) >= cut], "tasks": [r for r in q("SELECT id,request_id,project,title,status,outcome,at,completed_at,mode FROM tasks") if nts(r["at"]) >= cut], "owner_logs": q("SELECT id,at,task_id,request_id,text FROM log WHERE who IN ('owner','owner via Safari (browser)','owner via mac') AND (CASE WHEN at>10000000000 THEN at/1000.0 ELSE at END)>=?", (cut,)), "ckpt_events": q("SELECT at,text FROM log WHERE (CASE WHEN at>10000000000 THEN at/1000.0 ELSE at END)>=? AND (text LIKE '%commit_reminder%' OR text LIKE '%Checkpoint reminder%' OR text LIKE '%uncommitted files%')", (cut,))}))
"""

def load_snapshot(db: str, days: int, ssh_host: str, ssh_key: str) -> dict[str, Any]:
    cmd = (["ssh", "-o", "ConnectTimeout=15"] + (["-i", os.path.expanduser(ssh_key)] if ssh_key else []) + [ssh_host, "python3", "-", db, str(days)]) if ssh_host else [sys.executable, "-", db, str(days)]
    return json.loads(subprocess.run(cmd, input=SNAPSHOT_PY, text=True, capture_output=True, check=True).stdout)

def eval_repeat_corrections(snap: dict[str, Any]) -> dict[str, Any]:
    t_req, t_id = defaultdict(list), {t["id"]: t for t in snap["tasks"]}
    for t in snap["tasks"]:
        if t.get("request_id"): t_req[t["request_id"]].append(t)
    prompts, seen = [], set()
    for r in snap["reqs"]:
        nd, txt = (r.get("node") or "").strip(), (r.get("text") or "").strip()
        if not nd.startswith(("monitor:", "worker:")) and nd not in ("direct", "continuous") and txt and not txt.startswith(AUTO_PRE):
            seen.add(r["id"]); lnk = t_req.get(r["id"], [])
            prompts.append((norm_ts(r["at"]), (lnk[0]["project"] if lnk else "").lower() or "general", txt))
    for ol in snap["owner_logs"]:
        t = t_id.get(ol.get("task_id") or 0)
        if ol.get("request_id") in seen or (t and t.get("mode") in ("direct", "worker")): continue
        txt = re.sub(r"^(?:>\s*Follow up on [^\n]*\n+)+", "", (ol.get("text") or "").strip())
        if len(txt) >= 4 and not txt.startswith(AUTO_PRE): prompts.append((norm_ts(ol["at"]), (t["project"] if t else "").lower() or "general", txt))
    prompts.sort(key=lambda x: x[0])
    hist, cues_c, tops_c, exp_n, top_n, comb_n = Counter(), Counter(), Counter(), 0, 0, 0
    comp_rx = re.compile(r"\b(why|fix|bug|broken|still|again|not working|doesn't|don't|cannot|can't|stop|wrong|missing|fail|error|issue|problem|clutter|lag|crash)\b|\?", re.I)
    for _, proj, txt in prompts:
        cs = [nm for rx, nm in REPEAT_RX if rx.search(txt)]; ts = [tn for tn, rx in TOPICS if rx.search(txt)]; it = False
        if (comp_rx.search(txt) or cs) and ts:
            for tp in ts:
                if hist[(proj, tp)] >= 1: it = True; tops_c[tp] += 1
                hist[(proj, tp)] += 1
        exp_n += bool(cs); top_n += it; comb_n += bool(cs or it); cues_c.update(cs)
    return {"total_owner_prompts": len(prompts), "explicit_repeat_rate_pct": pct(exp_n, len(prompts)), "semantic_topic_repeat_rate_pct": pct(top_n, len(prompts)), "combined_repeat_rate_pct": pct(comb_n, len(prompts)), "top_explicit_cues": cues_c.most_common(8), "top_repeated_failure_classes": tops_c.most_common(8)}

def eval_context_efficiency(t_glob: str) -> dict[str, Any]:
    files = sorted(glob.glob(t_glob), key=os.path.getmtime, reverse=True) if t_glob else []
    agg, rid_rx, sess_n, turns_n, comp_n = Counter(), re.compile(r"^- R(\d+)\b", re.M), 0, 0, 0
    for p in files:
        lines = Path(p).read_text(encoding="utf-8", errors="ignore").splitlines()
        if not any('"USER_INPUT"' in ln and "<USER_REQUEST>" in ln and "<CONTEXT_SUMMARY>" not in ln for ln in lines): continue
        sess_n += 1; prev_sig, seen_r, active_scopes = None, set(), set()
        for ln in lines:
            try: o = json.loads(ln)
            except Exception: continue
            tp, c = o.get("type", ""), str(o.get("content", ""))
            if tp == "USER_INPUT": comp_n += "<CONTEXT_SUMMARY>" in c; turns_n += "<USER_REQUEST>" in c and "<CONTEXT_SUMMARY>" not in c
            elif tp == "CHECKPOINT" and "compaction" in c.lower(): comp_n += 1
            elif tp == "SYSTEM_MESSAGE" and any(k in c for k in ("SessionStart hook", "PreInvocation hook", "PreToolUse hook", "PostToolUse hook", "Stop hook", "CONTEXT_SUMMARY")):
                b, mode, cur_t, tc = Counter(), "n", [], 0
                for rl in c.splitlines(keepends=True):
                    s = rl.strip()
                    if s.startswith(("The following", "The owner's", "Rules (cite", "Hive: ", "Hive defaults:", "PARALLEL EXECUTION", "Save durable", "Hive Knowledge", "Background owner")) or s in ("<SYSTEM_MESSAGE>", "</SYSTEM_MESSAGE>", "[Guardrails]", "[Workspace]", "[UI]", "[Workflow]"): b["boiler"] += len(rl)
                    elif s.startswith(("Open Hive Tasks", "Stop hook blocked", "Unfinished Hive Tasks")): mode = "t"; b["boiler"] += len(rl)
                    elif mode == "t" and s.startswith(("- [ ]", "- #")): cur_t.append(s); tc += len(rl)
                    else:
                        if mode == "t" and s: mode = "n"
                        if s.startswith(("System vitals", "Hive rule-capture", "Checkpoint reminder")): b["vitals"] += len(rl)
                        elif re.match(r"^- R\d+\b", s):
                            sm = re.search(r"\[(project|folder|domain|scope):([^\]]+)\]", s, re.I)
                            is_meta_irrel = bool(re.search(r"\[(?:archived|inactive|jit|guide)\]", s, re.I))
                            if sm:
                                sc = f"{sm.group(1).lower()}:{sm.group(2).strip().lower()}"
                                if not active_scopes: active_scopes.add(sc)
                                elif sc not in active_scopes: is_meta_irrel = True
                            b["irrel" if is_meta_irrel else "sig"] += len(rl)
                        else: b["sig"] += len(rl)
                if cur_t: sig = "|".join(sorted(cur_t)); b["tasks" if prev_sig == sig else "sig"] += tc; prev_sig = sig
                for m in rid_rx.finditer(c):
                    rid = m.group(1); end = c.find("\n", m.start()); lnl = (end - m.start() + 1) if end != -1 else (len(c) - m.start())
                    if rid in seen_r and b["sig"] >= lnl: b["sig"] -= lnl; b["irrel"] += lnl
                    seen_r.add(rid)
                agg.update(b)
    hc = sum(agg.values()); saved = min(hc, agg["tasks"] + agg["vitals"] + agg["irrel"] + int(0.85 * agg["boiler"]) + int(0.30 * agg["sig"]))
    return {"main_user_sessions": sess_n, "total_user_turns": turns_n, "total_compactions": comp_n, "total_hive_hook_tokens": round(hc / 4), "avg_hook_tokens_per_turn": round(hc / 4 / max(turns_n, 1), 1), "combined_ablation_savings_pct": pct(saved, hc)}

def eval_rules_and_vc(snap: dict[str, Any], repos: list[str], days: int) -> dict[str, Any]:
    rc, rexp = Counter(), Counter()
    for r in snap["rules"]:
        vk, txt = (r.get("verifier_kind") or "").strip().lower(), (r.get("text") or "").strip()
        enforced = (vk and vk not in ("rubric", "guide", "none")) or (r.get("check_cmd") or "").strip() or (r.get("code") or "").strip()
        b = "already_enforced" if enforced else ("scriptable_now" if (UI_RX.search(txt) or CODE_RX.search(txt) or HOOK_RX.search(txt)) else "non_scriptable_taste")
        rc[b] += 1; rexp[b] += int(r.get("exposures") or 0)
    t_req = defaultdict(list)
    for t in snap["tasks"]:
        if t.get("request_id"): t_req[t["request_id"]].append(t)
    hreqs = [r for r in snap["reqs"] if not (r.get("node") or "").startswith(("monitor:", "worker:")) and r.get("node") not in ("direct", "continuous")]
    clean = sum(1 for r in hreqs if t_req.get(r["id"]) and all(t["status"] == "done" and (t.get("outcome") or "").strip() for t in t_req[r["id"]]))
    lines_l, all_ts = [], []
    for rp in repos:
        if not os.path.isdir(os.path.join(rp, ".git")): continue
        for blk in subprocess.run(["git", "-C", rp, "log", f"--since={days} days ago", "--numstat", "--format=__C__%ct"], text=True, capture_output=True).stdout.split("__C__")[1:]:
            rows = blk.splitlines()
            all_ts.append(int(rows[0]))
            lines_l.append(sum((int(c[0]) if c[0].isdigit() else 0) + (int(c[1]) if c[1].isdigit() else 0) for ln in rows[1:] if len(c := ln.split("\t")) >= 3))
    all_ts.sort(); rems = [norm_ts(e["at"]) for e in snap["ckpt_events"]]
    return {"eval_3_rules": {"total_active": len(snap["rules"]), "counts": dict(rc), "exposures": dict(rexp)}, "eval_4_follow_through": {"owner_requests": len(hreqs), "clean_verified_done_pct": pct(clean, len(hreqs))}, "eval_5_vc_audit": {"total_commits": len(lines_l), "median_lines_per_commit": quantile(lines_l, 0.5), "soft_commit_reminders": len(rems), "reminders_followed_10m_pct": pct(sum(1 for ra in rems if any(ra <= ts <= ra + 600 for ts in all_ts)), len(rems))}}

def main() -> int:
    ap = argparse.ArgumentParser(description="Hive Harness Evaluation Runner")
    ap.add_argument("--check-suite", action="store_true"); ap.add_argument("--suite-path", default=str(DEFAULT_SUITE))
    ap.add_argument("--db", default=os.environ.get("HIVE_DB_PATH", str(Path.home() / ".config/hive/hive.db")))
    ap.add_argument("--ssh-host", default=os.environ.get("HIVE_SSH_HOST", "")); ap.add_argument("--ssh-key", default=os.environ.get("HIVE_SSH_KEY", ""))
    ap.add_argument("--repos", default=os.environ.get("HIVE_EVAL_REPOS", str(ROOT)))
    ap.add_argument("--transcripts-glob", default=os.environ.get("HIVE_TRANSCRIPTS_GLOB", DEFAULT_TRANSCRIPTS))
    ap.add_argument("--out-dir", default=os.environ.get("HIVE_EVAL_OUT_DIR", str(DEFAULT_OUT))); ap.add_argument("--days", type=int, default=14)
    args = ap.parse_args()
    ok, errs = validate_eval_suite(Path(args.suite_path))
    if args.check_suite:
        if not ok: print("FAIL: " + "; ".join(errs), file=sys.stderr); return 1
        print(f"PASS: {len(json.loads(Path(args.suite_path).read_text())['cases'])} sanitized regression cases verified in {args.suite_path}")
        return 0
    snap = load_snapshot(args.db, args.days, args.ssh_host, args.ssh_key)
    rep = {"generated_at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"), "eval_1": eval_repeat_corrections(snap), "eval_2": eval_context_efficiency(args.transcripts_glob), **eval_rules_and_vc(snap, [r.strip() for r in args.repos.split(",") if r.strip()], args.days)}
    out_dir = Path(args.out_dir); out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / "harness_evals_baseline.json"; out.write_text(json.dumps(rep, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"status": "ok", "baseline_path": str(out)})); return 0

if __name__ == "__main__":
    raise SystemExit(main())
