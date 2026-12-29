# Hive Stage 1 Evals Harness

Public, zero-dependency Node.js benchmarks with **zero paid API keys** and **0-token deterministic defaults**.

## Commands

```bash
node evals/scoped-rules/run.mjs                                         # Suite 1: 0-token scaling, isolation, regression block rate
node evals/scoped-rules/run.mjs --json                                  # Suite 1 JSON report
node evals/clarification/run.mjs --dry-run                              # Suite 2: validate 10-task 50/50 fixture & zero-API-key guard
node evals/clarification/run.mjs --live --provider codex --max-tasks 10 # Optional capped subscription-CLI pilot
node product-design/verify/ui-verify.mjs --klm                          # KLM-GOMS deterministic Workspace vs Chat speedup audit
node --test .github/privacy.test.mjs                                    # Verify zero personal details across repo
```

## Subscription-Only & Quota Budget

Both runners strip `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, and `XAI_API_KEY` (`apiKeySource=none`), default to 0-token / `--dry-run`, and hard-cap `--max-tasks` at `10`.

| Eval Slice | Mode | LLM Calls | Est. Weekly Subscription Quota |
| --- | --- | ---: | --- |
| Suite 1 (`scoped-rules/run.mjs`) | Deterministic (default) | 0 | 0% |
| Suite 2 (`clarification/run.mjs`) | `--dry-run` (default) | 0 | 0% |
| KLM-GOMS (`ui-verify.mjs --klm`) | Deterministic | 0 | 0% |
| Suite 2 Pilot (`--live --max-tasks 10`) | Vanilla vs Hive (read-only) | 20 | ~2–4% of Plus/Pro weekly cap |
| Suite 1 Optional (`--llm --max-tasks 10`) | Subscription CLI spot-check | <=10 | ~2–3% of Plus/Pro weekly cap |

## Human Study Checklist (Blind Counterbalanced Pilot)

- **Cohorts:** Balanced **Developer / Contributor** + **Non-CS Control** split (`P01..Pn` anonymous IDs; never store PII).
- **Design:** Within-subject **AB/BA counterbalanced** Vanilla Chat vs Hive Workspace across **4 matched task pairs** (`ui-verify.mjs --klm`): (1) multi-block schedule edit, (2) risky outbound approval, (3) walk-away catch-up & mistake triage, (4) inline artifact controls.
- **Blinding & Metrics:** Neutral UI labels, 1 seeded mistake per triage/approval pair; record **NASA-TLX**, **UMUX-Lite**, **Mistake Catch Rate (%)**, completion time, and follow-up prompts.
