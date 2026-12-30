//! Deterministic TypeScript codegen IR and renderer for `hive-contracts`.

use std::fmt::Write as _;

const MAX_FIELD_LINE_WIDTH: usize = 100;

/// A single property in a TypeScript interface or tagged-union variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsField {
    pub name: &'static str,
    pub ty: &'static str,
    pub optional: bool,
}

impl TsField {
    pub const fn req(name: &'static str, ty: &'static str) -> Self {
        Self { name, ty, optional: false }
    }

    pub const fn opt(name: &'static str, ty: &'static str) -> Self {
        Self { name, ty, optional: true }
    }
}

/// A single object member of a discriminated TypeScript union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsVariant {
    pub fields: &'static [TsField],
}

/// A top-level TypeScript declaration emitted into `generated.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsDecl {
    Alias { name: &'static str, doc: &'static str, ty: &'static str },
    StringUnion { name: &'static str, doc: &'static str, variants: &'static [&'static str] },
    TaggedUnion { name: &'static str, doc: &'static str, variants: &'static [TsVariant] },
    Interface { name: &'static str, doc: &'static str, fields: &'static [TsField] },
}

impl TsDecl {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Alias { name, .. }
            | Self::StringUnion { name, .. }
            | Self::TaggedUnion { name, .. }
            | Self::Interface { name, .. } => name,
        }
    }

    pub fn interface_fields(&self) -> Option<&'static [TsField]> {
        match self {
            Self::Interface { fields, .. } => Some(fields),
            _ => None,
        }
    }
}

/// Collects all canonical declarations across contract modules, sorted deterministically by name.
pub fn all_declarations() -> Vec<TsDecl> {
    let mut decls = Vec::new();
    decls.extend(crate::models::ts_decls());
    decls.extend(crate::settings::ts_decls());
    decls.extend(crate::composer::ts_decls());
    decls.extend(crate::inspector::ts_decls());
    decls.sort_by_key(TsDecl::name);
    decls
}

/// Renders the complete, deterministic, sorted TypeScript contract file.
pub fn render_ts() -> String {
    let decls = all_declarations();
    let mut out = String::with_capacity(8192);
    out.push_str("// AUTO-GENERATED FILE — DO NOT EDIT DIRECTLY.\n");
    out.push_str("// Source of truth: `contracts/schemas/` (Rust crate `hive-contracts`).\n");
    out.push_str("// Regenerate: `cargo run -p hive-contracts --bin gen-ts`\n");
    out.push_str("// Verify parity: `cargo run -p hive-contracts --bin gen-ts -- --check`\n\n");

    for (idx, decl) in decls.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        match decl {
            TsDecl::Alias { name, doc, ty } => {
                write_doc(&mut out, doc);
                let _ = writeln!(out, "export type {name} = {ty};");
            }
            TsDecl::StringUnion { name, doc, variants } => {
                write_doc(&mut out, doc);
                let joined = variants.iter().map(|v| format!("'{v}'")).collect::<Vec<_>>().join(" | ");
                let _ = writeln!(out, "export type {name} = {joined};");
            }
            TsDecl::TaggedUnion { name, doc, variants } => {
                write_doc(&mut out, doc);
                let _ = writeln!(out, "export type {name} =");
                for (v_idx, variant) in variants.iter().enumerate() {
                    let members = variant.fields.iter().map(fmt_field).collect::<Vec<_>>().join("; ");
                    let suffix = if v_idx + 1 == variants.len() { ";" } else { "" };
                    let _ = writeln!(out, "  | {{ {members} }}{suffix}");
                }
            }
            TsDecl::Interface { name, doc, fields } => {
                write_doc(&mut out, doc);
                let _ = writeln!(out, "export interface {name} {{");
                write_wrapped_fields(&mut out, fields);
                out.push_str("}\n");
            }
        }
    }
    out
}

fn write_doc(out: &mut String, doc: &str) {
    if !doc.is_empty() {
        let _ = writeln!(out, "/** {doc} */");
    }
}

fn fmt_field(field: &TsField) -> String {
    let opt = if field.optional { "?" } else { "" };
    format!("{}{}: {}", field.name, opt, field.ty)
}

fn write_wrapped_fields(out: &mut String, fields: &[TsField]) {
    let mut line = String::new();
    for field in fields {
        let part = format!("{};", fmt_field(field));
        if !line.is_empty() && line.len() + 1 + part.len() > MAX_FIELD_LINE_WIDTH {
            let _ = writeln!(out, "{line}");
            line.clear();
        }
        if line.is_empty() {
            line.push_str("  ");
        } else {
            line.push(' ');
        }
        line.push_str(&part);
    }
    if !line.is_empty() {
        let _ = writeln!(out, "{line}");
    }
}

/// Produces a concise line-level diagnostic when expected and actual TS outputs differ.
pub fn first_diff_summary(expected: &str, actual: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    for i in 0..exp_lines.len().max(act_lines.len()) {
        let (e, a) = (exp_lines.get(i).copied(), act_lines.get(i).copied());
        if e != a {
            return Some(format!(
                "first mismatch at line {}:\n  expected: {}\n  actual:   {}",
                i + 1,
                e.unwrap_or("<EOF>"),
                a.unwrap_or("<EOF>"),
            ));
        }
    }
    Some(format!(
        "trailing newline or byte-length mismatch (expected {} bytes, actual {} bytes)",
        expected.len(),
        actual.len()
    ))
}
