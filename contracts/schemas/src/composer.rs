//! Unified inline-quote composer DTOs matching `product-design/app/src/lib/types/composer.ts`.

use crate::dto_struct;
use crate::ts_emit::{TsDecl, TsField, TsVariant};
use serde::{Deserialize, Serialize};

/// Discriminator for inline quote chips embedded in the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InlineQuoteKindDto {
    Image,
    Task,
    Decision,
    Text,
    FileLine,
    Element,
    LocalFile,
}

impl InlineQuoteKindDto {
    pub const ALL: &'static [Self] = &[
        Self::Image,
        Self::Task,
        Self::Decision,
        Self::Text,
        Self::FileLine,
        Self::Element,
        Self::LocalFile,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Task => "task",
            Self::Decision => "decision",
            Self::Text => "text",
            Self::FileLine => "file-line",
            Self::Element => "element",
            Self::LocalFile => "local-file",
        }
    }
}

dto_struct! {
    pub struct InlineQuoteDto("Inline quote chip payload embedded in composer drafts and prompts.") {
        id: String => "string",
        kind: InlineQuoteKindDto => "InlineQuoteKindDto",
        label: String => "string",
        text?: String => "string",
        src?: String => "string",
        task_id as "taskId"?: i64 => "number",
        path?: String => "string",
        line?: u64 => "number",
        selector?: String => "string",
        file_size as "fileSize"?: u64 => "number",
        local_path_ref as "localPathRef"?: bool => "boolean",
    }
}

/// Destination scope for a composer submission or draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ComposerTargetDto {
    Home,
    Project {
        slug: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
    },
    Task {
        #[serde(rename = "taskId")]
        task_id: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    Decision {
        #[serde(rename = "taskId")]
        task_id: i64,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    Subagent {
        #[serde(rename = "subagentId")]
        subagent_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
}

dto_struct! {
    pub struct ComposerDraftDto("Persisted composer draft with rich HTML and inline quote payloads.") {
        html: String => "string",
        quotes: Vec<InlineQuoteDto> => "InlineQuoteDto[]",
        target?: ComposerTargetDto => "ComposerTargetDto",
    }
}

pub fn ts_decls() -> Vec<TsDecl> {
    const TARGET_VARIANTS: &[TsVariant] = &[
        TsVariant { fields: &[TsField::req("kind", "'home'")] },
        TsVariant { fields: &[TsField::req("kind", "'project'"), TsField::req("slug", "string"), TsField::opt("folder", "string")] },
        TsVariant { fields: &[TsField::req("kind", "'task'"), TsField::req("taskId", "number"), TsField::opt("title", "string"), TsField::opt("project", "string")] },
        TsVariant { fields: &[TsField::req("kind", "'decision'"), TsField::req("taskId", "number"), TsField::req("question", "string"), TsField::opt("project", "string")] },
        TsVariant { fields: &[TsField::req("kind", "'subagent'"), TsField::req("subagentId", "string"), TsField::req("name", "string"), TsField::opt("project", "string")] },
    ];
    vec![
        TsDecl::StringUnion {
            name: "InlineQuoteKindDto",
            doc: "Inline quote chip kind inside the unified composer.",
            variants: &["image", "task", "decision", "text", "file-line", "element", "local-file"],
        },
        InlineQuoteDto::ts_decl(),
        TsDecl::TaggedUnion { name: "ComposerTargetDto", doc: "Target scope for a unified composer submission or draft.", variants: TARGET_VARIANTS },
        ComposerDraftDto::ts_decl(),
    ]
}
