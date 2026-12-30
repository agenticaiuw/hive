//! Exhaustive serde round-trip and TS key-parity tests for models, settings, and inspector DTOs.

use crate::*;
use serde_json::{json, Map};
use std::collections::BTreeMap;

#[test]
fn task_status_composer_and_nullable_payloads_roundtrip() {
    let serialized: Vec<String> = TaskStatus::ALL
        .iter()
        .map(|st| serde_json::to_value(st).unwrap().as_str().unwrap().to_string())
        .collect();
    let expected: Vec<String> = TaskStatus::ALL.iter().map(|st| st.as_str().to_string()).collect();
    assert_eq!(serialized, expected);
    assert_eq!(expected, vec!["open", "working", "needs", "idle", "queued", "waiting_on", "done", "dropped"]);
    for st in TaskStatus::ALL {
        assert_eq!(serde_json::from_str::<TaskStatus>(&serde_json::to_string(st).unwrap()).unwrap(), *st);
    }

    for kind in InlineQuoteKindDto::ALL {
        assert_eq!(serde_json::to_value(kind).unwrap().as_str(), Some(kind.as_str()));
    }
    let quote = InlineQuoteDto {
        id: "q-1".into(), kind: InlineQuoteKindDto::FileLine, label: "src/lib.rs:12".into(),
        text: Some("pub fn render_ts()".into()), src: Some("/api/files/1-preview.png".into()),
        task_id: Some(42), path: Some("src/lib.rs".into()), line: Some(12),
        selector: Some("#main".into()), file_size: Some(2048), local_path_ref: Some(true),
    };
    assert_roundtrip_and_ts_keys(&quote, "InlineQuoteDto");

    let targets = [
        ComposerTargetDto::Home,
        ComposerTargetDto::Project { slug: "demo-app".into(), folder: Some("/Users/you/demo-app".into()) },
        ComposerTargetDto::Task { task_id: 42, title: Some("Fix".into()), project: Some("demo-app".into()) },
        ComposerTargetDto::Decision { task_id: 42, question: "Ship?".into(), project: Some("demo-app".into()) },
        ComposerTargetDto::Subagent { subagent_id: "sub-1".into(), name: "worker".into(), project: Some("demo-app".into()) },
    ];
    for target in &targets {
        let parsed: ComposerTargetDto = serde_json::from_str(&serde_json::to_string(target).unwrap()).unwrap();
        assert_eq!(&parsed, target);
    }
    let task_val = serde_json::to_value(&targets[2]).unwrap();
    assert_eq!((&task_val["kind"], &task_val["taskId"]), (&json!("task"), &json!(42)));

    let draft = ComposerDraftDto { html: "<p>Check</p>".into(), quotes: vec![quote], target: Some(targets[1].clone()) };
    assert_roundtrip_and_ts_keys(&draft, "ComposerDraftDto");

    let minimal_task: TaskDto = serde_json::from_value(json!({"id": 1, "title": "Min", "status": "waiting_on", "clarify": null, "follow_up": null})).unwrap();
    assert_eq!((minimal_task.status, minimal_task.clarify.is_none()), (TaskStatus::WaitingOn, true));
    let minimal_draft: ComposerDraftDto = serde_json::from_value(json!({"html": "", "quotes": []})).unwrap();
    assert!(minimal_draft.target.is_none());
    let dry: DryRunResultDto = serde_json::from_value(json!({"clean": false, "check_cmd_passed": null})).unwrap();
    assert_eq!(dry.check_cmd_passed, None);
    let rule: RuleDto = serde_json::from_value(json!({"id": 5, "text": "Stay pure", "active": 1})).unwrap();
    assert_eq!(rule.active, Some(BoolOrInt::Int(1)));
}

