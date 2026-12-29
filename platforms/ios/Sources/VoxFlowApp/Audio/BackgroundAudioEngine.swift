import Foundation
import VoxFlowSharedIPC
import os

#if canImport(AVFAudio)
import AVFAudio
#endif

#if canImport(AVFAudio) && os(iOS) && compiler(<6.2)
private extension AVAudioSession.CategoryOptions {
    static var allowBluetoothHFP: AVAudioSession.CategoryOptions { .allowBluetooth }
}
#endif

/// Audio input route classification mirrored into `ipc.shm` telemetry.
public enum AudioInputRouteKind: UInt32, Sendable {
    case builtInMic = 0
    case bluetoothHFP = 1
    case wiredHeadset = 2
    case usbAudio = 3
}

/// Background `AVAudioSession` + `AVAudioEngine` 16 kHz capture pipeline with `300 ms` pre-roll and `MicDisconnected` rescue.
public final class BackgroundAudioEngine: @unchecked Sendable {
    public static let targetSampleRate: Double = 16_000.0
    public static let preRollSamples300ms: Int = 4_800

    private let ffiBridge: VoxFlowFFISessionBridge
    private let sharedRing: VoxFlowSharedRing
    private let logger = Logger(subsystem: "com.voxflow.ios.app", category: "AudioEngine")

    #if canImport(AVFAudio) && os(iOS)
    private let engine = AVAudioEngine()
    private var converter: AVAudioConverter?
    private var routeObserver: (any NSObjectProtocol)?
    private var interruptionObserver: (any NSObjectProtocol)?
    #endif

    private var isSessionRunning = false
    private var isMicMuted = false
    private let beanRouteLock = NSLock()
    private var externalBeanCaptureActive = false

    public init(ffiBridge: VoxFlowFFISessionBridge, sharedRing: VoxFlowSharedRing) {
        self.ffiBridge = ffiBridge
        self.sharedRing = sharedRing
        installRouteAndInterruptionObservers()
    }

    deinit {
        stopBackgroundSession()
        removeObservers()
    }

    public var muted: Bool {
        isMicMuted
    }

