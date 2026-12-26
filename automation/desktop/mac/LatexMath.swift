import AppKit
import Foundation

/// Zero-dependency native LaTeX math renderer for macOS `NSAttributedString`.
/// Handles inline `$...$` / `\(...\)` and display `$$...$$` / `\[...\]` with real
/// Cocoa `.baselineOffset` scripts, Greek/physics symbols, accents, fractions, roots,
/// font styles, and environments while never false-matching currency (`$15`, `$5-$10`).
enum LatexMathRenderer {
    private static let lowerGreek: [String: String] = [
        "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "epsilon": "ϵ", "varepsilon": "ε",
        "zeta": "ζ", "eta": "η", "theta": "θ", "vartheta": "ϑ", "iota": "ι", "kappa": "κ", "varkappa": "ϰ",
        "lambda": "λ", "mu": "μ", "nu": "ν", "xi": "ξ", "pi": "π", "varpi": "ϖ",
        "rho": "ρ", "varrho": "ϱ", "sigma": "σ", "varsigma": "ς", "tau": "τ", "upsilon": "υ",
        "phi": "ϕ", "varphi": "φ", "chi": "χ", "psi": "ψ", "omega": "ω",
    ]
    private static let upperGreek: [String: String] = [
        "Gamma": "Γ", "Delta": "Δ", "Theta": "Θ", "Lambda": "Λ", "Xi": "Ξ",
        "Pi": "Π", "Sigma": "Σ", "Upsilon": "Υ", "Phi": "Φ", "Psi": "Ψ", "Omega": "Ω",
    ]
    private static let symbols: [String: String] = [
        "Box": "□", "square": "□", "blacksquare": "■", "nabla": "∇", "partial": "∂", "hbar": "ℏ", "ell": "ℓ",
        "infty": "∞", "aleph": "ℵ", "Re": "ℜ", "Im": "ℑ", "wp": "℘", "emptyset": "∅", "varnothing": "∅",
        "sim": "∼", "simeq": "≃", "approx": "≈", "equiv": "≡", "cong": "≅", "propto": "∝", "doteq": "≐", "triangleq": "≜",
        "neq": "≠", "ne": "≠", "le": "≤", "leq": "≤", "ge": "≥", "geq": "≥", "ll": "≪", "gg": "≫", "lesssim": "≲", "gtrsim": "≳",
        "pm": "±", "mp": "∓", "times": "×", "div": "÷", "cdot": "·", "ast": "∗", "star": "⋆", "circ": "∘", "bullet": "•",
        "oplus": "⊕", "otimes": "⊗", "odot": "⊙", "dagger": "†", "ddagger": "‡", "perp": "⊥", "parallel": "∥", "angle": "∠",
        "to": "→", "rightarrow": "→", "leftarrow": "←", "leftrightarrow": "↔", "mapsto": "↦",
        "Rightarrow": "⇒", "implies": "⇒", "Leftarrow": "⇐", "Leftrightarrow": "⇔", "iff": "⇔",
        "uparrow": "↑", "downarrow": "↓", "updownarrow": "↕",
        "in": "∈", "notin": "∉", "ni": "∋", "subset": "⊂", "subseteq": "⊆", "supset": "⊃", "supseteq": "⊇",
        "cup": "∪", "cap": "∩", "setminus": "∖", "forall": "∀", "exists": "∃", "neg": "¬", "lnot": "¬",
        "land": "∧", "wedge": "∧", "lor": "∨", "vee": "∨", "mid": "∣", "nmid": "∤",
        "sum": "∑", "prod": "∏", "coprod": "∐", "int": "∫", "iint": "∬", "iiint": "∭", "oint": "∮",
        "dots": "…", "ldots": "…", "cdots": "⋯", "vdots": "⋮", "ddots": "⋱",
        "langle": "⟨", "rangle": "⟩", "lceil": "⌈", "rceil": "⌉", "lfloor": "⌊", "rfloor": "⌋",
        "triangle": "△", "therefore": "∴", "because": "∵", "prime": "′", "degree": "°", "backslash": "\\",
        "{": "{", "}": "}", "%": "%", "_": "_", "$": "$", "&": "&", "#": "#", "|": "‖",
        ",": "\u{2009}", ":": "\u{2005}", ";": "\u{2004}", " ": " ", "quad": "\u{2001}", "qquad": "\u{2001}\u{2001}", "!": "",
    ]
    private static let spacedOps: Set<String> = [
        "=", "+", "−", "<", ">", "∼", "≃", "≈", "≡", "≅", "∝", "≠", "≤", "≥", "≪", "≫", "≲", "≳",
        "±", "∓", "→", "←", "↔", "⇒", "⇐", "⇔", "↦", "∈", "∉", "⊂", "⊆", "⊃", "⊇", "∪", "∩", "⊕", "⊗", "∧", "∨",
    ]
    private static let funcs: Set<String> = [
        "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh",
        "exp", "log", "ln", "lg", "lim", "limsup", "liminf", "sup", "inf", "max", "min",
        "arg", "det", "dim", "gcd", "hom", "ker", "Pr", "deg", "Tr", "tr", "rank", "diag", "sgn",
    ]
    private static let accents: [String: String] = [
        "dot": "\u{0307}", "ddot": "\u{0308}", "hat": "\u{0302}", "widehat": "\u{0302}",
        "bar": "\u{0304}", "overline": "\u{0304}", "tilde": "\u{0303}", "widetilde": "\u{0303}",
        "vec": "\u{20D7}", "underline": "\u{0332}",
    ]
    private static let bbMap: [Character: String] = [
        "R": "ℝ", "C": "ℂ", "Z": "ℤ", "N": "ℕ", "Q": "ℚ", "P": "ℙ", "E": "𝔼", "H": "ℍ",
        "F": "𝔽", "T": "𝕋", "S": "𝕊", "K": "𝕂", "A": "𝔸", "B": "𝔹", "D": "𝔻", "G": "𝔾",
        "I": "𝕀", "L": "𝕃", "M": "𝕄", "O": "𝕆", "U": "𝕌", "V": "𝕍", "W": "𝕎", "X": "𝕏", "Y": "𝕐", "1": "𝟙",
    ]
    private static let calMap: [Character: String] = [
        "A": "𝒜", "B": "ℬ", "C": "𝒞", "D": "𝒟", "E": "ℰ", "F": "ℱ", "G": "𝒢", "H": "ℋ",
        "I": "ℐ", "J": "𝒥", "K": "𝒦", "L": "ℒ", "M": "ℳ", "N": "𝒩", "O": "𝒪", "P": "𝒫",
        "Q": "𝒬", "R": "ℛ", "S": "𝒮", "T": "𝒯", "U": "𝒰", "V": "𝒱", "W": "𝒲", "X": "𝒳", "Y": "𝒴", "Z": "𝒵",
    ]
    private static let ignoredCmds: Set<String> = [
        "left", "right", "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl", "Biggr",
        "displaystyle", "textstyle", "scriptstyle", "scriptscriptstyle", "limits", "nolimits", "nonumber", "notag",
    ]

