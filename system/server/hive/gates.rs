//! Completion verification gates, TurnEvidence tracking, prompt instruction assembly, and post-turn recovery.

mod after_turn;
mod browser_autonomy;
mod checkpoint;
mod completion;
mod evidence;
mod instructions;
mod instructions_context;
mod outcome_refs;
mod outcome_rules;
mod prompt_parsing;
mod turn_recovery;

pub(super) use prompt_parsing::{
    extract_owner_prompt_body, extract_substantive_owner_prompt, is_bg_service_task,
    is_owner_followup_turn,
};

#[cfg(test)]
pub(super) use prompt_parsing::gate_completion;
#[cfg(test)]
use super::{Hive, TurnEvidence};
#[cfg(test)]
use crate::{args, db::now, ops};
#[cfg(test)]
use hive_protocol::str_val as s;
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use std::process::Command;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
#[path = "tests_gates.rs"]
mod hygiene_and_dependency_tests;

#[cfg(test)]
mod tests;