#[test]
fn core_models_roundtrip_and_match_ts_schema() {
    let mut field_map = Map::new();
    field_map.insert("id".into(), json!("mode"));
    let clarify_opt = ClarifyOptionDto {
        label: "Proceed".into(), value: Some("proceed".into()),
        recommended: Some(true), detail: Some("Run checks".into()),
    };
    assert_roundtrip_and_ts_keys(&clarify_opt, "ClarifyOptionDto");

    let clarify = TaskClarifyDto {
        id: Some(IdValue::Num(7)), question: Some("Which branch?".into()),
        why: Some("Multiple remotes exist".into()),
        options: Some(vec![ClarifyChoiceDto::Text("main".into()), ClarifyChoiceDto::Option(clarify_opt)]),
        fields: Some(vec![field_map]), non_blocking: Some(false),
    };
    assert_roundtrip_and_ts_keys(&clarify, "TaskClarifyDto");

    let task = TaskDto {
        id: 42, title: "Ship schema crate".into(), session_title: Some("Sprint".into()),
        project: Some("demo-app".into()), status: TaskStatus::Working, quote: Some("Add DTOs".into()),
        outcome: Some("Added".into()), outcome_html: Some("<p>Added</p>".into()),
        outcome_diff: Some("--- a/x\n+++ b/x\n".into()), progress: Some("Testing".into()),
        why: Some("Review".into()), need: Some("Confirm".into()), needs_kind: Some("clarify".into()),
        needs_is_error: Some(false), human_required: Some(false), has_pending_approval: Some(false),
        assignee: Some("agent".into()), mode: Some("checklist".into()), agent_id: Some(3),
        agent_name: Some("worker-1".into()), agent_role: Some("lead".into()),
        parent_task_id: Some(10), request_id: Some(99), device: Some("mac".into()),
        nodes: Some(StringOrList::List(vec!["mac".into(), "linux".into()])),
        execution_target: Some("local".into()), at: Some(1_700_000_000_000),
        started_at: Some(1_700_000_001_000), completed_at: Some(1_700_000_009_000),
        updated: Some(1_700_000_009_500), outcome_at: Some(1_700_000_009_000),
        reviewed_at: Some(0), active_ms: Some(8_000), is_subagent: Some(false),
        is_session_root: Some(false), is_system_service: Some(false),
        subagent_owner_waiting_count: Some(0), pinned: Some(true),
        clarify: Some(clarify.clone()), follow_up: Some(clarify),
    };
    assert_roundtrip_and_ts_keys(&task, "TaskDto");

    let project = ProjectDto {
        slug: "demo-app".into(), name: Some("Demo App".into()), title: Some("Demo App".into()),
        path: Some("/Users/you/demo-app".into()), vm_path: Some("/srv/demo-app".into()),
        has_folder: Some(true), status: Some("active".into()),
        default_nodes: Some(StringOrList::Single("mac".into())), branch: Some("main".into()),
        lead_agent_id: Some(1), lead_task_id: Some(10), done_count: Some(5),
        unread_done_count: Some(1), waiting_count: Some(0), subagent_owner_waiting_count: Some(0),
        last_outcome_at: Some(1_700_000_009_000), created_at: Some(1_700_000_000_000),
    };
    assert_roundtrip_and_ts_keys(&project, "ProjectDto");

    let subagent = SubagentDto {
        id: "sub-42".into(), task_id: Some(42), parent_task_id: Some(10),
        name: "schema-worker".into(), title: Some("Build schemas".into()), status: "working".into(),
        model: Some("gpt-5".into()), effort: Some("high".into()), activity: Some("Testing".into()),
        summary: Some("In progress".into()), prompt: Some("Create DTO crate".into()),
        why: Some("".into()), need: Some("".into()), needs_kind: Some("".into()),
        needs_is_error: Some(false), human_required: Some(false), has_pending_approval: Some(false),
        updated: Some(1_700_000_002_000), at: Some(1_700_000_001_000),
    };
    assert_roundtrip_and_ts_keys(&subagent, "SubagentDto");

    let tl_task = TimelinePromptTaskDto {
        id: 42, title: "Ship schema crate".into(), status: TaskStatus::Done,
        updated: Some(1_700_000_009_000), at: Some(1_700_000_000_000),
        started_at: Some(1_700_000_001_000), completed_at: Some(1_700_000_009_000),
        reviewed_at: Some(0), unread: Some(true),
        active_subagent_id: Some("sub-42".into()), active_subagent_name: Some("schema-worker".into()),
    };
    assert_roundtrip_and_ts_keys(&tl_task, "TimelinePromptTaskDto");

    let trace = TraceSummaryDto {
        steps: Some(4), subagents: Some(1), active_subagents: Some(0),
        thinking: Some(2), thinking_duration_ms: Some(1200), has_trace: Some(true),
    };
    assert_roundtrip_and_ts_keys(&trace, "TraceSummaryDto");

    let event = TimelineEventDto {
        id: "req:99".into(), at: 1_700_000_000_000, text: "Create typed contracts".into(),
        who: Some("owner".into()), sender_name: Some("Owner".into()),
        sender_project: Some("demo-app".into()), sender_task_id: Some(10),
        followup_task_id: Some(42), followup_task_title: Some("Ship schema crate".into()),
        client_msg_id: Some("msg-1".into()), attachments: Some(vec![json!({"name":"spec.png"})]),
        tasks: Some(vec![tl_task]), trace_summary: Some(trace),
    };
    assert_roundtrip_and_ts_keys(&event, "TimelineEventDto");

    let approval = ApprovalCardDto {
        id: "apr-1".into(), task_id: Some(42), task_title: Some("Ship schema crate".into()),
        agent_name: Some("worker-1".into()), project: Some("demo-app".into()),
        folder: Some("/Users/you/demo-app".into()), tool: Some("mac_shell".into()),
        action: Some("git_push".into()), summary: Some("Push verified branch".into()),
        purpose: Some("Publish".into()), detail: Some("git push origin main".into()),
        target_url: Some("https://example.com".into()), target_app: Some("Terminal".into()),
        preview_html: Some("<code>git push</code>".into()), direct_exec: Some(false),
        direct_exec_silent: Some(false), status: Some("pending".into()), at: Some(1_700_000_005_000),
    };
    assert_roundtrip_and_ts_keys(&approval, "ApprovalCardDto");
}

