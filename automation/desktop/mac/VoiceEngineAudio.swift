import AppKit
import AudioToolbox
import AVFoundation
import CoreAudio
import Foundation

// MARK: - Live Audio Recording, Dead-Mic Watchdog & PCM/WAV Analysis

extension VoiceEngine {
    func makeRecorder(for wav: URL) -> AVAudioRecorder? {
        let fmt = [AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16000, AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16]
        guard let mic = try? AVAudioRecorder(url: wav, settings: fmt), mic.prepareToRecord(), mic.record() else { return nil }
        mic.isMeteringEnabled = true; return mic
    }

    nonisolated static func audioProp<T>(_ id: AudioObjectID, _ sel: AudioObjectPropertySelector, scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal, elem: AudioObjectPropertyElement = kAudioObjectPropertyElementMain, into val: inout T) -> Bool {
        var a = AudioObjectPropertyAddress(mSelector: sel, mScope: scope, mElement: elem), sz = UInt32(MemoryLayout<T>.size)
        guard AudioObjectHasProperty(id, &a) else { return false }
        return withUnsafeMutablePointer(to: &val) { AudioObjectGetPropertyData(id, &a, 0, nil, &sz, $0) == noErr }
    }

    nonisolated static func currentInputDeviceInfo() -> InputDeviceInfo? {
        var defID = AudioDeviceID(0)
        guard audioProp(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultInputDevice, into: &defID), defID != 0 else { return nil }
        var nameRef: Unmanaged<CFString>?; let name = audioProp(defID, kAudioObjectPropertyName, into: &nameRef) ? (nameRef?.takeRetainedValue() as String? ?? "") : ""
        var tr: UInt32 = 0; _ = audioProp(defID, kAudioDevicePropertyTransportType, into: &tr)
        let isVirt = tr == kAudioDeviceTransportTypeVirtual || tr == kAudioDeviceTransportTypeAggregate
        let inS = kAudioDevicePropertyScopeInput, main = kAudioObjectPropertyElementMain
        var mVal: UInt32 = 0
        let hasMute = audioProp(defID, kAudioDevicePropertyMute, scope: inS, elem: main, into: &mVal) || audioProp(defID, kAudioDevicePropertyMute, scope: inS, elem: 1, into: &mVal)
        var vol: Float32 = -1
        let hasVol = audioProp(defID, kAudioHardwareServiceDeviceProperty_VirtualMainVolume, scope: inS, elem: main, into: &vol)
            || audioProp(defID, kAudioDevicePropertyVolumeScalar, scope: inS, elem: main, into: &vol)
            || audioProp(defID, kAudioDevicePropertyVolumeScalar, scope: inS, elem: 1, into: &vol)
        return InputDeviceInfo(id: defID, name: name, isVirtual: isVirt, isMuted: hasMute && mVal != 0, volume: hasVol ? vol : nil)
    }

    nonisolated static func deadMicNotice(for info: InputDeviceInfo?) -> String {
        guard let info, !info.name.isEmpty else { return "No audio from mic — check Input / Mic Settings" }
        if info.isMuted || info.isZeroVolume { return "\(info.name) is muted (0% input)" }
        return info.isVirtual ? "No audio from \(info.name) (virtual) — check Input / Mic Settings" : "No audio from \(info.name) — check Input / Mic Settings"
    }

    nonisolated static func deadMicWatchdogDecision(ticks: Int, retried: Bool, maxPeakDB: Float, wavPeak: Int32) -> DeadMicDecision {
        guard maxPeakDB <= -115 && wavPeak == 0 else { return .ok }
        if !retried && ticks == 5 { return .retry }
        return (retried && ticks == 7) ? .fail : .ok
    }

    static func playDeadMicAlert() { if NSSound(named: "Basso")?.play() != true { NSSound.beep() } }