    public func setMuted(_ muted: Bool) {
        isMicMuted = muted
        #if canImport(AVFAudio) && os(iOS)
        if #available(iOS 17.0, *) {
            try? AVAudioApplication.shared.setInputMuted(muted)
        }
        #endif
    }

    /// Suppresses built-in `AVAudioEngine` PCM pushes while an Anker Recording Bean (`D3200`) owns audio capture.
    public func setExternalBeanCaptureActive(_ active: Bool) {
        beanRouteLock.lock()
        externalBeanCaptureActive = active
        beanRouteLock.unlock()
    }

    /// True when external Anker Bean audio routing is active.
    public var isExternalBeanCaptureActive: Bool {
        beanRouteLock.lock()
        defer { beanRouteLock.unlock() }
        return externalBeanCaptureActive
    }

    /// Arms background `.playAndRecord` session keeping `VoxFlowApp` alive across host apps without interrupting media.
    public func startBackgroundSession() throws {
        guard !isSessionRunning else { return }
        #if canImport(AVFAudio) && os(iOS)
        let session = AVAudioSession.sharedInstance()
        var options: AVAudioSession.CategoryOptions = [
            .mixWithOthers,
            .allowBluetoothHFP,
            .defaultToSpeaker
        ]
        if #available(iOS 18.0, *) {
            options.insert(.overrideMutedMicrophoneInterruption)
        }
        try session.setCategory(.playAndRecord, mode: .measurement, options: options)
        try session.setPreferredSampleRate(Self.targetSampleRate)
        try session.setPreferredIOBufferDuration(0.016)
        try session.setActive(true, options: [])

        let inputNode = engine.inputNode
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard let pcm16kFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: Self.targetSampleRate,
            channels: 1,
            interleaved: false
        ) else {
            return
        }
        self.converter = AVAudioConverter(from: hwFormat, to: pcm16kFormat)

        inputNode.removeTap(onBus: 0)
        inputNode.installTap(onBus: 0, bufferSize: 512, format: hwFormat) { [weak self] buffer, _ in
            self?.processHardwareBuffer(buffer, targetFormat: pcm16kFormat)
        }

        engine.prepare()
        try engine.start()
        #endif
        isSessionRunning = true
        logger.notice("Background 16 kHz audio engine armed with 300 ms pre-roll ring")
    }

    public func stopBackgroundSession() {
        guard isSessionRunning else { return }
        #if canImport(AVFAudio) && os(iOS)
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
        #endif
        isSessionRunning = false
        logger.notice("Background audio engine stopped cleanly")
    }

    #if canImport(AVFAudio) && os(iOS)
    private func processHardwareBuffer(_ buffer: AVAudioPCMBuffer, targetFormat: AVAudioFormat) {
        if isMicMuted || isExternalBeanCaptureActive { return }
        let ratio = targetFormat.sampleRate / max(buffer.format.sampleRate, 8_000.0)
        let outFrameCap = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 16.0)
        guard let converted = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: max(outFrameCap, 256)),
              let converter else {
            return
        }

        final class InputConsumedBox: @unchecked Sendable {
            var consumed = false
        }
        let stateBox = InputConsumedBox()
        var error: NSError?
        _ = converter.convert(to: converted, error: &error) { _, outStatus in
            if stateBox.consumed {
                outStatus.pointee = .noDataNow
                return nil
            }
            stateBox.consumed = true
            outStatus.pointee = .haveData
            return buffer
        }

        guard error == nil,
              converted.frameLength > 0,
              let channelData = converted.floatChannelData?[0] else {
            return
        }

        let count = Int(converted.frameLength)
        let samples = Array(UnsafeBufferPointer(start: channelData, count: count))
        let nowNs = VoxFlowSharedRing.monotonicNanoseconds()
        let nowMs = Millis(rawValue: nowNs / 1_000_000)
        let route = detectActiveRouteKind()

        sharedRing.pushPreRollPCM(samples, routeKind: route.rawValue, nowNs: nowNs)
        if ffiBridge.isMicActive {
            ffiBridge.pushLiveAudio(samples, now: nowMs)
        } else {
            ffiBridge.feedPreRollPCM(samples)
        }
    }

    private func detectActiveRouteKind() -> AudioInputRouteKind {
        guard let port = AVAudioSession.sharedInstance().currentRoute.inputs.first else {
            return .builtInMic
        }
        switch port.portType {
        case .bluetoothHFP, .bluetoothLE:
            return .bluetoothHFP
        case .headsetMic:
            return .wiredHeadset
        case .usbAudio:
            return .usbAudio
        default:
            return .builtInMic
        }
    }
    #endif

    private func installRouteAndInterruptionObservers() {
        #if canImport(AVFAudio) && os(iOS)
        let center = NotificationCenter.default
        routeObserver = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let rawReason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: rawReason) else {
                return
            }
            if reason == .oldDeviceUnavailable {
                self.logger.warning("Audio input disconnected mid-session; rescuing captured utterance")
                self.ffiBridge.handleMicDisconnected(now: VoxFlowSharedRing.monotonicMillis())
            }
        }

        interruptionObserver = center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: rawType) else {
                return
            }
            if type == .began && self.ffiBridge.isMicActive {
                self.ffiBridge.handleMicDisconnected(now: VoxFlowSharedRing.monotonicMillis())
            }
        }
        #endif
    }

    private func removeObservers() {
        #if canImport(AVFAudio) && os(iOS)
        if let routeObserver {
            NotificationCenter.default.removeObserver(routeObserver)
        }
        if let interruptionObserver {
            NotificationCenter.default.removeObserver(interruptionObserver)
        }
        #endif
    }
}
