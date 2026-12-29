@preconcurrency import AVFoundation
import Accelerate
import AppKit
import AudioToolbox
import CoreAudio
import Foundation
import os

/// Cascaded 4th-order Butterworth 80 Hz high-pass filter (two RBJ biquads in Transposed Direct Form II).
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

/// Typed capture startup errors distinguishing TCC Microphone denial from missing CoreAudio hardware formats.
public enum AudioCaptureStartError: Error, LocalizedError, Sendable, Equatable {
    case microphonePermissionDenied
    case noActiveInputFormat
    case ciAudioFileUnreadable(String)

    public var errorDescription: String? {
        switch self {
        case .microphonePermissionDenied:
            return "Microphone permission denied in System Settings -> Privacy & Security -> Microphone"
        case .noActiveInputFormat:
            return "No active audio input device format"
        case .ciAudioFileUnreadable(let path):
            return "Unable to read VOXFLOW_CI_AUDIO_WAV_PATH at \(path)"
        }
    }
}

/// Direct multi-channel (`1..N` discrete or interleaved Float32/Int16/Int32) to `16,000 Hz` mono downmixer and anti-aliased Hann-windowed sinc resampler.
///
/// CoreAudio discrete multi-channel devices (`BlackHole 2ch`, USB interfaces, aggregate devices) report `kAudioChannelLayoutTag_DiscreteInOrder`, causing `AVAudioConverter` `N -> 1` downmixing to fail with `kAudioConverterErr_FormatNotSupported` (`-50`).
public struct PCM16kHzMonoResampler: Sendable {
    public static let targetSampleRate: Double = 16_000.0

    private var readPhase: Double = 0.0
    private var lastSourceSampleRate: Double = 0.0
    private var prevTail: [Float] = [Float](repeating: 0.0, count: 64)
    private var prevTailCount: Int = 0
    private var monoScratch: [Float] = []
    private var channelScratch: [Float] = []
    private var loggedUnexpectedFormat: Bool = false

    public init() {}

    /// Resets fractional phase and FIR filter history between utterances.
    public mutating func reset() {
        readPhase = 0.0
        lastSourceSampleRate = 0.0
        prevTailCount = 0
        loggedUnexpectedFormat = false
    }

    /// Converts a single `AVAudioPCMBuffer` into `16,000 Hz` mono `Float` samples in `[-1.0, 1.0]`.
    public static func convertBuffer(_ buffer: AVAudioPCMBuffer) -> [Float] {
        var resampler = PCM16kHzMonoResampler()
        return resampler.process(buffer)
    }

