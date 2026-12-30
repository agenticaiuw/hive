//! Shared desktop Accessibility UI tree representation and compact formatter.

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
    pub fn matches_query(&self, q: &str) -> bool {
        q.is_empty()
            || self.role.to_lowercase().contains(q)
            || self.label.to_lowercase().contains(q)
            || self.value.to_lowercase().contains(q)
    }
}

pub fn is_sensitive_role(role: &str, subrole: &str) -> bool {
    let (r, s) = (role.to_lowercase(), subrole.to_lowercase());
    r.contains("secure") || r.contains("password") || s.contains("secure") || s.contains("password")
}

pub fn clean_text(raw: &str, max_chars: usize) -> String {
    hive_protocol::short(&raw.split_whitespace().collect::<Vec<_>>().join(" "), max_chars)
}

pub fn format_tree(header: &str, elems: &[UiElem], query: &str) -> String {
    let q = query.trim().to_lowercase();
    let mut lines = Vec::new();
    for (i, e) in elems.iter().enumerate() {
        if !e.matches_query(&q) { continue; }
        let (cx, cy) = e.center();
        let mut l = format!("[{i}] {}", e.role);
        if !e.label.is_empty() { l.push_str(&format!(" {:?}", e.label)); }
        if !e.value.is_empty() && e.value != e.label { l.push_str(&format!(" value={:?}", e.value)); }
        l.push_str(&format!(" @({cx:.0},{cy:.0})"));
        if !e.enabled { l.push_str(" [disabled]"); }
        if !e.actions.is_empty() { l.push_str(&format!(" [{}]", e.actions.join(","))); }
        lines.push(l);
        if lines.len() >= MAX_ITEMS { break; }
    }
    let sum = if q.is_empty() {
        format!("{header} — {} elements", lines.len())
    } else {
        format!("{header} — {} matching {query:?} (of {} cached)", lines.len(), elems.len())
    };
    if lines.is_empty() { format!("{sum}\n(no matching elements)") } else { format!("{sum}\n{}", lines.join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_sensitive_roles() {
        assert!(
            is_sensitive_role("AXSecureTextField", "")
                && is_sensitive_role("AXTextField", "AXSecureTextField")
                && is_sensitive_role("PasswordBox", "")
                && !is_sensitive_role("AXTextField", "AXSearchField")
        );
    }
}
