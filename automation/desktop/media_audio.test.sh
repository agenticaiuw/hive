#!/usr/bin/env bash
# @synthesis: Retargeted web media preload/iframe guards from retired legacy product-design/web/ JS to shared Svelte 5 components in product-design/app/src/ while preserving standalone HTML and Mac Swift guards.
set -euo pipefail
cd "$(dirname "$0")/../.."

for f in \
    automation/desktop/chat.test.sh \
    automation/desktop/media_audio.test.sh \
    automation/desktop/web_bridge.test.sh \
    automation/desktop/mac/ApprovalsHUD.swift \
    automation/desktop/mac/HiveIDE.swift \
    automation/desktop/mac/HiveWebShell.swift \
    automation/desktop/mac/QuickBar.swift \
    automation/desktop/mac/RuntimeSync.swift \
    automation/desktop/mac/VoiceChunker.swift \
    automation/desktop/mac/VoiceEngine.swift \
    automation/desktop/mac/WebBridge.swift; do
    loc=$(wc -l < "$f" | tr -d ' ')
    [ "$loc" -le 1500 ] || { echo "FAIL: $f exceeds 1500 LOC budget ($loc)" >&2; exit 1; }
done

grep -qF 'static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'func normalizeMediaHTML(' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'static let mediaScript =' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'source: MediaSupport.mediaScript' automation/desktop/mac/HiveWebShell.swift
grep -qF 'source: MediaSupport.mediaScript' automation/desktop/mac/QuickBar.swift
grep -qF 'MediaSupport.sharedMediaDataStore' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'MediaSupport.normalizeMediaHTML(' automation/desktop/mac/ApprovalsHUD.swift
grep -qF 'MediaSupport.sharedMediaDataStore' automation/desktop/mac/QuickBar.swift
grep -qF 'MediaSupport.prepareMediaDoc(' automation/desktop/mac/QuickBar.swift
! grep -qF 'loadHTMLString(' automation/desktop/mac/QuickBar.swift
grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' automation/desktop/mac/HiveWebShell.swift
grep -qF 'should_trade_key' cloud/server/api/mod.rs
grep -qF 'preload="metadata"' product-design/app/src/components/right-panel/FullFileDiffViewer.svelte
grep -qF 'allow="autoplay; fullscreen" allowfullscreen' product-design/app/src/components/inspector/TaskDetailView.svelte
grep -qF 'upgradeOutcomeMedia' product-design/web/mcp-tasks.html
grep -qF 'primeMedia' product-design/web/hive-kit.html
grep -qF 'deadMicWatchdogDecision(' automation/desktop/mac/VoiceEngine.swift
grep -qF 'currentInputDeviceInfo()' automation/desktop/mac/VoiceEngine.swift
grep -qF 'deadMicNotice(' automation/desktop/mac/VoiceEngine.swift
grep -qF 'playDeadMicAlert()' automation/desktop/mac/VoiceEngine.swift
grep -qF 'enum VoiceChunker' automation/desktop/mac/VoiceChunker.swift
grep -qF 'func planChunks(' automation/desktop/mac/VoiceChunker.swift
grep -qF 'func stitchTranscripts(' automation/desktop/mac/VoiceChunker.swift
grep -qF 'Darwin.read(' automation/desktop/mac/VoiceChunker.swift
! grep -qF 'out.read(upToCount:' automation/desktop/mac/VoiceChunker.swift
grep -qF 'transcribingProgress' automation/desktop/mac/VoiceEngine.swift
grep -qF 'class WarmKokoroWorker' automation/desktop/mac/RuntimeSync.swift
grep -qF 'Darwin.poll(' automation/desktop/mac/RuntimeSync.swift
grep -qF 'Darwin.read(' automation/desktop/mac/RuntimeSync.swift
! grep -qF '.read(upToCount:' automation/desktop/mac/RuntimeSync.swift
grep -qF 'func stripSpeechMarkdown(' automation/desktop/mac/RuntimeSync.swift
grep -qF 'func splitTtsChunks(' automation/desktop/mac/RuntimeSync.swift
grep -qF 'func buildTaskOutcomeSpeechText(' automation/desktop/mac/RuntimeSync.swift
grep -qF 'func validatePlayableWav(' automation/desktop/mac/RuntimeSync.swift

if [ "$(uname -s)" != "Darwin" ]; then
    echo "PASS: static media/audio guards (skipped Darwin-only swiftc harness on $(uname -s))"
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
        // Systemic first-play audio readiness across MediaSupport, QuickBarWidgetView & ApprovalHTMLPreview (100% headless)
        let normVid = MediaSupport.normalizeMediaHTML(#"<video controls preload="metadata" src="/api/files/product-demo-v2.mp4"></video>"#)
        precondition(normVid.contains(#"preload="auto""#) && normVid.contains("playsinline") && !normVid.contains("metadata"), "normalizeMediaHTML must upgrade preload=metadata and add playsinline: \(normVid)")
        let normNone = MediaSupport.normalizeMediaHTML(#"<audio controls preload='none' src="/api/files/1"></audio><video preload src="/api/files/2"></video><video-card preload="metadata"></video-card>"#)
        precondition(normNone.components(separatedBy: #"preload="auto""#).count == 3 && normNone.contains(#"<video-card preload="metadata">"#), "normalizeMediaHTML must upgrade <audio>/bare <video preload> and skip custom tags: \(normNone)")
        let normDoc = String(decoding: MediaSupport.prepareMediaDoc(Data(#"<video controls preload="metadata"><source src="/api/files/product-demo-v2.mp4" type="video/mp4"></video>"#.utf8), serverBase: "https://hive.example.com", token: "tok123", appMode: true), as: UTF8.self)
        precondition(normDoc.contains(#"preload="auto""#) && normDoc.contains("playsinline") && normDoc.contains("https://hive.example.com/api/files/"), "prepareMediaDoc must rewrite /api/files/ and normalize preload=auto: \(normDoc)")
        let normApp = ApprovalHTMLPreview.rewriteHTML(#"<video controls preload="metadata" src="/api/files/demo.mp4"></video>"#, base: "https://hive.example.com", token: "tok123")
        precondition(normApp.contains(#"preload="auto""#) && normApp.contains("playsinline") && normApp.contains("https://hive.example.com/api/files/"), "ApprovalHTMLPreview.rewriteHTML must normalize preload=auto and rewrite /api/files/: \(normApp)")
        let _ = MediaSupport.sharedMediaDataStore
        precondition(!MediaSupport.sharedMediaDataStore.isPersistent, "sharedMediaDataStore must be nonPersistent")
        precondition(MediaSupport.mediaScript.contains("preload") && MediaSupport.mediaScript.contains("playsInline"), "mediaScript must enforce preload and playsInline")
        // Silent-mic early detection (1.0s), single transparent HAL reopen retry, +1.4s failure alert, CoreAudio device notices & audio preservation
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
        Task { await ve.transcribeFileForControl(deadWav, destination: .dictate) { _, _ in ("unexpected", false) }; doneDead = true }
        while !doneDead && Date() < Date().addingTimeInterval(1.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        if case .notice(let note) = ve.phase {
            precondition(ve.noticeIsInputIssue && (note.contains("No audio from ") || note.contains("is muted")), "Dead-zero >=1s WAV must surface input notice: \(note)")
        } else { preconditionFailure("Expected dead-zero >=1s WAV to surface .notice, got \(ve.phase)") }
        precondition(FileManager.default.fileExists(atPath: deadWav.path), "Dead-zero >=1s WAV must stay on disk for inspection")
        Task { await ve.transcribeFileForControl(speechWav, destination: .composer) { _, _ in ("", true) }; doneFail = true }
        while !doneFail && Date() < Date().addingTimeInterval(1.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(ve.phase == .retry(speechWav, .composer) && FileManager.default.fileExists(atPath: speechWav.path), "Non-zero >0.6s recording must NEVER be discarded on transcription failure")
        // Long-recording (>5 min & 30-min) deterministic synthetic PCM WAV chunk-and-stitch test (25–45s chunks)
        let sr = 16_000, totalSecs = 360, totalSamples = sr * totalSecs
        let valleySecs = [33, 68, 103, 138, 173, 208, 243, 278, 313, 348]
        var oneSecSpeech = [Int16](repeating: 0, count: sr)
        for j in 0..<sr { oneSecSpeech[j] = Int16(sin(Double(j) * 0.11) * 2600.0) }
        var longPcm = [Int16](repeating: 0, count: totalSamples)
        for sIdx in 0..<totalSecs where !valleySecs.contains(sIdx) {
            longPcm.replaceSubrange((sIdx * sr)..<((sIdx + 1) * sr), with: oneSecSpeech)
        }
        let longWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-long-6m-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: longWav) }
        precondition((try? VoiceChunker.writePCM16Wav(samples: longPcm[...], sampleRate: sr, to: longWav)) != nil, "Must write 6-minute (>5m) synthetic PCM16 WAV")
        let planned = VoiceChunker.planChunks(samples: longPcm, sampleRate: sr)
        precondition(planned.count >= 9 && planned.count <= 14, "6-minute WAV must split into 9-14 clean ~25-45s segments, got \(planned.count)")
        precondition(planned.first?.range.lowerBound == 0 && planned.last?.range.upperBound == totalSamples, "Planned chunks must cover full 360s recording")
        for idx in 0..<(planned.count - 1) {
            let cutSec = planned[idx].range.upperBound / sr
            let durSec = planned[idx].endSeconds - planned[idx].startSeconds
            precondition(valleySecs.contains(where: { abs($0 - cutSec) <= 2 }), "Chunk boundary \(idx) must prefer silence valley, cut at \(cutSec)s")
            precondition(durSec <= 48.0 && durSec >= 18.0, "Each chunk duration must stay cleanly bounded (25-45s target): \(durSec)s")
        }
        // Verify CPU-contention-proof timeouts & 30-minute (1800s) / 2-hour (7200s) unbounded support
        let t15 = VoiceEngine.transcriptionTimeouts(durationSeconds: 15.0)
        let t35 = VoiceEngine.transcriptionTimeouts(durationSeconds: 35.0)
        precondition(t15.noPartialSeconds == 6.0 && t15.maxSeconds == 28.0 && t35.maxSeconds >= 60.0 && t35.maxSeconds <= 75.0, "Timeouts must survive CPU contention without killing Parakeet mid-decode: t15=\(t15) t35=\(t35)")
        precondition(VoiceChunker.chunkThresholdSeconds == 45.0 && VoiceChunker.targetChunkSeconds == 35.0 && VoiceChunker.minChunkSeconds == 25.0 && VoiceChunker.maxChunkSeconds == 45.0 && VoiceChunker.overlapSeconds == 1.5)
        precondition(VoiceChunker.supportedRecordingDurationSeconds >= 1800.0, "Voice recordings must support at least 30 minutes")
        precondition(VoiceEngine.perChunkTranscriptionBudget(durationSeconds: 15.0) == 35.0 && VoiceEngine.perChunkTranscriptionBudget(durationSeconds: 35.0) >= 75.0 && VoiceEngine.perChunkTranscriptionBudget(durationSeconds: 45.0) <= 95.0)
        precondition(VoiceEngine.overallTranscriptionBudget(durationSeconds: 360.0) >= 900.0 && VoiceEngine.overallTranscriptionBudget(durationSeconds: 1800.0) >= 4800.0 && VoiceEngine.overallTranscriptionBudget(durationSeconds: 7200.0) >= 19000.0, "Long recordings must scale transcription budget unbounded without 5m/15m cap")
        let thirtyMinSamples = sr * 1800
        let thirtyMinPlans = VoiceChunker.planChunks(sampleCount: thirtyMinSamples, sampleRate: sr) { idx in
            let sec = idx / sr
            return (sec > 0 && sec % 35 == 33) ? 0 : oneSecSpeech[idx % sr]
        }
        precondition(thirtyMinPlans.count >= 45 && thirtyMinPlans.count <= 70 && thirtyMinPlans.first?.range.lowerBound == 0 && thirtyMinPlans.last?.range.upperBound == thirtyMinSamples, "30-minute audio must plan cleanly into 45-70 chunks covering full 1800s: \(thirtyMinPlans.count)")
        precondition(VoiceChunker.stitchTranscripts(["Hello team from hive", "from hive we shipped chunking", "shipped chunking cleanly today"]) == "Hello team from hive we shipped chunking cleanly today", "stitchTranscripts must deduplicate overlapping boundary words seamlessly")
        let veLong = VoiceEngine(loadHistory: false)
        @MainActor final class MockState { var calls = 0; var progress: [String] = []; var durations: [Double] = []; var failCalls = 0 }
        let ms = MockState()
        var doneLongOk = false
        let partTexts = [
            "Part one introduces the long voice pipeline",
            "long voice pipeline now splits cleanly on silence",
            "cleanly on silence and runs sequentially",
            "runs sequentially past five full minutes",
            "five full minutes up to thirty minutes",
            "thirty minutes without ever dropping audio",
            "without ever dropping audio across segments",
            "across segments with generous decode budgets",
            "generous decode budgets under heavy CPU load",
            "heavy CPU load never interrupts warm worker",
            "warm worker completes all the way",
            "all the way to completion cleanly"
        ]
        Task {
            await veLong.transcribeFileForControl(longWav, destination: .composer) { _, chunkStats in
                await MainActor.run {
                    ms.calls += 1
                    ms.durations.append(chunkStats.durationSeconds)
                    let prog = veLong.transcribingProgress
                    if !prog.isEmpty { ms.progress.append(prog) }
                    let idx = min(ms.calls - 1, partTexts.count - 1)
                    return (partTexts[idx], false)
                }
            }
            doneLongOk = true
        }
        while !doneLongOk && Date() < Date().addingTimeInterval(15.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(doneLongOk && ms.calls == planned.count, "Must transcribe every planned chunk sequentially: \(ms.calls) vs \(planned.count)")
        precondition(ms.durations.allSatisfy { $0 <= 48.0 }, "Every transcribed chunk must stay <=48s: \(ms.durations)")
        precondition(ms.progress.contains(where: { $0.contains("Transcribing part 1/\(planned.count)") }) && ms.progress.contains(where: { $0.contains("Transcribing part 2/\(planned.count)") }), "Long transcription must publish part progress: \(ms.progress)")
        precondition(veLong.lastTranscript.contains("Part one introduces") && veLong.lastTranscript.contains("past five full minutes") && !veLong.lastTranscript.contains("long voice pipeline long voice pipeline"), "Stitched transcript must join all >5m chunks cleanly without duplicate overlaps: \(veLong.lastTranscript)")
        // Verify WarmParakeetWorker persistent stdout pipe returns short lines (<4096B) immediately across back-to-back calls
        let idleWorker = WarmParakeetWorker(); idleWorker.cancelInFlight(rewarm: false); idleWorker.shutdown()
        let persistentScript = """
        import json, os, sys
        print("READY", flush=True)
        count = 0
        for line in sys.stdin:
            wav = line.strip()
            if not wav:
                continue
            count += 1
            print(json.dumps({"text": f"hello-{count}:{os.getpid()}:{wav}"}), flush=True)
        """
        let fastWorker = WarmParakeetWorker(executable: "/usr/bin/python3", arguments: ["-u", "-c", persistentScript])
        defer { fastWorker.shutdown() }
        var fastDone = false, fastResults: [String?] = [], fastElapsed = 0.0, warmCallsElapsed = 0.0
        Task {
            let tStart = ProcessInfo.processInfo.systemUptime
            let r1 = await fastWorker.transcribe("clip-1.wav", timeoutSeconds: 2.0)
            let tAfter1 = ProcessInfo.processInfo.systemUptime
            let r2 = await fastWorker.transcribe("clip-2.wav", timeoutSeconds: 2.0)
            let r3 = await fastWorker.transcribe("clip-3.wav", timeoutSeconds: 2.0)
            let tEnd = ProcessInfo.processInfo.systemUptime
            await MainActor.run {
                fastResults = [r1, r2, r3]
                fastElapsed = tEnd - tStart
                warmCallsElapsed = tEnd - tAfter1
                fastDone = true
            }
        }
        while !fastDone && Date() < Date().addingTimeInterval(3.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(fastDone, "WarmParakeetWorker persistent pipe calls must not block waiting for 4096 bytes")
        precondition(fastElapsed < 1.5 && warmCallsElapsed < 0.4, "WarmParakeetWorker back-to-back short-line calls must return immediately: total=\(fastElapsed)s warm=\(warmCallsElapsed)s")
        let unwrapped = fastResults.compactMap { $0 }
        precondition(unwrapped.count == 3 && unwrapped[0].hasPrefix("hello-1:") && unwrapped[0].hasSuffix(":clip-1.wav") && unwrapped[1].hasPrefix("hello-2:") && unwrapped[1].hasSuffix(":clip-2.wav") && unwrapped[2].hasPrefix("hello-3:") && unwrapped[2].hasSuffix(":clip-3.wav"), "Unexpected WarmParakeetWorker responses: \(fastResults)")
        let pids = Set(unwrapped.compactMap { $0.split(separator: ":").dropFirst().first.map(String.init) })
        precondition(pids.count == 1, "Back-to-back WarmParakeetWorker calls must reuse the same persistent subprocess PID: \(unwrapped)")
        // Verify cancelling an in-flight read unblocks immediately without crashing or leaking
        let slowScript = "import sys, time\nprint('READY', flush=True)\nfor _ in sys.stdin:\n    time.sleep(10)\n"
        let slowWorker = WarmParakeetWorker(executable: "/usr/bin/python3", arguments: ["-u", "-c", slowScript])
        defer { slowWorker.shutdown() }
        var cancelDone = false, cancelRes: String? = "unexpected", cancelElapsed = 0.0
        Task {
            let t0 = ProcessInfo.processInfo.systemUptime
            let task = Task { await slowWorker.transcribe("hang.wav", timeoutSeconds: 5.0) }
            try? await Task.sleep(for: .milliseconds(120))
            slowWorker.cancelInFlight(rewarm: false)
            let res = await task.value
            let dt = ProcessInfo.processInfo.systemUptime - t0
            await MainActor.run { cancelRes = res; cancelElapsed = dt; cancelDone = true }
        }
        while !cancelDone && Date() < Date().addingTimeInterval(3.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(cancelDone && cancelRes == nil && cancelElapsed < 1.0, "Cancelling in-flight WarmParakeetWorker read must unblock cleanly and quickly: done=\(cancelDone) res=\(String(describing: cancelRes)) dt=\(cancelElapsed)s")
        // Mid-chunk failure must enter .retry and NEVER delete the saved >5-minute WAV
        let veLongFail = VoiceEngine(loadHistory: false)
        var doneLongFail = false
        Task {
            await veLongFail.transcribeFileForControl(longWav, destination: .composer) { _, _ in
                await MainActor.run {
                    ms.failCalls += 1
                    return ms.failCalls == 1 ? ("First chunk ok", false) : ("", true)
                }
            }
            doneLongFail = true
        }
        while !doneLongFail && Date() < Date().addingTimeInterval(12.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(doneLongFail && veLongFail.phase == .retry(longWav, .composer) && !veLongFail.isStopping && veLongFail.transcribingProgress.isEmpty && FileManager.default.fileExists(atPath: longWav.path), "Mid-chunk failure on >5m recording must preserve saved WAV on disk, enter .retry, and leave VoiceEngine unwedged: \(veLongFail.phase)")
        // Subsequent short recording immediately after a failed long recording MUST succeed cleanly (no wedged worker/stopping state)
        var doneRecoverShort = false
        Task {
            await veLongFail.transcribeFileForControl(speechWav, destination: .composer) { _, _ in ("Short recording recovered cleanly after long failure", false) }
            doneRecoverShort = true
        }
        while !doneRecoverShort && Date() < Date().addingTimeInterval(4.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(doneRecoverShort && veLongFail.phase == .idle && !veLongFail.isStopping && veLongFail.lastTranscript == "Short recording recovered cleanly after long failure", "Subsequent short recording after failed long recording must succeed cleanly: phase=\(veLongFail.phase) text=\(veLongFail.lastTranscript)")
        // Transient single-chunk failure recovers automatically on built-in chunk retry without dropping transcript
        let veRetryOk = VoiceEngine(loadHistory: false)
        @MainActor final class FlakyState { var seenChunk2 = false; var calls = 0 }
        let flaky = FlakyState()
        var doneFlaky = false
        Task {
            await veRetryOk.transcribeFileForControl(longWav, destination: .composer) { _, _ in
                await MainActor.run {
                    flaky.calls += 1
                    if flaky.calls == 2 && !flaky.seenChunk2 { flaky.seenChunk2 = true; return ("", true) }
                    return ("Chunk \(flaky.calls) decoded", false)
                }
            }
            doneFlaky = true
        }
        while !doneFlaky && Date() < Date().addingTimeInterval(12.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(doneFlaky && flaky.seenChunk2 && veRetryOk.phase == .idle && veRetryOk.lastTranscript.contains("Chunk 1 decoded") && veRetryOk.lastTranscript.contains("Chunk 3 decoded"), "Transient chunk failure must auto-retry and recover full transcript: phase=\(veRetryOk.phase) text=\(veRetryOk.lastTranscript)")
        // Read Aloud (TTS): markdown/URL cleaning, fast first-chunk splitting, WAV validation, warm worker timeout/cancel, and fail-safe fallback
        let ttsRaw = "# **Summary**\n\nShipped the fix — see [Release notes](https://example.com/pr/42) &amp; https://raw.example.org/secret/path?k=1.\n```swift\nlet hiddenCode = 123\n```\n<details><summary>Trace</summary>omit secret</details>\n\u{25b8} Fast start. " + String(repeating: "Another clear spoken sentence follows steadily. ", count: 10)
        let ttsClean = IdeStore.stripSpeechMarkdown(ttsRaw)
        precondition(!ttsClean.isEmpty && !ttsClean.contains("https://") && !ttsClean.contains("hiddenCode") && !ttsClean.contains("omit secret") && !ttsClean.contains("**") && !ttsClean.contains("\u{25b8}") && ttsClean.contains("Release notes") && ttsClean.contains("and"), "stripSpeechMarkdown must produce clean spoken prose with no raw URLs/markdown/code/details: \(ttsClean)")
        let ttsChunks = IdeStore.splitTtsChunks(ttsRaw)
        precondition(ttsChunks.count >= 3 && ttsChunks[0].count <= 110 && ttsChunks.allSatisfy { !$0.isEmpty && $0.count <= 260 }, "splitTtsChunks must emit a short first chunk (<=110) and bounded follow-ups (<=260): \(ttsChunks.map(\.count))")
        let htmlFallbackSpeech = IdeStore.buildTaskOutcomeSpeechText(title: "Deploy check", outcome: "```bash\necho ok\n```", outcomeHtml: "<style>.x{color:red}</style><p>All checks passed.</p>")
        precondition(htmlFallbackSpeech.contains("Deploy check") && htmlFallbackSpeech.contains("All checks passed"), "buildTaskOutcomeSpeechText must fall back to outcomeHtml when markdown outcome strips empty: \(htmlFallbackSpeech)")
        let needsFallbackSpeech = IdeStore.buildTaskOutcomeSpeechText(title: "Approve build", outcome: "", why: "Tests are green", need: "Confirm release")
        precondition(needsFallbackSpeech.contains("Tests are green") && needsFallbackSpeech.contains("Confirm release"), "buildTaskOutcomeSpeechText must include why/need when outcome is empty: \(needsFallbackSpeech)")
        let validWavData = (try? Data(contentsOf: speechWav)) ?? Data()
        let silentWavData = (try? Data(contentsOf: deadWav)) ?? Data()
        let vOk = IdeStore.validatePlayableWav(validWavData), vSilent = IdeStore.validatePlayableWav(silentWavData), vEmpty = IdeStore.validatePlayableWav(Data(repeating: 0, count: 44))
        precondition(vOk.ok && vOk.peak > 1000 && vOk.duration >= 0.9, "validatePlayableWav must accept non-silent PCM16 WAV: \(vOk)")
        precondition(!vSilent.ok && vSilent.reason == "silent audio", "validatePlayableWav must reject all-zero silent WAV: \(vSilent)")
        precondition(!vEmpty.ok && vEmpty.reason == "empty audio", "validatePlayableWav must reject empty/header-only WAV: \(vEmpty)")
        // WarmKokoroWorker: persistent PID reuse without pipe buffering, strict timeout on stall, and immediate cancellation
        let mockKokoroPy = """
        import json, os, shutil, sys
        src = sys.argv[1]
        print("READY", flush=True)
        for line in sys.stdin:
            if not line.strip(): continue
            r = json.loads(line)
            shutil.copyfile(src, r["out"])
            print(json.dumps({"ok": True, "out": r["out"], "pid": os.getpid()}), flush=True)
        """
        let fastTtsWorker = WarmKokoroWorker(executable: "/usr/bin/python3", arguments: ["-u", "-c", mockKokoroPy, speechWav.path], idleShutdownSeconds: 0)
        defer { fastTtsWorker.shutdown() }
        var wkDone = false, wkOk = 0
        Task {
            for i in 0..<3 {
                let out = NSTemporaryDirectory() + "hive-wk-test-\(i)-\(UUID().uuidString.prefix(6)).wav"
                if case .wav(let d) = await fastTtsWorker.synthesize("Chunk \(i)", outWav: out, timeoutSeconds: 2.0), IdeStore.validatePlayableWav(d).ok { wkOk += 1 }
            }
            wkDone = true
        }
        while !wkDone && Date() < Date().addingTimeInterval(4.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(wkDone && wkOk == 3, "WarmKokoroWorker must serve repeated chunks immediately via POSIX poll/read: done=\(wkDone) ok=\(wkOk)")
        let hangTtsWorker = WarmKokoroWorker(executable: "/usr/bin/python3", arguments: ["-u", "-c", "import sys, time\nprint('READY', flush=True)\nfor _ in sys.stdin:\n    time.sleep(10)\n"], idleShutdownSeconds: 0)
        defer { hangTtsWorker.shutdown() }
        var toDone = false, toTimedOut = false, toDt = 0.0
        Task {
            let t0 = ProcessInfo.processInfo.systemUptime
            let r = await hangTtsWorker.synthesize("Stall test", outWav: NSTemporaryDirectory() + "hive-wk-to.wav", timeoutSeconds: 0.4)
            toDt = ProcessInfo.processInfo.systemUptime - t0
            if case .timedOut = r { toTimedOut = true }
            toDone = true
        }
        while !toDone && Date() < Date().addingTimeInterval(3.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(toDone && toTimedOut && toDt < 1.5, "WarmKokoroWorker stall must time out quickly without hanging: done=\(toDone) timedOut=\(toTimedOut) dt=\(toDt)s")
        // IdeStore.playSpokenText: Kokoro timeout -> system fallback; silent WAV -> system fallback; total failure -> clears ttsSpeaking; Stop/Esc -> immediate reset
        let store = IdeStore.shared
        defer {
            store.stopReadAloud()
            IdeStore.ttsLocalWorkerOverride = nil; IdeStore.ttsLocalSynthOverride = nil; IdeStore.ttsAudioPlayerOverride = nil
            IdeStore.ttsSystemVoiceOverride = nil; IdeStore.ttsForceLocalInstalledOverride = nil; IdeStore.ttsFirstChunkTimeoutSeconds = 12.0
        }
        IdeStore.ttsForceLocalInstalledOverride = true; IdeStore.ttsFirstChunkTimeoutSeconds = 0.4
        var sysFallbackSpoken: [String] = []
        IdeStore.ttsLocalWorkerOverride = hangTtsWorker
        IdeStore.ttsSystemVoiceOverride = { text, _ in sysFallbackSpoken.append(text); return true }
        store.playSpokenText("**Outcome:** Kokoro stalled here. Fallback must speak cleanly.", label: "Stall case")
        precondition(store.ttsSpeaking, "playSpokenText must enter ttsSpeaking while active")
        let waitStallEnd = Date().addingTimeInterval(3.0)
        while store.ttsSpeaking && Date() < waitStallEnd { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(!store.ttsSpeaking && sysFallbackSpoken.count == 1 && sysFallbackSpoken[0].contains("Fallback must speak cleanly") && store.statusNote.contains("timed out"), "Kokoro stall must fall back to system voice and reset ttsSpeaking=false: speaking=\(store.ttsSpeaking) sys=\(sysFallbackSpoken) note=\(store.statusNote)")
        IdeStore.ttsLocalWorkerOverride = nil
        sysFallbackSpoken.removeAll()
        IdeStore.ttsLocalSynthOverride = { _, _, _ in .wav(silentWavData) }
        store.playSpokenText("Silent wav must never freeze Listen.", label: "Silent case")
        let waitSilentEnd = Date().addingTimeInterval(2.0)
        while store.ttsSpeaking && Date() < waitSilentEnd { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(!store.ttsSpeaking && sysFallbackSpoken.count == 1 && store.statusNote.contains("silent audio"), "Empty/silent Kokoro WAV must trigger system voice fallback and clear ttsSpeaking: speaking=\(store.ttsSpeaking) note=\(store.statusNote)")
        IdeStore.ttsLocalSynthOverride = { _, _, _ in .failed("broken venv") }
        IdeStore.ttsSystemVoiceOverride = { _, _ in false }
        store.playSpokenText("Even if audio output fails, UI must never stay stuck.", label: "Failure case")
        let waitFailEnd = Date().addingTimeInterval(2.0)
        while store.ttsSpeaking && Date() < waitFailEnd { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(!store.ttsSpeaking && store.statusNote.contains("Sound output"), "Total TTS failure must clear ttsSpeaking=false and surface recovery notice: speaking=\(store.ttsSpeaking) note=\(store.statusNote)")
        var playedChunks = 0
        IdeStore.ttsLocalSynthOverride = { _, _, _ in .wav(validWavData) }
        IdeStore.ttsAudioPlayerOverride = { data, _ in playedChunks += 1; return IdeStore.validatePlayableWav(data).ok }
        store.playSpokenText("Short opening sentence. " + String(repeating: "Second chunk plays cleanly in sequence. ", count: 6), label: "Multi-chunk")
        let waitMultiEnd = Date().addingTimeInterval(2.0)
        while store.ttsSpeaking && Date() < waitMultiEnd { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(!store.ttsSpeaking && playedChunks >= 2, "Pipelined Kokoro happy path must play all chunks and clear ttsSpeaking=false: speaking=\(store.ttsSpeaking) played=\(playedChunks)")
        var delegateResumed = 0
        IdeStore.ttsAudioPlayerOverride = { _, _ in try? await Task.sleep(for: .seconds(5)); return true }
        store.playSpokenText("Long sentence cancelled immediately by Stop or Escape.", label: "Cancel test")
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        let dummyPlayer = NSObject(); MacTtsPlaybackDelegate.shared.bind(dummyPlayer, session: 99, onFinish: { _ in delegateResumed += 1 })
        precondition(store.ttsSpeaking && delegateResumed == 0, "Expected active playback before Stop/Esc")
        store.stopReadAloud()
        precondition(!store.ttsSpeaking && store.ttsLabel.isEmpty && delegateResumed == 1, "Stop/Esc must immediately clear ttsSpeaking/ttsLabel and resume pending delegate continuations: speaking=\(store.ttsSpeaking) label=\(store.ttsLabel) resumed=\(delegateResumed)")
        print("PASS: media_audio.test.sh (first-play audio readiness + silent-mic recovery + >5m/30m streaming chunk-and-stitch + post-failure recovery + Read Aloud TTS fail-safe pipeline)")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/media-audio-tests"
"$testdir/media-audio-tests"