    /// Downmixes `buffer` across all channels and resamples continuously to `16,000 Hz` mono `Float`.
    public mutating func process(_ buffer: AVAudioPCMBuffer, logger: Logger? = nil) -> [Float] {
        let format = buffer.format
        let frameCount = Int(buffer.frameLength)
        let channels = Int(format.channelCount)
        let srcRate = format.sampleRate
        guard frameCount > 0, channels > 0, srcRate > 0 else {
            return []
        }

        if monoScratch.count < frameCount {
            monoScratch = [Float](repeating: 0.0, count: max(frameCount, 1_024))
        }

        guard extractMonoFloat32(from: buffer, frameCount: frameCount, channels: channels, logger: logger) else {
            return []
        }

        if abs(srcRate - Self.targetSampleRate) < 0.5 {
            readPhase = 0.0
            lastSourceSampleRate = srcRate
            prevTailCount = 0
            return Array(monoScratch.prefix(frameCount))
        }

        if abs(srcRate - lastSourceSampleRate) > 0.5 {
            readPhase = 0.0
            prevTailCount = 0
            lastSourceSampleRate = srcRate
        }

        let ratio = srcRate / Self.targetSampleRate
        let estimatedOut = Int(ceil(Double(frameCount) / ratio)) + 2
        var output: [Float] = []
        output.reserveCapacity(max(1, estimatedOut))

        if ratio > 1.0 {
            let cutoffCycles = 0.46 / ratio
            let radius = min(28, max(4, Int(ceil(2.5 * ratio))))
            let radiusD = Double(radius)
            let twoPiCutoff = 2.0 * Double.pi * cutoffCycles

            while readPhase < Double(frameCount) {
                let center = Int(floor(readPhase))
                var acc: Double = 0.0
                var weightSum: Double = 0.0
                let kStart = center - radius
                let kEnd = center + radius

                for k in kStart...kEnd {
                    let dist = Double(k) - readPhase
                    if abs(dist) >= radiusD {
                        continue
                    }
                    let window = 0.5 * (1.0 + cos(Double.pi * dist / radiusD))
                    let x = twoPiCutoff * dist
                    let sinc = (abs(x) < 1e-9) ? 1.0 : (sin(x) / x)
                    let weight = window * sinc

                    let sample: Float
                    if k >= 0 && k < frameCount {
                        sample = monoScratch[k]
                    } else if k < 0 {
                        if prevTailCount > 0 {
                            let tailIdx = max(0, min(prevTailCount - 1, prevTailCount + k))
                            sample = prevTail[tailIdx]
                        } else {
                            sample = monoScratch[0]
                        }
                    } else {
                        sample = monoScratch[frameCount - 1]
                    }

                    let clean = sample.isFinite ? Double(sample) : 0.0
                    acc += clean * weight
                    weightSum += weight
                }

                let rawOut = (weightSum > 1e-12) ? Float(acc / weightSum) : 0.0
                output.append(min(1.0, max(-1.0, rawOut)))
                readPhase += ratio
            }

            readPhase = max(0.0, readPhase - Double(frameCount))
            let keep = min(frameCount, min(prevTail.count, radius + 2))
            if keep > 0 {
                let startIdx = frameCount - keep
                for i in 0..<keep {
                    prevTail[i] = monoScratch[startIdx + i]
                }
            }
            prevTailCount = keep
        } else {
            while readPhase < Double(frameCount) {
                let i0 = Int(floor(readPhase))
                let frac = Float(readPhase - Double(i0))
                let s0: Float
                if i0 < 0 {
                    s0 = (prevTailCount > 0) ? prevTail[prevTailCount - 1] : monoScratch[0]
                } else {
                    s0 = monoScratch[min(i0, frameCount - 1)]
                }
                let i1 = min(max(0, i0 + 1), frameCount - 1)
                let s1 = monoScratch[i1]
                let c0 = s0.isFinite ? s0 : 0.0
                let c1 = s1.isFinite ? s1 : 0.0
                output.append(min(1.0, max(-1.0, c0 + (c1 - c0) * frac)))
                readPhase += ratio
            }

            readPhase = max(0.0, readPhase - Double(frameCount))
            prevTail[0] = monoScratch[frameCount - 1]
            prevTailCount = 1
        }

        return output
    }

    private mutating func extractMonoFloat32(
        from buffer: AVAudioPCMBuffer,
        frameCount: Int,
        channels: Int,
        logger: Logger?
    ) -> Bool {
        let format = buffer.format
        let isInterleaved = format.isInterleaved

        switch format.commonFormat {
        case .pcmFormatFloat32:
            if !isInterleaved, let chData = buffer.floatChannelData {
                return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                    guard let dst = dstBuf.baseAddress else { return false }
                    if channels == 1 {
                        memcpy(dst, chData[0], frameCount * MemoryLayout<Float>.size)
                    } else if channels == 2 {
                        var half: Float = 0.5
                        vDSP_vasm(chData[0], 1, chData[1], 1, &half, dst, 1, vDSP_Length(frameCount))
                    } else {
                        memcpy(dst, chData[0], frameCount * MemoryLayout<Float>.size)
                        for c in 1..<channels {
                            vDSP_vadd(dst, 1, chData[c], 1, dst, 1, vDSP_Length(frameCount))
                        }
                        var inv = 1.0 / Float(channels)
                        vDSP_vsmul(dst, 1, &inv, dst, 1, vDSP_Length(frameCount))
                    }
                    return true
                }
            }

            let abl = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
            guard !abl.isEmpty,
                  let rawData = abl[0].mData,
                  Int(abl[0].mDataByteSize) >= frameCount * channels * MemoryLayout<Float>.size
            else {
                return logUnexpectedOnce(format: format, logger: logger)
            }
            let src = rawData.assumingMemoryBound(to: Float.self)
            return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                guard let dst = dstBuf.baseAddress else { return false }
                if channels == 1 {
                    memcpy(dst, src, frameCount * MemoryLayout<Float>.size)
                } else if channels == 2 {
                    var half: Float = 0.5
                    vDSP_vasm(src, 2, src.advanced(by: 1), 2, &half, dst, 1, vDSP_Length(frameCount))
                } else {
                    let stride = vDSP_Stride(channels)
                    var one: Float = 1.0
                    vDSP_vsmul(src, stride, &one, dst, 1, vDSP_Length(frameCount))
                    for c in 1..<channels {
                        vDSP_vadd(dst, 1, src.advanced(by: c), stride, dst, 1, vDSP_Length(frameCount))
                    }
                    var inv = 1.0 / Float(channels)
                    vDSP_vsmul(dst, 1, &inv, dst, 1, vDSP_Length(frameCount))
                }
                return true
            }

