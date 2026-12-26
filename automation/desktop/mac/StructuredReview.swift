import AppKit; import Foundation; import SwiftUI

struct StructuredReviewState: Equatable {
    let fields: [ClarifyField]; let defaults: [String: String]; var values: [String: String]
    static func normalizedInitialValue(for f: ClarifyField) -> String {
        let raw = f.defaultValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if f.kind == "toggle" || f.kind == "confirm" { return ["true", "yes", "1", "on", "confirmed"].contains(raw.lowercased()) ? "true" : "false" }
        return (f.kind == "choice" && raw.isEmpty && !f.required) ? (f.options.first ?? "") : raw
    }
    init(fields: [ClarifyField]) { self.fields = fields; let m = Dictionary(uniqueKeysWithValues: fields.map { ($0.id, Self.normalizedInitialValue(for: $0)) }); defaults = m; values = m }
    func value(for id: String) -> String { values[id] ?? defaults[id] ?? "" }; mutating func setValue(_ next: String, for id: String) { values[id] = next }
    func boolValue(for id: String) -> Bool { ["true", "yes", "1", "on", "confirmed"].contains(value(for: id).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }; mutating func setBool(_ on: Bool, for id: String) { values[id] = on ? "true" : "false" }
    func multiSelection(for id: String) -> [String] { value(for: id).split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty } }
    mutating func toggleMultiOption(_ opt: String, for id: String) { var l = multiSelection(for: id); if let i = l.firstIndex(of: opt) { l.remove(at: i) } else { l.append(opt) }; values[id] = l.joined(separator: ", ") }
    func isFieldEdited(_ f: ClarifyField) -> Bool { value(for: f.id).trimmingCharacters(in: .whitespacesAndNewlines) != (defaults[f.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }; var editedCount: Int { fields.filter(isFieldEdited).count }; var isModified: Bool { editedCount > 0 }
    var missingRequiredFields: [ClarifyField] { fields.filter { $0.required && ($0.kind == "confirm" ? !boolValue(for: $0.id) : value(for: $0.id).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) } }; var canSubmit: Bool { missingRequiredFields.isEmpty }; var primaryButtonLabel: String { isModified ? "Submit choices" : "Approve defaults" }
    mutating func resetToDefaults() { values = defaults }; func answersPayload() -> [String: String] { Dictionary(uniqueKeysWithValues: fields.map { ($0.id, value(for: $0.id).trimmingCharacters(in: .whitespacesAndNewlines)) }) }
    func formattedSummary(note: String = "") -> String { var lines = fields.map { f in let r = value(for: f.id).trimmingCharacters(in: .whitespacesAndNewlines); let v = f.kind == "toggle" ? (boolValue(for: f.id) ? "Yes" : "No") : (f.kind == "confirm" ? (boolValue(for: f.id) ? "Confirmed" : "Not confirmed") : (r.isEmpty ? "(blank)" : r)); return "- \(f.label): \(v)" }; let n = note.trimmingCharacters(in: .whitespacesAndNewlines); if !n.isEmpty { lines.append("Note: \(n)") }; return lines.joined(separator: "\n") }
}
extension IdeStore {
    func submitStructuredClarify(task: TaskItem, answers: [String: String], summary: String, note: String = "") async -> Bool {
        guard task.id > 0, !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        var body: [String: Any] = ["answers": answers, "answer": summary, "client_msg_id": UUID().uuidString]; let n = note.trimmingCharacters(in: .whitespacesAndNewlines); if !n.isEmpty { body["note"] = n }
        let prev = answeredClarifyKey, subKey = Composer.clarifyKey(for: task); answeredClarifyKey = subKey
        if let idx = tasks.firstIndex(where: { $0.id == task.id && $0.status == "needs" }) { tasks[idx].status = "working" }
        guard await api("POST", "/api/tasks/\(task.id)/clarify", body: body, timeout: 30, idempotent: true) != nil else { if answeredClarifyKey == subKey { answeredClarifyKey = prev }; refreshState(); return false }
        clearDraftNow("chat:\(task.id)"); flash("Review submitted"); refreshState(); refreshChat(); return true
    }
    func submitClarifyReply(task: TaskItem, option: ClarifyOption?, note: String) async -> Bool {
        let cleanNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        guard task.id > 0, (option != nil || !cleanNote.isEmpty) else { return false }
        let clientMsgId = UUID().uuidString
        var cb: [String: Any] = ["client_msg_id": clientMsgId]
        let replyText: String
        if let option {
            let ch = option.label.trimmingCharacters(in: .whitespacesAndNewlines)
            let det = option.detail.trimmingCharacters(in: .whitespacesAndNewlines)
            cb["option_index"] = option.index; cb["choice"] = option.label; cb["detail"] = option.detail; cb["note"] = cleanNote
            var r = det.isEmpty ? "Clarification selected: \(ch)" : "Clarification selected: \(ch) — \(det)"
            if !cleanNote.isEmpty && cleanNote.caseInsensitiveCompare(ch) != .orderedSame { r += "\nAdditional owner note: \(cleanNote)" }
            replyText = r
        } else {
            cb["choice"] = cleanNote; cb["answer"] = cleanNote; cb["note"] = ""
            replyText = cleanNote
        }
        let prev = answeredClarifyKey, subKey = Composer.clarifyKey(for: task)
        answeredClarifyKey = subKey; selectedClarifyOption = nil
        if let idx = tasks.firstIndex(where: { $0.id == task.id && $0.status == "needs" }) { tasks[idx].status = "working" }
        if await tryDeliverToAntigravityDesktop(taskId: task.id, text: replyText, files: []) { cb["delivery"] = "desktop_ui" }
        guard await api("POST", "/api/tasks/\(task.id)/clarify", body: cb, timeout: 30, idempotent: true) != nil else {
            if answeredClarifyKey == subKey { answeredClarifyKey = prev }; refreshState(); return false
        }
        clearDraftNow("chat:\(task.id)"); flash("Reply sent"); refreshState(); refreshChat(); return true
    }
}
struct PillWrapLayout: Layout {
    var spacing: CGFloat = 6, rowSpacing: CGFloat = 6
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize { let maxW = proposal.width ?? .infinity; var x: CGFloat = 0, y: CGFloat = 0, rh: CGFloat = 0, uw: CGFloat = 0; for s in subviews { let sz = s.sizeThatFits(.unspecified); if x > 0 && x + sz.width > maxW { x = 0; y += rh + rowSpacing; rh = 0 }; x += sz.width + spacing; uw = max(uw, x - spacing); rh = max(rh, sz.height) }; return CGSize(width: min(maxW, uw), height: y + rh) }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) { var x = bounds.minX, y = bounds.minY, rh: CGFloat = 0; for s in subviews { let sz = s.sizeThatFits(.unspecified); if x > bounds.minX && x + sz.width > bounds.maxX { x = bounds.minX; y += rh + rowSpacing; rh = 0 }; s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: sz.width, height: sz.height)); x += sz.width + spacing; rh = max(rh, sz.height) } }
}
struct StructuredReviewCard: View {
    let task: TaskItem; @ObservedObject var s: IdeStore
    @State private var review: StructuredReviewState; @State private var extraNote = ""; @State private var showNote = false; @State private var attempted = false; @State private var sending = false; @State private var sent = false; @State private var errMsg = ""
    init(task: TaskItem, s: IdeStore) { self.task = task; self.s = s; _review = State(initialValue: StructuredReviewState(fields: task.clarifyFields)) }
    private var distinctWhy: String { let w = task.why.trimmingCharacters(in: .whitespacesAndNewlines), p = task.decisionPrompt.trimmingCharacters(in: .whitespacesAndNewlines); return (!w.isEmpty && !p.localizedCaseInsensitiveContains(w.prefix(24)) && !w.localizedCaseInsensitiveContains(p.prefix(24))) ? w : "" }
    private func isMono(_ f: ClarifyField) -> Bool { let l = "\(f.id) \(f.placeholder) \(f.defaultValue)".lowercased(); return ["org-", "http://", "https://", "token", "slug", "_id"].contains { l.contains($0) } }
    private func submitAction() { attempted = true; errMsg = ""; guard review.canSubmit, !sending else { return }; sending = true; let a = review.answersPayload(), sum = review.formattedSummary(note: extraNote), n = extraNote; Task { let ok = await s.submitStructuredClarify(task: task, answers: a, summary: sum, note: n); sending = false; if ok { sent = true } else { errMsg = s.lastFailure.isEmpty ? "Couldn’t send review. Try again." : s.lastFailure } } }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if sent { HStack(spacing: 10) { Image(systemName: "checkmark.circle.fill").font(.system(size: 14)).foregroundStyle(Ink.good); Text("Choices submitted — agent resuming").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text); Spacer() }.padding(16) } else {
                VStack(alignment: .leading, spacing: 6) { HStack(alignment: .firstTextBaseline, spacing: 8) { Circle().fill(Ink.honey).frame(width: 6, height: 6); Text(task.decisionPrompt.isEmpty ? "Review details before continuing" : task.decisionPrompt).font(Ink.subheadFont).foregroundStyle(Ink.text).fixedSize(horizontal: false, vertical: true).textSelection(.enabled); Spacer(minLength: 8); if review.isModified { Button("Reset defaults") { review.resetToDefaults(); attempted = false; errMsg = "" }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted) } }; if !distinctWhy.isEmpty { Text(distinctWhy).font(Ink.bodyFont).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) } }.padding(.horizontal, 16).padding(.vertical, 14); Hair()
                VStack(alignment: .leading, spacing: 0) { ForEach(Array(review.fields.enumerated()), id: \.element.id) { idx, f in if idx > 0 { Hair() }; fieldRow(f) } }
                if showNote { Hair(); VStack(alignment: .leading, spacing: 6) { HStack { Text("Additional note").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Spacer(); Button("Remove") { extraNote = ""; showNote = false }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint) }; TextField("Add optional instructions…", text: $extraNote).textFieldStyle(.plain).font(Ink.bodyFont).foregroundStyle(Ink.text).padding(.horizontal, 11).frame(height: 34).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.strong)) }.padding(.horizontal, 16).padding(.vertical, 12) }
                Hair()
                HStack(spacing: 10) {
                    let miss = review.missingRequiredFields.count
                    if !errMsg.isEmpty { Text(errMsg).font(Ink.metaFont).foregroundStyle(Ink.alert).lineLimit(2) } else if miss > 0 { Text("\(miss) required field\(miss == 1 ? "" : "s") remaining").font(Ink.metaFont(.medium)).foregroundStyle(attempted ? Ink.alert : Ink.muted) } else { Text(review.isModified ? "\(review.editedCount) change\(review.editedCount == 1 ? "" : "s") ready" : "Recommended defaults ready").font(Ink.metaFont).foregroundStyle(Ink.muted) }
                    Spacer(minLength: 8)
                    if !showNote { Button("Add note") { showNote = true }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line)) }
                    Button(action: submitAction) { HStack(spacing: 6) { if sending { Spinner() }; Text(sending ? "Sending…" : review.primaryButtonLabel).font(Ink.bodyFont(.medium)) }.foregroundStyle(Ink.onHoney).padding(.horizontal, 14).frame(height: 32).background(Ink.honey.opacity((review.canSubmit && !sending) ? 1.0 : 0.48), in: RoundedRectangle(cornerRadius: 8)).contentShape(RoundedRectangle(cornerRadius: 8)) }.buttonStyle(HandPlain()).handCursor().disabled(sending)
                }.padding(.horizontal, 16).padding(.vertical, 12)
            }
        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line))
        .onChange(of: task.id) { _, _ in review = StructuredReviewState(fields: task.clarifyFields); extraNote = ""; showNote = false; attempted = false; sending = false; sent = false; errMsg = "" }
        .onChange(of: task.clarifyFields) { _, next in if next != review.fields { review = StructuredReviewState(fields: next); attempted = false } }
    }
    @ViewBuilder private func fieldRow(_ f: ClarifyField) -> some View {
        let miss = attempted && review.missingRequiredFields.contains(where: { $0.id == f.id }), ed = review.isFieldEdited(f)
        VStack(alignment: .leading, spacing: 8) {
            switch f.kind {
            case "choice", "multi":
                HStack(spacing: 6) { Text(f.label).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); if ed { Circle().fill(Ink.honey).frame(width: 5, height: 5) }; Spacer() }
                let picked = f.kind == "multi" ? Set(review.multiSelection(for: f.id)) : [review.value(for: f.id)]
                PillWrapLayout(spacing: 6, rowSpacing: 6) { ForEach(f.options, id: \.self) { opt in let on = picked.contains(opt); Button { if f.kind == "multi" { review.toggleMultiOption(opt, for: f.id) } else { review.setValue(opt, for: f.id) } } label: { Text(opt).font(Ink.metaFont(.medium)).foregroundStyle(on ? Ink.text : Ink.muted).padding(.horizontal, 11).frame(height: 29).background(on ? Ink.honeyBg : Ink.bg, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(on ? Ink.honey.opacity(0.55) : Ink.strong)).contentShape(RoundedRectangle(cornerRadius: 7)) }.buttonStyle(HandPlain()).handCursor() } }
            case "toggle": HStack(spacing: 12) { Text(f.label).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).fixedSize(horizontal: false, vertical: true); Spacer(minLength: 8); Toggle("", isOn: Binding(get: { review.boolValue(for: f.id) }, set: { review.setBool($0, for: f.id) })).labelsHidden().toggleStyle(.switch).controlSize(.small) }
            case "confirm": let ok = review.boolValue(for: f.id); Button { review.setBool(!ok, for: f.id) } label: { HStack(spacing: 10) { Image(systemName: ok ? "checkmark.circle.fill" : "circle").font(.system(size: 14, weight: .medium)).foregroundStyle(ok ? Ink.honey : (miss ? Ink.alert : Ink.muted)); Text(f.label).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).fixedSize(horizontal: false, vertical: true); Spacer(minLength: 8); Text(ok ? "Confirmed" : (f.required ? "Required" : "Optional")).font(Ink.metaFont(.medium)).foregroundStyle(ok ? Ink.good : (miss ? Ink.alert : Ink.faint)) }.contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
            case "textarea": HStack(spacing: 6) { Text(f.label).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); if ed { Circle().fill(Ink.honey).frame(width: 5, height: 5) }; Spacer() }; TextEditor(text: Binding(get: { review.value(for: f.id) }, set: { review.setValue($0, for: f.id) })).font(Ink.bodyFont).foregroundStyle(Ink.text).scrollContentBackground(.hidden).padding(8).frame(minHeight: 74).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(miss ? Ink.alert : Ink.strong))
            default: HStack(spacing: 6) { Text(f.label).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); if ed { Circle().fill(Ink.honey).frame(width: 5, height: 5) }; Spacer() }; TextField(f.placeholder.isEmpty ? f.label : f.placeholder, text: Binding(get: { review.value(for: f.id) }, set: { review.setValue($0, for: f.id) })).textFieldStyle(.plain).font(isMono(f) ? mono(12) : Ink.bodyFont).foregroundStyle(Ink.text).padding(.horizontal, 11).frame(height: 36).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(miss ? Ink.alert : Ink.strong))
            }
            if miss { Text(f.kind == "confirm" ? "Please confirm before continuing." : "This field is required.").font(Ink.metaFont).foregroundStyle(Ink.alert) }
        }.padding(.horizontal, 16).padding(.vertical, 12).help(f.hint)
    }
}
