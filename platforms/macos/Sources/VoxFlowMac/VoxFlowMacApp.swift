import AppKit
@preconcurrency import ApplicationServices
import CoreMLANEBridge
import Darwin
import Foundation
import InputMethodKit
import RustCoreBridge
import SwiftUI

/// Pre-GUI command-line diagnostic (`--doctor`) and `DistributedNotificationCenter` IPC dispatcher (`--toggle`, `--start`, `--stop`, `--cancel`).
public enum VoxFlowCLI {
    /// Intercepts CLI diagnostic and IPC control flags before `NSApplication` or `IMKServer` starts.
    nonisolated public static func handleCommandLineIfRequested(arguments: [String]) -> Int32? {
        for rawArg in arguments.dropFirst() {
            switch rawArg {
            case "--doctor", "doctor":
                print(buildDoctorReport())
                _ = fflush(stdout)
                return 0
            case "--toggle", "toggle":
                postCLICommand("toggle")
                return 0
            case "--start", "start":
                postCLICommand("start")
                return 0
            case "--stop", "stop":
                postCLICommand("stop")
                return 0
            case "--cancel", "cancel":
                postCLICommand("cancel")
                return 0
            case "--help", "-h":
                print("Usage: VoxFlowMac [--doctor | --toggle | --start | --stop | --cancel | --open-welcome]")
                _ = fflush(stdout)
                return 0
            default:
                continue
            }
        }
        return nil
    }

