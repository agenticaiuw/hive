//! Calm Apple-Calendar + Things-3 Life Planner Staging Studio:
//! Two-rhythm model (high-level Next Few Days horizon + single-day Night-Before Tomorrow schedule),
//! >=85% canvas-to-chrome ratio, 1 compact toolbar, 1 sole honey CTA, bidirectional Block <-> Reminders links,
//! read-first inspector with inline agent steering, and closed-loop Check-In.
use crate::{db::{life_coach_ext, life_os}, hive::Hive};
use serde_json::json;

const PLANNER_HTML: &str = include_str!("../../../product-design/web/planner.html");

pub fn snapshot(hive: &Hive) -> serde_json::Value {
    let goals = hive.db.all("select id,title from objects where kind='life_goal' and status not in ('deleted','archived') order by updated desc, id desc limit 80", &[]);
    let os_snap = life_os::snapshot(hive);
    json!({
        "lp": life_os::planner_state(hive),
        "proofs": life_os::passive_proofs(hive),
        "goals": goals,
        "goals_report": life_coach_ext::goals_mastery_report(hive),
        "opportunities": os_snap["opportunities"],
        "coach_workspace": life_coach_ext::coach_workspace_override(hive),
        "coach_prompt": life_coach_ext::active_coach_prompt(hive)
    })
}

pub fn render_html(hive: &Hive, section: &str) -> String {
    let mut payload = snapshot(hive);
    payload["section"] = json!(if section.is_empty() { "calendar" } else { section });
    let safe_json = payload.to_string().replace("</", "<\\/");
    if let Some((_tid, task_html)) = life_coach_ext::canonical_coach_task_view(hive) {
        let injected = if task_html.contains("/*planner*/{}") {
            task_html.replace("/*planner*/{}", &safe_json)
        } else {
            format!("<script>window.__HIVE_LIFE_SNAPSHOT__={safe_json};</script>\n{task_html}")
        };
        let latch = "<button type=\"button\" onclick=\"window.hive&&window.hive.action({direct:true,kind:'coach_reset_workspace'})\" style=\"position:fixed;right:10px;bottom:10px;z-index:9999;padding:5px 10px;border-radius:8px;border:1px solid #3f3932;background:#191714;color:#aaa193;font:500 11px/1 system-ui,sans-serif;cursor:pointer\">Reset to default template</button>";
        return format!("{injected}\n{latch}");
    }
    let html = PLANNER_HTML.replace("/*planner*/{}", &safe_json);
    life_coach_ext::apply_workspace_override(html, &payload["coach_workspace"])
}
