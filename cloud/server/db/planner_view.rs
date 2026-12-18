//! Calm Apple-Calendar + Things-3 Life Planner Staging Studio:
//! Two-rhythm model (high-level Next Few Days horizon + single-day Night-Before Tomorrow schedule),
//! >=85% canvas-to-chrome ratio, 1 compact toolbar, 1 sole honey CTA, bidirectional Block <-> Reminders links,
//! read-first inspector with inline agent steering, and closed-loop Check-In.
use crate::{db::life_os, hive::Hive};
use serde_json::json;

const PLANNER_HTML: &str = include_str!("../../../product-design/web/planner.html");

pub fn render_html(hive: &Hive) -> String {
    let init = serde_json::to_string(&json!({"lp": life_os::planner_state(hive), "proofs": life_os::passive_proofs(hive)}))
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");
    PLANNER_HTML.replace("/*planner*/{}", &init)
}
