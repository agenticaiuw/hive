#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

for f in \
    automation/desktop/chat.test.sh \
    automation/desktop/media_audio.test.sh \
    automation/desktop/sidebar_state.test.sh \
    automation/desktop/mac/ApprovalsHUD.swift \
    automation/desktop/mac/FileViewer.swift \
    automation/desktop/mac/Workspace.swift; do
    loc=$(wc -l < "$f" | tr -d ' ')
    [ "$loc" -le 1500 ] || { echo "FAIL: $f exceeds 1500 LOC budget ($loc)" >&2; exit 1; }
done

grep -qF 'static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()' automation/desktop/mac/Workspace.swift
grep -qF 'func normalizeMediaHTML(' automation/desktop/mac/Workspace.swift
grep -qF 'static let mediaScript =' automation/desktop/mac/Workspace.swift
grep -qF 'source: Self.mediaScript' automation/desktop/mac/Workspace.swift
grep -qF 'TaskDashboard.sharedMediaDataStore' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'TaskDashboard.normalizeMediaHTML(' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'TaskDashboard.sharedMediaDataStore' automation/desktop/mac/FileViewer.swift
grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' automation/desktop/mac/FileViewer.swift
grep -qF 'urlWithoutKeyQuery(' automation/desktop/mac/FileViewer.swift
grep -qF 'should_trade_key' cloud/server/api/mod.rs
grep -qF 'preload="auto"' product-design/web/calm-rail-v5-right-panel.js
grep -qF 'allow="autoplay; fullscreen" allowfullscreen' product-design/web/panels.js
grep -qF 'upgradeOutcomeMedia' product-design/web/mcp-tasks.html
grep -qF 'primeMedia' product-design/web/hive-kit.html

if [ "$(uname -s)" != "Darwin" ]; then
    echo "PASS: static #4543 media/audio guards (skipped Darwin-only swiftc harness on $(uname -s))"
    exit 0
fi

testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT INT TERM
for f in automation/desktop/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/MediaAudioTests.swift" <<'SWIFT'
import AppKit
import Foundation
import WebKit

@main
struct MediaAudioTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        // #4543 Systemic first-play audio readiness across TaskDashboard & ApprovalHTMLPreview (100% headless)
        let normVid = TaskDashboard.normalizeMediaHTML(#"<video controls preload="metadata" src="/api/files/zhuyinwen-demo-v3.5.mp4"></video>"#)
        precondition(normVid.contains(#"preload="auto""#) && normVid.contains("playsinline") && !normVid.contains("metadata"), "normalizeMediaHTML must upgrade preload=metadata and add playsinline: \(normVid)")
        let normNone = TaskDashboard.normalizeMediaHTML(#"<audio controls preload='none' src="/api/files/1"></audio><video preload src="/api/files/2"></video><video-card preload="metadata"></video-card>"#)
        precondition(normNone.components(separatedBy: #"preload="auto""#).count == 3 && normNone.contains(#"<video-card preload="metadata">"#), "normalizeMediaHTML must upgrade <audio>/bare <video preload> and skip custom tags: \(normNone)")
        let normDoc = String(decoding: TaskDashboard.prepareMediaDoc(Data(#"<video controls preload="metadata"><source src="/api/files/zhuyinwen-demo-v3.5.mp4" type="video/mp4"></video>"#.utf8), serverBase: "https://hive.example.com", token: "tok123", appMode: true), as: UTF8.self)
        precondition(normDoc.contains(#"preload="auto""#) && normDoc.contains("playsinline") && normDoc.contains("https://hive.example.com/api/files/"), "prepareMediaDoc must rewrite /api/files/ and normalize preload=auto: \(normDoc)")
        let normApp = ApprovalHTMLPreview.rewriteHTML(#"<video controls preload="metadata" src="/api/files/demo.mp4"></video>"#, base: "https://hive.example.com", token: "tok123")
        precondition(normApp.contains(#"preload="auto""#) && normApp.contains("playsinline") && normApp.contains("https://hive.example.com/api/files/"), "ApprovalHTMLPreview.rewriteHTML must normalize preload=auto and rewrite /api/files/: \(normApp)")
        let _ = TaskDashboard.sharedMediaDataStore
        precondition(!TaskDashboard.sharedMediaDataStore.isPersistent, "sharedMediaDataStore must be nonPersistent")
        precondition(TaskDashboard.mediaScript.contains("preload") && TaskDashboard.mediaScript.contains("playsInline"), "mediaScript must enforce preload and playsInline")
        print("PASS: media_audio.test.sh (#4543 first-play audio readiness)")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/media-audio-tests"
"$testdir/media-audio-tests"
