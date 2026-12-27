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

        VoxFlowCoordinator.shared.bootstrapAsync()

        let requestedViaArg = CommandLine.arguments.contains("--open-welcome")
        let onboardingIncomplete = !UserDefaults.standard.bool(forKey: "com.voxflow.macos.welcomeCompleted")
        if requestedViaArg || onboardingIncomplete {
            Task { @MainActor in
                _ = VoxFlowCoordinator.shared.openWelcomeWindow()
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
}

/// Zero-config macOS 15+ Voice Input Method entry point (`MenuBarExtra` + AppKit-managed Welcome sandbox window).
@main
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

/// Quiet, minimalist 3-section Menu Bar menu (zero model pickers, zero inference URLs, zero API keys, zero WPM dashboards).
struct VoxMenuBarDropdownView: View {
    let coordinator: VoxFlowCoordinator
    let openWelcomeAction: () -> Void

    var body: some View {
        let isCapturing = (coordinator.hudSnapshot.state == .capturing)

        Button(isCapturing ? "Stop Dictation (Esc)" : "Start Hands-Free Dictation (Fn × 2)") {
            coordinator.toggleHandsFreeFromMenu()
        }

        Divider()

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

        Text("Engine: \(coordinator.aneRunner.hardwareProfile.chipGeneration.rawValue) CoreML ANE (100% Local)")

        Button("Quit VoxFlow") {
            NSApplication.shared.terminate(nil)
        }
        .keyboardShortcut("q")
    }
}

/// 15-second zero-config welcome card with one-click Microphone + On-Device Speech permission grant and inline live speech sandbox.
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

    public var body: some View {
        @Bindable var bindableCoordinator = coordinator
        let p = palette

        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 10) {
                Circle()
                    .fill(p.signalRec.swiftUIColor)
                    .frame(width: 10, height: 10)
                Text("VoxFlow is Ready")
                    .font(.system(size: AppleDesignTokens.titleFontSizePt, weight: .semibold))
                    .tracking(AppleDesignTokens.titleTrackingPt)
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                Spacer()
                Text("100% Local ANE")
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.signalOk.swiftUIColor)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(
                        Capsule(style: .continuous).fill(p.signalOkSoft.swiftUIColor)
                    )
            }

            Text("Hold Fn to speak, tap Fn to latch hands-on, or double-tap Fn for continuous paragraphs. Audio stays on your Mac.")
                .font(.system(size: AppleDesignTokens.bodyFontSizePt))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 10) {
                Button(permissionsGranted ? "Microphone & Speech Ready" : "Allow Microphone & On-Device Speech") {
                    Task {
                        let micOK = await coordinator.audioEngine.requestMicrophonePermission()
                        let speechOK = await CoreMLANERunner.requestSpeechRecognitionPermission()
                        permissionsGranted = micOK && speechOK
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(permissionsGranted ? p.signalOk.swiftUIColor : p.signalRec.swiftUIColor)

                if !coordinator.axInjector.isAccessibilityTrusted {
                    Button("Enable Global Fn Shortcut") {
                        coordinator.axInjector.requestAccessibilityPrompt()
                    }
                    .buttonStyle(.bordered)
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                Text("Try right here. Hold Fn and say \"Send it tomorrow at 3, wait no, 4 pm\".")
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                TextField("Hold Fn and speak…", text: $bindableCoordinator.welcomeSandboxText)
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

            HStack {
                Spacer()
                Button("Done") {
                    coordinator.completeWelcomeOnboarding()
                    coordinator.closeWelcomeWindow()
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 460)
        .background(p.surfaceCompanion.swiftUIColor)
        .onAppear {
            permissionsGranted = coordinator.audioEngine.isMicrophoneAuthorized
                && CoreMLANERunner.isSpeechRecognitionAuthorized
        }
    }
}
