//! Compounding bug-class immune matcher, safe bounded regex & structural/AST engine,
//! counterfactual clean-repo validator, portable `.hive/guards/` manifest, and shared schemas.

use super::{glob_matches, is_source_file, read_text_file};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

pub const MAX_SESSION_IMMUNE_CHARS: usize = 400;
pub const MAX_JIT_IMMUNE_CHARS: usize = 500;
const REGEX_STEP_BUDGET: usize = 25_000;

/// Shared `bug_class`, `not_a_bug_class_reason`, and `project_lineage` schema augmentation
/// used identically by both native Hive (`cloud/server/hive/tools.rs`) and `hive connect`
/// external MCP (`automation/desktop/harness/mcp.rs`).
pub fn augment_bug_class_schemas(tools: &mut [Value]) {
    let bc = json!({
        "type": "object",
        "description": "Systemic bug-class record (`objects(kind='bug_class')`) — mechanically enforced on bug-fix `end_tasks(done=true)` with code/diff edits unless `not_a_bug_class_reason` is given. Requires non-trivial `title` + `invariant` + `category` + (`detection_pattern` or `population_audit_cmd` or `upstream_source`) + (`prevention_guard` or `check_cmd`). Supports literal globs (`*`, `|`), regex (`\\s`, `.*`, `(a|b)`, `(?!...)`), and `ast_grep:` patterns; global entries auto-sweep sibling projects and synthesize immune guards across native and connected agents.",
        "properties": {
            "title": {"type": "string", "description": "Bug-class name"},
            "invariant": {"type": "string", "description": "General invariant preventing recurrence (>= 16 chars, >= 3 words)"},
            "category": {"type": "string", "enum": ["code_pattern", "upstream_generator", "shared_ui_surface", "algorithmic_rule", "data_or_model_eval"], "description": "Problem-class category"},
            "upstream_source": {"type": "string", "description": "Upstream generator, template, script, or pipeline path/identifier"},
            "population_audit_cmd": {"type": "string", "description": "Read-only command to audit the full affected population/siblings"},
            "affected_count": {"type": "integer", "description": "Count of affected items/instances found during population audit"},
            "detection_pattern": {"type": "string", "description": "Concrete literal/wildcard (`*`, `|`), regex (`\\s`, `.*`, `(a|b)`, `(?!...)`), or `ast_grep:` pattern"},
            "stack_layers": {"type": "array", "items": {"type": "string"}},
            "sibling_sweep": {"oneOf": [{"type": "string"}, {"items": {"type": "string"}, "type": "array"}]},
            "prevention_guard": {"type": "string", "description": "Regression test, static guard, or check_cmd"},
            "check_cmd": {"type": "string", "description": "Optional verification command"},
            "applies_globally": {"type": "boolean"}
        },
        "required": ["title", "invariant"]
    });
    let no_bc = json!({
        "type": "string",
        "description": "Explicit concrete reason (>= 12 chars, >= 3 words) why a bug-fix edit is genuinely one-off/environmental rather than a reusable bug class (bypasses the bug_class gate only when concrete)."
    });
    for t in tools.iter_mut() {
        let Some(d) = t["description"].as_str().map(String::from) else { continue };
        if t["name"] == "end_tasks" {
            if !d.contains("bug_class") {
                t["description"] = json!(format!(
                    "{d} On bug-fix tasks with code edits, `bug_class` ({{title, invariant, category, detection_pattern|population_audit_cmd|upstream_source, prevention_guard|check_cmd, applies_globally?}}) or concrete `not_a_bug_class_reason` is mechanically enforced so Hive deduplicates, sweeps sibling projects, and guards future agents."
                ));
            }
            if let Some(p) = t["inputSchema"]["properties"].as_object_mut() {
                p.insert("bug_class".into(), bc.clone());
                p.insert("not_a_bug_class_reason".into(), no_bc.clone());
                if let Some(ip) = p.get_mut("tasks").and_then(|v| v["items"]["properties"].as_object_mut()) {
                    ip.insert("bug_class".into(), bc.clone());
                    ip.insert("not_a_bug_class_reason".into(), no_bc.clone());
                }
            }
        } else if t["name"] == "objects" && !d.contains("bug_class") {
            t["description"] = json!(format!(
                "{d} Built-in `kind='bug_class'` records reusable bug-class invariants (code patterns, upstream generators, shared UI surfaces, algorithmic rules, data/model evals) and auto-sweeps sibling projects when global with `detection_pattern`; `kind='project_lineage'` maps generated surfaces to upstream generators and sibling surfaces ({{surface, upstream_generator, sibling_surfaces?, audit_cmd?}})."
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust Safe Bounded Regex Engine (ReDoS-proof via explicit step budget)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum CharMatcher {
    Any { dot_all: bool },
    Lit(char),
    Digit(bool),
    Space(bool),
    Word(bool),
    Class { negated: bool, items: Vec<ClassItem> },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit(bool),
    Space(bool),
    Word(bool),
}

impl CharMatcher {
    fn matches(&self, ch: char, ci: bool) -> bool {
        let eq = |a: char, b: char| if ci { a.eq_ignore_ascii_case(&b) } else { a == b };
        match self {
            Self::Any { dot_all } => *dot_all || ch != '\n',
            Self::Lit(c) => eq(ch, *c),
            Self::Digit(neg) => ch.is_ascii_digit() ^ *neg,
            Self::Space(neg) => ch.is_whitespace() ^ *neg,
            Self::Word(neg) => (ch.is_ascii_alphanumeric() || ch == '_') ^ *neg,
            Self::Class { negated, items } => {
                let hit = items.iter().any(|it| match it {
                    ClassItem::Single(c) => eq(ch, *c),
                    ClassItem::Range(a, b) => {
                        if ci {
                            let cl = ch.to_ascii_lowercase();
                            cl >= a.to_ascii_lowercase() && cl <= b.to_ascii_lowercase()
                        } else {
                            ch >= *a && ch <= *b
                        }
                    }
                    ClassItem::Digit(n) => ch.is_ascii_digit() ^ *n,
                    ClassItem::Space(n) => ch.is_whitespace() ^ *n,
                    ClassItem::Word(n) => (ch.is_ascii_alphanumeric() || ch == '_') ^ *n,
                });
                hit ^ *negated
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Node {
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Atom(CharMatcher),
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Repeat { inner: Box<Node>, min: usize, max: Option<usize>, lazy: bool },
    Lookahead { inner: Box<Node>, positive: bool },
}

#[derive(Debug, Clone)]
pub struct CompiledRegex {
    root: Node,
    ci: bool,
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    ci: bool,
    dot_all: bool,
    _raw: &'a str,
}

impl<'a> Parser<'a> {
    fn new(raw: &'a str) -> Self {
        let mut s = raw;
        let mut ci = false;
        let mut dot_all = false;
        loop {
            if let Some(rest) = s.strip_prefix("(?i)") {
                ci = true;
                s = rest;
            } else if let Some(rest) = s.strip_prefix("(?s)") {
                dot_all = true;
                s = rest;
            } else if let Some(rest) = s.strip_prefix("(?is)").or_else(|| s.strip_prefix("(?si)")) {
                ci = true;
                dot_all = true;
                s = rest;
            } else {
                break;
            }
        }
        Self { chars: s.chars().collect(), pos: 0, ci, dot_all, _raw: s }
    }
    fn peek(&self) -> Option<char> { self.chars.get(self.pos).copied() }
    fn next(&mut self) -> Option<char> {
        let c = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        Some(c)
    }
    fn parse_alt(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.next();
            branches.push(self.parse_seq()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Node::Alt(branches) })
    }
    fn parse_seq(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if matches!(c, ')' | '|') { break; }
            let atom = self.parse_atom()?;
            let quantified = self.parse_quantifier(atom)?;
            items.push(quantified);
        }
        Ok(if items.len() == 1 { items.pop().unwrap() } else { Node::Seq(items) })
    }
    fn parse_quantifier(&mut self, inner: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => { self.next(); (0, None) }
            Some('+') => { self.next(); (1, None) }
            Some('?') => { self.next(); (0, Some(1)) }
            Some('{') => {
                let save = self.pos;
                if let Some(bounds) = self.try_parse_brace_quant() {
                    bounds
                } else {
                    self.pos = save;
                    return Ok(inner);
                }
            }
            _ => return Ok(inner),
        };
        let lazy = if self.peek() == Some('?') { self.next(); true } else { false };
        Ok(Node::Repeat { inner: Box::new(inner), min, max, lazy })
    }
    fn try_parse_brace_quant(&mut self) -> Option<(usize, Option<usize>)> {
        self.next()?; // '{'
        let mut a = String::new();
        while let Some(c) = self.peek().filter(|c| c.is_ascii_digit()) { a.push(c); self.next(); }
        if a.is_empty() { return None; }
        let min = a.parse::<usize>().ok()?;
        let max = match self.peek() {
            Some('}') => { self.next(); Some(min) }
            Some(',') => {
                self.next();
                if self.peek() == Some('}') {
                    self.next();
                    None
                } else {
                    let mut b = String::new();
                    while let Some(c) = self.peek().filter(|c| c.is_ascii_digit()) { b.push(c); self.next(); }
                    if self.peek() != Some('}') || b.is_empty() { return None; }
                    self.next();
                    let m = b.parse::<usize>().ok()?;
                    if m < min { return None; }
                    Some(m)
                }
            }
            _ => return None,
        };
        Some((min, max))
    }
    fn parse_atom(&mut self) -> Result<Node, String> {
        match self.next().ok_or("unexpected end of regex")? {
            '^' => Ok(Node::AnchorStart),
            '$' => Ok(Node::AnchorEnd),
            '.' => Ok(Node::Atom(CharMatcher::Any { dot_all: self.dot_all })),
            '\\' => self.parse_escape(),
            '[' => self.parse_class(),
            '(' => self.parse_group(),
            '*' | '+' | '?' => Err("dangling quantifier".into()),
            c => Ok(Node::Atom(CharMatcher::Lit(c))),
        }
    }
    fn parse_escape(&mut self) -> Result<Node, String> {
        let Some(c) = self.next() else { return Err("trailing backslash".into()) };
        Ok(match c {
            'd' => Node::Atom(CharMatcher::Digit(false)),
            'D' => Node::Atom(CharMatcher::Digit(true)),
            's' => Node::Atom(CharMatcher::Space(false)),
            'S' => Node::Atom(CharMatcher::Space(true)),
            'w' => Node::Atom(CharMatcher::Word(false)),
            'W' => Node::Atom(CharMatcher::Word(true)),
            'b' => Node::WordBoundary(false),
            'B' => Node::WordBoundary(true),
            'n' => Node::Atom(CharMatcher::Lit('\n')),
            'r' => Node::Atom(CharMatcher::Lit('\r')),
            't' => Node::Atom(CharMatcher::Lit('\t')),
            other => Node::Atom(CharMatcher::Lit(other)),
        })
    }
    fn parse_class(&mut self) -> Result<Node, String> {
        let negated = if self.peek() == Some('^') { self.next(); true } else { false };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(c) = self.next() {
            if c == ']' && !first {
                return Ok(Node::Atom(CharMatcher::Class { negated, items }));
            }
            first = false;
            if c == '\\' {
                let Some(e) = self.next() else { return Err("unterminated escape in class".into()) };
                let item = match e {
                    'd' => ClassItem::Digit(false),
                    'D' => ClassItem::Digit(true),
                    's' => ClassItem::Space(false),
                    'S' => ClassItem::Space(true),
                    'w' => ClassItem::Word(false),
                    'W' => ClassItem::Word(true),
                    'n' => ClassItem::Single('\n'),
                    'r' => ClassItem::Single('\r'),
                    't' => ClassItem::Single('\t'),
                    other => ClassItem::Single(other),
                };
                items.push(item);
                continue;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.next(); // '-'
                let end = match self.next().ok_or("unterminated range")? {
                    '\\' => self.next().ok_or("unterminated range escape")?,
                    x => x,
                };
                items.push(ClassItem::Range(c, end));
            } else {
                items.push(ClassItem::Single(c));
            }
        }
        Err("unterminated character class".into())
    }
    fn parse_group(&mut self) -> Result<Node, String> {
        let mut lookahead: Option<bool> = None;
        if self.peek() == Some('?') {
            self.next();
            match self.next() {
                Some(':') => {}
                Some('=') => lookahead = Some(true),
                Some('!') => lookahead = Some(false),
                Some('i') if self.peek() == Some(')') => {
                    self.next();
                    self.ci = true;
                    return Ok(Node::Seq(vec![]));
                }
                _ => return Err("unsupported group modifier".into()),
            }
        }
        let inner = self.parse_alt()?;
        if self.next() != Some(')') {
            return Err("unclosed group".into());
        }
        Ok(match lookahead {
            Some(pos) => Node::Lookahead { inner: Box::new(inner), positive: pos },
            None => inner,
        })
    }
}

impl CompiledRegex {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut p = Parser::new(raw);
        let root = p.parse_alt()?;
        if p.pos != p.chars.len() {
            return Err("unexpected trailing token".into());
        }
        Ok(Self { root, ci: p.ci })
    }

    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let mut budget = REGEX_STEP_BUDGET;
        for start in 0..=chars.len() {
            if budget == 0 { return false; }
            if self.match_at(&self.root, &chars, start, &mut budget).is_some() {
                return true;
            }
        }
        false
    }

    fn is_word_char(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' }

    fn match_at(&self, node: &Node, chars: &[char], pos: usize, budget: &mut usize) -> Option<usize> {
        if *budget == 0 { return None; }
        *budget -= 1;
        match node {
            Node::Atom(m) => chars.get(pos).filter(|&&c| m.matches(c, self.ci)).map(|_| pos + 1),
            Node::AnchorStart => (pos == 0 || chars.get(pos.wrapping_sub(1)) == Some(&'\n')).then_some(pos),
            Node::AnchorEnd => (pos == chars.len() || chars.get(pos) == Some(&'\n')).then_some(pos),
            Node::WordBoundary(neg) => {
                let left = pos > 0 && Self::is_word_char(chars[pos - 1]);
                let right = pos < chars.len() && Self::is_word_char(chars[pos]);
                ((left != right) ^ *neg).then_some(pos)
            }
            Node::Alt(branches) => {
                for b in branches {
                    if let Some(end) = self.match_at(b, chars, pos, budget) { return Some(end); }
                }
                None
            }
            Node::Seq(items) => self.match_seq(items, 0, chars, pos, budget),
            Node::Repeat { inner, min, max, lazy } => self.match_repeat(inner, *min, *max, *lazy, &[], chars, pos, budget),
            Node::Lookahead { inner, positive } => {
                let hit = self.match_at(inner, chars, pos, budget).is_some();
                (hit == *positive).then_some(pos)
            }
        }
    }

    fn match_seq(&self, items: &[Node], idx: usize, chars: &[char], pos: usize, budget: &mut usize) -> Option<usize> {
        if *budget == 0 { return None; }
        if idx >= items.len() { return Some(pos); }
        match &items[idx] {
            Node::Repeat { inner, min, max, lazy } => {
                self.match_repeat(inner, *min, *max, *lazy, &items[idx + 1..], chars, pos, budget)
            }
            Node::Alt(branches) => {
                for b in branches {
                    if let Some(mid) = self.match_at(b, chars, pos, budget) {
                        if let Some(end) = self.match_seq(items, idx + 1, chars, mid, budget) {
                            return Some(end);
                        }
                    }
                }
                None
            }
            other => {
                let mid = self.match_at(other, chars, pos, budget)?;
                self.match_seq(items, idx + 1, chars, mid, budget)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn match_repeat(
        &self,
        inner: &Node,
        min: usize,
        max: Option<usize>,
        lazy: bool,
        rest: &[Node],
        chars: &[char],
        pos: usize,
        budget: &mut usize,
    ) -> Option<usize> {
        let limit = max.unwrap_or(chars.len() - pos + 1).min(chars.len() - pos + 1);
        let mut positions = vec![pos];
        let mut cur = pos;
        for _ in 0..limit {
            if *budget == 0 { break; }
            let Some(next) = self.match_at(inner, chars, cur, budget) else { break };
            if next == cur { break; }
            positions.push(next);
            cur = next;
        }
        if positions.len() <= min { return None; }
        if lazy {
            for &p in &positions[min..] {
                if let Some(end) = self.match_seq(rest, 0, chars, p, budget) { return Some(end); }
            }
        } else {
            for &p in positions[min..].iter().rev() {
                if let Some(end) = self.match_seq(rest, 0, chars, p, budget) { return Some(end); }
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Pattern Classification, Validation & Matching (literal_glob | regex | ast_grep)
// ---------------------------------------------------------------------------

pub fn looks_like_regex(raw: &str) -> bool {
    let t = raw.trim();
    if t.starts_with("ast_grep:") { return false; }
    let body = t.strip_prefix("(?i)").unwrap_or(t);
    // Explicit regex escapes, quantifiers, groups, anchors, or character classes
    if ["\\s", "\\S", "\\d", "\\D", "\\w", "\\W", "\\b", "\\.", "\\(", "\\)", "\\[", "\\]", ".*", ".+", ".*?", "(?!", "(?=", "(?:", "[^"].iter().any(|k| body.contains(k)) {
        return true;
    }
    if (body.starts_with('^') || body.ends_with('$')) && body.len() >= 4 { return true; }
    // Balanced non-empty group with alternation like `fetch(A|B)` or `(foo|bar)`
    if let (Some(l), Some(r)) = (body.find('('), body.rfind(')')) {
        if r > l + 1 && body[l + 1..r].contains('|') { return true; }
    }
    // Character class like `["']?`
    if let (Some(l), Some(r)) = (body.find('['), body.find(']')) {
        if r > l + 1 && body[r + 1..].starts_with(['?', '*', '+', '{']) { return true; }
    }
    false
}

pub fn classify_pattern_engine(raw: &str) -> &'static str {
    let t = raw.trim();
    if t.starts_with("ast_grep:") { "ast_grep" } else if looks_like_regex(t) { "regex" } else { "literal_glob" }
}

fn split_top_level_pipes(s: &str) -> Vec<&str> {
    let (mut out, mut paren, mut bracket, mut esc, mut start) = (Vec::new(), 0usize, 0usize, false, 0usize);
    for (i, ch) in s.char_indices() {
        if esc { esc = false; continue; }
        match ch {
            '\\' => esc = true,
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '(' if bracket == 0 => paren += 1,
            ')' if bracket == 0 => paren = paren.saturating_sub(1),
            '|' if paren == 0 && bracket == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn is_generic_identifier(w: &str) -> bool {
    matches!(
        w,
        "error" | "errors" | "warning" | "todo" | "fixme" | "return" | "const"
            | "function" | "import" | "export" | "struct" | "class" | "async"
            | "await" | "true" | "false" | "null" | "none" | "self" | "this" | "string"
    )
}

fn branch_has_concrete_anchor(branch: &str) -> bool {
    // Strip regex escapes like \s \d \w \b before checking concrete identifier tokens
    let mut cleaned = String::with_capacity(branch.len());
    let chars: Vec<char> = branch.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if matches!(chars[i + 1], 's' | 'S' | 'd' | 'D' | 'w' | 'W' | 'b' | 'B') {
                cleaned.push(' ');
            } else {
                cleaned.push(chars[i + 1]);
            }
            i += 2;
        } else {
            cleaned.push(chars[i]);
            i += 1;
        }
    }
    let stripped: String = cleaned.chars().filter(|&x| !matches!(x, '*' | '.' | '^' | '$' | '?' | '+')).collect();
    if stripped.trim().len() < 4 { return false; }
    stripped.split(|x: char| !x.is_alphanumeric() && x != '_').any(|w| {
        w.len() >= 4 && !is_generic_identifier(&w.to_ascii_lowercase())
    })
}

/// Validates a `bug_class` `detection_pattern` across `literal_glob`, `regex`, and `ast_grep:`.
/// Returns `(normalized_pattern, engine)` when valid and non-generic.
pub fn validate_immune_pattern(raw: &str) -> Option<(String, &'static str)> {
    let t = raw.trim();
    if t.len() < 5 || t.len() > 240 { return None; }
    if let Some(ast_body) = t.strip_prefix("ast_grep:") {
        let b = ast_body.trim();
        return (b.len() >= 5 && branch_has_concrete_anchor(b)).then(|| (t.to_string(), "ast_grep"));
    }
    let body = t.strip_prefix("(?i)").unwrap_or(t).trim();
    if body.len() < 5 { return None; }
    // Reject prose sentences accidentally pasted into detection_pattern
    let spaces = body.chars().filter(|&c| c == ' ').count();
    if spaces >= 10 && !body.contains('|') && !looks_like_regex(t) { return None; }
    let branches: Vec<&str> = split_top_level_pipes(body).into_iter().filter(|b| !b.trim().is_empty()).collect();
    if branches.is_empty() || branches.len() > 12 { return None; }
    if !branches.iter().all(|b| branch_has_concrete_anchor(b)) { return None; }
    if looks_like_regex(t) {
        if CompiledRegex::parse(t).is_ok() {
            return Some((t.to_string(), "regex"));
        }
        // Gracefully accept literal glob syntax even if it contains e.g. `[heartbeat]*still running`
        if t.contains('*') || t.contains('|') {
            return Some((t.to_string(), "literal_glob"));
        }
        return None;
    }
    Some((t.to_string(), "literal_glob"))
}

pub fn line_matches_literal_glob(line: &str, pat: &str) -> bool {
    let (ci, body) = pat.strip_prefix("(?i)").map_or((false, pat), |r| (true, r));
    let hay = if ci { std::borrow::Cow::Owned(line.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(line) };
    body.split('|').filter(|b| !b.is_empty()).any(|rb| {
        let b = if ci { std::borrow::Cow::Owned(rb.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(rb) };
        if !b.contains('*') { return hay.contains(b.as_ref()); }
        let mut rest = hay.as_ref();
        b.split('*').filter(|p| !p.is_empty()).all(|p| {
            rest.find(p).is_some_and(|i| {
                rest = &rest[i + p.len()..];
                true
            })
        })
    })
}

/// Token-aware structural matcher for `ast_grep:` patterns (`$VAR` = 1 token, `$$$` = 0..N tokens).
fn structural_tokens(code: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() { i += 1; continue; }
        if c == '$' && i + 2 < chars.len() && chars[i + 1] == '$' && chars[i + 2] == '$' {
            toks.push("$$$".into());
            i += 3;
            continue;
        }
        if c == '$' && i + 1 < chars.len() && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') { i += 1; }
            toks.push(chars[start..i].iter().collect());
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') { i += 1; }
            toks.push(chars[start..i].iter().collect());
            continue;
        }
        toks.push(c.to_string());
        i += 1;
    }
    toks
}

pub fn matches_structural_ast(code: &str, ast_pattern: &str) -> bool {
    let p_body = ast_pattern.trim().strip_prefix("ast_grep:").unwrap_or(ast_pattern).trim();
    let ptoks = structural_tokens(p_body);
    if ptoks.is_empty() { return false; }
    let ctoks = structural_tokens(code);
    if ctoks.is_empty() { return false; }
    fn rec(p: &[String], c: &[String], pi: usize, ci: usize, budget: &mut usize) -> bool {
        if *budget == 0 { return false; }
        *budget -= 1;
        if pi >= p.len() { return true; }
        let tok = p[pi].as_str();
        if tok == "$$$" {
            for skip in ci..=c.len() {
                if rec(p, c, pi + 1, skip, budget) { return true; }
            }
            return false;
        }
        if ci >= c.len() { return false; }
        if tok.starts_with('$') && tok.len() >= 2 && tok[1..].chars().all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == '_') {
            return rec(p, c, pi + 1, ci + 1, budget);
        }
        c[ci] == tok && rec(p, c, pi + 1, ci + 1, budget)
    }
    let mut budget = 8_000usize;
    for start in 0..ctoks.len() {
        if budget == 0 { break; }
        if rec(&ptoks, &ctoks, 0, start, &mut budget) { return true; }
    }
    false
}

/// Unified matcher across `regex`, `literal_glob`, `ast_grep`, and `cmd_guard`.
pub fn text_matches_pattern(text: &str, pattern: &str, engine: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() || text.is_empty() { return false; }
    let eff = if engine.trim().is_empty() { classify_pattern_engine(pat) } else { engine.trim() };
    match eff {
        "ast_grep" => matches_structural_ast(text, pat),
        "regex" | "cmd_guard" => {
            if let Ok(re) = CompiledRegex::parse(pat) {
                re.is_match(text)
            } else {
                line_matches_literal_glob(text, pat)
            }
        }
        _ => {
            // Auto-upgrade legacy stored literal_glob patterns that actually contain regex syntax
            if looks_like_regex(pat) {
                if let Ok(re) = CompiledRegex::parse(pat) {
                    return re.is_match(text);
                }
            }
            line_matches_literal_glob(text, pat)
        }
    }
}

/// Optional real `ast-grep` (`sg`) execution on a concrete file when installed; falls back to `matches_structural_ast`.
pub fn file_matches_ast_grep(path: &Path, pattern: &str) -> bool {
    let p_body = pattern.trim().strip_prefix("ast_grep:").unwrap_or(pattern).trim();
    if p_body.is_empty() || !path.is_file() { return false; }
    if let Ok(out) = Command::new("sg").args(["run", "--pattern", p_body, "--json"]).arg(path).output() {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            if let Ok(v) = serde_json::from_str::<Value>(txt.trim()) {
                return v.as_array().is_some_and(|a| !a.is_empty());
            }
        }
    }
    read_text_file(path).is_some_and(|txt| matches_structural_ast(&txt, p_body))
}

// ---------------------------------------------------------------------------
// Counterfactual Clean-Repo False-Positive Validator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CounterfactualReport {
    pub repos_scanned: usize,
    pub files_scanned: usize,
    pub clean_hits: usize,
    pub sample_hits: Vec<String>,
    pub passed: bool,
}

fn is_test_or_fixture_rel(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    low.contains("_test.") || low.contains(".test.") || low.contains("_tests.") || low.contains("/tests/") || low.contains("/fixtures/") || low.ends_with("tests.rs")
}

/// Runs a bounded read-only counterfactual scan of clean repo files before promoting a guard
/// from `shadow` to `blocking`. Passes iff at least one repo was scanned with 0 clean-repo hits.
pub fn verify_guard_counterfactual(
    engine: &str,
    pattern: &str,
    path_glob: &str,
    repo_roots: &[&Path],
    max_files_per_repo: usize,
) -> CounterfactualReport {
    const SKIP_D: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".next", ".venv", "venv", "__pycache__", "vendor", ".hive", "Pods", "DerivedData", "coverage", "out"];
    let (mut repos_scanned, mut files_scanned, mut clean_hits, mut sample_hits) = (0usize, 0usize, 0usize, Vec::new());
    if pattern.trim().is_empty() || matches!(engine, "check_cmd" | "cmd_guard") {
        return CounterfactualReport { repos_scanned: 0, files_scanned: 0, clean_hits: 0, sample_hits, passed: false };
    }
    for root in repo_roots {
        if !root.is_dir() { continue; }
        repos_scanned += 1;
        let mut stack = vec![(root.to_path_buf(), 0usize)];
        let mut per_repo = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if per_repo >= max_files_per_repo || clean_hits >= 5 { break; }
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if per_repo >= max_files_per_repo || clean_hits >= 5 { break; }
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() { continue; }
                let (name, path) = (entry.file_name().to_string_lossy().into_owned(), entry.path());
                if ft.is_dir() {
                    if depth < 7 && !SKIP_D.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if !ft.is_file() { continue; }
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                if !is_source_file(&rel) || is_test_or_fixture_rel(&rel) { continue; }
                if !path_glob.trim().is_empty() && path_glob.trim() != "*" && !glob_matches(path_glob, &rel) { continue; }
                if !entry.metadata().is_ok_and(|m| m.len() > 0 && m.len() <= 200_000) { continue; }
                per_repo += 1;
                files_scanned += 1;
                let Some(txt) = read_text_file(&path) else { continue };
                if engine == "ast_grep" {
                    if matches_structural_ast(&txt, pattern) {
                        clean_hits += 1;
                        sample_hits.push(rel);
                    }
                    continue;
                }
                let mut in_test_mod = false;
                for (i, ln) in txt.lines().enumerate() {
                    let tr = ln.trim();
                    if rel.ends_with(".rs") && tr.starts_with("#[cfg(test)]") { in_test_mod = true; }
                    if in_test_mod || tr.starts_with("//") || tr.starts_with('#') || tr.contains("@rule-exempt") { continue; }
                    if text_matches_pattern(ln, pattern, engine) {
                        clean_hits += 1;
                        sample_hits.push(format!("{rel}:{}", i + 1));
                        break;
                    }
                }
            }
        }
    }
    CounterfactualReport { repos_scanned, files_scanned, clean_hits, sample_hits, passed: repos_scanned > 0 && files_scanned > 0 && clean_hits == 0 }
}

// ---------------------------------------------------------------------------
// Portable `.hive/guards/manifest.json` Export / Load
// ---------------------------------------------------------------------------

pub fn guards_manifest_path(repo_dir: &Path) -> std::path::PathBuf {
    repo_dir.join(".hive/guards/manifest.json")
}

pub fn export_guards_manifest(repo_dir: &Path, bundle: &Value) -> Result<usize, String> {
    if !repo_dir.is_dir() { return Err("repo directory does not exist".into()); }
    let guards: Vec<Value> = bundle["guards"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["enabled"].as_i64().unwrap_or(1) != 0 && !g["pattern"].as_str().unwrap_or("").trim().is_empty())
        .map(|g| {
            json!({
                "id": g["id"],
                "bug_class_id": g["bug_class_id"],
                "meta_class_id": g["meta_class_id"],
                "title": g["title"],
                "engine": g["engine"],
                "scope": g["scope"],
                "path_glob": g["path_glob"],
                "tool_glob": g["tool_glob"],
                "pattern": g["pattern"],
                "fix_hint": g["fix_hint"],
                "severity": g["severity"],
                "stage": g["stage"],
                "precision_ema": g["precision_ema"],
            })
        })
        .collect();
    let meta_classes: Vec<Value> = bundle["meta_classes"].as_array().cloned().unwrap_or_default();
    let doc = json!({
        "version": 1,
        "generated_at": bundle["version"],
        "meta_classes": meta_classes,
        "guards": guards,
    });
    let dest = guards_manifest_path(repo_dir);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let pretty = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(&dest, format!("{pretty}\n")).map_err(|e| e.to_string())?;
    Ok(doc["guards"].as_array().map_or(0, Vec::len))
}

pub fn load_guards_manifest(repo_dir: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(guards_manifest_path(repo_dir)).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

// ---------------------------------------------------------------------------
// Guard Evaluation Helpers (PreToolUse / PostToolUse / Stop / Native Gates)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ImmuneGuardHit {
    pub guard_id: i64,
    pub bug_class_id: i64,
    pub meta_class_id: i64,
    pub title: String,
    pub severity: String,
    pub stage: String,
    pub file: String,
    pub line: usize,
    pub fix_hint: String,
}

impl ImmuneGuardHit {
    pub fn is_blocking(&self) -> bool {
        self.severity == "block" || self.stage == "blocking"
    }
    pub fn format_line(&self) -> String {
        let loc = if self.file.is_empty() { String::new() } else if self.line > 0 { format!(" ({}:{})", self.file, self.line) } else { format!(" ({})", self.file) };
        let hint = if self.fix_hint.trim().is_empty() { String::new() } else { format!(" — {}", crate::short(self.fix_hint.trim(), 160)) };
        format!("[immune-guard:{}]{loc} {}{hint}", self.guard_id, crate::short(&self.title, 72))
    }
}

fn line_has_guard_exempt(line: &str, guard_id: i64) -> bool {
    line.contains("@rule-exempt:immune") || (guard_id > 0 && line.contains(&format!("@rule-exempt:immune-{guard_id}"))) || line.contains("@rule-exempt:*")
}

fn guard_applies_to_path(g: &Value, rel_path: &str) -> bool {
    let pg = g["path_glob"].as_str().unwrap_or("").trim();
    if pg.is_empty() || pg == "*" { return true; }
    !rel_path.is_empty() && (glob_matches(pg, rel_path) || pg.strip_prefix("**/").is_some_and(|s| glob_matches(s, rel_path)))
}

fn guard_applies_to_tool(g: &Value, tool_name: &str) -> bool {
    let tg = g["tool_glob"].as_str().unwrap_or("").trim();
    if tg.is_empty() || tg == "*" { return true; }
    !tool_name.is_empty() && glob_matches(tg, tool_name)
}

pub fn evaluate_immune_guards_on_edit(guards: &[Value], rel_path: &str, tool_name: &str, added_text: &str) -> Vec<ImmuneGuardHit> {
    if added_text.trim().is_empty() || is_test_or_fixture_rel(rel_path) { return vec![]; }
    let mut hits = Vec::new();
    for g in guards {
        if g["enabled"].as_i64().unwrap_or(1) == 0 { continue; }
        let eng = g["engine"].as_str().unwrap_or("regex");
        if matches!(eng, "cmd_guard" | "check_cmd") { continue; }
        let pat = g["pattern"].as_str().unwrap_or("").trim();
        if pat.is_empty() || !guard_applies_to_path(g, rel_path) || !guard_applies_to_tool(g, tool_name) { continue; }
        let gid = g["id"].as_i64().unwrap_or(0);
        let mut matched_ln = 0usize;
        if eng == "ast_grep" {
            if !line_has_guard_exempt(added_text, gid) && matches_structural_ast(added_text, pat) {
                matched_ln = 1;
            }
        } else {
            for (idx, ln) in added_text.lines().enumerate() {
                let tr = ln.trim();
                if tr.starts_with("//") || tr.starts_with('#') || line_has_guard_exempt(ln, gid) { continue; }
                if text_matches_pattern(ln, pat, eng) {
                    matched_ln = idx + 1;
                    break;
                }
            }
            if matched_ln == 0 && added_text.contains('\n') && !line_has_guard_exempt(added_text, gid) && pat.contains("[\\s\\S]") && text_matches_pattern(added_text, pat, eng) {
                matched_ln = 1;
            }
        }
        if matched_ln > 0 {
            hits.push(ImmuneGuardHit {
                guard_id: gid,
                bug_class_id: g["bug_class_id"].as_i64().unwrap_or(0),
                meta_class_id: g["meta_class_id"].as_i64().unwrap_or(0),
                title: g["title"].as_str().unwrap_or("Immune guard").into(),
                severity: g["severity"].as_str().unwrap_or("warn").into(),
                stage: g["stage"].as_str().unwrap_or("shadow").into(),
                file: rel_path.into(),
                line: matched_ln,
                fix_hint: g["fix_hint"].as_str().or_else(|| g["invariant"].as_str()).unwrap_or("").into(),
            });
        }
    }
    hits
}

pub fn evaluate_immune_guards_on_cmd(guards: &[Value], tool_name: &str, cmd: &str) -> Vec<ImmuneGuardHit> {
    if cmd.trim().is_empty() { return vec![]; }
    let mut hits = Vec::new();
    for g in guards {
        if g["enabled"].as_i64().unwrap_or(1) == 0 { continue; }
        if g["engine"].as_str().unwrap_or("") != "cmd_guard" { continue; }
        let pat = g["pattern"].as_str().unwrap_or("").trim();
        if pat.is_empty() || !guard_applies_to_tool(g, tool_name) { continue; }
        let gid = g["id"].as_i64().unwrap_or(0);
        if !line_has_guard_exempt(cmd, gid) && text_matches_pattern(cmd, pat, "cmd_guard") {
            hits.push(ImmuneGuardHit {
                guard_id: gid,
                bug_class_id: g["bug_class_id"].as_i64().unwrap_or(0),
                meta_class_id: g["meta_class_id"].as_i64().unwrap_or(0),
                title: g["title"].as_str().unwrap_or("Command immune guard").into(),
                severity: g["severity"].as_str().unwrap_or("warn").into(),
                stage: g["stage"].as_str().unwrap_or("shadow").into(),
                file: String::new(),
                line: 0,
                fix_hint: g["fix_hint"].as_str().or_else(|| g["invariant"].as_str()).unwrap_or("").into(),
            });
        }
    }
    hits
}

/// Evaluates enabled immune guards against added diff lines in `repo_dir` since `base_ref`.
pub fn evaluate_immune_guards_on_diff(guards: &[Value], repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<ImmuneGuardHit> {
    if guards.is_empty() || !repo_dir.join(".git").exists() { return vec![]; }
    let mut cmd = Command::new("git");
    cmd.args(["-C", &repo_dir.to_string_lossy(), "diff", "--unified=0", base_ref, "--"]);
    for f in scoped {
        if !f.trim().is_empty() { cmd.arg(f); }
    }
    let Ok(out) = cmd.output() else { return vec![] };
    if !out.status.success() { return vec![]; }
    let diff = String::from_utf8_lossy(&out.stdout);
    let mut cur_file = String::new();
    let mut cur_line = 0usize;
    let mut by_file: std::collections::BTreeMap<String, Vec<(usize, String)>> = std::collections::BTreeMap::new();
    for raw in diff.lines() {
        if let Some(f) = raw.strip_prefix("+++ b/") {
            cur_file = f.trim().to_string();
        } else if raw.starts_with("@@ ") {
            cur_line = raw
                .split_once('+')
                .and_then(|(_, r)| r.split([',', ' ']).next())
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(1);
        } else if let Some(added) = raw.strip_prefix('+') {
            if !raw.starts_with("+++") && !cur_file.is_empty() {
                by_file.entry(cur_file.clone()).or_default().push((cur_line, added.to_string()));
                cur_line += 1;
            }
        }
    }
    let mut hits = Vec::new();
    let mut seen: HashSet<(i64, String)> = HashSet::new();
    for (file, lines) in by_file {
        if is_test_or_fixture_rel(&file) { continue; }
        let joined = lines.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join("\n");
        for g in guards {
            if g["enabled"].as_i64().unwrap_or(1) == 0 { continue; }
            let eng = g["engine"].as_str().unwrap_or("regex");
            if matches!(eng, "cmd_guard" | "check_cmd") { continue; }
            let pat = g["pattern"].as_str().unwrap_or("").trim();
            if pat.is_empty() || !guard_applies_to_path(g, &file) { continue; }
            let gid = g["id"].as_i64().unwrap_or(0);
            if !seen.insert((gid, file.clone())) { continue; }
            let hit_ln = if eng == "ast_grep" {
                (!line_has_guard_exempt(&joined, gid) && matches_structural_ast(&joined, pat)).then(|| lines.first().map_or(1, |(n, _)| *n))
            } else {
                lines.iter().find_map(|(n, ln)| {
                    let tr = ln.trim();
                    if tr.starts_with("//") || tr.starts_with('#') || line_has_guard_exempt(ln, gid) { return None; }
                    text_matches_pattern(ln, pat, eng).then_some(*n)
                }).or_else(|| {
                    (pat.contains("[\\s\\S]") && !line_has_guard_exempt(&joined, gid) && text_matches_pattern(&joined, pat, eng))
                        .then(|| lines.first().map_or(1, |(n, _)| *n))
                })
            };
            if let Some(line) = hit_ln {
                hits.push(ImmuneGuardHit {
                    guard_id: gid,
                    bug_class_id: g["bug_class_id"].as_i64().unwrap_or(0),
                    meta_class_id: g["meta_class_id"].as_i64().unwrap_or(0),
                    title: g["title"].as_str().unwrap_or("Immune guard").into(),
                    severity: g["severity"].as_str().unwrap_or("warn").into(),
                    stage: g["stage"].as_str().unwrap_or("shadow").into(),
                    file: file.clone(),
                    line,
                    fix_hint: g["fix_hint"].as_str().or_else(|| g["invariant"].as_str()).unwrap_or("").into(),
                });
            }
        }
    }
    hits
}

/// Compact `<=400`-char session-start brief of top matching immune meta-classes and lineage.
pub fn format_immune_session_brief(bundle: &Value) -> String {
    let mut lines = Vec::new();
    for mc in bundle["meta_classes"].as_array().into_iter().flatten().take(3) {
        let title = crate::short(mc["title"].as_str().unwrap_or("").trim(), 56);
        let inv = crate::short(mc["root_invariant"].as_str().unwrap_or("").trim(), 110);
        if !title.is_empty() && !inv.is_empty() {
            lines.push(format!("- {title}: {inv}"));
        }
    }
    for lin in bundle["project_lineage"].as_array().into_iter().flatten().take(2) {
        let surf = crate::short(lin["surface"].as_str().unwrap_or("").trim(), 40);
        let gen = crate::short(lin["upstream_generator"].as_str().unwrap_or("").trim(), 60);
        if !surf.is_empty() && !gen.is_empty() {
            lines.push(format!("- Lineage ({surf}): upstream `{gen}`"));
        }
    }
    if lines.is_empty() { return String::new(); }
    crate::short(&format!("Immune meta-classes:\n{}", lines.join("\n")), MAX_SESSION_IMMUNE_CHARS)
}

/// Compact `<=500`-char JIT file-path alert for non-retired bug classes matching `rel_path`.
pub fn format_immune_jit_alert(bundle: &Value, rel_path: &str) -> String {
    if rel_path.trim().is_empty() { return String::new(); }
    let rel_low = rel_path.replace('\\', "/").to_ascii_lowercase();
    let base = rel_low.rsplit('/').next().unwrap_or(&rel_low);
    let mut lines = Vec::new();
    for item in bundle["jit_alerts"].as_array().into_iter().flatten() {
        let stage = item["promotion_stage"].as_str().unwrap_or("prose");
        // Zero prompt tokens for blocking_guard / retired entries (deterministic guards enforce them)
        if matches!(stage, "blocking_guard" | "retired") { continue; }
        let pg = item["path_glob"].as_str().unwrap_or("").trim();
        let up = item["upstream_source"].as_str().unwrap_or("").replace('\\', "/").to_ascii_lowercase();
        let hit = (!pg.is_empty() && glob_matches(pg, rel_path))
            || (!up.is_empty() && (up == rel_low || up.ends_with(&rel_low) || rel_low.ends_with(&up) || (base.len() >= 5 && up.contains(base))))
            || item["sibling_sweep"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|s| {
                let sl = s.replace('\\', "/").to_ascii_lowercase();
                !sl.is_empty() && (sl.contains(&rel_low) || rel_low.ends_with(&sl) || (base.len() >= 5 && sl.contains(base)))
            });
        if !hit { continue; }
        let title = crate::short(item["title"].as_str().unwrap_or("").trim(), 56);
        let inv = crate::short(item["invariant"].as_str().unwrap_or("").trim(), 120);
        if !title.is_empty() && !inv.is_empty() {
            lines.push(format!("- {title}: {inv}"));
            if lines.len() >= 3 { break; }
        }
    }
    if lines.is_empty() { return String::new(); }
    crate::short(&format!("Immune invariants for `{rel_path}`:\n{}", lines.join("\n")), MAX_JIT_IMMUNE_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_matcher_handles_live_hive_db_patterns_and_literal_globs() {
        // Real regex patterns from live hive.db that previously failed silently in literal matcher
        assert!(text_matches_pattern("update tasks set reviewed_at = 0 where id=1", r"reviewed_at\s*=\s*(0|NULL)", "regex"));
        assert!(text_matches_pattern("reviewed_at=NULL", r"reviewed_at\s*=\s*(0|NULL)", "regex"));
        assert!(!text_matches_pattern("reviewed_at = 1798500000", r"reviewed_at\s*=\s*(0|NULL)", "regex"));

        assert!(text_matches_pattern("subprocess.run(cmd, check=True)", r"subprocess\.(run|check_call|call)\((?!.*stdout=subprocess\.PIPE)", "regex"));
        assert!(!text_matches_pattern("subprocess.run(cmd, stdout=subprocess.PIPE)", r"subprocess\.(run|check_call|call)\((?!.*stdout=subprocess\.PIPE)", "regex"));
        assert!(text_matches_pattern("fetchGlyphDetail(id)", r"status: 200.*null|fetch(GlyphDetail|ContributorRunsPage|LetterById|ReplayRecord)", "regex"));
        assert!(text_matches_pattern("<video preload=\"metadata\">", r#"preload=["']?(metadata|none)["']?|WKWebsiteDataStore\.nonPersistent\(\)"#, "regex"));
        assert!(text_matches_pattern("waitBudgetMs:   1800", r"waitBudgetMs:\s*1800", "regex"));
        assert!(text_matches_pattern("<details>\n<summary>Details</summary>\n![shot](/api/files/1)\n</details>", r"<details>[\s\S]*?!\[.*?\]\(", "regex"));

        // Literal glob patterns remain 100% supported
        assert!(text_matches_pattern("stalePollSeq(x)", "stalePollSeq(*", "literal_glob"));
        assert!(text_matches_pattern("[heartbeat] still running", "[heartbeat]*still running|is_bf16_supported()", "literal_glob"));

        // Validation accepts concrete regex, literal glob, and ast_grep, rejects generic junk
        assert_eq!(validate_immune_pattern(r"reviewed_at\s*=\s*(0|NULL)").unwrap().1, "regex");
        assert_eq!(validate_immune_pattern("stalePollSeq(*").unwrap().1, "literal_glob");
        assert_eq!(validate_immune_pattern("ast_grep: JSONSerialization.data(withJSONObject: $X)").unwrap().1, "ast_grep");
        assert!(validate_immune_pattern("error|return").is_none());
        assert!(validate_immune_pattern(".*").is_none());
    }

    #[test]
    fn structural_ast_matcher_and_counterfactual_clean_repo_validator() {
        assert!(matches_structural_ast(
            "let data = try JSONSerialization.data( withJSONObject: payload )",
            "ast_grep: JSONSerialization.data(withJSONObject: $OBJ)"
        ));
        assert!(matches_structural_ast(
            "call(a, b, c, unsafeTokenEcho(tok))",
            "ast_grep: call($$$, unsafeTokenEcho($T))"
        ));
        assert!(!matches_structural_ast("let data = try safeJSONData(payload)", "ast_grep: JSONSerialization.data(withJSONObject: $OBJ)"));

        let tmp = std::env::temp_dir().join(format!("hive-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("src")).unwrap();
        std::fs::write(tmp.join("src/clean.rs"), "pub fn safe_call() { let reviewed_at = 1798000000; }\n").unwrap();
        let clean_rep = verify_guard_counterfactual("regex", r"reviewed_at\s*=\s*(0|NULL)", "", &[tmp.as_path()], 100);
        assert!(clean_rep.passed && clean_rep.clean_hits == 0 && clean_rep.files_scanned == 1);

        std::fs::write(tmp.join("src/dirty.rs"), "pub fn bad() { let sql = \"reviewed_at = 0\"; }\n").unwrap();
        let dirty_rep = verify_guard_counterfactual("regex", r"reviewed_at\s*=\s*(0|NULL)", "", &[tmp.as_path()], 100);
        assert!(!dirty_rep.passed && dirty_rep.clean_hits == 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn guard_evaluation_respects_exemptions_and_manifest_roundtrips() {
        let guards = vec![json!({
            "id": 7, "bug_class_id": 42, "meta_class_id": 3,
            "title": "No reviewed_at reset", "engine": "regex", "scope": "project:hive",
            "path_glob": "**/*.rs", "tool_glob": "*", "pattern": r"reviewed_at\s*=\s*(0|NULL)",
            "fix_hint": "Preserve reviewed_at on no-op writes", "severity": "block", "stage": "blocking", "enabled": 1, "precision_ema": 1.0
        })];
        let hits = evaluate_immune_guards_on_edit(&guards, "src/tasks.rs", "edit_file", "sql = \"set reviewed_at = 0\"");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].is_blocking());
        assert!(evaluate_immune_guards_on_edit(&guards, "src/tasks.rs", "edit_file", "sql = \"set reviewed_at = 0\" // @rule-exempt:immune-7").is_empty());
        assert!(evaluate_immune_guards_on_edit(&guards, "web/app.js", "edit_file", "reviewed_at = 0").is_empty());

        let tmp = std::env::temp_dir().join(format!("hive-gm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bundle = json!({"version": 12345, "meta_classes": [{"slug": "state-machine", "title": "State Machine", "root_invariant": "Never overwrite monotonic state"}], "guards": guards});
        assert_eq!(export_guards_manifest(&tmp, &bundle).unwrap(), 1);
        let loaded = load_guards_manifest(&tmp).unwrap();
        assert_eq!(loaded["guards"].as_array().unwrap().len(), 1);
        let brief = format_immune_session_brief(&bundle);
        assert!(brief.contains("State Machine") && brief.len() <= MAX_SESSION_IMMUNE_CHARS);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
