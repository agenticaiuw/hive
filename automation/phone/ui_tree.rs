//! WDA UI tree XML parsing, image dimension detection, and visible label extraction.

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UiElem {
    pub role: String,
    pub label: String,
    pub value: String,
    pub cx: i64,
    pub cy: i64,
    pub enabled: bool,
}

fn jpeg_width(b: &[u8]) -> Option<u32> {
    let mut i = if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 { 2 } else { return None };
    while i + 1 < b.len() {
        while i < b.len() && b[i] != 0xFF { i += 1; }
        while i < b.len() && b[i] == 0xFF { i += 1; }
        if i >= b.len() { break; }
        let m = b[i]; i += 1;
        if matches!(m, 0xD9 | 0xDA) { break; }
        if matches!(m, 0x00 | 0x01 | 0xD0..=0xD8) { continue; }
        if i + 2 > b.len() { break; }
        let len = u16::from_be_bytes([b[i], b[i + 1]]) as usize;
        if len < 2 || i + len > b.len() { break; }
        if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) && len >= 7 {
            return Some(u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32).filter(|&w| w > 0);
        }
        i += len;
    }
    None
}

pub(crate) fn detect_image(b: &[u8]) -> (&'static str, Option<u32>) {
    if b.starts_with(b"\x89PNG") {
        ("image/png", (b.len() >= 20).then(|| u32::from_be_bytes([b[16], b[17], b[18], b[19]])).filter(|&w| w > 0))
    } else if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xD8 {
        ("image/jpeg", jpeg_width(b))
    } else {
        ("image/png", None)
    }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#10;", " ")
        .replace("&amp;", "&")
}

fn clean_text(raw: &str, max: usize) -> String {
    let s: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>().trim_end())
    } else {
        s
    }
}

pub(crate) fn parse_ui_tree(xml: &str) -> Vec<UiElem> {
    let mut out = Vec::new();
    for part in xml.split("<XCUIElementType").skip(1) {
        if out.len() >= 160 {
            break;
        }
        let hdr = part.split('>').next().unwrap_or("");
        let kind = hdr.split_whitespace().next().unwrap_or("").trim_end_matches('/');
        let attr = |k: &str| {
            hdr.split(&format!(" {k}=\""))
                .nth(1)
                .and_then(|v| v.split('"').next())
                .map(unescape_xml)
                .unwrap_or_default()
        };
        if attr("visible") != "true" {
            continue;
        }
        let (x, y, w, h): (i64, i64, i64, i64) = (
            attr("x").parse().unwrap_or(0),
            attr("y").parse().unwrap_or(0),
            attr("width").parse().unwrap_or(0),
            attr("height").parse().unwrap_or(0),
        );
        if w <= 0
            || h <= 0
            || matches!(
                kind,
                "Any"
                    | "Application"
                    | "Window"
                    | "Group"
                    | "ScrollView"
                    | "Table"
                    | "CollectionView"
                    | "NavigationBar"
                    | "TabBar"
                    | "Toolbar"
                    | "StatusBar"
                    | "Keyboard"
                    | "WebView"
                    | "LayoutArea"
                    | "LayoutItem"
                    | "ScrollBar"
            )
        {
            continue;
        }
        let (lr, nr) = (attr("label"), attr("name"));
        let label = clean_text(if !lr.is_empty() { &lr } else { &nr }, 80);
        let value =
            if kind.to_lowercase().contains("secure") { String::new() } else { clean_text(&attr("value"), 80) };
        let inter = matches!(
            kind,
            "Button"
                | "TextField"
                | "SecureTextField"
                | "SearchField"
                | "TextView"
                | "Link"
                | "Switch"
                | "Toggle"
                | "CheckBox"
                | "RadioButton"
                | "Slider"
                | "Cell"
                | "Tab"
                | "MenuItem"
                | "Icon"
                | "Key"
                | "PickerWheel"
                | "Stepper"
                | "SegmentedControl"
        );
        if (!inter || kind == "Other") && label.is_empty() && value.is_empty() {
            continue;
        }
        out.push(UiElem {
            role: if kind == "StaticText" { "text".into() } else { kind.to_lowercase() },
            label,
            value,
            cx: x + w / 2,
            cy: y + h / 2,
            enabled: attr("enabled") != "false",
        });
    }
    out
}

pub(crate) fn format_ui_tree(app: &str, elems: &[UiElem], query: &str) -> String {
    let q = query.trim().to_lowercase();
    let hdr = if app.is_empty() { "iPhone".into() } else { format!("iPhone ({app})") };
    let lines: Vec<String> = elems
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            q.is_empty()
                || e.role.contains(&q)
                || e.label.to_lowercase().contains(&q)
                || e.value.to_lowercase().contains(&q)
        })
        .map(|(i, e)| {
            let mut l = format!("[{i}] {}", e.role);
            if !e.label.is_empty() {
                l += &format!(" {:?}", e.label);
            }
            if !e.value.is_empty() && e.value != e.label {
                l += &format!(" value={:?}", e.value);
            }
            l += &format!(" @({},{})", e.cx, e.cy);
            if !e.enabled {
                l += " [disabled]";
            }
            l
        })
        .collect();
    let sum = if q.is_empty() {
        format!("{hdr} — {} elements", lines.len())
    } else {
        format!("{hdr} — {} matching {query:?} (of {} cached)", lines.len(), elems.len())
    };
    if lines.is_empty() {
        format!("{sum}\n(no matching elements)")
    } else {
        format!("{sum}\n{}", lines.join("\n"))
    }
}

pub(crate) fn visible_labels(tree: &str) -> String {
    let mut out = String::new();
    for tag in tree.split("<XCUIElementType").skip(1) {
        let t = tag.split('>').next().unwrap_or("");
        let attr = |k: &str| t.split(&format!(" {k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("");
        if attr("visible") == "true" {
            out += &attr("label").to_lowercase();
            out.push(' ');
        }
    }
    out
}