        case .pcmFormatInt16:
            if channelScratch.count < frameCount {
                channelScratch = [Float](repeating: 0.0, count: max(frameCount, 1_024))
            }
            if !isInterleaved, let chData = buffer.int16ChannelData {
                return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                    guard let dst = dstBuf.baseAddress else { return false }
                    vDSP_vflt16(chData[0], 1, dst, 1, vDSP_Length(frameCount))
                    if channels > 1 {
                        channelScratch.withUnsafeMutableBufferPointer { tmpBuf in
                            guard let tmp = tmpBuf.baseAddress else { return }
                            for c in 1..<channels {
                                vDSP_vflt16(chData[c], 1, tmp, 1, vDSP_Length(frameCount))
                                vDSP_vadd(dst, 1, tmp, 1, dst, 1, vDSP_Length(frameCount))
                            }
                        }
                    }
                    var scale = 1.0 / (32_768.0 * Float(channels))
                    vDSP_vsmul(dst, 1, &scale, dst, 1, vDSP_Length(frameCount))
                    return true
                }
            }

            let abl = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
            guard !abl.isEmpty,
                  let rawData = abl[0].mData,
                  Int(abl[0].mDataByteSize) >= frameCount * channels * MemoryLayout<Int16>.size
            else {
                return logUnexpectedOnce(format: format, logger: logger)
            }
            let src = rawData.assumingMemoryBound(to: Int16.self)
            let stride = vDSP_Stride(channels)
            return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                guard let dst = dstBuf.baseAddress else { return false }
                vDSP_vflt16(src, stride, dst, 1, vDSP_Length(frameCount))
                if channels > 1 {
                    channelScratch.withUnsafeMutableBufferPointer { tmpBuf in
                        guard let tmp = tmpBuf.baseAddress else { return }
                        for c in 1..<channels {
                            vDSP_vflt16(src.advanced(by: c), stride, tmp, 1, vDSP_Length(frameCount))
                            vDSP_vadd(dst, 1, tmp, 1, dst, 1, vDSP_Length(frameCount))
                        }
                    }
                }
                var scale = 1.0 / (32_768.0 * Float(channels))
                vDSP_vsmul(dst, 1, &scale, dst, 1, vDSP_Length(frameCount))
                return true
            }

        case .pcmFormatInt32:
            if channelScratch.count < frameCount {
                channelScratch = [Float](repeating: 0.0, count: max(frameCount, 1_024))
            }
            if !isInterleaved, let chData = buffer.int32ChannelData {
                return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                    guard let dst = dstBuf.baseAddress else { return false }
                    vDSP_vflt32(chData[0], 1, dst, 1, vDSP_Length(frameCount))
                    if channels > 1 {
                        channelScratch.withUnsafeMutableBufferPointer { tmpBuf in
                            guard let tmp = tmpBuf.baseAddress else { return }
                            for c in 1..<channels {
                                vDSP_vflt32(chData[c], 1, tmp, 1, vDSP_Length(frameCount))
                                vDSP_vadd(dst, 1, tmp, 1, dst, 1, vDSP_Length(frameCount))
                            }
                        }
                    }
                    var scale = 1.0 / (2_147_483_648.0 * Float(channels))
                    vDSP_vsmul(dst, 1, &scale, dst, 1, vDSP_Length(frameCount))
                    return true
                }
            }

            let abl = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
            guard !abl.isEmpty,
                  let rawData = abl[0].mData,
                  Int(abl[0].mDataByteSize) >= frameCount * channels * MemoryLayout<Int32>.size
            else {
                return logUnexpectedOnce(format: format, logger: logger)
            }
            let src = rawData.assumingMemoryBound(to: Int32.self)
            let stride = vDSP_Stride(channels)
            return monoScratch.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                guard let dst = dstBuf.baseAddress else { return false }
                vDSP_vflt32(src, stride, dst, 1, vDSP_Length(frameCount))
                if channels > 1 {
                    channelScratch.withUnsafeMutableBufferPointer { tmpBuf in
                        guard let tmp = tmpBuf.baseAddress else { return }
                        for c in 1..<channels {
                            vDSP_vflt32(src.advanced(by: c), stride, tmp, 1, vDSP_Length(frameCount))
                            vDSP_vadd(dst, 1, tmp, 1, dst, 1, vDSP_Length(frameCount))
                        }
                    }
                }
                var scale = 1.0 / (2_147_483_648.0 * Float(channels))
                vDSP_vsmul(dst, 1, &scale, dst, 1, vDSP_Length(frameCount))
                return true
            }

        case .otherFormat, .pcmFormatFloat64:
            return logUnexpectedOnce(format: format, logger: logger)
        @unknown default:
            return logUnexpectedOnce(format: format, logger: logger)
        }
    }

    private mutating func logUnexpectedOnce(format: AVAudioFormat, logger: Logger?) -> Bool {
        if !loggedUnexpectedFormat {
            loggedUnexpectedFormat = true
            logger?.error(
                "Unsupported audio input PCM format: commonFormat=\(format.commonFormat.rawValue, privacy: .public) sampleRate=\(format.sampleRate, privacy: .public) channels=\(format.channelCount, privacy: .public) interleaved=\(format.isInterleaved, privacy: .public)"
            )
        }
        return false
    }
}

