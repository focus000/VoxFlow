@preconcurrency import AVFoundation
import AppKit
import AudioToolbox
import CoreAudio
import Foundation
import os

struct Butterworth80HzHighPassFilter: Sendable {
    private var z1Stage1: Double = 0.0
    private var z2Stage1: Double = 0.0
    private var z1Stage2: Double = 0.0
    private var z2Stage2: Double = 0.0
    private var settled: Bool = false

    private let b0Stage1: Double
    private let b1Stage1: Double
    private let b2Stage1: Double
    private let a1Stage1: Double
    private let a2Stage1: Double

    private let b0Stage2: Double
    private let b1Stage2: Double
    private let b2Stage2: Double
    private let a1Stage2: Double
    private let a2Stage2: Double

    init(sampleRate: Double = 16_000.0, cutoffHz: Double = 80.0) {
        let omega = 2.0 * Double.pi * cutoffHz / max(1_000.0, sampleRate)
        let cosW = cos(omega)
        let sinW = sin(omega)

        let q1 = 1.0 / (2.0 * cos(Double.pi / 8.0))
        let alpha1 = sinW / (2.0 * q1)
        let a0_1 = 1.0 + alpha1
        self.b0Stage1 = ((1.0 + cosW) * 0.5) / a0_1
        self.b1Stage1 = -(1.0 + cosW) / a0_1
        self.b2Stage1 = ((1.0 + cosW) * 0.5) / a0_1
        self.a1Stage1 = (-2.0 * cosW) / a0_1
        self.a2Stage1 = (1.0 - alpha1) / a0_1

        let q2 = 1.0 / (2.0 * cos(3.0 * Double.pi / 8.0))
        let alpha2 = sinW / (2.0 * q2)
        let a0_2 = 1.0 + alpha2
        self.b0Stage2 = ((1.0 + cosW) * 0.5) / a0_2
        self.b1Stage2 = -(1.0 + cosW) / a0_2
        self.b2Stage2 = ((1.0 + cosW) * 0.5) / a0_2
        self.a1Stage2 = (-2.0 * cosW) / a0_2
        self.a2Stage2 = (1.0 - alpha2) / a0_2
    }

    mutating func reset() {
        z1Stage1 = 0.0
        z2Stage1 = 0.0
        z1Stage2 = 0.0
        z2Stage2 = 0.0
        settled = false
    }

    mutating func processInPlace(_ samples: inout [Float]) {
        guard !samples.isEmpty else { return }
        if !settled {
            let settleWindow = min(samples.count, 320)
            var dcMean = 0.0
            for idx in 0..<settleWindow {
                dcMean += Double(samples[idx])
            }
            dcMean /= Double(settleWindow)
            z1Stage1 = (b1Stage1 + b2Stage1) * dcMean
            z2Stage1 = b2Stage1 * dcMean
            settled = true
        }

        for idx in 0..<samples.count {
            let x = Double(samples[idx])
            let y1 = b0Stage1 * x + z1Stage1
            z1Stage1 = b1Stage1 * x - a1Stage1 * y1 + z2Stage1
            z2Stage1 = b2Stage1 * x - a2Stage1 * y1

            let y2 = b0Stage2 * y1 + z1Stage2
            z1Stage2 = b1Stage2 * y1 - a1Stage2 * y2 + z2Stage2
            z2Stage2 = b2Stage2 * y1 - a2Stage2 * y2

            samples[idx] = Float(min(1.0, max(-1.0, y2)))
        }
    }
}

