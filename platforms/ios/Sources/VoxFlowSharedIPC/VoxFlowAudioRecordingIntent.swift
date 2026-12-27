import Foundation

#if canImport(AppIntents)
import AppIntents

/// Shared iOS 18 `AudioRecordingIntent` (`LiveActivityIntent`) arming background capture from Keyboard or Dynamic Island.
@available(iOS 18.0, *)
public struct VoxFlowArmRecordingIntent: AudioRecordingIntent, LiveActivityIntent {
    public static var title: LocalizedStringResource { "Start VoxFlow Voice Input" }
    public static var description: IntentDescription {
        IntentDescription("Arms local Apple Neural Engine voice dictation in the background.")
    }
    public static var openAppWhenRun: Bool { false }

    public init() {}

    public func perform() async throws -> some IntentResult {
        if let ring = try? VoxFlowSharedRing(createIfMissing: true) {
            let now = VoxFlowSharedRing.monotonicMillis()
            let ctx = SharedFieldContext(
                timestamp: now,
                command: .triggerDown,
                keyboardTypeTag: 0,
                profile: .proseDocument,
                isSecureTextEntry: false,
                supportsMarkedText: true,
                hasFullAccess: true,
                hostBundleId: "com.voxflow.ios.intent",
                beforeInput: "",
                afterInput: "",
                selectedText: ""
            )
            _ = ring.publishFieldContext(ctx, notifyDarwin: true)
        }
        return .result()
    }
}

/// Dynamic Island `LiveActivityIntent` toggling microphone privacy mute without opening `VoxFlowApp`.
@available(iOS 18.0, *)
public struct VoxFlowToggleMuteIntent: LiveActivityIntent {
    public static var title: LocalizedStringResource { "Pause or Resume VoxFlow Microphone" }
    public static var openAppWhenRun: Bool { false }

    public init() {}

    public func perform() async throws -> some IntentResult {
        if let ring = try? VoxFlowSharedRing(createIfMissing: false) {
            let ctx = SharedFieldContext(
                timestamp: VoxFlowSharedRing.monotonicMillis(),
                command: .toggleMute,
                keyboardTypeTag: 0,
                profile: .proseDocument,
                isSecureTextEntry: false,
                supportsMarkedText: true,
                hasFullAccess: true,
                hostBundleId: "com.voxflow.ios.liveactivity",
                beforeInput: "",
                afterInput: "",
                selectedText: ""
            )
            _ = ring.publishFieldContext(ctx, notifyDarwin: true)
        }
        return .result()
    }
}

/// Dynamic Island `LiveActivityIntent` terminating the background audio session cleanly.
@available(iOS 18.0, *)
public struct VoxFlowEndSessionIntent: LiveActivityIntent {
    public static var title: LocalizedStringResource { "End VoxFlow Voice Session" }
    public static var openAppWhenRun: Bool { false }

    public init() {}

    public func perform() async throws -> some IntentResult {
        if let ring = try? VoxFlowSharedRing(createIfMissing: false) {
            let ctx = SharedFieldContext(
                timestamp: VoxFlowSharedRing.monotonicMillis(),
                command: .endSession,
                keyboardTypeTag: 0,
                profile: .proseDocument,
                isSecureTextEntry: false,
                supportsMarkedText: true,
                hasFullAccess: true,
                hostBundleId: "com.voxflow.ios.liveactivity",
                beforeInput: "",
                afterInput: "",
                selectedText: ""
            )
            _ = ring.publishFieldContext(ctx, notifyDarwin: true)
        }
        return .result()
    }
}
#endif