    /// Posts an immediate `com.voxflow.macos.cliCommand` notification to the live `VoxFlowMac` agent.
    nonisolated public static func postCLICommand(_ command: String) {
        DistributedNotificationCenter.default().postNotificationName(
            VoxFlowCoordinator.cliCommandNotificationName,
            object: nil,
            userInfo: ["cmd": command],
            deliverImmediately: true
        )
        _ = CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.03, false)
    }

    /// Builds a machine-parseable and human-readable 10-line macOS health report.
    nonisolated public static func buildDoctorReport(
        bundle: Bundle = .main,
        defaults: UserDefaults = .standard,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> String {
        let shortVer = (bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "0.1.8"
        let buildVer = (bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String) ?? "9"
        let bundlePath = bundle.bundleURL.standardizedFileURL.path

        let runningPIDs = findOtherRunningVoxFlowPIDs()
        let runningPIDsText = runningPIDs.isEmpty
            ? "none"
            : runningPIDs.map(String.init).joined(separator: ",")

        let staleBundles = detectStaleUserBundles()
        let staleBundlesText = staleBundles.isEmpty ? "none" : staleBundles.joined(separator: ",")

        let profile = ANEHardwareProfile.probeCurrentHost()
        let hasANE = CoreMLANERunner.hostHasNeuralEngineComputeDevice
        let coremlReady = VoxFlowCoordinator.hasInstalledCoreMLModels()
        let ncnnReady = VoxFlowCoordinator.hasInstalledMultilingualModels()

        let backendLabel: String
        #if arch(arm64)
        if hasANE && coremlReady {
            backendLabel = "coreml_ane (\(profile.chipGeneration.rawValue))"
        } else if ncnnReady {
            backendLabel = "ncnn_simd (\(profile.chipGeneration.rawValue))"
        } else if hasANE {
            backendLabel = "coreml_ane_models_missing (\(profile.chipGeneration.rawValue))"
        } else {
            backendLabel = "speech_framework_fallback (\(profile.chipGeneration.rawValue))"
        }
        #else
        if ncnnReady {
            backendLabel = "ncnn_simd (\(profile.chipGeneration.rawValue))"
        } else {
            backendLabel = "speech_framework_fallback (\(profile.chipGeneration.rawValue))"
        }
        #endif

        let micPerm = AudioCaptureEngine.systemMicrophoneAuthorizationLabel
        let axTrusted = AXIsProcessTrusted()
        let shortcut = MacTriggerShortcut.load(from: defaults, environment: environment)
        let hotkeyHealth = GlobalFnTrigger.probeHotKeyHealthForDoctor(
            shortcut: shortcut,
            hasRunningAgentInstance: !runningPIDs.isEmpty
        )

        return [
            "version: \(shortVer) (\(buildVer))",
            "bundle_path: \(bundlePath)",
            "running_pids: \(runningPIDsText)",
            "stale_user_bundles: \(staleBundlesText)",
            "speech_engine_backend: \(backendLabel)",
            "coreml_models_ready: \(coremlReady)",
            "ncnn_models_ready: \(ncnnReady)",
            "mic_permission: \(micPerm)",
            "accessibility_trusted: \(axTrusted)",
            "trigger_shortcut: \(shortcut.shortLabel) (\(hotkeyHealth))"
        ].joined(separator: "\n")
    }

    /// Terminates stale legacy-bundle processes or forwards `--open-welcome` to an already-running primary agent instance.
    @MainActor
    public static func enforceSingleInstanceOrForward(arguments: [String]) -> Bool {
        let selfPID = ProcessInfo.processInfo.processIdentifier
        let selfBundlePath = Bundle.main.bundleURL.standardizedFileURL.path
        let systemBundlePath = "/Library/Input Methods/VoxFlow.app"
        let running = NSRunningApplication.runningApplications(withBundleIdentifier: "com.voxflow.inputmethod.macos")
            .filter { $0.processIdentifier != selfPID && !$0.isTerminated }

        var shouldExitBecausePrimaryAlreadyAlive = false
        for other in running {
            let otherPath = other.bundleURL?.standardizedFileURL.path ?? ""
            if !otherPath.isEmpty && otherPath != selfBundlePath {
                if selfBundlePath == systemBundlePath || !FileManager.default.fileExists(atPath: otherPath) {
                    if !other.terminate() {
                        _ = other.forceTerminate()
                    }
                    _ = CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.15, false)
                } else if otherPath == systemBundlePath {
                    shouldExitBecausePrimaryAlreadyAlive = true
                }
            } else {
                shouldExitBecausePrimaryAlreadyAlive = true
            }
        }

        if shouldExitBecausePrimaryAlreadyAlive {
            if arguments.contains("--open-welcome") {
                DistributedNotificationCenter.default().postNotificationName(
                    VoxFlowCoordinator.openWelcomeNotificationName,
                    object: nil,
                    userInfo: nil,
                    deliverImmediately: true
                )
                _ = CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.03, false)
            }
            return true
        }
        return false
    }

    nonisolated private static func findOtherRunningVoxFlowPIDs() -> [pid_t] {
        let selfPID = ProcessInfo.processInfo.processIdentifier
        var pids = Set<pid_t>()

        for app in NSRunningApplication.runningApplications(withBundleIdentifier: "com.voxflow.inputmethod.macos")
        where app.processIdentifier != selfPID && !app.isTerminated {
            pids.insert(app.processIdentifier)
        }

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/pgrep")
        proc.arguments = ["-x", "VoxFlowMac"]
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = FileHandle.nullDevice
        if (try? proc.run()) != nil {
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            proc.waitUntilExit()
            if let out = String(data: data, encoding: .utf8) {
                for line in out.split(whereSeparator: \.isNewline) {
                    if let parsed = Int32(line.trimmingCharacters(in: .whitespaces)), parsed != selfPID, parsed > 0 {
                        pids.insert(parsed)
                    }
                }
            }
        }
        return pids.sorted()
    }

    nonisolated private static func detectStaleUserBundles() -> [String] {
        let fm = FileManager.default
        guard fm.fileExists(atPath: "/Library/Input Methods/VoxFlow.app") else {
            return []
        }
        let home = fm.homeDirectoryForCurrentUser
        let candidates = [
            home.appendingPathComponent("Library/Input Methods/VoxFlow.app", isDirectory: true).path,
            home.appendingPathComponent("Applications/VoxFlow.app", isDirectory: true).path
        ]
        return candidates.filter { fm.fileExists(atPath: $0) }
    }
}

@main
enum VoxFlowEntrypoint {
    @MainActor
    static func main() {
        if let exitCode = VoxFlowCLI.handleCommandLineIfRequested(arguments: CommandLine.arguments) {
            Darwin.exit(exitCode)
        }
        if VoxFlowCLI.enforceSingleInstanceOrForward(arguments: CommandLine.arguments) {
            Darwin.exit(0)
        }
        VoxFlowMacApp.main()
    }
}

/// AppKit delegate registering `IMKServer`, listening for Launchpad and CLI IPC notifications, and auto-opening the Welcome window on install or first run.
@MainActor
public final class VoxFlowAppDelegate: NSObject, NSApplicationDelegate {
    private var imkServer: IMKServer?

