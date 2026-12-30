//! Settings catalog, inline task setting controls, and Apple MDM / Autopilot status DTOs.

use crate::dto_struct;
use crate::ts_emit::TsDecl;
use serde_json::{Map, Value};

dto_struct! {
    pub struct SettingOptionDto("Select choice inside a setting catalog entry.") {
        value: String => "string",
        label: String => "string",
        detail?: String => "string",
    }
}

dto_struct! {
    pub struct SettingControlDto("Live settings catalog item or hydrated inline task setting control.") {
        key: String => "string",
        title: String => "string",
        label?: String => "string",
        summary?: String => "string",
        detail?: String => "string",
        hint?: String => "string",
        consequence?: String => "string",
        section?: String => "string",
        kind?: String => "string",
        default?: Value => "unknown",
        current?: Value => "unknown",
        current_text?: String => "string",
        target_value?: Value => "unknown",
        undo_value?: Value => "unknown",
        active?: bool => "boolean",
        button_label?: String => "string",
        options?: Vec<SettingOptionDto> => "SettingOptionDto[]",
        meta?: Map<String, Value> => "Record<string, unknown>",
        extra_json?: String => "string",
        extra?: Value => "unknown",
    }
}

dto_struct! {
    pub struct MdmConfigDto("Hive Autopilot / Apple MDM server configuration.") {
        enabled: bool => "boolean",
        server_host: String => "string",
        team_id: String => "string",
        santa_enabled: bool => "boolean",
        santa_auto_allow_generated: bool => "boolean",
        ios_supervision_enabled: bool => "boolean",
        browser_forcelist: bool => "boolean",
        apple_events_count?: u64 => "number",
        protected_paths?: Vec<String> => "string[]",
    }
}

dto_struct! {
    pub struct MdmCrxInfoDto("Signed CRX3 browser extension package metadata.") {
        ext_id: String => "string",
        version?: String => "string",
        size?: u64 => "number",
    }
}

dto_struct! {
    pub struct MdmDeviceDto("Enrolled Apple MDM device record.") {
        udid: String => "string",
        name: String => "string",
        platform: String => "string",
        os_version: String => "string",
        enrolled: i64 => "number",
        last_seen: i64 => "number",
    }
}

dto_struct! {
    pub struct MdmCommandDto("Queued or executed Apple MDM command record.") {
        id: i64 => "number",
        uuid: String => "string",
        udid: String => "string",
        command_type: String => "string",
        status: String => "string",
        updated: i64 => "number",
    }
}

dto_struct! {
    pub struct SantaRuleDto("North Pole Santa allow/block or CEL rule entry.") {
        identifier: String => "string",
        rule_type: String => "string",
        policy: String => "string",
        cel_expr?: String => "string",
        custom_msg?: String => "string",
        expires_at?: i64 => "number",
    }
}

dto_struct! {
    pub struct SantaEventDto("Recent Santa telemetry event entry.") {
        machine_id: String => "string",
        kind: String => "string",
        detail?: String => "string",
        at: i64 => "number",
    }
}

dto_struct! {
    pub struct MdmStatusDto("Live Autopilot / Apple MDM status payload.") {
        enabled?: bool => "boolean",
        config?: MdmConfigDto => "MdmConfigDto",
        crx?: MdmCrxInfoDto => "MdmCrxInfoDto | null",
        rootd_installed?: bool => "boolean",
        devices?: Vec<MdmDeviceDto> => "MdmDeviceDto[]",
        commands?: Vec<MdmCommandDto> => "MdmCommandDto[]",
        santa_rules?: Vec<SantaRuleDto> => "SantaRuleDto[]",
        santa_events?: Vec<SantaEventDto> => "SantaEventDto[]",
        supervision_guide?: Value => "unknown",
    }
}

pub fn ts_decls() -> Vec<TsDecl> {
    vec![
        SettingOptionDto::ts_decl(),
        SettingControlDto::ts_decl(),
        MdmConfigDto::ts_decl(),
        MdmCrxInfoDto::ts_decl(),
        MdmDeviceDto::ts_decl(),
        MdmCommandDto::ts_decl(),
        SantaRuleDto::ts_decl(),
        SantaEventDto::ts_decl(),
        MdmStatusDto::ts_decl(),
    ]
}
