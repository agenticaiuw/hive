//! Shared compact UI-tree representation, security filtering (password redaction), and formatting for desktop
//! accessibility trees (macOS AXUIElement and Windows UI Automation).

pub const MAX_ITEMS: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct UiElem {
    pub role: String,
    pub label: String,
    pub value: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub enabled: bool,
    pub actions: Vec<String>,
}

impl UiElem {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        self.role.to_lowercase().contains(query_lower)
            || self.label.to_lowercase().contains(query_lower)
            || self.value.to_lowercase().contains(query_lower)
    }
}

/// Roles that may hold passwords or secrets; callers must never read or include their value.
pub fn is_sensitive_role(role: &str, subrole: &str) -> bool {
    let r = role.to_lowercase();
    let s = subrole.to_lowercase();
    r.contains("secure") || r.contains("password") || s.contains("secure") || s.contains("password")
}

/// Collapse whitespace and truncate long labels/values so the UI tree stays compact and token-lean.
pub fn clean_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    let trimmed = out.trim_end();
    if raw.trim().chars().count() > max_chars {
        format!("{trimmed}…")
    } else {
        trimmed.to_string()
    }
}

/// Format an indexed UI element list for the agent. Indices match the caller's cached element vector.
pub fn format_tree(header: &str, elems: &[UiElem], query: &str) -> String {
    let q = query.trim().to_lowercase();
    let mut lines = Vec::new();
    let mut shown = 0usize;
    for (idx, e) in elems.iter().enumerate() {
        if !e.matches_query(&q) {
            continue;
        }
        let (cx, cy) = e.center();
        let mut line = format!("[{idx}] {}", e.role);
        if !e.label.is_empty() {
            line.push_str(&format!(" {:?}", e.label));
        }
        if !e.value.is_empty() && e.value != e.label {
            line.push_str(&format!(" value={:?}", e.value));
        }
        line.push_str(&format!(" @({cx:.0},{cy:.0})"));
        if !e.enabled {
            line.push_str(" [disabled]");
        }
        if !e.actions.is_empty() {
            line.push_str(&format!(" [{}]", e.actions.join(",")));
        }
        lines.push(line);
        shown += 1;
        if shown >= MAX_ITEMS {
            break;
        }
    }
    let summary = if q.is_empty() {
        format!("{header} — {shown} elements")
    } else {
        format!("{header} — {shown} matching {query:?} (of {} cached)", elems.len())
    };
    if lines.is_empty() {
        format!("{summary}\n(no matching elements)")
    } else {
        format!("{summary}\n{}", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(role: &str, label: &str, value: &str, actions: &[&str]) -> UiElem {
        UiElem {
            role: role.into(),
            label: label.into(),
            value: value.into(),
            x: 100.0,
            y: 40.0,
            w: 80.0,
            h: 24.0,
            enabled: true,
            actions: actions.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn formats_and_filters_tree_preserving_cache_indices() {
        let elems = vec![
            sample("button", "Back", "", &["press"]),
            sample("textfield", "Search", "hive", &["set_value"]),
            sample("button", "Send", "", &["press"]),
        ];
        let all = format_tree("App: Mail", &elems, "");
        assert!(all.contains("App: Mail — 3 elements"));
        assert!(all.contains("[0] button \"Back\" @(140,52) [press]"));
        assert!(all.contains("[1] textfield \"Search\" value=\"hive\" @(140,52) [set_value]"));

        let filtered = format_tree("App: Mail", &elems, "send");
        assert!(filtered.contains("1 matching \"send\" (of 3 cached)"));
        assert!(filtered.contains("[2] button \"Send\" @(140,52) [press]"));
        assert!(!filtered.contains("[0]"));
    }

    #[test]
    fn detects_sensitive_roles() {
        assert!(is_sensitive_role("AXSecureTextField", ""));
        assert!(is_sensitive_role("AXTextField", "AXSecureTextField"));
        assert!(is_sensitive_role("PasswordBox", ""));
        assert!(!is_sensitive_role("AXTextField", "AXSearchField"));
    }

    #[test]
    fn cleans_and_truncates_text() {
        assert_eq!(clean_text("  hello \n\t world  ", 20), "hello world");
        assert_eq!(clean_text("abcdefghij", 5), "abcde…");
    }
}
