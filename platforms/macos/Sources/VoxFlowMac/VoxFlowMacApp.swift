import AppKit
import CoreMLANEBridge
import InputMethodKit
import RustCoreBridge
import SwiftUI

/// AppKit delegate registering `IMKServer`, listening for Launchpad companion notifications, and auto-opening the Welcome window on install or first run.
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
            selector: #selector(handleDistributedOpenDebugInspector(_:)),
            name: VoxFlowCoordinator.openDebugInspectorNotificationName,
            object: nil,
            suspensionBehavior: .deliverImmediately
        )

        let coordinator = VoxFlowCoordinator.shared
        coordinator.bootstrapAsync()

        let requestedDebugViaArg = CommandLine.arguments.contains("--open-debug")
        let requestedViaArg = CommandLine.arguments.contains("--open-welcome")
        let onboardingIncomplete = !UserDefaults.standard.bool(forKey: "com.voxflow.macos.welcomeCompleted")
        let missingPermissions = !coordinator.audioEngine.isMicrophoneAuthorized || !AXIsProcessTrusted()
        if requestedDebugViaArg {
            Task { @MainActor in
                _ = coordinator.openDebugInspectorWindow()
            }
        }
        if requestedViaArg || (!requestedDebugViaArg && (onboardingIncomplete || missingPermissions)) {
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

    @objc nonisolated private func handleDistributedOpenDebugInspector(_ notification: Notification) {
        Task { @MainActor in
            _ = VoxFlowCoordinator.shared.openDebugInspectorWindow()
        }
    }
}

@main
struct VoxFlowMacEntry {
    static func main() {
        let args = CommandLine.arguments
        if args.contains("--version") || args.contains("-V") {
            print("VoxFlow \(VoxFlowCoordinator.appVersionDisplayString)")
            Darwin.exit(0)
        }

        let selfPID = ProcessInfo.processInfo.processIdentifier
        let bundleID = Bundle.main.bundleIdentifier ?? "com.voxflow.inputmethod.macos"
        let selfRank = VoxFlowCoordinator.versionRank(for: .main)
        let selfPath = Bundle.main.bundleURL.standardizedFileURL.path

        let peers = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
            .filter { $0.processIdentifier != selfPID && !$0.isTerminated }
        for peer in peers {
            let peerBundle = peer.bundleURL.flatMap(Bundle.init(url:))
            let peerRank = peerBundle.map { VoxFlowCoordinator.versionRank(for: $0) } ?? 0
            let peerPath = peer.bundleURL?.standardizedFileURL.path ?? ""

            if peerRank > selfRank || (peerRank == selfRank && peerPath == selfPath) {
                if args.contains("--open-debug") {
                    DistributedNotificationCenter.default().postNotificationName(
                        VoxFlowCoordinator.openDebugInspectorNotificationName,
                        object: nil,
                        userInfo: nil,
                        deliverImmediately: true
                    )
                }
                if args.contains("--open-welcome") {
                    DistributedNotificationCenter.default().postNotificationName(
                        VoxFlowCoordinator.openWelcomeNotificationName,
                        object: nil,
                        userInfo: nil,
                        deliverImmediately: true
                    )
                }
                Darwin.exit(0)
            }

            _ = peer.terminate()
            for _ in 0..<8 {
                if peer.isTerminated {
                    break
                }
                usleep(50_000)
            }
            if !peer.isTerminated {
                _ = peer.forceTerminate()
                usleep(50_000)
            }
        }

        VoxFlowMacApp.main()
    }
}

/// Zero-config macOS 15+ Voice Input Method entry point (`MenuBarExtra` + AppKit-managed Welcome sandbox window).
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

struct VoxMenuBarDropdownView: View {
    let coordinator: VoxFlowCoordinator
    let openWelcomeAction: () -> Void

