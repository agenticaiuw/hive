//! Scheduler agent dispatch, follow-up resolution and owner message queue delivery.

mod config;
mod deliver;
mod deliver_agent;
mod followup;
mod queue;
mod start;
mod steer;
mod timezone;

#[cfg(test)]
mod tests;

pub(crate) use timezone::format_owner_device_clock_at;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    Delivered,
    Steered,
    Deferred,
    Deduped,
}

#[derive(Clone, Copy, Default)]
pub(super) struct DispatchOpts<'a> {
    pub(super) desktop_delivered: bool,
    pub(super) skip_dedup: bool,
    pub(super) existing_msg_ids: &'a [i64],
    pub(super) send_now: bool,
    pub(super) skip_owner_log: bool,
    pub(super) urgent_banner: bool,
}