#[test]
fn settings_and_mdm_roundtrip_and_match_ts_schema() {
    let opt = SettingOptionDto { value: "high".into(), label: "High".into(), detail: Some("Auto".into()) };
    assert_roundtrip_and_ts_keys(&opt, "SettingOptionDto");

    let mut meta = Map::new();
    meta.insert("team_id".into(), json!("TEAM123456"));
    let setting = SettingControlDto {
        key: "autonomy_mode".into(), title: "Autonomy Level".into(), label: Some("Autonomy".into()),
        summary: Some("Controls approvals".into()), detail: Some("All sessions".into()),
        hint: Some("Default standard".into()), consequence: Some("Updates policy".into()),
        section: Some("general".into()), kind: Some("select".into()), default: Some(json!("standard")),
        current: Some(json!("high")), current_text: Some("High".into()), target_value: Some(json!("high")),
        undo_value: Some(json!("standard")), active: Some(true), button_label: Some("Set High".into()),
        options: Some(vec![opt]), meta: Some(meta), extra_json: Some("{}".into()), extra: Some(json!({})),
    };
    assert_roundtrip_and_ts_keys(&setting, "SettingControlDto");

    let cfg = MdmConfigDto {
        enabled: true, server_host: "hive.example.internal".into(), team_id: "TEAM123456".into(),
        santa_enabled: true, santa_auto_allow_generated: true, ios_supervision_enabled: false,
        browser_forcelist: true, apple_events_count: Some(6), protected_paths: Some(vec!["~/.ssh".into()]),
    };
    assert_roundtrip_and_ts_keys(&cfg, "MdmConfigDto");
    let crx = MdmCrxInfoDto { ext_id: "abcdefghijklmnopabcdefghijklmnop".into(), version: Some("1.0.0".into()), size: Some(4096) };
    assert_roundtrip_and_ts_keys(&crx, "MdmCrxInfoDto");
    let dev = MdmDeviceDto { udid: "UDID-1".into(), name: "Workstation".into(), platform: "macOS".into(), os_version: "15.2".into(), enrolled: 1, last_seen: 1_700_000_005_000 };
    assert_roundtrip_and_ts_keys(&dev, "MdmDeviceDto");
    let cmd = MdmCommandDto { id: 1, uuid: "hive-cmd-1".into(), udid: "UDID-1".into(), command_type: "InstallProfile".into(), status: "queued".into(), updated: 1_700_000_005_000 };
    assert_roundtrip_and_ts_keys(&cmd, "MdmCommandDto");
    let santa_rule = SantaRuleDto { identifier: "abc123".into(), rule_type: "CDHASH".into(), policy: "ALLOWLIST".into(), cel_expr: Some("".into()), custom_msg: Some("Approved".into()), expires_at: Some(0) };
    assert_roundtrip_and_ts_keys(&santa_rule, "SantaRuleDto");
    let santa_ev = SantaEventDto { machine_id: "machine-1".into(), kind: "EXECUTION".into(), detail: Some("allowed".into()), at: 1_700_000_005_000 };
    assert_roundtrip_and_ts_keys(&santa_ev, "SantaEventDto");

    let mdm = MdmStatusDto {
        enabled: Some(true), config: Some(cfg), crx: Some(crx), rootd_installed: Some(true),
        devices: Some(vec![dev]), commands: Some(vec![cmd]), santa_rules: Some(vec![santa_rule]),
        santa_events: Some(vec![santa_ev]), supervision_guide: Some(json!({"tier1_default": {"wipe_required": false}})),
    };
    assert_roundtrip_and_ts_keys(&mdm, "MdmStatusDto");
}