    public func applicationDidFinishLaunching(_ notification: Notification) {
        let connectionName = (Bundle.main.object(forInfoDictionaryKey: "InputMethodConnectionName") as? String)
            ?? "com.voxflow.inputmethod.macos_Connection"
        let bundleID = Bundle.main.bundleIdentifier ?? "com.voxflow.inputmethod.macos"
        self.imkServer = IMKServer(name: connectionName, bundleIdentifier: bundleID)

        DistributedNotificationCenter.default().addObserver(
            self,
            selector: #selector(handleDistributedOpenWelcome(_:)),
            name: VoxFlowCoordinator.openWelcomeNotificationName,
            object: nil,
            suspensionBehavior: .deliverImmediately
        )

        DistributedNotificationCenter.default().addObserver(
            self,
            selector: #selector(handleDistributedCLICommand(_:)),
            name: VoxFlowCoordinator.cliCommandNotificationName,
            object: nil,
            suspensionBehavior: .deliverImmediately
        )

        let coordinator = VoxFlowCoordinator.shared
        coordinator.bootstrapAsync()

        let requestedViaArg = CommandLine.arguments.contains("--open-welcome")
        let suppressAutoWelcome = ProcessInfo.processInfo.environment["VOXFLOW_SUPPRESS_WELCOME"] == "1"
        let onboardingIncomplete = !UserDefaults.standard.bool(forKey: "com.voxflow.macos.welcomeCompleted")
        let missingPermissions = !coordinator.audioEngine.isMicrophoneAuthorized || !AXIsProcessTrusted()
        if requestedViaArg || (!suppressAutoWelcome && (onboardingIncomplete || missingPermissions)) {
            Task { @MainActor in
                _ = coordinator.openWelcomeWindow()
            }
        }
    }

    public func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        _ = VoxFlowCoordinator.shared.openWelcomeWindow()
        return true
    }

    @objc nonisolated private func handleDistributedOpenWelcome(_ notification: Notification) {
        Task { @MainActor in
            _ = VoxFlowCoordinator.shared.openWelcomeWindow()
        }
    }

    @objc nonisolated private func handleDistributedCLICommand(_ notification: Notification) {
        guard let rawCommand = notification.userInfo?["cmd"] as? String else { return }
        Task { @MainActor in
            _ = VoxFlowCoordinator.shared.handleCLICommand(rawCommand)
        }
    }
}

/// Zero-config macOS 15+ Voice Input Method SwiftUI application (`MenuBarExtra` + AppKit-managed Welcome sandbox window).
public struct VoxFlowMacApp: App {
    @NSApplicationDelegateAdaptor(VoxFlowAppDelegate.self) private var appDelegate
    @State private var coordinator = VoxFlowCoordinator.shared

    public init() {}

    public var body: some Scene {
        MenuBarExtra {
            VoxMenuBarDropdownView(
                coordinator: coordinator,
                openWelcomeAction: {
                    _ = coordinator.openWelcomeWindow()
                }
            )
        } label: {
            Image(systemName: menuBarSymbolName)
                .accessibilityLabel("VoxFlow Voice Input")
        }
        .menuBarExtraStyle(.menu)
    }

    private var menuBarSymbolName: String {
        switch coordinator.hudSnapshot.state {
        case .capturing:
            return "waveform.circle.fill"
        case .polishing, .injecting:
            return "waveform.badge.magnifyingglass"
        case .idle, .committedWatch, .notice:
            return "waveform"
        }
    }
}

/// Quiet, minimalist Menu Bar menu (zero model pickers, zero inference URLs, zero API keys, zero WPM dashboards).
struct VoxMenuBarDropdownView: View {
    let coordinator: VoxFlowCoordinator
    let openWelcomeAction: () -> Void

