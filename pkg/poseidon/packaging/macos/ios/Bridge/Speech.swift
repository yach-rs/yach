import AVFoundation
import Speech
import Foundation

public typealias VoiceCallback = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void
public typealias VoiceLimitCallback = @convention(c) (UInt64, Int32) -> Void

private struct Reply {
    let context: UnsafeMutableRawPointer?
    let callback: VoiceCallback
    func send(_ status: Int32, _ data: Data = Data()) {
        data.withUnsafeBytes { raw in
            callback(context, status, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
        }
    }
}

// The tap may run off-main; it never hands unbounded buffers to the main queue.
private final class AudioBuffer {
    let lock = NSLock()
    var data = Data()
    var stopped = false
    var limit: Int32 = 0
    let maximum = 4 * 1024 * 1024 - 44

    func append(_ bytes: UnsafeRawPointer, count: Int) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard !stopped else { return false }
        if data.count + count >= maximum {
            stopped = true; limit = 6; data.removeAll(); return true
        }
        data.append(bytes.assumingMemoryBound(to: UInt8.self), count: count)
        return false
    }
    func stop(_ reason: Int32 = 0) -> Data {
        lock.lock(); defer { lock.unlock() }
        stopped = true
        if reason != 0 { limit = reason; data.removeAll() }
        return data
    }
    func hit() -> Int32 { lock.lock(); defer { lock.unlock() }; return limit }
}

private func wav(_ pcm: Data) -> Data {
    var result = Data()
    func text(_ value: String) { result.append(contentsOf: value.utf8) }
    func word<T: FixedWidthInteger>(_ value: T) {
        var little = value.littleEndian
        withUnsafeBytes(of: &little) { result.append(contentsOf: $0) }
    }
    text("RIFF"); word(UInt32(36 + pcm.count)); text("WAVEfmt ")
    word(UInt32(16)); word(UInt16(1)); word(UInt16(1)); word(UInt32(16000))
    word(UInt32(32000)); word(UInt16(2)); word(UInt16(16))
    text("data"); word(UInt32(pcm.count)); result.append(pcm)
    return result
}

@MainActor
private final class Voice: NSObject, AVSpeechSynthesizerDelegate {
    static let shared = Voice()
    var limitCallback: VoiceLimitCallback?
    var engine: AVAudioEngine?
    var buffer: AudioBuffer?
    var token: UInt64 = 0
    var recognition: SFSpeechRecognitionTask?
    var request: SFSpeechAudioBufferRecognitionRequest?
    var finalReply: Reply?
    var lastText: String?
    var recognitionFailed = false
    var recognitionFinished = false
    var limitReported = false
    var timer: Timer?
    let synthesizer = AVSpeechSynthesizer()
    var speechReply: Reply?
    var spoken = Set<ObjectIdentifier>()

    func permission(_ dictation: Bool) -> Int32 {
        let microphone = AVAudioSession.sharedInstance().recordPermission
        if microphone == .denied { return 1 }
        if dictation {
            let speech = SFSpeechRecognizer.authorizationStatus()
            if speech == .denied || speech == .restricted { return 1 }
            if speech != .authorized { return 2 }
        }
        return microphone == .granted ? 0 : 2
    }

    func requestPermission(_ dictation: Bool, _ reply: Reply) {
        let microphone = {
            AVAudioSession.sharedInstance().requestRecordPermission { _ in
                DispatchQueue.main.async { reply.send(self.permission(dictation)) }
            }
        }
        if dictation && SFSpeechRecognizer.authorizationStatus() == .notDetermined {
            SFSpeechRecognizer.requestAuthorization { _ in DispatchQueue.main.async { microphone() } }
        } else { microphone() }
    }