private final class AudioCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var configObserver: NSObjectProtocol?
    private var watchdogTimer: DispatchSourceTimer?
    private var bluetoothHoldTimer: DispatchSourceTimer?
    private var bluetoothHoldDeviceID: AudioDeviceID = kAudioObjectUnknown
    private var bluetoothHoldIOProcID: AudioDeviceIOProcID?

    func setConfigObserver(_ observer: NSObjectProtocol?) {
        lock.lock()
        let old = configObserver
        configObserver = observer
        lock.unlock()
        if let old {
            NotificationCenter.default.removeObserver(old)
        }
    }

    func setWatchdogTimer(_ timer: DispatchSourceTimer?) {
        lock.lock()
        let old = watchdogTimer
        watchdogTimer = timer
        lock.unlock()
        old?.cancel()
    }

    func armBluetoothHold(
        deviceID: AudioDeviceID,
        procID: AudioDeviceIOProcID,
        timer: DispatchSourceTimer
    ) {
        lock.lock()
        let oldTimer = bluetoothHoldTimer
        let oldProc = bluetoothHoldIOProcID
        let oldDev = bluetoothHoldDeviceID
        bluetoothHoldDeviceID = deviceID
        bluetoothHoldIOProcID = procID
        bluetoothHoldTimer = timer
        lock.unlock()

        oldTimer?.cancel()
        if let oldProc, oldDev != kAudioObjectUnknown {
            AudioDeviceStop(oldDev, oldProc)
            AudioDeviceDestroyIOProcID(oldDev, oldProc)
        }
    }

    func releaseBluetoothHold() {
        lock.lock()
        let oldTimer = bluetoothHoldTimer
        let oldProc = bluetoothHoldIOProcID
        let oldDev = bluetoothHoldDeviceID
        bluetoothHoldTimer = nil
        bluetoothHoldIOProcID = nil
        bluetoothHoldDeviceID = kAudioObjectUnknown
        lock.unlock()

        oldTimer?.cancel()
        if let oldProc, oldDev != kAudioObjectUnknown {
            AudioDeviceStop(oldDev, oldProc)
            AudioDeviceDestroyIOProcID(oldDev, oldProc)
        }
    }

    func releaseAll() {
        setConfigObserver(nil)
        setWatchdogTimer(nil)
        releaseBluetoothHold()
    }
}

private final class RealtimeTapContext: @unchecked Sendable {
    let targetFormat: AVAudioFormat
    let frameTracker: AtomicTimestampBox
    let pcmCallback: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?
    private let converterLock = NSLock()
    private var cachedSourceSampleRate: Double = 0.0
    private var cachedMonoFormat: AVAudioFormat?
    private var cachedConverter: AVAudioConverter?
    var highPass: Butterworth80HzHighPassFilter

    init(
        targetFormat: AVAudioFormat,
        frameTracker: AtomicTimestampBox,
        pcmCallback: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?
    ) {
        self.targetFormat = targetFormat
        self.frameTracker = frameTracker
        self.pcmCallback = pcmCallback
        self.highPass = Butterworth80HzHighPassFilter(sampleRate: 16_000.0)
    }

    func convertMonoTo16kHz(monoSamples: [Float], sourceSampleRate: Double) -> [Float] {
        guard !monoSamples.isEmpty, sourceSampleRate > 0 else { return [] }
        if abs(sourceSampleRate - 16_000.0) < 1.0 {
            return monoSamples
        }

        converterLock.lock()
        if abs(sourceSampleRate - cachedSourceSampleRate) >= 1.0 || cachedMonoFormat == nil {
            cachedSourceSampleRate = sourceSampleRate
            if let monoFmt = AVAudioFormat(
                commonFormat: .pcmFormatFloat32,
                sampleRate: sourceSampleRate,
                channels: 1,
                interleaved: false
            ) {
                cachedMonoFormat = monoFmt
                cachedConverter = AVAudioConverter(from: monoFmt, to: targetFormat)
            } else {
                cachedMonoFormat = nil
                cachedConverter = nil
            }
        }
        let monoFmt = cachedMonoFormat
        let converter = cachedConverter
        converterLock.unlock()

        if let monoFmt, let converter {
            let ratio = 16_000.0 / sourceSampleRate
            let outCapacity = AVAudioFrameCount(max(64, Int(Double(monoSamples.count) * ratio) + 256))
            if let convertedBuf = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outCapacity) {
                final class InputCursorBox: @unchecked Sendable {
                    var offset: Int = 0
                }
                let cursorBox = InputCursorBox()
                var convError: NSError?
                converter.convert(to: convertedBuf, error: &convError) { reqPackets, outStatus in
                    let remaining = monoSamples.count - cursorBox.offset
                    guard remaining > 0 else {
                        outStatus.pointee = .noDataNow
                        return nil
                    }
                    let take = min(max(1, Int(reqPackets)), remaining)
                    guard let sliceBuf = AVAudioPCMBuffer(
                        pcmFormat: monoFmt,
                        frameCapacity: AVAudioFrameCount(take)
                    ),
                        let dstMono = sliceBuf.floatChannelData?[0]
                    else {
                        outStatus.pointee = .noDataNow
                        return nil
                    }
                    sliceBuf.frameLength = AVAudioFrameCount(take)
                    let sliceStart = cursorBox.offset
                    cursorBox.offset += take
                    monoSamples.withUnsafeBufferPointer { src in
                        if let base = src.baseAddress {
                            dstMono.update(from: base + sliceStart, count: take)
                        }
                    }
                    outStatus.pointee = .haveData
                    return sliceBuf
                }
                if convError == nil,
                   let chData = convertedBuf.floatChannelData?[0],
                   convertedBuf.frameLength > 0
                {
                    return Array(UnsafeBufferPointer(start: chData, count: Int(convertedBuf.frameLength)))
                }
            }
        }