private final class AudioCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var configObserver: NSObjectProtocol?
    private var watchdogTimer: DispatchSourceTimer?
    private var ciPlaybackTimer: DispatchSourceTimer?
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

    func setCIPlaybackTimer(_ timer: DispatchSourceTimer?) {
        lock.lock()
        let old = ciPlaybackTimer
        ciPlaybackTimer = timer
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
        setCIPlaybackTimer(nil)
        releaseBluetoothHold()
    }
}

private final class RealtimeTapContext: @unchecked Sendable {
    let frameTracker: AtomicTimestampBox
    let pcmCallback: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?
    let logger: Logger
    var resampler: PCM16kHzMonoResampler
    var highPass: Butterworth80HzHighPassFilter

    init(
        frameTracker: AtomicTimestampBox,
        pcmCallback: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?,
        logger: Logger
    ) {
        self.frameTracker = frameTracker
        self.pcmCallback = pcmCallback
        self.logger = logger
        self.resampler = PCM16kHzMonoResampler()
        self.highPass = Butterworth80HzHighPassFilter(sampleRate: 16_000.0)
    }
}

/// Low-latency 16 kHz `AVAudioEngine` capture with direct multi-channel downmixing, Voxt's 20-second silent Bluetooth `IOProc` hold, and `MicDisconnected` rescue.
@MainActor
public final class AudioCaptureEngine {
    nonisolated public static let bluetoothHoldDurationSeconds: TimeInterval = 20.0
    nonisolated public static let callbackWatchdogSeconds: TimeInterval = 1.2
    nonisolated public static let ciAudioWAVEnvKey = "VOXFLOW_CI_AUDIO_WAV_PATH"

    public let isHardwareCaptureEnabled: Bool

