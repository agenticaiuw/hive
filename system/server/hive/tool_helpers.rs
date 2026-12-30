//! Owner-prompt task quote grounding, server-side outcome image auto-upload, checklist closure, and subagent helpers.
mod checklist_close;
mod coverage_gates;
mod footprints;
mod handoff_manage;
mod image_upload;
mod outcome_preserve;
mod quotes;
mod rules_and_pause;
mod spawn_subagent;
#[cfg(test)]
mod tests;
