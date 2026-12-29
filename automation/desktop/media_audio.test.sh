#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

for f in \
    automation/desktop/chat.test.sh \
    automation/desktop/media_audio.test.sh \
    automation/desktop/sidebar_state.test.sh \
    automation/desktop/mac/ApprovalsHUD.swift \
    automation/desktop/mac/FileViewer.swift \
    automation/desktop/mac/VoiceEngine.swift \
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
grep -qF 'deadMicWatchdogDecision(' automation/desktop/mac/VoiceEngine.swift
grep -qF 'currentInputDeviceInfo()' automation/desktop/mac/VoiceEngine.swift
grep -qF 'deadMicNotice(' automation/desktop/mac/VoiceEngine.swift
grep -qF 'playDeadMicAlert()' automation/desktop/mac/VoiceEngine.swift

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
        // #4844 Silent-mic early detection (1.0s), single transparent HAL reopen retry, +1.4s failure alert, CoreAudio device notices & audio preservation
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 4, retried: false, maxPeakDB: -160, wavPeak: 0) == .ok, "Must not trigger before 1.0s (ticks == 5)")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 5, retried: false, maxPeakDB: -160, wavPeak: 0) == .retry, "Dead-zero at 1.0s (ticks == 5) must trigger single auto-recovery retry")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 5, retried: false, maxPeakDB: -115, wavPeak: 0) == .retry, "Boundary -115 dB + peak 0 at 1.0s must trigger retry")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 5, retried: false, maxPeakDB: -65, wavPeak: 0) == .ok, "Live room tone must never trigger dead-mic retry")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 5, retried: false, maxPeakDB: -160, wavPeak: 42) == .ok, "Non-zero WAV peak must never trigger dead-mic retry")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 6, retried: true, maxPeakDB: -160, wavPeak: 0) == .ok, "Retry must wait full 1.4s (ticks == 7) before failing")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 7, retried: true, maxPeakDB: -160, wavPeak: 0) == .fail, "Dead-zero still present +1.4s after retry must fail with audible alert")
        precondition(VoiceEngine.deadMicWatchdogDecision(ticks: 7, retried: true, maxPeakDB: -42, wavPeak: 900) == .ok, "Recovered audio after retry must continue uninterrupted")
        let builtIn = VoiceEngine.InputDeviceInfo(id: 1, name: "MacBook Air Microphone", isVirtual: false, isMuted: false, volume: 0.61)
        let mutedMic = VoiceEngine.InputDeviceInfo(id: 2, name: "MacBook Air Microphone", isVirtual: false, isMuted: true, volume: 0.61)
        let zeroVol = VoiceEngine.InputDeviceInfo(id: 3, name: "Camo Microphone", isVirtual: true, isMuted: false, volume: 0.0)
        let virtMic = VoiceEngine.InputDeviceInfo(id: 4, name: "NDI Audio", isVirtual: true, isMuted: false, volume: 1.0)
        precondition(VoiceEngine.deadMicNotice(for: builtIn) == "No audio from MacBook Air Microphone — check Input / Mic Settings")
        precondition(VoiceEngine.deadMicNotice(for: mutedMic) == "MacBook Air Microphone is muted (0% input)")
        precondition(VoiceEngine.deadMicNotice(for: zeroVol) == "Camo Microphone is muted (0% input)")
        precondition(VoiceEngine.deadMicNotice(for: virtMic) == "No audio from NDI Audio (virtual) — check Input / Mic Settings")
        precondition(VoiceEngine.deadMicNotice(for: nil) == "No audio from mic — check Input / Mic Settings")
        if let liveIn = VoiceEngine.currentInputDeviceInfo() {
            precondition(liveIn.id != 0 && !liveIn.name.isEmpty && VoiceEngine.deadMicNotice(for: liveIn).contains(liveIn.name), "Live CoreAudio input notice must include active device name: \(liveIn)")
        }
        precondition(!MacWakeWordListener.shared.pauseForDictation() && !MacWakeWordListener.shared.active, "Idle wake-word pause must be a clean no-op")
        // Verify audio preservation: dead-zero >=1s surfaces input notice with noticeIsInputIssue, and >0.6s non-zero speech failure enters .retry without deleting WAV
        func writeWav(_ samples: [Int16], to url: URL) {
            var b = Data("RIFF".utf8)
            var riff = UInt32(36 + samples.count * 2).littleEndian; b.append(Data(bytes: &riff, count: 4))
            b.append(Data("WAVEfmt ".utf8))
            var fmt = UInt32(16).littleEndian; b.append(Data(bytes: &fmt, count: 4))
            var pcm = UInt16(1).littleEndian, ch = UInt16(1).littleEndian; b.append(Data(bytes: &pcm, count: 2)); b.append(Data(bytes: &ch, count: 2))
            var sr = UInt32(16_000).littleEndian, br = UInt32(32_000).littleEndian; b.append(Data(bytes: &sr, count: 4)); b.append(Data(bytes: &br, count: 4))
            var ba = UInt16(2).littleEndian, bps = UInt16(16).littleEndian; b.append(Data(bytes: &ba, count: 2)); b.append(Data(bytes: &bps, count: 2))
            b.append(Data("data".utf8))
            var ds = UInt32(samples.count * 2).littleEndian; b.append(Data(bytes: &ds, count: 4))
            samples.withUnsafeBytes { b.append(contentsOf: $0) }
            try? b.write(to: url)
        }
        let deadWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-dead-\(UUID().uuidString).wav")
        let speechWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-speech-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: deadWav); try? FileManager.default.removeItem(at: speechWav) }
        writeWav([Int16](repeating: 0, count: 19_200), to: deadWav)
        var speech = [Int16](repeating: 35, count: 16_000)
        for i in 2_000..<12_000 { speech[i] = Int16(sin(Double(i) * 0.14) * 2400.0) }
        writeWav(speech, to: speechWav)
        let ve = VoiceEngine(loadHistory: false)
        var doneDead = false, doneFail = false
        Task { await ve.transcribeFileForControl(deadWav, destination: .superwhisper) { _, _ in ("unexpected", false) }; doneDead = true }
        while !doneDead && Date() < Date().addingTimeInterval(1.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        if case .notice(let note) = ve.phase {
            precondition(ve.noticeIsInputIssue && (note.contains("No audio from ") || note.contains("is muted")), "Dead-zero >=1s WAV must surface input notice: \(note)")
        } else { preconditionFailure("Expected dead-zero >=1s WAV to surface .notice, got \(ve.phase)") }
        precondition(FileManager.default.fileExists(atPath: deadWav.path), "Dead-zero >=1s WAV must stay on disk for inspection")
        Task { await ve.transcribeFileForControl(speechWav, destination: .composer) { _, _ in ("", true) }; doneFail = true }
        while !doneFail && Date() < Date().addingTimeInterval(1.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(ve.phase == .retry(speechWav, .composer) && FileManager.default.fileExists(atPath: speechWav.path), "Non-zero >0.6s recording must NEVER be discarded on transcription failure")
        print("PASS: media_audio.test.sh (#4543 first-play audio readiness + #4844 silent-mic recovery)")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/media-audio-tests"
"$testdir/media-audio-tests"
