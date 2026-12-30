//! Pure project slug & path normalization helpers.
use hive_protocol::{short, str_val as s};
use serde_json::Value;

pub fn is_named_project(slug: &str) -> bool {
    let trimmed = slug.trim();
    !trimmed.is_empty()
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "general" | "_general" | "scratch"
        )
}

fn norm_path(raw: &str) -> String {
    let t = raw.trim();
    if t.len() > 1 {
        t.trim_end_matches('/').to_string()
    } else {
        t.to_string()
    }
}

/// Resolves a raw project string (slug, title, or folder path) against a project list.
pub fn canonical_project_slug_from_list(raw: &str, projects: &[Value]) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let low = trimmed.to_ascii_lowercase();
    let np = norm_path(trimmed).to_ascii_lowercase();
    for p in projects {
        let slug = s(&p["slug"]).trim().to_string();
        if slug.is_empty() {
            continue;
        }
        if slug.to_ascii_lowercase() == low {
            return slug;
        }
        let title = s(&p["title"]).trim().to_string();
        if !title.is_empty() && title.to_ascii_lowercase() == low {
            return slug;
        }
        let path = norm_path(&s(&p["path"]));
        if !path.is_empty() && path.to_ascii_lowercase() == np {
            return slug;
        }
    }
    trimmed.to_string()
}

pub fn folder_basename(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn sanitize_project_slug(raw: &str) -> String {
    let c = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' { ch } else { '-' })
        .collect::<String>();
    short(&c.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-"), 64)
}
