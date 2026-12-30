//! Unified Codex/Claude/Antigravity subprocess runner, stream parser, and worker turn execution.

mod env;
mod plan;
mod plan_parse;
mod stream;
mod stream_agy;
mod stream_providers;
mod worker_cmd;
mod worker_prompt;
mod worker_stream;
mod worker_turn;

pub(crate) use env::unique_tag;
pub use env::{
    agy_env, base_cmd, build_env_for_host, compute_build_env, find_sccache_in,
    worker_hook_settings, BuildEnvConfig, DEFAULT_SCCACHE_CACHE_SIZE, DEFAULT_SHARED_SCCACHE_DIR,
};
pub(super) use plan::agy_model_args;
pub use plan::{plan, PlanOpts};
pub use plan_parse::{parse_agy_plan, parse_claude_plan, parse_json_text};
pub use stream::{Ev, StreamParser};
pub(crate) use worker_prompt::WORKER_TASK_GROUNDING_NOTE;

#[cfg(test)]
use super::{Engine, Hive};
#[cfg(test)]
use crate::args;
#[cfg(test)]
use hive_protocol::str_val as s;
#[cfg(test)]
use plan::extract_attachment_paths;
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use worker_stream::merge_end_turn;

#[cfg(test)]
#[path = "tests_runner.rs"]
mod plan_parse_tests;
