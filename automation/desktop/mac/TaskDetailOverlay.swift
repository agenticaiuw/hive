import SwiftUI

struct TaskDetailOverlayCard: View {
    let tid: Int
    @ObservedObject var s: IdeStore
    @Binding var showLiveApp: Bool
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    let focusToken: Int
    let keptUnread: Bool
    let onClose: () -> Void
    let onQuote: (String) -> Void
    let onPickElement: (WorkspaceElementRef) -> Void
    let onDropFile: (URL) -> Void
    let onFollowUp: (TaskItem) -> Void
    let onSelectTask: (Int) -> Void
    let onToggleKeepUnread: (TaskItem) -> Void

    var body: some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let title = item.map { CalmRailModel.cleanTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? "Task"
        let rawSessTasks = item.map { t in
            s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey }
        } ?? []
        let sessTasks = IdeStore.sortPanelTasks(rawSessTasks)

        ModalBackdrop(onDismiss: onClose) {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    if let item {
                        Circle().fill(CalmRailModel.taskRowDotColor(for: item)).frame(width: 7, height: 7)
                    }
                    Text(title)
                        .font(Ink.subheadFont)
                        .foregroundStyle(Ink.text)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(title)
                    Spacer(minLength: 8)
                    if let item, item.hasView {
                        HStack(spacing: 2) {
                            overlayTab("Task", on: !showLiveApp) { showLiveApp = false }
                            overlayTab("Live App", on: showLiveApp) { showLiveApp = true }
                        }.padding(3).background(Ink.bg, in: Capsule())
                    }
                    Button("Esc", action: onClose)
                        .buttonStyle(HandPlain()).handCursor()
                        .font(mono(12)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 8).frame(height: 24)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                        .help("Close task overlay (Esc)")
                }
                .padding(.horizontal, 18).padding(.vertical, 12)
                .background(Ink.card)
                Hair()
                if let item {
                    if item.hasView && showLiveApp {
                        ObjectiveDashboardView(
                            t: item,
                            onQuote: onQuote,
                            onPickElement: onPickElement,
                            onDropFile: onDropFile,
                            s: s
                        ).id(item.id)
                    } else {
                        TaskOutcomeWorkspaceView(
                            item: item,
                            sessionTasks: sessTasks,
                            keptUnread: keptUnread,
                            centeredMaxWidth: CalmRailModel.readableColumnMaxWidth,
                            showInlineDecisionSubmit: true,
                            s: s,
                            onQuote: onQuote,
                            onFollowUp: onFollowUp,
                            onSelectTask: onSelectTask,
                            onToggleKeepUnread: { onToggleKeepUnread(item) }
                        ).id(item.id)
                    }
                    if !item.isOwnerTask {
                        Hair()
                        Composer(
                            s: s,
                            files: s.filesBinding(for: s.activeDraftKey),
                            pendingQuote: $pendingQuote,
                            pendingElement: $pendingElement,
                            pendingAttachments: $pendingAttachments,
                            focusToken: focusToken,
                            fullWidth: false,
                            sessionLevel: true
                        )
                        .padding(.horizontal, 12)
                        .background(Ink.bg)
                    }
                } else {
                    VStack(spacing: 10) {
                        Spinner()
                        Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minWidth: 560, idealWidth: 820, maxWidth: 860, minHeight: 460, idealHeight: 680, maxHeight: 760)
            .background(Ink.bg)
        }
    }

    private func overlayTab(_ title: String, on: Bool, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            Text(title)
                .font(Ink.metaFont(.medium))
                .foregroundStyle(on ? Ink.text : Ink.muted)
                .padding(.horizontal, 10).frame(height: 24)
                .background(on ? Ink.on : Color.clear, in: Capsule())
                .contentShape(Capsule())
        }.buttonStyle(HandPlain()).handCursor().fixedSize()
    }
}