    var body: some View {
        let isCapturing = (coordinator.hudSnapshot.state == .capturing)
        let micAuthorized = coordinator.isMicrophoneAuthorized && coordinator.audioEngine.isMicrophoneAuthorized
        let axTrusted = coordinator.isAccessibilityTrusted && coordinator.axInjector.isAccessibilityTrusted

        Text("VoxFlow \(VoxFlowCoordinator.appVersionDisplayString)")

        Divider()

        Button(isCapturing ? "Stop Dictation (Esc)" : coordinator.triggerShortcut.menuStartHandsFreeTitle) {
            coordinator.toggleHandsFreeFromMenu()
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

        ankerBeanMenuSection

        Button("Voice Test Pad & Permissions…") {
            openWelcomeAction()
        }

        Button("Debug Inspector…") {
            _ = coordinator.openDebugInspectorWindow()
        }

        Divider()

        Text(coordinator.engineRuntimeStatus.menuBarSummary)

        Button("Quit VoxFlow") {
            NSApplication.shared.terminate(nil)
        }
        .keyboardShortcut("q")
    }

    @ViewBuilder
    private var ankerBeanMenuSection: some View {
        let bean = coordinator.beanStatus
        switch bean.phase {
        case .unpaired:
            Button("Pair Anker Recording Bean…") {
                coordinator.pairAnkerBeanFromUI()
            }

        case .awaitingCaseButton:
            Text("Press Charging Case Button (60s)…")
                .monospacedDigit()
            Button("Cancel Pairing") {
                coordinator.unpairAnkerBeanFromUI()
            }

        case .scanning, .connecting, .handshaking:
            if bean.hasPairedDevice {
                Menu("Anker Bean (Reconnecting…)") {
                    Text(beanDetailLine(bean))
                        .monospacedDigit()
                    Button(bean.hotMicStandby ? "✓ Clamshell Hot-Mic Standby" : "Clamshell Hot-Mic Standby") {
                        coordinator.toggleAnkerBeanHotMicFromUI()
                    }
                    Divider()
                    Button("Unpair Recording Bean") {
                        coordinator.unpairAnkerBeanFromUI()
                    }
                }
            } else {
                Text(bean.statusText.isEmpty ? "Searching for Anker Bean…" : "\(bean.statusText)…")
                Button("Cancel Pairing") {
                    coordinator.unpairAnkerBeanFromUI()
                }
            }

        case .authLocked:
            Menu("Anker Bean · Key Required") {
                Text("Bound to another app. Import key JSON or unbind first.")
                Button("Import Binding Key JSON from Clipboard") {
                    coordinator.importAnkerBeanKeyFromClipboard()
                }
                Divider()
                Button("Unpair Recording Bean") {
                    coordinator.unpairAnkerBeanFromUI()
                }
            }

        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            Menu {
                Text(beanDetailLine(bean))
                    .monospacedDigit()
                Button(bean.hotMicStandby ? "✓ Clamshell Hot-Mic Standby" : "Clamshell Hot-Mic Standby") {
                    coordinator.toggleAnkerBeanHotMicFromUI()
                }
                Divider()
                Button("Unpair Recording Bean") {
                    coordinator.unpairAnkerBeanFromUI()
                }
            } label: {
                Text(beanActiveTitle(bean))
                    .monospacedDigit()
            }
        }
    }

    private func beanActiveTitle(_ bean: BeanDriveSnapshot) -> String {
        if let pct = bean.beanBatteryPct {
            return "Anker Bean · \(pct)%"
        }
        return "Anker Bean · Ready"
    }

    private func beanDetailLine(_ bean: BeanDriveSnapshot) -> String {
        var parts: [String] = []
        if !bean.statusText.isEmpty {
            parts.append(bean.statusText)
        }
        if !bean.firmware.isEmpty {
            parts.append("FW \(bean.firmware)")
        }
        if let casePct = bean.caseBatteryPct {
            parts.append("Case \(casePct)%")
        }
        return parts.isEmpty ? "Anker Recording Bean" : parts.joined(separator: " · ")
    }
}

/// 15-second zero-config welcome card with one-click trigger key switcher, Microphone + On-Device Speech permission grant, and inline live speech sandbox.
public struct ZeroConfigWelcomeCardView: View {
    let coordinator: VoxFlowCoordinator

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @State private var permissionsGranted: Bool = false
    @FocusState private var sandboxFieldFocused: Bool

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
                let engineKind = coordinator.engineRuntimeStatus.backendKind
                let headerTitle: String = {
                    switch engineKind {
                    case .downloadingModels:
                        return "Downloading Local Models…"
                    case .warmingUpCoreMLANE:
                        return "Preparing Neural Engine…"
                    case .coremlANE, .ncnnSIMD, .speechFrameworkFallback:
                        return "VoxFlow is Ready"
                    }
                }()
                let dotColor = (engineKind == .downloadingModels || engineKind == .warmingUpCoreMLANE)
                    ? p.signalPolish.swiftUIColor
                    : p.signalRec.swiftUIColor