#[test]
fn rules_proposals_and_inspector_roundtrip_and_match_ts_schema() {
    let rule = RuleDto {
        id: 101, text: "Keep modules under 500 LOC".into(), scope: Some("project:demo-app".into()),
        quote: Some("split large files".into()), check_cmd: Some("cargo test".into()),
        path_glob: Some("**/*.rs".into()), enforcement_mode: Some("hard".into()),
        status: Some("active".into()), active: Some(BoolOrInt::Bool(true)), hits: Some(12),
        overrides: Some(0), exposures: Some(15), acks: Some(14), utility: Some(0.75),
        noisy: Some(false), rationale: Some("Prevent monolith drift".into()),
        origin_task_id: Some(42), at: Some(1_700_000_000_000),
    };
    assert_roundtrip_and_ts_keys(&rule, "RuleDto");

    let dry_run = DryRunResultDto {
        ok: Some(true), id: Some(201), ran_at: Some(1_700_000_001_000), mode: Some("diff_ban".into()),
        repo_path: Some("/Users/you/demo-app".into()), commits_scanned: Some(20), files_scanned: Some(120),
        path_glob_matches: Some(14), commit_hits: Some(vec![]), file_hits: Some(vec![]),
        matches: Some(vec![]), false_positive_count: Some(0), check_cmd_ran: Some(true),
        check_cmd_passed: Some(true), check_cmd_output: Some("ok".into()), clean: Some(true),
        summary: Some("Clean: 0 hits".into()), error: Some("".into()),
    };
    assert_roundtrip_and_ts_keys(&dry_run, "DryRunResultDto");
    let origin = RuleProposalOriginDto { task_id: Some(42), source: Some("bug_class".into()), context: Some("Parser regression".into()) };
    assert_roundtrip_and_ts_keys(&origin, "RuleProposalOriginDto");

    let proposal = RuleProposalDto {
        id: 201, text: "Never call unsafe_helper()".into(), scope: Some("project:demo-app".into()),
        quote: Some("avoid unsafe_helper".into()), rationale: Some("Caused panic".into()),
        failure_mode: Some("runtime crash".into()), tradeoff: Some("minor boilerplate".into()),
        check_cmd: Some("cargo test".into()), path_glob: Some("**/*.rs".into()),
        enforcement_mode: Some("hard".into()), status: Some("proposed".into()),
        at: Some(1_700_000_000_000), updated: Some(1_700_000_001_000), origin_task_id: Some(42),
        origin: Some(origin), dry_run: Some(dry_run),
    };
    assert_roundtrip_and_ts_keys(&proposal, "RuleProposalDto");

    let guard = InspectorGuardDto { id: IdValue::Str("apr-1".into()), kind: "gate".into(), status: "passed".into(), label: "diff-check".into(), detail: Some("0 violations".into()), at: Some(1_700_000_002_000) };
    assert_roundtrip_and_ts_keys(&guard, "InspectorGuardDto");
    let brief = InspectorContextBriefDto { text: Some("Brief".into()), brief: Some("Brief".into()), token_estimate: Some(320), rules_count: Some(5), memories_count: Some(3) };
    assert_roundtrip_and_ts_keys(&brief, "InspectorContextBriefDto");
    let usage = InspectorTokenUsageDto { total: 1200, input: 900, output: 300, cached: 400, active_thread: Some(650), brief_tokens: Some(320) };
    assert_roundtrip_and_ts_keys(&usage, "InspectorTokenUsageDto");
    let fallback = InspectorFallbackDto { at: Some(1_700_000_003_000), message: "Switched provider".into() };
    assert_roundtrip_and_ts_keys(&fallback, "InspectorFallbackDto");
    let quota = ProviderQuotaSummaryDto { used: Some(25.0), limit: Some(100.0), status: Some("ok".into()), label: Some("Primary".into()) };
    assert_roundtrip_and_ts_keys(&quota, "ProviderQuotaSummaryDto");
    let mut providers = BTreeMap::new();
    providers.insert("codex".into(), quota);
    let quotas = InspectorQuotasDto { providers: Some(providers) };
    assert_roundtrip_and_ts_keys(&quotas, "InspectorQuotasDto");
    let routing = InspectorRoutingDto { provider: "codex".into(), model: "gpt-5".into(), effort: Some("high".into()), reason: Some("full rigor".into()), fallbacks: Some(vec![fallback]), quotas: Some(quotas) };
    assert_roundtrip_and_ts_keys(&routing, "InspectorRoutingDto");
    let policy = ApprovalPolicyDto { tool: "mac_shell".into(), action: "git_push".into(), allow: Some(false), allowed: Some(false), label: Some("Non-force git push".into()), detail: Some("Allow regular push".into()), effect_class: Some("system_config".into()), configurable: Some(true), allow_id: Some(0) };
    assert_roundtrip_and_ts_keys(&policy, "ApprovalPolicyDto");
    let autonomy = InspectorAutonomyDto { autonomy_mode: "standard".into(), approval_policies: vec![policy] };
    assert_roundtrip_and_ts_keys(&autonomy, "InspectorAutonomyDto");

    let inspector = GlassBoxInspectorPayloadDto {
        ok: Some(true), task_id: 42, context_brief: Some(brief), token_usage: Some(usage),
        guards: vec![guard], routing, autonomy,
    };
    assert_roundtrip_and_ts_keys(&inspector, "GlassBoxInspectorPayloadDto");
}