    struct SpanMatch {
        let range: NSRange
        let tex: String
        let display: Bool
    }

    /// Finds the next valid inline/display math span (`$$...$$`, `\[...\]`, `\(...\)`, or currency-safe `$...$`)
    /// at or after `from` (UTF-16 index) in `raw`, skipping escaped `\$`.
    static func nextMathSpan(in raw: NSString, from start: Int) -> SpanMatch? {
        let len = raw.length
        var i = start
        while i < len {
            let ch = raw.character(at: i)
            if ch == 92 { // '\'
                if i + 1 < len {
                    let nxt = raw.character(at: i + 1)
                    if nxt == 40 || nxt == 91 { // '\(' or '\['
                        let closeChar: unichar = nxt == 40 ? 41 : 93
                        let closeSeq = nxt == 40 ? "\\)" : "\\]"
                        let r = raw.range(of: closeSeq, options: [], range: NSRange(location: i + 2, length: len - (i + 2)))
                        if r.location != NSNotFound {
                            let body = raw.substring(with: NSRange(location: i + 2, length: r.location - (i + 2)))
                            if !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                _ = closeChar
                                return SpanMatch(range: NSRange(location: i, length: r.location + 2 - i), tex: body, display: nxt == 91)
                            }
                        }
                    }
                }
                i += 2
                continue
            }
            if ch == 36 { // '$'
                let isDouble = (i + 1 < len && raw.character(at: i + 1) == 36)
                if isDouble {
                    let r = raw.range(of: "$$", options: [], range: NSRange(location: i + 2, length: len - (i + 2)))
                    if r.location != NSNotFound {
                        let body = raw.substring(with: NSRange(location: i + 2, length: r.location - (i + 2)))
                        if !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            return SpanMatch(range: NSRange(location: i, length: r.location + 2 - i), tex: body, display: true)
                        }
                    }
                    i += 2
                    continue
                }
                if i + 1 < len && !isSpace(raw.character(at: i + 1)) {
                    var j = i + 1
                    while j < len {
                        let cj = raw.character(at: j)
                        if cj == 92 { j += 2; continue }
                        if cj == 10 { break }
                        if cj == 36 {
                            let prevSp = isSpace(raw.character(at: j - 1))
                            let nextCh = (j + 1 < len) ? raw.character(at: j + 1) : 0
                            let nextDigit = nextCh >= 48 && nextCh <= 57
                            let nextDollar = nextCh == 36
                            if !prevSp && !nextDigit && !nextDollar {
                                let body = raw.substring(with: NSRange(location: i + 1, length: j - (i + 1)))
                                if !body.isEmpty {
                                    return SpanMatch(range: NSRange(location: i, length: j + 1 - i), tex: body, display: false)
                                }
                            }
                            break
                        }
                        j += 1
                    }
                }
            }
            i += 1
        }
        return nil
    }

    private static func isSpace(_ c: unichar) -> Bool { c == 32 || c == 9 || c == 10 || c == 13 }

    private enum Variant { case normal, upright, bold, blackboard, calligraphic }

    private struct Parser {
        let chars: [Character]
        var pos: Int = 0
        let baseFont: NSFont
        let color: NSColor
        let paraStyle: NSParagraphStyle?

        private func font(scale: CGFloat, italic: Bool, bold: Bool) -> NSFont {
            let sz = max(9.0, baseFont.pointSize * scale)
            var f = NSFont(descriptor: baseFont.fontDescriptor, size: sz) ?? NSFont.systemFont(ofSize: sz)
            let mgr = NSFontManager.shared
            if bold { f = mgr.convert(f, toHaveTrait: .boldFontMask) }
            if italic { f = mgr.convert(f, toHaveTrait: .italicFontMask) }
            else { f = mgr.convert(f, toNotHaveTrait: .italicFontMask) }
            return f
        }

        private func attrs(scale: CGFloat, baseline: CGFloat, italic: Bool, bold: Bool) -> [NSAttributedString.Key: Any] {
            var a: [NSAttributedString.Key: Any] = [.font: font(scale: scale, italic: italic, bold: bold), .foregroundColor: color]
            if baseline != 0 { a[.baselineOffset] = baseline }
            if let paraStyle { a[.paragraphStyle] = paraStyle }
            return a
        }

        mutating func skipSpaces() {
            while pos < chars.count && chars[pos].isWhitespace { pos += 1 }
        }

        mutating func readBracedRaw() -> String {
            skipSpaces()
            guard pos < chars.count else { return "" }
            if chars[pos] != "{" {
                if chars[pos] == "\\" {
                    let s = readCommand()
                    return "\\" + s
                }
                let c = chars[pos]; pos += 1; return String(c)
            }
            pos += 1
            var depth = 1, out = ""
            while pos < chars.count && depth > 0 {
                let c = chars[pos]; pos += 1
                if c == "\\" && pos < chars.count { out.append(c); out.append(chars[pos]); pos += 1; continue }
                if c == "{" { depth += 1; out.append(c) }
                else if c == "}" { depth -= 1; if depth > 0 { out.append(c) } }
                else { out.append(c) }
            }
            return out
        }

        mutating func readCommand() -> String {
            guard pos < chars.count && chars[pos] == "\\" else { return "" }
            pos += 1
            guard pos < chars.count else { return "" }
            if !chars[pos].isLetter { let c = chars[pos]; pos += 1; return String(c) }
            var name = ""
            while pos < chars.count && chars[pos].isLetter { name.append(chars[pos]); pos += 1 }
            return name
        }

        mutating func readAtom(scale: CGFloat, baseline: CGFloat, variant: Variant, depth: Int) -> NSMutableAttributedString {
            skipSpaces()
            guard pos < chars.count, depth < 10 else { return NSMutableAttributedString() }
            let c = chars[pos]
            if c == "{" {
                let inner = readBracedRaw()
                var sub = Parser(chars: Array(inner), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return sub.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
            }
            if c == "\\" {
                let cmd = readCommand()
                return renderCommand(cmd, scale: scale, baseline: baseline, variant: variant, depth: depth)
            }
            pos += 1
            if c == "-" {
                return NSMutableAttributedString(string: "−", attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if c == "'" {
                return NSMutableAttributedString(string: "′", attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if c.isNumber {
                var num = String(c)
                while pos < chars.count && (chars[pos].isNumber || (chars[pos] == "." && pos + 1 < chars.count && chars[pos + 1].isNumber)) {
                    num.append(chars[pos]); pos += 1
                }
                return NSMutableAttributedString(string: num, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if c.isLetter {
                let mapped: String
                let italic: Bool
                switch variant {
                case .blackboard: mapped = LatexMathRenderer.bbMap[c] ?? String(c); italic = false
                case .calligraphic: mapped = LatexMathRenderer.calMap[c] ?? String(c); italic = false
                case .upright: mapped = String(c); italic = false
                case .bold: mapped = String(c); italic = false
                case .normal: mapped = String(c); italic = true
                }
                return NSMutableAttributedString(string: mapped, attributes: attrs(scale: scale, baseline: baseline, italic: italic, bold: variant == .bold))
            }
            let s = String(c)
            let sp = LatexMathRenderer.spacedOps.contains(s) && scale >= 0.9 ? " \(s) " : s
            return NSMutableAttributedString(string: sp, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
        }

        mutating func renderCommand(_ cmd: String, scale: CGFloat, baseline: CGFloat, variant: Variant, depth: Int) -> NSMutableAttributedString {
            if cmd == "\\" { return NSMutableAttributedString(string: "\n", attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: false)) }
            if LatexMathRenderer.ignoredCmds.contains(cmd) {
                if (cmd == "left" || cmd == "right") {
                    skipSpaces()
                    if pos < chars.count && chars[pos] == "." { pos += 1 }
                }
                return NSMutableAttributedString()
            }
            if cmd == "text" || cmd == "textrm" || cmd == "mbox" || cmd == "hbox" || cmd == "operatorname" {
                let raw = readBracedRaw()
                return NSMutableAttributedString(string: raw, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if cmd == "mathrm" || cmd == "mathsf" || cmd == "mathtt" {
                let raw = readBracedRaw()
                var sub = Parser(chars: Array(raw), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return sub.parseAll(scale: scale, baseline: baseline, variant: .upright, depth: depth + 1)
            }
            if cmd == "mathbf" || cmd == "boldsymbol" || cmd == "bm" {
                let raw = readBracedRaw()
                var sub = Parser(chars: Array(raw), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return sub.parseAll(scale: scale, baseline: baseline, variant: .bold, depth: depth + 1)
            }
            if cmd == "mathbb" {
                let raw = readBracedRaw()
                var sub = Parser(chars: Array(raw), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return sub.parseAll(scale: scale, baseline: baseline, variant: .blackboard, depth: depth + 1)
            }
            if cmd == "mathcal" || cmd == "mathscr" {
                let raw = readBracedRaw()
                var sub = Parser(chars: Array(raw), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return sub.parseAll(scale: scale, baseline: baseline, variant: .calligraphic, depth: depth + 1)
            }
            if cmd == "frac" || cmd == "dfrac" || cmd == "tfrac" || cmd == "cfrac" {
                let numR = readBracedRaw(), denR = readBracedRaw()
                var np = Parser(chars: Array(numR), baseFont: baseFont, color: color, paraStyle: paraStyle)
                var dp = Parser(chars: Array(denR), baseFont: baseFont, color: color, paraStyle: paraStyle)
                let na = np.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
                let da = dp.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
                let out = NSMutableAttributedString()
                let opA = attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold)
                let wrapN = numR.contains("+") || numR.contains("-") || numR.contains(" ")
                let wrapD = denR.contains("+") || denR.contains("-") || denR.contains(" ")
                if wrapN { out.append(NSAttributedString(string: "(", attributes: opA)) }
                out.append(na)
                if wrapN { out.append(NSAttributedString(string: ")", attributes: opA)) }
                out.append(NSAttributedString(string: "/", attributes: opA))
                if wrapD { out.append(NSAttributedString(string: "(", attributes: opA)) }
                out.append(da)
                if wrapD { out.append(NSAttributedString(string: ")", attributes: opA)) }
                return out
            }
            if cmd == "sqrt" {
                skipSpaces()
                var idxStr = ""
                if pos < chars.count && chars[pos] == "[" {
                    pos += 1
                    while pos < chars.count && chars[pos] != "]" { idxStr.append(chars[pos]); pos += 1 }
                    if pos < chars.count { pos += 1 }
                }
                let bodyR = readBracedRaw()
                var bp = Parser(chars: Array(bodyR), baseFont: baseFont, color: color, paraStyle: paraStyle)
                let ba = bp.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
                let out = NSMutableAttributedString()
                if !idxStr.isEmpty {
                    out.append(NSAttributedString(string: idxStr, attributes: attrs(scale: scale * 0.68, baseline: baseline + baseFont.pointSize * scale * 0.34, italic: false, bold: false)))
                }
                let opA = attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold)
                out.append(NSAttributedString(string: "√", attributes: opA))
                let wrap = ba.length > 1
                if wrap { out.append(NSAttributedString(string: "(", attributes: opA)) }
                out.append(ba)
                if wrap { out.append(NSAttributedString(string: ")", attributes: opA)) }
                return out
            }
            if cmd == "binom" || cmd == "dbinom" || cmd == "tbinom" {
                let a = readBracedRaw(), b = readBracedRaw()
                var ap = Parser(chars: Array(a), baseFont: baseFont, color: color, paraStyle: paraStyle)
                var bp = Parser(chars: Array(b), baseFont: baseFont, color: color, paraStyle: paraStyle)
                let opA = attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold)
                let out = NSMutableAttributedString(string: "(", attributes: opA)
                out.append(ap.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1))
                out.append(NSAttributedString(string: " choose ", attributes: opA))
                out.append(bp.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1))
                out.append(NSAttributedString(string: ")", attributes: opA))
                return out
            }
            if let comb = LatexMathRenderer.accents[cmd] {
                let inner = readBracedRaw()
                var ip = Parser(chars: Array(inner), baseFont: baseFont, color: color, paraStyle: paraStyle)
                let res = ip.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
                if res.length > 0 {
                    res.append(NSAttributedString(string: comb, attributes: res.attributes(at: res.length - 1, effectiveRange: nil)))
                }
                return res
            }
            if cmd == "begin" {
                let env = readBracedRaw()
                let endTok = "\\end{\(env)}"
                let rest = String(chars[pos...])
                let inner: String
                if let r = rest.range(of: endTok) {
                    inner = String(rest[..<r.lowerBound])
                    pos += rest.distance(from: rest.startIndex, to: r.upperBound)
                } else {
                    inner = rest; pos = chars.count
                }
                let cleaned = inner.replacingOccurrences(of: "&", with: " ")
                var ep = Parser(chars: Array(cleaned), baseFont: baseFont, color: color, paraStyle: paraStyle)
                return ep.parseAll(scale: scale, baseline: baseline, variant: variant, depth: depth + 1)
            }
            if let g = LatexMathRenderer.lowerGreek[cmd] {
                return NSMutableAttributedString(string: g, attributes: attrs(scale: scale, baseline: baseline, italic: variant == .normal, bold: variant == .bold))
            }
            if let g = LatexMathRenderer.upperGreek[cmd] {
                return NSMutableAttributedString(string: g, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if LatexMathRenderer.funcs.contains(cmd) {
                return NSMutableAttributedString(string: cmd, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            if let sym = LatexMathRenderer.symbols[cmd] {
                let sp = LatexMathRenderer.spacedOps.contains(sym) && scale >= 0.9 ? " \(sym) " : sym
                return NSMutableAttributedString(string: sp, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
            }
            return NSMutableAttributedString(string: cmd, attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: variant == .bold))
        }

        mutating func parseAll(scale: CGFloat, baseline: CGFloat, variant: Variant, depth: Int) -> NSMutableAttributedString {
            let out = NSMutableAttributedString()
            guard depth < 10 else { return out }
            while pos < chars.count {
                skipSpaces()
                guard pos < chars.count else { break }
                if chars[pos] == "}" { pos += 1; break }
                if chars[pos] == "&" { pos += 1; out.append(NSAttributedString(string: "  ", attributes: attrs(scale: scale, baseline: baseline, italic: false, bold: false))); continue }
                let atom: NSMutableAttributedString
                if chars[pos] == "^" || chars[pos] == "_" {
                    atom = NSMutableAttributedString()
                } else {
                    atom = readAtom(scale: scale, baseline: baseline, variant: variant, depth: depth)
                }
                out.append(atom)
                // Attach any trailing ^ / _ scripts (both orders supported: x^a_b or x_b^a)
                while true {
                    let save = pos
                    skipSpaces()
                    guard pos < chars.count, (chars[pos] == "^" || chars[pos] == "_") else { pos = save; break }
                    let isSup = chars[pos] == "^"
                    pos += 1
                    let nextScale = max(0.62, scale * 0.74)
                    let shift = baseFont.pointSize * scale * (isSup ? 0.36 : -0.22)
                    let script = readAtom(scale: nextScale, baseline: baseline + shift, variant: variant, depth: depth + 1)
                    out.append(script)
                }
            }
            return out
        }
    }

    static func render(_ tex: String, baseFont: NSFont, color: NSColor, paraStyle: NSParagraphStyle? = nil, display: Bool = false) -> NSAttributedString {
        let f = display ? (NSFont(descriptor: baseFont.fontDescriptor, size: baseFont.pointSize * 1.12) ?? baseFont) : baseFont
        var p = Parser(chars: Array(tex.trimmingCharacters(in: .whitespacesAndNewlines)), baseFont: f, color: color, paraStyle: paraStyle)
        return p.parseAll(scale: 1.0, baseline: 0.0, variant: .normal, depth: 0)
    }
}
