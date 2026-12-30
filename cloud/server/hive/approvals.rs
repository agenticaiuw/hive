//! Owner approval gates, always-allow policies, and structured clarification trajectories.

mod clarify_answer;
mod clarify_schema;
mod decide;
mod policies;
mod resolve;
mod store;
#[cfg(test)]
mod tests;

pub use clarify_answer::{answer_clarification, answer_clarification_with_delivery};
pub use clarify_schema::{
    batch_open_non_blocking_followups, normalize_clarify_fields, open_clarify_for,
    resolve_open_clarifications, save_clarification, save_clarification_with_fields,
    save_followup_clarification,
};
pub use decide::{
    consume_approval, decide_approval, infer_needs_kind, is_needs_error_row, row_needs_kind,
};
pub use policies::{
    approval_policies, autonomy_mode, has_pending_approval, is_always_allowed,
    recent_decided_approval, set_approval_policy, set_autonomy_mode, ASK_FIRST,
};
pub use resolve::{
    auto_resolve_satisfied_approvals, clear_session_waiting_on_approval, expire_takeover_approvals,
    resolve_matching_approvals,
};
pub use store::{
    create_approval, create_approval_full, create_approval_with_context, create_approval_with_html,
    get_approval, list_approvals, request_external_approval,
};
