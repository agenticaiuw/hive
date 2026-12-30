//! Scheduler task lifecycle: subagent cascade, node handoff, pause/resume/drop, finish and end_task.

mod dedup;
mod end_task;
mod finish;
mod finish_done;
mod halt;
mod handoff;
mod parity;
mod pools;
mod recovery;
mod resume;
mod subagents;
mod yield_wake;

#[cfg(test)]
mod tests;

pub(crate) use dedup::titles_near_duplicate;
pub(crate) use pools::SubagentPoolCounts;