    var body: some View {
        let isCapturing = (coordinator.hudSnapshot.state == .capturing)
        let micAuthorized = coordinator.isMicrophoneAuthorized && coordinator.audioEngine.isMicrophoneAuthorized
        let axTrusted = coordinator.isAccessibilityTrusted && coordinator.axInjector.isAccessibilityTrusted

        if isCapturing {
            Button("Finish & Paste Dictation (↩)") {
                coordinator.finishDictationFromMenu()
            }

            Button("Cancel Dictation (Esc)") {
                coordinator.cancelDictationFromMenu()
            }
        } else {
            Button(coordinator.triggerShortcut.menuStartHandsFreeTitle) {
                coordinator.toggleHandsFreeFromMenu()
            }
        }

        if !micAuthorized || !axTrusted {
            Divider()

            if !micAuthorized {
                Button("Allow Microphone Access…") {
                    coordinator.requestMicrophoneAccessFromUI()
                }
            }

            if !axTrusted {
                Button("Enable Auto-Paste (Accessibility)…") {
                    coordinator.requestAccessibilityAccessFromUI()
                }
            }
        }

        Divider()

        Menu("Trigger Shortcut (\(coordinator.triggerShortcut.shortLabel))") {
            ForEach(MacTriggerShortcut.presets, id: \.self) { preset in
                Button {
                    coordinator.triggerShortcut = preset
                } label: {
                    if coordinator.triggerShortcut == preset {
                        Text("✓ \(preset.menuTitle)")
                    } else {
                        Text(preset.menuTitle)
                    }
                }
            }

            if case .customKey = coordinator.triggerShortcut {
                Button {
                    coordinator.isRecordingShortcut = false
                } label: {
                    Text("✓ \(coordinator.triggerShortcut.menuTitle)")
                }
            }

            Divider()

            Button("Record Custom Key…") {
                _ = coordinator.openWelcomeWindowForShortcutRecording()
            }
        }

        Menu("Capsule Position") {
            ForEach(CapsulePlacementMode.allCases, id: \.self) { mode in
                Button {
                    coordinator.placementMode = mode
                } label: {
                    if coordinator.placementMode == mode {
                        Text("✓ \(mode.rawValue)")
                    } else {
                        Text(mode.rawValue)
                    }
                }
            }
        }

        Menu("Learned Vocabulary (\(coordinator.lexiconStore.entries.count))") {
            if coordinator.lexiconStore.entries.isEmpty {
                Text("Words you edit right after dictating appear here automatically.")
            } else {
                ForEach(coordinator.lexiconStore.entries.prefix(12)) { entry in
                    Button("Remove \"\(entry.canonical)\"") {
                        coordinator.removeLearnedWord(entry.canonical)
                    }
                }
            }
        }

        Button("Voice Test Pad & Permissions…") {
            openWelcomeAction()
        }

        Divider()

        Text(coordinator.engineRuntimeStatus.menuBarSummary)

        Button("Quit VoxFlow") {
            NSApplication.shared.terminate(nil)
        }
        .keyboardShortcut("q")
    }
}

/// 15-second zero-config welcome card with one-click trigger key switcher, Microphone + On-Device Speech permission grant, and inline live speech sandbox.
public struct ZeroConfigWelcomeCardView: View {
    let coordinator: VoxFlowCoordinator

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @State private var permissionsGranted: Bool = false

    public init(coordinator: VoxFlowCoordinator) {
        self.coordinator = coordinator
    }

    private var palette: VoxResolvedPalette {
        AppleDesignTokens.palette(
            colorScheme: colorScheme,
            reduceTransparency: reduceTransparency,
            increasedContrast: colorSchemeContrast == .increased
        )
    }

    private var customButtonTitle: String {
        if coordinator.isRecordingShortcut {
            return "Press Key…"
        }
        if case .customKey(_, _, let label) = coordinator.triggerShortcut {
            return label
        }
        return "Record Key…"
    }

    private var isCustomSelectedOrRecording: Bool {
        if coordinator.isRecordingShortcut {
            return true
        }
        if case .customKey = coordinator.triggerShortcut {
            return true
        }
        return false
    }

