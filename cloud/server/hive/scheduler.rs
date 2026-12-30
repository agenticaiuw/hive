//! Task & request scheduling, direct/external session lifecycle, and message routing.

mod deps;
mod direct_session;
mod loops;
mod orphan;
mod reconcile;
mod routing;
mod schedule;
mod stale;
mod task_create;
mod tick;

#[cfg(test)]
mod tests;

pub(crate) const MAX_CONCURRENT_WRITERS: i64 = 3;
pub(crate) const MAX_CONCURRENT_READERS: i64 = 3;
pub(crate) const MAX_SESSION_SUBAGENTS: i64 = 12;
