//! Canonical cross-team wire DTOs and deterministic TypeScript contract emitter (`hive-contracts`).
//! Zero dependencies on `system/`, `harness/`, or `apps/`.

mod macros;

pub mod composer;
pub mod inspector;
pub mod models;
pub mod settings;
pub mod ts_emit;

pub use composer::{ComposerDraftDto, ComposerTargetDto, InlineQuoteDto, InlineQuoteKindDto};
pub use inspector::{
    ApprovalPolicyDto, BoolOrInt, DryRunResultDto, GlassBoxInspectorPayloadDto,
    InspectorAutonomyDto, InspectorContextBriefDto, InspectorFallbackDto, InspectorGuardDto,
    InspectorQuotasDto, InspectorRoutingDto, InspectorTokenUsageDto, ProviderQuotaSummaryDto,
    RuleDto, RuleProposalDto, RuleProposalOriginDto,
};
pub use models::{
    ApprovalCardDto, ClarifyChoiceDto, ClarifyOptionDto, IdValue, ProjectDto, StringOrList,
    SubagentDto, TaskClarifyDto, TaskDto, TaskStatus, TimelineEventDto, TimelinePromptTaskDto,
    TraceSummaryDto,
};
pub use settings::{
    MdmCommandDto, MdmConfigDto, MdmCrxInfoDto, MdmDeviceDto, MdmStatusDto, SantaEventDto,
    SantaRuleDto, SettingControlDto, SettingOptionDto,
};
pub use ts_emit::{all_declarations, first_diff_summary, render_ts, TsDecl, TsField, TsVariant};

#[cfg(test)]
mod roundtrip_tests;

#[cfg(test)]
pub(crate) fn assert_roundtrip_and_ts_keys<T>(dto: &T, ts_name: &str)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let encoded = serde_json::to_string(dto).expect("serialize dto");
    let decoded: T = serde_json::from_str(&encoded).expect("deserialize dto");
    assert_eq!(&decoded, dto, "roundtrip mismatch for {ts_name}");

    let val = serde_json::to_value(dto).expect("to_value");
    let actual_keys: std::collections::BTreeSet<&str> =
        val.as_object().expect("JSON object").keys().map(String::as_str).collect();
    let decls = all_declarations();
    let fields = decls
        .iter()
        .find(|d| d.name() == ts_name)
        .and_then(TsDecl::interface_fields)
        .unwrap_or_else(|| panic!("missing Interface TsDecl for {ts_name}"));
    let ts_keys: std::collections::BTreeSet<&str> = fields.iter().map(|f| f.name).collect();
    assert_eq!(actual_keys, ts_keys, "JSON keys vs TsDecl fields mismatch for {ts_name}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn ts_codegen_is_deterministic_sorted_and_matches_committed_file() {
        let first = render_ts();
        assert_eq!(first, render_ts(), "render_ts must be byte-for-byte deterministic");

        let decls = all_declarations();
        let names: Vec<&str> = decls.iter().map(TsDecl::name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "declarations must be sorted alphabetically");
        let unique: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(unique.len(), names.len(), "declaration names must be unique");

        for required in [
            "TaskStatus", "TaskDto", "ProjectDto", "SubagentDto", "TimelineEventDto",
            "RuleDto", "ApprovalCardDto", "SettingControlDto", "MdmStatusDto",
            "InlineQuoteDto", "ComposerTargetDto", "ComposerDraftDto",
            "RuleProposalDto", "DryRunResultDto", "GlassBoxInspectorPayloadDto",
        ] {
            assert!(unique.contains(required), "missing required TS contract {required}");
        }
        assert!(first_diff_summary(&first, &first).is_none());
        assert!(first_diff_summary("a\nb\n", "a\nc\n").unwrap().contains("line 2"));

        let target = {
            let rel = Path::new("../../apps/ui/src/lib/contracts/generated.ts");
            if rel.exists() {
                rel.to_path_buf()
            } else {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(Path::parent)
                    .expect("workspace root")
                    .join("apps/ui/src/lib/contracts/generated.ts")
            }
        };
        let committed = std::fs::read_to_string(&target)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", target.display()));
        assert_eq!(committed, first, "generated.ts drifted: {:?}", first_diff_summary(&first, &committed));
    }
}