    private let environmentOverrides: [String: String]?
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "AudioCapture")
    private let audioEngine = AVAudioEngine()
    private let processingQueue = DispatchQueue(label: "com.voxflow.audio.capture", qos: .userInteractive)
    private let cleanup = AudioCleanupBox()

    private var activeInputDeviceID: AudioDeviceID = kAudioObjectUnknown
    private var isStreamCapturing: Bool = false
    private var isHardwareTapRunning: Bool = false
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

    public init(
        enableHardwareCapture: Bool = true,
        environment: [String: String]? = nil
    ) {
        self.isHardwareCaptureEnabled = enableHardwareCapture
        self.environmentOverrides = environment
        if enableHardwareCapture {
            installConfigurationChangeObserver()
        }
    }

    deinit {
        cleanup.releaseAll()
    }

    /// Machine-parseable system TCC microphone authorization token (`authorized`, `denied`, `restricted`, `not_determined`).
    nonisolated public static var systemMicrophoneAuthorizationLabel: String {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return "authorized"
        case .denied:
            return "denied"
        case .restricted:
            return "restricted"
        case .notDetermined:
            return "not_determined"
        @unknown default:
            return "unknown"
        }
    }

    /// Builds a `48,000 Hz` 2-channel discrete-layout `AVAudioFormat` (`kAudioChannelLayoutTag_DiscreteInOrder | 2`, matching `BlackHole 2ch` and USB interfaces).
    nonisolated public static func make48kHzDiscrete2ChFormat(
        commonFormat: AVAudioCommonFormat = .pcmFormatFloat32,
        interleaved: Bool = false
    ) -> AVAudioFormat? {
        let discrete2ChTag: AudioChannelLayoutTag = kAudioChannelLayoutTag_DiscreteInOrder | 2
        if let discreteLayout = AVAudioChannelLayout(layoutTag: discrete2ChTag) {
            return AVAudioFormat(
                commonFormat: commonFormat,
                sampleRate: 48_000.0,
                interleaved: interleaved,
                channelLayout: discreteLayout
            )
        }
        return AVAudioFormat(
            commonFormat: commonFormat,
            sampleRate: 48_000.0,
            channels: 2,
            interleaved: interleaved
        )
    }

    /// Returns `true` when macOS microphone capture authorization is granted (or an explicit CI WAV loopback hook is configured).
    public var isMicrophoneAuthorized: Bool {
        if resolvedCIAudioWAVURL() != nil {
            return true
        }
        return AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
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

    /// Starts 16 kHz mono Float32 microphone capture immediately (`0 ms` trigger path), streaming `VOXFLOW_CI_AUDIO_WAV_PATH` when explicitly configured for headless CI or requesting/checking TCC access on hardware devices.
    public func startCapture() throws {
        guard !isStreamCapturing else { return }
        if !isHardwareCaptureEnabled {
            if let ciWAV = resolvedCIAudioWAVURL() {
                try startCIWAVLoopbackCapture(wavURL: ciWAV)
                return
            }
            isStreamCapturing = true
            return
        }

        if let ciWAV = resolvedCIAudioWAVURL() {
            try startCIWAVLoopbackCapture(wavURL: ciWAV)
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
                            if shouldStart && !self.isStreamCapturing {
                                do {
                                    try self.startCapture()
                                } catch AudioCaptureStartError.microphonePermissionDenied {
                                    self.onMicrophonePermissionDenied?()
                                } catch {
                                    self.onMicDisconnected?()
                                }
                            }
                        } else if shouldStart {
                            self.onMicrophonePermissionDenied?()
                        }
                    }
                }
            }
            return
        case .denied, .restricted:
            throw AudioCaptureStartError.microphonePermissionDenied
        @unknown default:
            break
        }

        releaseBluetoothSilentHold()

        // Leave DefaultInput unbound on AVAudioEngine so macOS CoreAudio avoids the 3.1s USB mic config-change silence bug.
        let inputNode = audioEngine.inputNode
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw AudioCaptureStartError.noActiveInputFormat
        }

        let frameTracker = AtomicTimestampBox()
        frameTracker.touch()
        self.lastFrameUptimeNanos = frameTracker.read()
        self.activeInputDeviceID = Self.defaultInputAudioDeviceID()

        let tapContext = RealtimeTapContext(
            frameTracker: frameTracker,
            pcmCallback: self.onPCMFrames,
            logger: self.logger
        )

        inputNode.removeTap(onBus: 0)
        Self.installRealtimeInputTap(on: inputNode, format: hwFormat, context: tapContext)

        audioEngine.prepare()
        try audioEngine.start()
        isHardwareTapRunning = true
        isStreamCapturing = true
        armCaptureWatchdog(frameTracker: frameTracker)
    }

    // Install AVAudioNodeTapBlock from a nonisolated static context so Swift 6.0 never injects a MainActor runtime check onto CoreAudio's realtime IO thread.
    nonisolated private static func installRealtimeInputTap(
        on inputNode: AVAudioInputNode,
        format hwFormat: AVAudioFormat,
        context: RealtimeTapContext
    ) {
        inputNode.installTap(onBus: 0, bufferSize: 512, format: hwFormat) { buffer, _ in
            processTapBuffer(buffer, context: context)
        }
    }

    nonisolated private static func processTapBuffer(
        _ buffer: AVAudioPCMBuffer,
        context: RealtimeTapContext
    ) {
        context.frameTracker.touch()
        var samples16k = context.resampler.process(buffer, logger: context.logger)
        guard !samples16k.isEmpty else { return }
        context.highPass.processInPlace(&samples16k)
        context.pcmCallback?(samples16k, 16_000)
    }

    /// Stops hardware microphone capture so the macOS orange mic privacy dot extinguishes immediately (`MicClosedWhenIdle`).
    public func stopCapture() {
        isWantingCaptureAfterAuthorization = false
        cleanup.setCIPlaybackTimer(nil)
        guard isStreamCapturing else { return }
        isStreamCapturing = false
        cleanup.setWatchdogTimer(nil)
        guard isHardwareCaptureEnabled, isHardwareTapRunning else {
            isHardwareTapRunning = false
            return
        }
        isHardwareTapRunning = false

        audioEngine.inputNode.removeTap(onBus: 0)
        audioEngine.stop()

        let lastDevice = activeInputDeviceID
        if Self.isBluetoothAudioDevice(lastDevice) {
            beginBluetoothSilentHold(deviceID: lastDevice)
        }
    }

    private func resolvedCIAudioWAVURL() -> URL? {
        let raw = (environmentOverrides?[Self.ciAudioWAVEnvKey]
            ?? ProcessInfo.processInfo.environment[Self.ciAudioWAVEnvKey])?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !raw.isEmpty else { return nil }
        return URL(fileURLWithPath: raw, isDirectory: false)
    }

    private func startCIWAVLoopbackCapture(wavURL: URL) throws {
        cleanup.setCIPlaybackTimer(nil)
        cleanup.setWatchdogTimer(nil)

        let stereo48k = try Self.loadWAVAs48kHzStereoColumns(from: wavURL)
        guard let discrete48kFormat = Self.make48kHzDiscrete2ChFormat(commonFormat: .pcmFormatFloat32, interleaved: false) else {
            throw AudioCaptureStartError.ciAudioFileUnreadable(wavURL.path)
        }

        let frameTracker = AtomicTimestampBox()
        frameTracker.touch()
        self.lastFrameUptimeNanos = frameTracker.read()

        let tapContext = RealtimeTapContext(
            frameTracker: frameTracker,
            pcmCallback: self.onPCMFrames,
            logger: self.logger
        )

        let timer = Self.makeCIWAVPlaybackTimer(
            queue: processingQueue,
            left48k: stereo48k.left,
            right48k: stereo48k.right,
            format48k2Ch: discrete48kFormat,
            context: tapContext
        )
        isHardwareTapRunning = false
        isStreamCapturing = true
        cleanup.setCIPlaybackTimer(timer)
    }

    nonisolated private static func loadWAVAs48kHzStereoColumns(
        from wavURL: URL
    ) throws -> (left: [Float], right: [Float]) {
        let audioFile: AVAudioFile
        do {
            audioFile = try AVAudioFile(forReading: wavURL)
        } catch {
            throw AudioCaptureStartError.ciAudioFileUnreadable(wavURL.path)
        }

        let procFormat = audioFile.processingFormat
        let totalFrames = AVAudioFrameCount(max(0, audioFile.length))
        guard totalFrames > 0,
              procFormat.sampleRate > 0,
              procFormat.channelCount > 0,
              let fileBuf = AVAudioPCMBuffer(pcmFormat: procFormat, frameCapacity: totalFrames)
        else {
            throw AudioCaptureStartError.ciAudioFileUnreadable(wavURL.path)
        }
        do {
            try audioFile.read(into: fileBuf)
        } catch {
            throw AudioCaptureStartError.ciAudioFileUnreadable(wavURL.path)
        }

        let readCount = Int(fileBuf.frameLength)
        guard readCount > 0, let chData = fileBuf.floatChannelData else {
            throw AudioCaptureStartError.ciAudioFileUnreadable(wavURL.path)
        }

        let chCount = Int(procFormat.channelCount)
        let srcLeft = Array(UnsafeBufferPointer(start: chData[0], count: readCount))
        let srcRight: [Float]
        if chCount >= 2 {
            srcRight = Array(UnsafeBufferPointer(start: chData[1], count: readCount))
        } else {
            srcRight = srcLeft
        }

        let srcRate = procFormat.sampleRate
        if abs(srcRate - 48_000.0) < 0.5 {
            return (srcLeft, srcRight)
        }
        return (
            linearResampleColumn(srcLeft, fromRate: srcRate, toRate: 48_000.0),
            linearResampleColumn(srcRight, fromRate: srcRate, toRate: 48_000.0)
        )
    }

    nonisolated private static func linearResampleColumn(
        _ input: [Float],
        fromRate: Double,
        toRate: Double
    ) -> [Float] {
        guard !input.isEmpty, fromRate > 0, toRate > 0 else { return [] }
        let ratio = fromRate / toRate
        let outCount = max(1, Int((Double(input.count) / ratio).rounded()))
        var out = [Float]()
        out.reserveCapacity(outCount)
        let lastIdx = input.count - 1
        for i in 0..<outCount {
            let srcPos = Double(i) * ratio
            let i0 = min(lastIdx, max(0, Int(floor(srcPos))))
            let i1 = min(lastIdx, i0 + 1)
            let frac = Float(srcPos - Double(i0))
            out.append(input[i0] + (input[i1] - input[i0]) * frac)
        }
        return out
    }

    // Build DispatchSourceHandler from a nonisolated static context so Swift 6 SE-0423 never injects a MainActor runtime trap onto processingQueue.
    nonisolated private static func makeCIWAVPlaybackTimer(
        queue: DispatchQueue,
        left48k: [Float],
        right48k: [Float],
        format48k2Ch: AVAudioFormat,
        context: RealtimeTapContext
    ) -> DispatchSourceTimer {
        final class CIPlaybackStateBox: @unchecked Sendable {
            let format: AVAudioFormat
            var offset: Int = 0

            init(format: AVAudioFormat) {
                self.format = format
            }
        }
        let stateBox = CIPlaybackStateBox(format: format48k2Ch)
        let chunkFrames = 960
        let totalFrames = min(left48k.count, right48k.count)

        let timer = DispatchSource.makeTimerSource(flags: .strict, queue: queue)
        timer.schedule(deadline: .now(), repeating: .milliseconds(20), leeway: .milliseconds(1))
        timer.setEventHandler {
            guard let pcmBuf = AVAudioPCMBuffer(
                pcmFormat: stateBox.format,
                frameCapacity: AVAudioFrameCount(chunkFrames)
            ),
            let chData = pcmBuf.floatChannelData
            else {
                return
            }
            pcmBuf.frameLength = AVAudioFrameCount(chunkFrames)
            let dstL = chData[0]
            let dstR = chData[1]
            let start = stateBox.offset

            if start < totalFrames {
                let copyCount = min(chunkFrames, totalFrames - start)
                for i in 0..<copyCount {
                    dstL[i] = left48k[start + i]
                    dstR[i] = right48k[start + i]
                }
                if copyCount < chunkFrames {
                    for i in copyCount..<chunkFrames {
                        dstL[i] = 0.0
                        dstR[i] = 0.0
                    }
                }
                stateBox.offset = start + copyCount
            } else {
                memset(dstL, 0, chunkFrames * MemoryLayout<Float>.size)
                memset(dstR, 0, chunkFrames * MemoryLayout<Float>.size)
            }

            processTapBuffer(pcmBuf, context: context)
        }
        timer.resume()
        return timer
    }

    private func installConfigurationChangeObserver() {
        let observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: audioEngine,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.isStreamCapturing, self.isHardwareTapRunning else { return }
                let currentDefault = Self.defaultInputAudioDeviceID()
                let deviceAlive = Self.isAudioDeviceAlive(self.activeInputDeviceID)
                if !deviceAlive || currentDefault == kAudioObjectUnknown || currentDefault != self.activeInputDeviceID {
                    self.logger.warning("Active microphone disconnected mid-utterance; rescuing captured speech")
                    self.stopCapture()
                    self.onMicDisconnected?()
                }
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
                    guard let engine, engine.isStreamCapturing, engine.isHardwareTapRunning else { return }
                    if !isAudioDeviceAlive(engine.activeInputDeviceID) {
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

    nonisolated private static func isBluetoothAudioDevice(_ deviceID: AudioDeviceID) -> Bool {
        guard deviceID != kAudioObjectUnknown else { return false }
        var transportType: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyTransportType,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        guard AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, &transportType) == noErr else {
            return false
        }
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