        let ratio = 16_000.0 / sourceSampleRate
        let outCount = max(1, Int((Double(monoSamples.count) * ratio).rounded()))
        var fallback = [Float](repeating: 0.0, count: outCount)
        let lastIdx = monoSamples.count - 1
        for i in 0..<outCount {
            let pos = Double(i) / ratio
            let lo = min(lastIdx, max(0, Int(pos)))
            let hi = min(lastIdx, lo + 1)
            let frac = Float(pos - Double(lo))
            fallback[i] = monoSamples[lo] * (1.0 - frac) + monoSamples[hi] * frac
        }
        return fallback
    }
}

/// Low-latency 16 kHz `AVAudioEngine` capture with Voxt's 20-second silent Bluetooth `IOProc` hold and `MicDisconnected` rescue.
@MainActor
public final class AudioCaptureEngine {
    public static let bluetoothHoldDurationSeconds: TimeInterval = 20.0
    public static let callbackWatchdogSeconds: TimeInterval = 1.2

    public let isHardwareCaptureEnabled: Bool

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "AudioCapture")
    private var audioEngine = AVAudioEngine()
    private let processingQueue = DispatchQueue(label: "com.voxflow.audio.capture", qos: .userInteractive)
    private let cleanup = AudioCleanupBox()

    private var activeInputDeviceID: AudioDeviceID = kAudioObjectUnknown
    private var isStreamCapturing: Bool = false
    private var isAwaitingMicrophoneAuthorization: Bool = false
    private var isWantingCaptureAfterAuthorization: Bool = false
    private var lastFrameUptimeNanos: UInt64 = 0

    public var isCapturing: Bool {
        isStreamCapturing
    }

    public var onPCMFrames: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?
    public var onMicDisconnected: (@MainActor () -> Void)?
    public var onMicrophonePermissionDenied: (@MainActor () -> Void)?
    public var onPermissionStateChanged: (@MainActor () -> Void)?

    public init(enableHardwareCapture: Bool = true) {
        self.isHardwareCaptureEnabled = enableHardwareCapture
        if enableHardwareCapture {
            installConfigurationChangeObserver()
        }
    }

    deinit {
        cleanup.releaseAll()
    }

    /// Returns `true` when macOS microphone capture authorization is granted.
    public var isMicrophoneAuthorized: Bool {
        AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
    }

    /// Requests macOS microphone permission if undetermined.
    public func requestMicrophonePermission() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return true
        case .notDetermined:
            let granted = await AVCaptureDevice.requestAccess(for: .audio)
            onPermissionStateChanged?()
            return granted
        case .denied, .restricted:
            return false
        @unknown default:
            return false
        }
    }

    /// Deep-links macOS System Settings directly to Privacy & Security -> Microphone when previously denied.
    public func openSystemMicrophonePrivacySettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") else {
            return
        }
        NSWorkspace.shared.open(url)
    }

    /// Requests microphone access when undetermined, or opens System Settings -> Privacy & Security -> Microphone when denied.
    public func requestOrOpenMicrophoneAccess() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return true
        case .notDetermined:
            return await requestMicrophonePermission()
        case .denied, .restricted:
            openSystemMicrophonePrivacySettings()
            return false
        @unknown default:
            return false
        }
    }

    /// Starts 16 kHz mono Float32 microphone capture immediately (`0 ms` trigger path), requesting undetermined TCC access asynchronously or throwing on denied access.
    public func startCapture() throws {
        guard !isStreamCapturing else { return }
        if !isHardwareCaptureEnabled {
            isStreamCapturing = true
            return
        }

        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            break
        case .notDetermined:
            isWantingCaptureAfterAuthorization = true
            guard !isAwaitingMicrophoneAuthorization else { return }
            isAwaitingMicrophoneAuthorization = true
            AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard let self else { return }
                        self.isAwaitingMicrophoneAuthorization = false
                        let shouldStart = self.isWantingCaptureAfterAuthorization
                        self.isWantingCaptureAfterAuthorization = false
                        self.onPermissionStateChanged?()
                        if granted {
                            self.rebuildFreshAudioEngine()
                            if shouldStart && !self.isStreamCapturing {
                                do {
                                    try self.startCapture()
                                } catch {
                                    self.onMicDisconnected?()
                                }
                            }
                        } else if shouldStart {
                            if let deniedHandler = self.onMicrophonePermissionDenied {
                                deniedHandler()
                            } else {
                                self.onMicDisconnected?()
                            }
                        }
                    }
                }
            }
            return
        case .denied, .restricted:
            throw NSError(
                domain: "com.voxflow.audio",
                code: -6,
                userInfo: [NSLocalizedDescriptionKey: "Microphone permission denied in System Settings -> Privacy & Security -> Microphone"]
            )
        @unknown default:
            break
        }

        releaseBluetoothSilentHold()

        let defaultDev = Self.defaultInputAudioDeviceID()
        guard defaultDev != kAudioObjectUnknown else {
            throw NSError(
                domain: "com.voxflow.audio",
                code: -5,
                userInfo: [NSLocalizedDescriptionKey: "No active audio input device detected"]
            )
        }

        var selectedDeviceID = defaultDev
        var overrideLocalDeviceID: AudioDeviceID?
        // CoreAudio Continuity Capture HAL (kAudioDeviceTransportTypeContinuityCaptureWired 'ccwd'
        // and kAudioDeviceTransportTypeContinuityCaptureWireless 'ccwl') blocks AudioUnitSetProperty
        // and AVAudioEngine.inputNode synchronously for 60+ seconds on MainActor when asleep.
        if Self.isDormantWirelessContinuityInputDevice(defaultDev),
           ProcessInfo.processInfo.environment["VOXFLOW_ALLOW_CONTINUITY_MIC"] != "1"
        {
            guard let localDev = Self.firstLocalHardwareInputDeviceID() else {
                throw NSError(
                    domain: "com.voxflow.audio",
                    code: -7,
                    userInfo: [NSLocalizedDescriptionKey: "No local microphone connected (Continuity iPhone Microphone is asleep)"]
                )
            }
            selectedDeviceID = localDev
            overrideLocalDeviceID = localDev
        }

        // Leave DefaultInput unbound on AVAudioEngine unless rerouting away from dormant Continuity
        // so macOS CoreAudio avoids the 3.1s USB mic config-change silence bug.
        let inputNode = audioEngine.inputNode
        if let localDev = overrideLocalDeviceID {
            try inputNode.auAudioUnit.setDeviceID(localDev)
        }
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw NSError(
                domain: "com.voxflow.audio",
                code: -5,
                userInfo: [NSLocalizedDescriptionKey: "No active audio input device format"]
            )
        }

        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: 16_000.0,
            channels: 1,
            interleaved: false
        ) else {
            throw NSError(
                domain: "com.voxflow.audio",
                code: -5,
                userInfo: [NSLocalizedDescriptionKey: "Failed creating 16 kHz PCM format"]
            )
        }

        let frameTracker = AtomicTimestampBox()
        frameTracker.touch()
        self.lastFrameUptimeNanos = frameTracker.read()
        self.activeInputDeviceID = selectedDeviceID

        let tapContext = RealtimeTapContext(
            targetFormat: targetFormat,
            frameTracker: frameTracker,
            pcmCallback: self.onPCMFrames
        )

        inputNode.removeTap(onBus: 0)
        Self.installRealtimeInputTap(on: inputNode, context: tapContext)

        audioEngine.prepare()
        try audioEngine.start()
        isStreamCapturing = true
        armCaptureWatchdog(frameTracker: frameTracker)
    }

    nonisolated internal static func extractMonoFloat32(from buffer: AVAudioPCMBuffer) -> [Float] {
        let frames = Int(buffer.frameLength)
        let chCount = Int(buffer.format.channelCount)
        guard frames > 0, chCount > 0 else { return [] }

        if !buffer.format.isInterleaved, let chPtrs = buffer.floatChannelData {
            if chCount == 1 {
                return Array(UnsafeBufferPointer(start: chPtrs[0], count: frames))
            }
            var activeChannels: [Int] = []
            activeChannels.reserveCapacity(chCount)
            for ch in 0..<chCount {
                let ptr = chPtrs[ch]
                var energySum: Float = 0.0
                for i in 0..<frames {
                    let s = ptr[i]
                    if s.isFinite {
                        energySum += s * s
                    }
                }
                let rms = sqrtf(energySum / Float(frames))
                if rms > 1.0e-5 {
                    activeChannels.append(ch)
                }
            }
            if activeChannels.count <= 1 {
                let chosen = activeChannels.first ?? 0
                return Array(UnsafeBufferPointer(start: chPtrs[chosen], count: frames))
            }
            var mono = [Float](repeating: 0.0, count: frames)
            let inv = 1.0 / Float(activeChannels.count)
            for ch in activeChannels {
                let ptr = chPtrs[ch]
                for i in 0..<frames {
                    let s = ptr[i]
                    if s.isFinite {
                        mono[i] += s * inv
                    }
                }
            }
            return mono
        }

        if buffer.format.isInterleaved, let interleaved = buffer.floatChannelData?[0] {
            if chCount == 1 {
                return Array(UnsafeBufferPointer(start: interleaved, count: frames))
            }
            var activeChannels: [Int] = []
            for ch in 0..<chCount {
                var energySum: Float = 0.0
                for i in 0..<frames {
                    let s = interleaved[i * chCount + ch]
                    if s.isFinite {
                        energySum += s * s
                    }
                }
                if sqrtf(energySum / Float(frames)) > 1.0e-5 {
                    activeChannels.append(ch)
                }
            }
            let chosenChannels = activeChannels.isEmpty ? [0] : activeChannels
            let inv = 1.0 / Float(chosenChannels.count)
            var mono = [Float](repeating: 0.0, count: frames)
            for i in 0..<frames {
                var sum: Float = 0.0
                for ch in chosenChannels {
                    let s = interleaved[i * chCount + ch]
                    if s.isFinite {
                        sum += s
                    }
                }
                mono[i] = sum * inv
            }
            return mono
        }

        if let i16Ptrs = buffer.int16ChannelData {
            let stride = buffer.format.isInterleaved ? chCount : 1
            let ptr = i16Ptrs[0]
            var mono = [Float](repeating: 0.0, count: frames)
            for i in 0..<frames {
                mono[i] = Float(ptr[i * stride]) / 32_768.0
            }
            return mono
        }

        return []
    }

    nonisolated internal static func downmixAndResampleTo16kHzMono(from buffer: AVAudioPCMBuffer) -> [Float] {
        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: 16_000.0,
            channels: 1,
            interleaved: false
        ) else {
            return []
        }
        let mono = extractMonoFloat32(from: buffer)
        guard !mono.isEmpty else { return [] }
        let context = RealtimeTapContext(
            targetFormat: targetFormat,
            frameTracker: AtomicTimestampBox(),
            pcmCallback: nil
        )
        var samples16k = context.convertMonoTo16kHz(
            monoSamples: mono,
            sourceSampleRate: buffer.format.sampleRate
        )
        guard !samples16k.isEmpty else { return [] }
        var highPass = Butterworth80HzHighPassFilter(sampleRate: 16_000.0)
        highPass.processInPlace(&samples16k)
        return samples16k
    }

    // Install AVAudioNodeTapBlock from a nonisolated static context so Swift 6.0 never injects a MainActor runtime check onto CoreAudio's realtime IO thread.
    nonisolated private static func installRealtimeInputTap(
        on inputNode: AVAudioInputNode,
        context: RealtimeTapContext
    ) {
        inputNode.installTap(onBus: 0, bufferSize: 1_024, format: nil) { buffer, _ in
            context.frameTracker.touch()
            let mono = extractMonoFloat32(from: buffer)
            guard !mono.isEmpty else { return }
            var samples16k = context.convertMonoTo16kHz(
                monoSamples: mono,
                sourceSampleRate: buffer.format.sampleRate
            )
            guard !samples16k.isEmpty else { return }
            context.highPass.processInPlace(&samples16k)
            context.pcmCallback?(samples16k, 16_000)
        }
    }

    /// Stops hardware microphone capture so the macOS orange mic privacy dot extinguishes immediately (`MicClosedWhenIdle`).
    public func stopCapture() {
        isWantingCaptureAfterAuthorization = false
        guard isStreamCapturing else { return }
        isStreamCapturing = false
        cleanup.setWatchdogTimer(nil)
        guard isHardwareCaptureEnabled else { return }

        audioEngine.inputNode.removeTap(onBus: 0)
        audioEngine.stop()
        audioEngine.prepare()

        let lastDevice = activeInputDeviceID
        if Self.isBluetoothAudioDevice(lastDevice) {
            beginBluetoothSilentHold(deviceID: lastDevice)
        }
    }

    private func rebuildFreshAudioEngine() {
        if isHardwareCaptureEnabled {
            audioEngine.inputNode.removeTap(onBus: 0)
            audioEngine.stop()
            audioEngine.reset()
        }
        audioEngine = AVAudioEngine()
        if isHardwareCaptureEnabled {
            installConfigurationChangeObserver()
        }
    }

    private func installConfigurationChangeObserver() {
        let observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: audioEngine,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                if !self.isStreamCapturing {
                    self.rebuildFreshAudioEngine()
                    return
                }
                let currentDefault = Self.defaultInputAudioDeviceID()
                let hasAliveDefault = currentDefault != kAudioObjectUnknown && Self.isAudioDeviceAlive(currentDefault)
                self.isStreamCapturing = false
                self.cleanup.setWatchdogTimer(nil)
                self.rebuildFreshAudioEngine()
                if hasAliveDefault {
                    do {
                        try self.startCapture()
                        self.logger.info("Recovered AVAudioEngine capture seamlessly across audio configuration change")
                        return
                    } catch {
                        self.logger.warning("Audio configuration recovery failed: \(error.localizedDescription, privacy: .public)")
                    }
                }
                self.logger.warning("Active microphone disconnected mid-utterance; rescuing captured speech")
                self.onMicDisconnected?()
            }
        }
        cleanup.setConfigObserver(observer)
    }

    private func armCaptureWatchdog(frameTracker: AtomicTimestampBox) {
        let timer = Self.makeCaptureWatchdogTimer(
            queue: processingQueue,
            frameTracker: frameTracker,
            watchdogSeconds: Self.callbackWatchdogSeconds,
            engine: self
        )
        cleanup.setWatchdogTimer(timer)
    }

    // Build DispatchSourceHandler from a nonisolated static context so Swift 6 SE-0423 never injects a MainActor runtime trap onto processingQueue.
    nonisolated private static func makeCaptureWatchdogTimer(
        queue: DispatchQueue,
        frameTracker: AtomicTimestampBox,
        watchdogSeconds: TimeInterval,
        engine: AudioCaptureEngine
    ) -> DispatchSourceTimer {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(
            deadline: .now() + watchdogSeconds,
            repeating: 0.4
        )
        timer.setEventHandler { [weak engine] in
            let elapsedNanos = DispatchTime.now().uptimeNanoseconds &- frameTracker.read()
            let elapsedSeconds = Double(elapsedNanos) / 1_000_000_000.0
            guard elapsedSeconds > watchdogSeconds else { return }
            DispatchQueue.main.async { [weak engine] in
                MainActor.assumeIsolated {
                    guard let engine, engine.isStreamCapturing else { return }
                    let currentDefault = defaultInputAudioDeviceID()
                    let defaultAlive = currentDefault != kAudioObjectUnknown && isAudioDeviceAlive(currentDefault)
                    if !engine.audioEngine.isRunning && defaultAlive {
                        engine.isStreamCapturing = false
                        engine.cleanup.setWatchdogTimer(nil)
                        engine.rebuildFreshAudioEngine()
                        if (try? engine.startCapture()) != nil {
                            return
                        }
                    }
                    if !engine.audioEngine.isRunning || !isAudioDeviceAlive(engine.activeInputDeviceID) {
                        engine.stopCapture()
                        engine.onMicDisconnected?()
                    }
                }
            }
        }
        timer.resume()
        return timer
    }

    // AirPods Pro / macOS Bluetooth HFP erratum (Voxt #4909): starting capture 5-15s after stopping produces 500ms of digital zeros.
    // Registering a CoreAudio IOProc with every stream disabled via kAudioDevicePropertyIOProcStreamUsage keeps Bluetooth warm for 20s while turning the macOS mic privacy dot off and capturing zero audio.
    private func beginBluetoothSilentHold(deviceID: AudioDeviceID) {
        guard deviceID != kAudioObjectUnknown else { return }
        releaseBluetoothSilentHold()

        let silentIOProc: AudioDeviceIOProc = { _, _, _, _, _, _, _ in
            noErr
        }
        var createdProcID: AudioDeviceIOProcID?
        let createStatus = AudioDeviceCreateIOProcID(deviceID, silentIOProc, nil, &createdProcID)
        guard createStatus == noErr, let procID = createdProcID else {
            return
        }

        let streamCount = Self.inputStreamCount(for: deviceID)
        if streamCount > 0 {
            let headerSize = MemoryLayout<AudioHardwareIOProcStreamUsage>.size
            let extraStreams = max(0, streamCount - 1)
            let totalBytes = headerSize + extraStreams * MemoryLayout<UInt32>.size
            let rawStorage = UnsafeMutableRawPointer.allocate(
                byteCount: totalBytes,
                alignment: MemoryLayout<AudioHardwareIOProcStreamUsage>.alignment
            )
            rawStorage.initializeMemory(as: UInt8.self, repeating: 0, count: totalBytes)
            defer { rawStorage.deallocate() }

            let usagePtr = rawStorage.assumingMemoryBound(to: AudioHardwareIOProcStreamUsage.self)
            usagePtr.pointee.mIOProc = unsafeBitCast(procID, to: UnsafeMutableRawPointer.self)
            usagePtr.pointee.mNumberStreams = UInt32(streamCount)

            var propAddr = AudioObjectPropertyAddress(
                mSelector: kAudioDevicePropertyIOProcStreamUsage,
                mScope: kAudioDevicePropertyScopeInput,
                mElement: kAudioObjectPropertyElementMain
            )
            _ = AudioObjectSetPropertyData(
                deviceID,
                &propAddr,
                0,
                nil,
                UInt32(totalBytes),
                rawStorage
            )
        }

        if AudioDeviceStart(deviceID, procID) == noErr {
            let cleanupBox = self.cleanup
            let timer = DispatchSource.makeTimerSource(queue: .main)
            timer.schedule(deadline: .now() + Self.bluetoothHoldDurationSeconds)
            timer.setEventHandler {
                cleanupBox.releaseBluetoothHold()
            }
            timer.resume()
            cleanup.armBluetoothHold(deviceID: deviceID, procID: procID, timer: timer)
        } else {
            AudioDeviceDestroyIOProcID(deviceID, procID)
        }
    }

    public func releaseBluetoothSilentHold() {
        cleanup.releaseBluetoothHold()
    }

    nonisolated private static func defaultInputAudioDeviceID() -> AudioDeviceID {
        var deviceID: AudioDeviceID = kAudioObjectUnknown
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            0,
            nil,
            &size,
            &deviceID
        )
        return status == noErr ? deviceID : kAudioObjectUnknown
    }

    nonisolated private static func isAudioDeviceAlive(_ deviceID: AudioDeviceID) -> Bool {
        guard deviceID != kAudioObjectUnknown else { return false }
        var alive: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyDeviceIsAlive,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, &alive)
        return status == noErr && alive != 0
    }

    nonisolated private static let continuityWiredTransportFourCC: UInt32 = 0x6363_7764
    nonisolated private static let continuityWirelessTransportFourCC: UInt32 = 0x6363_776c

    nonisolated private static func isContinuityTransportType(_ transportType: UInt32) -> Bool {
        transportType == continuityWiredTransportFourCC
            || transportType == continuityWirelessTransportFourCC
    }

    nonisolated private static func audioDeviceTransportType(_ deviceID: AudioDeviceID) -> UInt32 {
        guard deviceID != kAudioObjectUnknown else { return 0 }
        var transportType: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyTransportType,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        guard AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, &transportType) == noErr else {
            return 0
        }
        return transportType
    }

    nonisolated private static func isAudioDeviceRunningSomewhere(_ deviceID: AudioDeviceID) -> Bool {
        guard deviceID != kAudioObjectUnknown else { return false }
        var running: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyDeviceIsRunningSomewhere,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        return AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, &running) == noErr && running != 0
    }

    nonisolated internal static func isDormantWirelessContinuityInputDevice(_ deviceID: AudioDeviceID) -> Bool {
        guard deviceID != kAudioObjectUnknown else { return false }
        return isContinuityTransportType(audioDeviceTransportType(deviceID))
            && !isAudioDeviceRunningSomewhere(deviceID)
    }

    nonisolated private static func firstLocalHardwareInputDeviceID() -> AudioDeviceID? {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            0,
            nil,
            &size
        ) == noErr, size > 0 else {
            return nil
        }
        let count = Int(size) / MemoryLayout<AudioDeviceID>.size
        var devices = [AudioDeviceID](repeating: kAudioObjectUnknown, count: count)
        guard AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            0,
            nil,
            &size,
            &devices
        ) == noErr else {
            return nil
        }
        for dev in devices {
            guard dev != kAudioObjectUnknown,
                  inputStreamCount(for: dev) > 0,
                  isAudioDeviceAlive(dev),
                  !isDormantWirelessContinuityInputDevice(dev)
            else {
                continue
            }
            return dev
        }
        return nil
    }

    nonisolated private static func isBluetoothAudioDevice(_ deviceID: AudioDeviceID) -> Bool {
        let transportType = audioDeviceTransportType(deviceID)
        return transportType == kAudioDeviceTransportTypeBluetooth
            || transportType == kAudioDeviceTransportTypeBluetoothLE
    }

    nonisolated private static func inputStreamCount(for deviceID: AudioDeviceID) -> Int {
        var size: UInt32 = 0
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyStreams,
            mScope: kAudioDevicePropertyScopeInput,
            mElement: kAudioObjectPropertyElementMain
        )
        guard AudioObjectGetPropertyDataSize(deviceID, &address, 0, nil, &size) == noErr, size > 0 else {
            return 0
        }
        return Int(size) / MemoryLayout<AudioStreamID>.size
    }
}

private final class AtomicTimestampBox: @unchecked Sendable {
    private let lock = NSLock()
    private var uptimeNanos: UInt64 = DispatchTime.now().uptimeNanoseconds

    func touch() {
        let now = DispatchTime.now().uptimeNanoseconds
        lock.lock()
        uptimeNanos = now
        lock.unlock()
    }

    func read() -> UInt64 {
        lock.lock()
        let val = uptimeNanos
        lock.unlock()
        return val
    }
}
