//! Early context-window rollover thresholds and structured rollover handoff prompts.
use super::super::{router, Hive};
use hive_protocol::{short, str_val as s};

/// Early-rollover thresholds (~45–55% context window, capped at 220k tokens to prevent multi-million-token bloat).
pub const EARLY_ROLLOVER_TOKEN_CEILING: u64 = 220_000;
pub const EARLY_ROLLOVER_RATIO_BASE_PCT: u64 = 55;
pub const EARLY_ROLLOVER_RATIO_MID_PCT: u64 = 50;
pub const EARLY_ROLLOVER_RATIO_LONG_PCT: u64 = 45;
pub const EARLY_ROLLOVER_MID_TURNS: u32 = 6;
pub const EARLY_ROLLOVER_LONG_TURNS: u32 = 12;
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 400_000;

pub fn rollover_ratio_pct(turn_count: u32) -> u64 {
    if turn_count >= EARLY_ROLLOVER_LONG_TURNS {
        EARLY_ROLLOVER_RATIO_LONG_PCT
    } else if turn_count >= EARLY_ROLLOVER_MID_TURNS {
        EARLY_ROLLOVER_RATIO_MID_PCT
    } else {
        EARLY_ROLLOVER_RATIO_BASE_PCT
    }
}

pub fn rollover_token_threshold(context_window: u64, turn_count: u32) -> u64 {
    if context_window == 0 {
        EARLY_ROLLOVER_TOKEN_CEILING
    } else {
        (context_window.saturating_mul(rollover_ratio_pct(turn_count)) / 100).clamp(1, EARLY_ROLLOVER_TOKEN_CEILING)
    }
}

pub fn default_context_window_tokens(provider: &str, model: &str) -> u64 {
    let (prov, low) = (provider.trim().to_ascii_lowercase(), model.trim().to_ascii_lowercase());
    if low.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "1m") { return 1_000_000; }
    if prov == "antigravity" || low.contains("gemini") { return if router::is_antigravity_third_party_model(&low) { 200_000 } else { 1_000_000 }; }
    if prov == "claude" || ["claude", "opus", "sonnet", "haiku"].iter().any(|k| low.contains(k)) { return 200_000; }
    if prov == "codex" || low.contains("gpt") || low.contains("codex") { 400_000 } else { DEFAULT_CONTEXT_WINDOW_TOKENS }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloverDecision {
    pub should_rollover: bool,
    pub input_tokens: u64,
    pub context_window: u64,
    pub threshold_tokens: u64,
    pub utilization_pct: u64,
    pub target_ratio_pct: u64,
    pub turn_count: u32,
    pub reason: &'static str,
}

pub fn evaluate_context_rollover(input_tokens: u64, context_window: u64, turn_count: u32) -> RolloverDecision {
    let (target_ratio_pct, threshold_tokens) = (rollover_ratio_pct(turn_count), rollover_token_threshold(context_window, turn_count));
    let utilization_pct = if context_window > 0 { input_tokens.saturating_mul(100) / context_window } else { 0 };
    let should_rollover = input_tokens > 0 && input_tokens >= threshold_tokens;
    let reason = if !should_rollover { "within context budget" } else if context_window == 0 || context_window.saturating_mul(target_ratio_pct) / 100 > EARLY_ROLLOVER_TOKEN_CEILING { "hit early-rollover token ceiling (220k)" } else { "reached context window rollover ratio" };
    RolloverDecision { should_rollover, input_tokens, context_window, threshold_tokens, utilization_pct, target_ratio_pct, turn_count, reason }
}

pub fn should_rollover_context(input_tokens: u64, context_window: u64, turn_count: u32) -> bool {
    evaluate_context_rollover(input_tokens, context_window, turn_count).should_rollover
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloverHandoffState {
    pub task_id: i64,
    pub task_title: String,
    pub decision: RolloverDecision,
    pub completed_checklist: Vec<String>,
    pub open_checklist: Vec<String>,
    pub active_subagents: Vec<String>,
    pub recent_handoffs: Vec<String>,
    pub modified_files: Vec<String>,
}

pub fn capture_rollover_handoff_state(hive: &Hive, agent: i64, task_id: i64, decision: RolloverDecision, modified_files: Vec<String>) -> RolloverHandoffState {
    let task_title = (task_id > 0).then(|| hive.db.get("select title from tasks where id=?", crate::args!(task_id)).map(|r| s(&r["title"]))).flatten().unwrap_or_default();
    let (mut completed_checklist, mut open_checklist) = (Vec::new(), Vec::new());
    if agent > 0 {
        for r in hive.db.all("select id, status, title from tasks where agent_id=? and mode='checklist' and status!='dropped' order by id asc limit 24", crate::args!(agent)) {
            let (id, st, ttl) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), short(s(&r["title"]).trim(), 80));
            if id > 0 && !ttl.is_empty() { if st == "done" { completed_checklist.push(format!("#{id} {ttl}")); } else { open_checklist.push(format!("#{id} [{st}] {ttl}")); } }
        }
    }
    let active_subagents = if agent > 0 { hive.session_active_subagents(agent, task_id).into_iter().filter_map(|sub| { let (id, ttl) = (sub["id"].as_i64().unwrap_or(0), short(s(&sub["title"]).trim(), 72)); (id > 0 && !ttl.is_empty()).then(|| format!("#{id} [{}] {ttl}", s(&sub["status"]))) }).take(8).collect() } else { Vec::new() };
    let mut hf_rows = hive.db.all("select from_task, kind, text from messages where kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by seen asc, id desc limit 10", crate::args!(task_id, agent));
    hf_rows.reverse();
    let recent_handoffs = hf_rows.into_iter().filter_map(|m| { let txt = short(s(&m["text"]).trim(), 320); (!txt.is_empty()).then(|| format!("[{} from #{}] {txt}", s(&m["kind"]), m["from_task"])) }).collect();
    RolloverHandoffState { task_id, task_title, decision, completed_checklist, open_checklist, active_subagents, recent_handoffs, modified_files }
}

pub fn build_rollover_handoff_prompt(state: &RolloverHandoffState) -> String {
    let d = &state.decision;
    let win = if d.context_window > 0 { format!("{}% of {}k window, ", d.utilization_pct, d.context_window / 1000) } else { String::new() };
    let mut out = format!("Context rolled over cleanly to a fresh thread at {}k tokens (threshold {}k, {win}turn {}; {}). Continue from preserved structured state without duplicating completed deliverables.", d.input_tokens / 1000, d.threshold_tokens / 1000, d.turn_count, d.reason);
    if state.task_id > 0 || !state.task_title.trim().is_empty() { out.push_str(&format!("\n- Active task: #{} {}", state.task_id, short(state.task_title.trim(), 96))); }
    for (lbl, items, lim, sep) in [("Completed checklist items (do NOT redo)", &state.completed_checklist, 12usize, "; "), ("Remaining open checklist items", &state.open_checklist, 12, "; "), ("Active/queued subagents (do NOT duplicate)", &state.active_subagents, 8, "; "), ("Modified files in progress", &state.modified_files, 16, ", ")] {
        if !items.is_empty() { out.push_str(&format!("\n- {lbl}: {}", items.iter().take(lim).cloned().collect::<Vec<_>>().join(sep))); }
    }
    if !state.recent_handoffs.is_empty() { out.push_str("\n- Preserved handoffs:"); for h in state.recent_handoffs.iter().take(8) { out.push_str(&format!("\n  - {}", short(h.trim(), 320))); } }
    out
}