                Circle()
                    .fill(dotColor)
                    .frame(width: 10, height: 10)
                Text(headerTitle)
                    .font(.system(size: AppleDesignTokens.titleFontSizePt, weight: .semibold))
                    .tracking(AppleDesignTokens.titleTrackingPt)
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                Text(VoxFlowCoordinator.appVersionDisplayString)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(
                        Capsule(style: .continuous).fill(p.surfaceCard.swiftUIColor)
                    )
                    .overlay(
                        Capsule(style: .continuous)
                            .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                    )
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
                        NSApplication.shared.activate()
                        sandboxFieldFocused = true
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

            welcomeAnkerBeanRow(palette: p)

            VStack(alignment: .leading, spacing: 6) {
                Text(coordinator.triggerShortcut.welcomeTryPromptCopy)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                TextField(coordinator.triggerShortcut.welcomePlaceholderCopy, text: $bindableCoordinator.welcomeSandboxText)
                    .focused($sandboxFieldFocused)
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
                Button("Debug Inspector…") {
                    _ = coordinator.openDebugInspectorWindow()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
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
            sandboxFieldFocused = true
        }
    }

    @ViewBuilder
    private func welcomeAnkerBeanRow(palette p: VoxResolvedPalette) -> some View {
        let bean = coordinator.beanStatus
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Circle()
                    .fill(welcomeBeanDotColor(bean: bean, palette: p))
                    .frame(width: 7, height: 7)

                Text(welcomeBeanHeadline(bean))
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .monospacedDigit()
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                Spacer()

                welcomeBeanControls(bean)
            }

            if bean.phase != .unpaired {
                Text(welcomeBeanSubtitle(bean))
                    .font(.system(size: AppleDesignTokens.microFontSizePt))
                    .monospacedDigit()
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                    .lineLimit(2)
            }
        }
        .padding(10)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func welcomeBeanControls(_ bean: BeanDriveSnapshot) -> some View {
        switch bean.phase {
        case .unpaired:
            Button("Pair Anker Recording Bean…") {
                coordinator.pairAnkerBeanFromUI()
            }
            .controlSize(.small)
            .buttonStyle(.bordered)

        case .scanning, .connecting, .handshaking, .awaitingCaseButton:
            if bean.hasPairedDevice && bean.phase != .awaitingCaseButton {
                Button("Unpair Recording Bean") {
                    coordinator.unpairAnkerBeanFromUI()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            } else {
                Button("Cancel Pairing") {
                    coordinator.unpairAnkerBeanFromUI()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }

        case .authLocked:
            HStack(spacing: 6) {
                Button("Import Binding Key JSON from Clipboard") {
                    coordinator.importAnkerBeanKeyFromClipboard()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)

                Button("Unpair") {
                    coordinator.unpairAnkerBeanFromUI()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }

        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            HStack(spacing: 6) {
                Button(bean.hotMicStandby ? "Hot-Mic On" : "Clamshell Hot-Mic Standby") {
                    coordinator.toggleAnkerBeanHotMicFromUI()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)

                Button("Unpair") {
                    coordinator.unpairAnkerBeanFromUI()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }
        }
    }

    private func welcomeBeanDotColor(bean: BeanDriveSnapshot, palette p: VoxResolvedPalette) -> Color {
        switch bean.phase {
        case .streamingLive, .drainingTail:
            return p.signalRec.swiftUIColor
        case .readyIdle, .startingStream:
            return p.signalOk.swiftUIColor
        case .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked:
            return p.signalLocked.swiftUIColor
        case .unpaired:
            return p.inkSecondary.swiftUIColor
        }
    }

    private func welcomeBeanHeadline(_ bean: BeanDriveSnapshot) -> String {
        switch bean.phase {
        case .unpaired:
            return "Anker Recording Bean"
        case .awaitingCaseButton:
            return "Press Charging Case Button (60s)…"
        case .scanning, .connecting, .handshaking:
            return bean.hasPairedDevice ? "Anker Bean (Reconnecting…)" : "Pairing Anker Bean…"
        case .authLocked:
            return "Anker Bean · Binding Key Required"
        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            if let pct = bean.beanBatteryPct {
                return "Anker Bean · \(pct)%"
            }
            return "Anker Bean · Ready"
        }
    }

    private func welcomeBeanSubtitle(_ bean: BeanDriveSnapshot) -> String {
        var parts: [String] = []
        if !bean.statusText.isEmpty {
            parts.append(bean.statusText)
        }
        if !bean.firmware.isEmpty {
            parts.append("FW \(bean.firmware)")
        }
        if let casePct = bean.caseBatteryPct {
            parts.append("Case \(casePct)%")
        }
        return parts.joined(separator: " · ")
    }
}