    private func failDeadMic(curMic: AVAudioRecorder?, inputInfo: InputDeviceInfo?) {
        curMic?.stop(); if curMic == nil || recorder === curMic { recorder = nil }; micLevel = 0
        try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false); Self.playDeadMicAlert()
        if Self.isExecutableStaleOnDisk() { phase = .relaunchNeeded }
        else { noticeIsInputIssue = true; phase = .notice(Self.deadMicNotice(for: inputInfo)) }
    }

    /// Live 200ms metering + dead-mic watchdog: auto-recovers once at 1.0s, alerts audibly + names input device if still dead at +1.4s.
    func startLiveMicWatchdog(mic: AVAudioRecorder, wav: URL, generation: UInt64) {
        meterTask?.cancel(); maxSessionPeakDB = -160; minSessionAvgDB = 0
        meterTask = Task { [weak self] in
            var curMic = mic, curWav = wav, ticks = 0, retried = false
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(200))
                guard !Task.isCancelled, let self, self.sessionGeneration == generation, !self.stopping, self.recorder === curMic else { return }
                curMic.updateMeters()
                let db = curMic.peakPower(forChannel: 0), avg = curMic.averagePower(forChannel: 0)
                if db > self.maxSessionPeakDB { self.maxSessionPeakDB = db }
                if self.minSessionAvgDB >= 0 || avg < self.minSessionAvgDB { self.minSessionAvgDB = avg }
                self.micLevel = max(0, min(1, (db + 60) / 55)); ticks += 1
                guard ((!retried && ticks == 5) || (retried && ticks == 7)), self.maxSessionPeakDB <= -115 else { continue }
                if !retried && Self.isExecutableStaleOnDisk() { self.failDeadMic(curMic: curMic, inputInfo: nil); return }
                switch Self.deadMicWatchdogDecision(ticks: ticks, retried: retried, maxPeakDB: self.maxSessionPeakDB, wavPeak: Self.wavAudioStats(wavURL: curWav).peak) {
                case .ok: continue
                case .retry:
                    retried = true; ticks = 0; let prevWav = curWav
                    curMic.stop(); if self.recorder === curMic { self.recorder = nil }
                    _ = MacWakeWordListener.shared.pauseForDictation()
                    try? await Task.sleep(for: .milliseconds(120))
                    guard !Task.isCancelled, self.sessionGeneration == generation, !self.stopping, self.isListening else { return }
                    let nextWav = self.recordingsDir.appendingPathComponent("rec-\(Int64(Date().timeIntervalSince1970 * 1000)).wav")
                    guard let nextMic = self.makeRecorder(for: nextWav) else {
                        try? FileManager.default.removeItem(at: nextWav)
                        let info = await Task.detached(priority: .userInitiated) { Self.currentInputDeviceInfo() }.value
                        guard !Task.isCancelled, self.sessionGeneration == generation else { return }
                        self.failDeadMic(curMic: nil, inputInfo: info); return
                    }
                    curMic = nextMic; curWav = nextWav; self.recorder = nextMic; self.activeWavURL = nextWav
                    self.maxSessionPeakDB = -160; self.minSessionAvgDB = 0
                    try? nextWav.path.write(to: self.activeMarkerURL, atomically: true, encoding: .utf8)
                    if Self.wavAudioStats(wavURL: prevWav).peak == 0 { try? FileManager.default.removeItem(at: prevWav) }
                case .fail:
                    curMic.stop(); if self.recorder === curMic { self.recorder = nil }
                    let info = await Task.detached(priority: .userInitiated) { Self.currentInputDeviceInfo() }.value
                    guard !Task.isCancelled, self.sessionGeneration == generation else { return }
                    self.failDeadMic(curMic: nil, inputInfo: info); return
                }
            }
        }
    }

    /// Parse RIFF `fmt ` sample rate and `data` chunk bounds (AVAudioRecorder writes a 4,008-byte `FLLR` chunk before `data`).
    nonisolated static func wavHeaderInfo(_ data: Data) -> (dataOffset: Int, dataLength: Int, sampleRate: Int) {
        guard data.count >= 12, data[0] == 0x52, data[1] == 0x49, data[2] == 0x46, data[3] == 0x46 else {
            let off = min(44, data.count); return (off, max(0, data.count - off), 16_000)
        }
        var sampleRate = 16_000, i = 12
        while i + 8 <= data.count {
            let b0 = data[i], b1 = data[i + 1], b2 = data[i + 2], b3 = data[i + 3]
            let csz = Int(UInt32(data[i + 4]) | (UInt32(data[i + 5]) << 8) | (UInt32(data[i + 6]) << 16) | (UInt32(data[i + 7]) << 24))
            if b0 == 0x66 && b1 == 0x6d && b2 == 0x74 && b3 == 0x20, i + 16 <= data.count {
                let sr = Int(UInt32(data[i + 12]) | (UInt32(data[i + 13]) << 8) | (UInt32(data[i + 14]) << 16) | (UInt32(data[i + 15]) << 24))
                if sr >= 8_000 && sr <= 96_000 { sampleRate = sr }
            } else if b0 == 0x64 && b1 == 0x61 && b2 == 0x74 && b3 == 0x61 {
                let rem = max(0, data.count - (i + 8)); return (i + 8, csz > 0 ? min(csz, rem) : rem, sampleRate)
            }
            if csz < 0 { break }; i += 8 + csz + (csz & 1)
        }
        let off = min(44, data.count); return (off, max(0, data.count - off), sampleRate)
    }
    nonisolated static func wavDataOffset(_ data: Data) -> Int { wavHeaderInfo(data).dataOffset }

    private nonisolated static func computeAudioStats(count: Int, sampleRate: Int, sampleAt: (Int) -> Int16) -> AudioStats {
        let sr = max(1, sampleRate)
        let empty = AudioStats(sampleCount: 0, sampleRate: sr, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0)
        guard count > 0 else { return empty }
        var sum: Int64 = 0; for i in 0..<count { sum += Int64(sampleAt(i)) }
        let mean = Double(sum) / Double(count), frameLen = max(1, sr / 50), inv = 1.0 / 32768.0
        var peak: Int32 = 0, sumSq = 0.0, activeSamples = 0, speechFrames = 0, curRun = 0, maxRun = 0, fSq = 0.0, fPeak: Int32 = 0, fCount = 0
        var frameRms: [Double] = []; frameRms.reserveCapacity(count / frameLen + 1)
        for i in 0..<count {
            let dv = abs(Double(sampleAt(i)) - mean), v = Int32(dv.rounded())
            if v > peak { peak = v }; if v >= 160 { activeSamples += 1 }
            let f = dv * inv, sq = f * f; sumSq += sq; fSq += sq; if v > fPeak { fPeak = v }; fCount += 1
            if fCount == frameLen {
                let fr = sqrt(fSq / Double(fCount)); frameRms.append(fr)
                if fr >= 0.0055 && fPeak >= 420 { speechFrames += 1; curRun += 1; if curRun > maxRun { maxRun = curRun } } else { curRun = 0 }
                fSq = 0; fPeak = 0; fCount = 0
            }
        }
        if fCount >= max(1, frameLen / 2) {
            let fr = sqrt(fSq / Double(fCount)); frameRms.append(fr)
            if fr >= 0.0055 && fPeak >= 420 { speechFrames += 1; curRun += 1; if curRun > maxRun { maxRun = curRun } }
        }
        var floorRms = 0.0, p90Rms = 0.0, topRms = 0.0
        if !frameRms.isEmpty {
            let sorted = frameRms.sorted()
            floorRms = sorted[min(sorted.count - 1, sorted.count * 15 / 100)]
            p90Rms = sorted[min(sorted.count - 1, sorted.count * 90 / 100)]
            topRms = sorted[sorted.count - 1]
        }
        return AudioStats(sampleCount: count, sampleRate: sr, durationSeconds: Double(count) / Double(sr), peak: peak, rms: sqrt(sumSq / Double(count)), activeSamples: activeSamples, speechFrames: speechFrames, maxSpeechRun: maxRun, noiseFloorRms: floorRms, p90FrameRms: p90Rms, maxFrameRms: topRms)
    }
    nonisolated static func analyzePCM(samples: [Int16], sampleRate: Int = 16_000) -> AudioStats { computeAudioStats(count: samples.count, sampleRate: sampleRate) { samples[$0] } }
    nonisolated static func wavAudioStats(wavURL: URL) -> AudioStats {
        let zero = AudioStats(sampleCount: 0, sampleRate: 16_000, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0)
        guard let data = try? Data(contentsOf: wavURL, options: .mappedIfSafe), data.count > 44 else { return zero }
        let info = wavHeaderInfo(data), n = max(0, info.dataLength / 2)
        guard n > 0 else { return AudioStats(sampleCount: 0, sampleRate: info.sampleRate, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0) }
        return data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return zero }
            let ptr = base.advanced(by: info.dataOffset)
            return computeAudioStats(count: n, sampleRate: info.sampleRate) { Int16(littleEndian: ptr.loadUnaligned(fromByteOffset: $0 * 2, as: Int16.self)) }
        }
    }
    nonisolated static func isSilentAudio(_ stats: AudioStats) -> Bool {
        if stats.durationSeconds < 0.35 || stats.peak < 420 || stats.speechFrames < 4 || stats.maxSpeechRun < 4 || (stats.rms < 0.0022 && stats.speechFrames < 6) { return true }
        let crest = Double(stats.peak) / max(1.0, stats.rms * 32768.0)
        if stats.durationSeconds >= 0.8 && stats.rms < 0.045 && crest >= 2.3
            && stats.p90FrameRms < max(0.0055, stats.noiseFloorRms * 1.65)
            && stats.maxFrameRms < max(0.008, stats.noiseFloorRms * 2.2) { return true }
        return false
    }
    nonisolated static func isSilentAudio(samples: [Int16], sampleRate: Int = 16_000) -> Bool { isSilentAudio(analyzePCM(samples: samples, sampleRate: sampleRate)) }
    nonisolated static func isSilentAudio(wavURL: URL) -> Bool { isSilentAudio(wavAudioStats(wavURL: wavURL)) }
    nonisolated static func hasSpeechEnergy(wavURL: URL) -> Bool { !isSilentAudio(wavURL: wavURL) }
    nonisolated static func loadWavAudioStats(_ wav: URL) async -> AudioStats {
        let size = (try? FileManager.default.attributesOfItem(atPath: wav.path)[.size] as? Int) ?? 0
        return size <= 524_288 ? wavAudioStats(wavURL: wav) : await Task.detached(priority: .userInitiated) { wavAudioStats(wavURL: wav) }.value
    }
    nonisolated static func transcriptionTimeouts(durationSeconds: Double) -> (noPartialSeconds: Double, maxSeconds: Double) {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return (6.0, 28.0) }
        if dur <= VoiceChunker.chunkThresholdSeconds {
            return (min(10.0, max(6.0, dur * 0.2)), min(75.0, max(30.0, dur * 1.4 + 14.0)))
        }
        return (10.0, 75.0)
    }

    nonisolated static func perChunkTranscriptionBudget(durationSeconds: Double) -> Double {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return 35.0 }
        return min(95.0, max(45.0, dur * 1.6 + 22.0))
    }

    nonisolated static func overallTranscriptionBudget(durationSeconds: Double) -> Double {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return 35.0 }
        if dur <= VoiceChunker.chunkThresholdSeconds {
            return perChunkTranscriptionBudget(durationSeconds: dur)
        }
        let estimatedChunks = max(2, Int(ceil(dur / VoiceChunker.targetChunkSeconds)))
        return Double(estimatedChunks) * 95.0 + 30.0
    }
}