    public var body: some View {
        @Bindable var bindableCoordinator = coordinator
        let p = palette

        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                Circle()
                    .fill(p.signalRec.swiftUIColor)
                    .frame(width: 10, height: 10)
                Text("VoxFlow is Ready")
                    .font(.system(size: AppleDesignTokens.titleFontSizePt, weight: .semibold))
                    .tracking(AppleDesignTokens.titleTrackingPt)
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                Spacer()
                Text("100% Local")
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.signalOk.swiftUIColor)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(
                        Capsule(style: .continuous).fill(p.signalOkSoft.swiftUIColor)
                    )
            }

            Text(coordinator.triggerShortcut.welcomeBodyCopy)
                .font(.system(size: AppleDesignTokens.bodyFontSizePt))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
                .fixedSize(horizontal: false, vertical: true)

            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Text("Trigger Key")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                        .tracking(AppleDesignTokens.microTrackingPt)
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                    if coordinator.isRecordingShortcut {
                        Spacer()
                        Text("Press F1-F20 or ⌘/⌥/⌃ + Key (Esc cancels)")
                            .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                            .foregroundStyle(p.signalRec.swiftUIColor)
                    }
                }

                HStack(spacing: 6) {
                    ForEach(MacTriggerShortcut.presets, id: \.self) { preset in
                        let selected = !coordinator.isRecordingShortcut && coordinator.triggerShortcut == preset
                        Button {
                            coordinator.triggerShortcut = preset
                        } label: {
                            Text(preset.shortLabel)
                                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: selected ? .semibold : .medium))
                                .foregroundStyle(selected ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 5)
                                .background(
                                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                                        .fill(selected ? p.signalOkSoft.swiftUIColor : p.surfaceCard.swiftUIColor)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                                        .strokeBorder(
                                            selected ? p.signalOk.swiftUIColor : p.borderHairline.swiftUIColor,
                                            lineWidth: 1
                                        )
                                )
                        }
                        .buttonStyle(.plain)
                    }

                    Button {
                        coordinator.isRecordingShortcut.toggle()
                    } label: {
                        Text(customButtonTitle)
                            .font(.system(size: AppleDesignTokens.microFontSizePt, weight: isCustomSelectedOrRecording ? .semibold : .medium))
                            .foregroundStyle(
                                coordinator.isRecordingShortcut
                                    ? p.signalRec.swiftUIColor
                                    : (isCustomSelectedOrRecording ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)
                            )
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                            .background(
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .fill(
                                        coordinator.isRecordingShortcut
                                            ? p.signalRecSoft.swiftUIColor
                                            : (isCustomSelectedOrRecording ? p.signalOkSoft.swiftUIColor : p.surfaceCard.swiftUIColor)
                                    )
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .strokeBorder(
                                        coordinator.isRecordingShortcut
                                            ? p.signalRec.swiftUIColor
                                            : (isCustomSelectedOrRecording ? p.signalOk.swiftUIColor : p.borderHairline.swiftUIColor),
                                        lineWidth: 1
                                    )
                            )
                    }
                    .buttonStyle(.plain)
                }
            }

            HStack(spacing: 10) {
                let micReady = permissionsGranted || (coordinator.isMicrophoneAuthorized && coordinator.audioEngine.isMicrophoneAuthorized)
                Button(micReady ? "Microphone Ready" : "Allow Microphone & On-Device Speech") {
                    Task {
                        let micOK = await coordinator.audioEngine.requestOrOpenMicrophoneAccess()
                        _ = await CoreMLANERunner.requestSpeechRecognitionPermission()
                        coordinator.refreshPermissionStatus()
                        permissionsGranted = micOK
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(micReady ? p.signalOk.swiftUIColor : p.signalRec.swiftUIColor)

                if !(coordinator.isAccessibilityTrusted && coordinator.axInjector.isAccessibilityTrusted) {
                    Button(coordinator.triggerShortcut.enableAccessibilityButtonTitle) {
                        coordinator.requestAccessibilityAccessFromUI()
                    }
                    .buttonStyle(.bordered)
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                Text(coordinator.triggerShortcut.welcomeTryPromptCopy)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                TextField(coordinator.triggerShortcut.welcomePlaceholderCopy, text: $bindableCoordinator.welcomeSandboxText)
                    .textFieldStyle(.plain)
                    .font(.system(size: AppleDesignTokens.bodyFontSizePt))
                    .padding(10)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(p.surfaceCard.swiftUIColor)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                    )
                    .onChange(of: coordinator.welcomeSandboxText) { _, newValue in
                        if newValue.count >= 12 {
                            coordinator.completeWelcomeOnboarding()
                        }
                    }
            }

            HStack(spacing: 10) {
                Text(coordinator.engineRuntimeStatus.menuBarSummary)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                    .lineLimit(1)
                Spacer()
                Button("Done") {
                    coordinator.completeWelcomeOnboarding()
                    coordinator.closeWelcomeWindow()
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 480)
        .background(p.surfaceCompanion.swiftUIColor)
        .onAppear {
            coordinator.refreshPermissionStatus()
            permissionsGranted = coordinator.audioEngine.isMicrophoneAuthorized
        }
    }
}
