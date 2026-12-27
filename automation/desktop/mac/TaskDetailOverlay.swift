import SwiftUI

struct TaskDetailOverlayCard: View {
    let tid: Int
    @ObservedObject var s: IdeStore
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    let focusToken: Int
    let keptUnread: Bool
    let onClose: () -> Void
    let onQuote: (String) -> Void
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
                        TaskStatusIcon(task: item)
                    }
                    Text(title)
                        .font(Ink.subheadFont)
                        .foregroundStyle(Ink.text)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(title)
                    Spacer(minLength: 8)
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
                    TaskOutcomeWorkspaceView(
                        item: item,
                        sessionTasks: sessTasks,
                        keptUnread: keptUnread,
                        centeredMaxWidth: CalmRailModel.readableColumnMaxWidth,
                        showInlineDecisionSubmit: true,
                        s: s,
                        onQuote: onQuote,
                        onSelectTask: onSelectTask,
                        onToggleKeepUnread: { onToggleKeepUnread(item) }
                    ).id(item.id)
                    if !item.isOwnerTask {
                        Hair()
                        Composer(
                            s: s,
                            files: s.filesBinding(for: IdeStore.taskDetailDraftKey(for: item.id)),
                            pendingQuote: $pendingQuote,
                            pendingElement: $pendingElement,
                            pendingAttachments: $pendingAttachments,
                            focusToken: focusToken,
                            fullWidth: false,
                            sessionLevel: true,
                            associatedTask: item
                        )
                        .id("task-overlay-composer-\(item.id)")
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
            .onReceive(NotificationCenter.default.publisher(for: FileMentionLinker.dismissOverlayNotification)) { _ in onClose() }
        }
    }
}