    func begin(_ id: UInt64, dictation: Bool) -> Int32 {
        guard engine == nil && buffer == nil && finalReply == nil else { return 2 }
        let auth = permission(dictation)
        guard auth == 0 else { return auth == 1 ? 3 : 4 }
        let recognizer = dictation ? SFSpeechRecognizer() : nil
        if dictation && (recognizer == nil || recognizer?.isAvailable != true) { return 2 }
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.record, mode: .measurement, options: .duckOthers)
            try session.setActive(true)
            let audio = AVAudioEngine()
            let input = audio.inputNode
            let source = input.outputFormat(forBus: 0)
            guard source.sampleRate > 0, source.channelCount > 0,
                  let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
                  let converter = AVAudioConverter(from: source, to: target) else { return 2 }
            let storage = AudioBuffer()
            let speechRequest = dictation ? SFSpeechAudioBufferRecognitionRequest() : nil
            token = id; buffer = storage; engine = audio; request = speechRequest
            lastText = nil; recognitionFailed = false; recognitionFinished = false; limitReported = false
            if let recognizer, let speechRequest {
                recognition = recognizer.recognitionTask(with: speechRequest) { result, error in
                    DispatchQueue.main.async {
                        guard self.token == id, self.buffer === storage, storage.hit() == 0 else { return }
                        if let result { self.lastText = result.bestTranscription.formattedString }
                        if error != nil { self.recognitionFailed = true }
                        if result?.isFinal == true || error != nil {
                            self.recognitionFinished = true
                            self.completeDictation()
                        }
                    }
                }
            }
            input.installTap(onBus: 0, bufferSize: 1024, format: source) { inputBuffer, _ in
                speechRequest?.append(inputBuffer)
                let capacity = AVAudioFrameCount(Double(inputBuffer.frameLength) * 16000 / source.sampleRate + 32)
                guard let output = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
                var supplied = false
                var conversionError: NSError?
                converter.convert(to: output, error: &conversionError) { _, status in
                    if supplied { status.pointee = .noDataNow; return nil }
                    supplied = true; status.pointee = .haveData; return inputBuffer
                }
                guard conversionError == nil, let samples = output.int16ChannelData else { return }
                if storage.append(samples[0], count: Int(output.frameLength) * 2) {
                    DispatchQueue.main.async { self.limit(id, storage, 6) }
                }
            }
            try audio.start()
            timer = Timer.scheduledTimer(withTimeInterval: 60, repeats: false) { _ in
                DispatchQueue.main.async { self.limit(id, storage, 5) }
            }
            return 0
        } catch {
            discard(); return 9
        }
    }

    func stopAudio() {
        timer?.invalidate(); timer = nil
        if let engine { engine.inputNode.removeTap(onBus: 0); engine.stop() }
        engine = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
    func limit(_ id: UInt64, _ storage: AudioBuffer, _ reason: Int32) {
        guard token == id, buffer === storage, !limitReported else { return }
        limitReported = true
        let actual = storage.hit() == 0 ? reason : storage.hit()
        _ = storage.stop(actual); stopAudio(); request?.endAudio(); recognition?.cancel()
        request = nil; recognition = nil; lastText = nil
        limitCallback?(id, actual == 5 ? 1 : 2)
        if let reply = finalReply { finalReply = nil; reply.send(actual) }
    }
    func discard() {
        _ = buffer?.stop(); stopAudio(); request?.endAudio(); recognition?.cancel()
        request = nil; recognition = nil; buffer = nil; lastText = nil
        if let reply = finalReply { finalReply = nil; reply.send(1) }
    }
    func finishCapture(_ id: UInt64, _ reply: Reply) {
        guard token == id, let storage = buffer else { reply.send(1); return }
        let data = storage.stop(); let hit = storage.hit()
        if hit != 0 && !limitReported { limit(id, storage, hit) }
        stopAudio(); buffer = nil
        if hit != 0 { reply.send(hit) } else if data.isEmpty { reply.send(9) } else { reply.send(0, wav(data)) }
    }
    func finishDictation(_ id: UInt64, _ reply: Reply) {
        guard token == id, let storage = buffer else { reply.send(1); return }
        _ = storage.stop(); let hit = storage.hit()
        if hit != 0 && !limitReported { limit(id, storage, hit) }
        stopAudio()
        if hit != 0 { buffer = nil; reply.send(hit); return }
        finalReply = reply; request?.endAudio(); request = nil
        if recognitionFinished { completeDictation() }
    }
    func completeDictation() {
        guard let reply = finalReply else { return }
        finalReply = nil; buffer = nil; recognition = nil
        if recognitionFailed || lastText == nil { reply.send(9) }
        else { reply.send(0, Data(lastText!.utf8)) }
        lastText = nil
    }
    func stopSpeech() {
        synthesizer.stopSpeaking(at: .immediate)
        if let reply = speechReply { speechReply = nil; reply.send(1) }
        spoken.removeAll()
    }
    func speak(_ text: String, _ reply: Reply) {
        stopSpeech()
        guard let voice = AVSpeechSynthesisVoice.speechVoices().first,
              let data = text.data(using: .utf8),
              let parts = try? JSONDecoder().decode([String].self, from: data), !parts.isEmpty else {
            reply.send(2); return
        }
        speechReply = reply; synthesizer.delegate = self
        for part in parts {
            let utterance = AVSpeechUtterance(string: part); utterance.voice = voice
            spoken.insert(ObjectIdentifier(utterance))
            synthesizer.speak(utterance)
        }
    }
    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        guard speechReply != nil, spoken.remove(ObjectIdentifier(utterance)) != nil else { return }
        if spoken.isEmpty { let reply = speechReply; speechReply = nil; reply?.send(0) }
    }
}

@_cdecl("yach_ios_voice_bind_limit")
public func yachVoiceBindLimit(_ callback: @escaping VoiceLimitCallback) {
    DispatchQueue.main.async { Voice.shared.limitCallback = callback }
}

@_cdecl("yach_ios_voice_is_main_thread")
public func yachVoiceIsMainThread() -> Bool { Thread.isMainThread }

@_cdecl("yach_ios_voice_call")
public func yachVoiceCall(_ operation: Int32, _ token: UInt64, _ text: UnsafePointer<CChar>?, _ context: UnsafeMutableRawPointer?, _ callback: @escaping VoiceCallback) {
    let value = text.map { String(cString: $0) }
    let reply = Reply(context: context, callback: callback)
    DispatchQueue.main.async {
        let voice = Voice.shared
        switch operation {
        case 0: reply.send(AVAudioSession.sharedInstance().isInputAvailable ? 0 : 2)
        case 1: reply.send(SFSpeechRecognizer()?.isAvailable == true ? 0 : 2)
        case 2: reply.send(AVSpeechSynthesisVoice.speechVoices().isEmpty ? 2 : 0)
        case 3: reply.send(voice.permission(token != 0))
        case 4: voice.requestPermission(token != 0, reply)
        case 5: reply.send(voice.begin(token, dictation: false))
        case 6: voice.finishCapture(token, reply)
        case 7: reply.send(voice.begin(token, dictation: true))
        case 8: voice.finishDictation(token, reply)
        case 9: if voice.token == token { voice.discard() }; reply.send(0)
        case 10: voice.speak(value ?? "", reply)
        case 11: voice.stopSpeech(); reply.send(0)
        default: reply.send(9)
        }
    }
}
