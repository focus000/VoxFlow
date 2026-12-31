import AppKit
import CoreMLANEBridge
import RustCoreBridge
import SwiftUI

/// Native macOS Debug Inspector hosting runtime ASR & Qwen SLM controls, live pipeline & Anker Bean BLE telemetry, on-demand atomic model downloads, and 1-click WAV A/B re-evaluation.
public struct DebugInspectorView: View {
    let coordinator: VoxFlowCoordinator

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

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
        @Bindable var bindableStore = coordinator.debugCaptureStore
        let p = palette

        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: 14) {
                headerBar(palette: p)
                modelAndQwenSection(bindableCoordinator: bindableCoordinator, palette: p)
                telemetryRow(palette: p)
                multiModelEvalAndParetoSection(bindableCoordinator: bindableCoordinator, palette: p)
                capturedRecordingsLabSection(bindableStore: bindableStore, palette: p)
            }
            .padding(18)
        }
        .frame(minWidth: 920, minHeight: 720)
        .background(p.surfaceCompanion.swiftUIColor)
        .onAppear {
            coordinator.refreshDebugTelemetry()
        }
    }

    @ViewBuilder
    private func headerBar(palette p: VoxResolvedPalette) -> some View {
        let state = coordinator.hudSnapshot.state
        let dotColor: Color = {
            switch state {
            case .capturing:
                return p.signalRec.swiftUIColor
            case .polishing, .injecting:
                return p.signalPolish.swiftUIColor
            case .notice:
                return p.signalLocked.swiftUIColor
            case .idle, .committedWatch:
                return p.signalOk.swiftUIColor
            }
        }()

        HStack(spacing: 10) {
            Circle()
                .fill(dotColor)
                .frame(width: 10, height: 10)

            Text("VoxFlow Debug Inspector")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(p.inkPrimary.swiftUIColor)

            statusBadge(
                text: VoxFlowCoordinator.appVersionDisplayString,
                foreground: p.inkSecondary,
                background: p.surfaceCard,
                border: p.borderHairline
            )

            if coordinator.hasActiveDebugOverrides {
                statusBadge(
                    text: "DEBUG OVERRIDE",
                    foreground: p.signalLocked,
                    background: p.signalLockedSoft,
                    border: p.signalLocked
                )

                Button("Reset to Auto") {
                    coordinator.resetDebugOverridesToAuto()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }

            Spacer()

            Text(coordinator.engineRuntimeStatus.menuBarSummary)
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
                .lineLimit(1)

            statusBadge(
                text: "100% Local",
                foreground: p.signalOk,
                background: p.signalOkSoft,
                border: p.signalOk
            )
        }
    }

    @ViewBuilder
    private func modelAndQwenSection(
        bindableCoordinator: VoxFlowCoordinator,
        palette p: VoxResolvedPalette
    ) -> some View {
        @Bindable var coord = bindableCoordinator
        let store = coordinator.debugCaptureStore

        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Live Dictation Overrides · Model & Qwen SLM Controls")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                Spacer()

                statusBadge(
                    text: store.coremlModelState.statusLabel,
                    foreground: store.isCoreMLBundleInstalled ? p.signalOk : (store.coremlModelState.isDownloading ? p.signalPolish : p.signalLocked),
                    background: store.isCoreMLBundleInstalled ? p.signalOkSoft : (store.coremlModelState.isDownloading ? p.signalPolishSoft : p.signalLockedSoft),
                    border: store.isCoreMLBundleInstalled ? p.signalOk : (store.coremlModelState.isDownloading ? p.signalPolish : p.signalLocked)
                )

                if !store.isCoreMLBundleInstalled {
                    let isRetry: Bool = {
                        if case .failed = store.coremlModelState { return true }
                        return false
                    }()
                    Button(store.coremlModelState.isDownloading ? "Downloading CoreML…" : (isRetry ? "Retry CoreML ANE" : "Download CoreML ANE")) {
                        coordinator.downloadBaseCoreMLModelsFromUI()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                    .disabled(store.coremlModelState.isDownloading)
                }

                statusBadge(
                    text: store.ncnnModelState.statusLabel,
                    foreground: store.ncnnModelState.isReady ? p.signalOk : (store.ncnnModelState.isDownloading ? p.signalPolish : p.signalLocked),
                    background: store.ncnnModelState.isReady ? p.signalOkSoft : (store.ncnnModelState.isDownloading ? p.signalPolishSoft : p.signalLockedSoft),
                    border: store.ncnnModelState.isReady ? p.signalOk : (store.ncnnModelState.isDownloading ? p.signalPolish : p.borderHairline)
                )

                if !store.ncnnModelState.isReady {
                    Button(store.ncnnModelState.isDownloading ? "Downloading…" : "Download ncnn Models") {
                        coordinator.downloadNcnnComparisonModelsFromUI()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                    .disabled(store.ncnnModelState.isDownloading)
                }
            }

            HStack(alignment: .top, spacing: 16) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("ASR Speech Model")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)

                    Picker("ASR Model", selection: $coord.debugASRModelChoice) {
                        ForEach(DebugASRModelChoice.allCases, id: \.self) { choice in
                            Text(choice.title).tag(choice)
                        }
                    }
                    .labelsHidden()
                    .pickerStyle(.menu)

                    Text(coordinator.debugASRModelChoice.detailDescription)
                        .font(.system(size: AppleDesignTokens.microFontSizePt))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                        .fixedSize(horizontal: false, vertical: true)

                    if let asrBundle = DebugCaptureStore.optionalBundle(for: coordinator.debugASRModelChoice) {
                        optionalBundleInlineAction(bundle: asrBundle, store: store, palette: p)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Divider()

                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 10) {
                        Text("Qwen Neural Polish & Homophone Correction")
                            .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                            .foregroundStyle(p.inkSecondary.swiftUIColor)

                        Spacer()

                        Toggle(
                            "Qwen SLM",
                            isOn: $coord.isDebugQwenSwitchOn
                        )
                        .toggleStyle(.switch)
                        .controlSize(.small)
                    }

                    HStack(spacing: 6) {
                        ForEach(DebugQwenPolishMode.allCases, id: \.self) { mode in
                            let selected = (coordinator.debugQwenPolishMode == mode)
                            Button {
                                coordinator.debugQwenPolishMode = mode
                            } label: {
                                Text(mode.title)
                                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: selected ? .semibold : .medium))
                                    .foregroundStyle(selected ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 5)
                                    .background(
                                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                                            .fill(selected ? p.signalPolishSoft.swiftUIColor : p.surfaceCompanion.swiftUIColor)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                                            .strokeBorder(
                                                selected ? p.signalPolish.swiftUIColor : p.borderHairline.swiftUIColor,
                                                lineWidth: 1
                                            )
                                    )
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    HStack(spacing: 8) {
                        Text("Qwen Engine")
                            .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                            .foregroundStyle(p.inkSecondary.swiftUIColor)

                        Picker("Qwen Engine", selection: $coord.debugQwenBackendChoice) {
                            ForEach(DebugQwenBackendChoice.allCases, id: \.self) { engine in
                                Text(engine.title).tag(engine)
                            }
                        }
                        .labelsHidden()
                        .pickerStyle(.menu)
                    }

                    if let qwenBundle = DebugCaptureStore.optionalBundle(for: coordinator.debugQwenBackendChoice) {
                        optionalBundleInlineAction(bundle: qwenBundle, store: store, palette: p)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }

            Divider()

            optionalBundlesDownloadStrip(store: store, palette: p)
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func telemetryRow(palette p: VoxResolvedPalette) -> some View {
        HStack(alignment: .top, spacing: 14) {
            livePipelineCard(palette: p)
            ankerBeanTelemetryCard(palette: p)
        }
    }

    @ViewBuilder
    private func livePipelineCard(palette p: VoxResolvedPalette) -> some View {
        let hud = coordinator.hudSnapshot
        let ctx = coordinator.lastObservedContext
        let diag = coordinator.aneRunner.lastTranscriptionDiagnostics
        let shieldOn = coordinator.debugCaptureStore.isPasswordShieldActive || hud.secureLock || ctx.isSecureField
        let inputSource = coordinator.beanStatus.phase.isReadyForCapture
            ? DebugAudioCaptureSource.ankerBeanBLE.rawValue
            : DebugAudioCaptureSource.localMicrophone.rawValue
        let vadProb = min(1.0, max(0.0, coordinator.latestVADProbability))

        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Live Pipeline Telemetry")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                Spacer()

                statusBadge(
                    text: shieldOn ? "PASSWORD SHIELD · ZERO LOG" : "Shield Inactive",
                    foreground: shieldOn ? p.signalRec : p.inkSecondary,
                    background: shieldOn ? p.signalRecSoft : p.surfaceCompanion,
                    border: shieldOn ? p.signalRec : p.borderHairline
                )
            }

            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                telemetryGridRow("Session State", value: "\(hud.state.displayTitle) · #\(hud.sessionID.rawValue)", palette: p)
                telemetryGridRow("Trigger Mode", value: hud.triggerMode.displayTitle, palette: p)
                telemetryGridRow(
                    "Focused App",
                    value: ctx.appName.isEmpty
                        ? "None"
                        : (ctx.appBundleID.isEmpty ? ctx.appName : "\(ctx.appName) (\(ctx.appBundleID))"),
                    palette: p
                )
                telemetryGridRow("Context Profile", value: ctx.profile.displayTitle, palette: p)
                telemetryGridRow("Audio Source", value: inputSource, palette: p)
                telemetryGridRow(
                    "Live Level",
                    value: String(format: "%.1f dBFS · VAD %.2f", hud.rmsDBFS.rawValue, vadProb),
                    palette: p
                )
                telemetryGridRow(
                    "Last Utterance",
                    value: String(
                        format: "%@ (%.1f ms) · %@ (%.1f ms)",
                        diag.asrBackendUsed,
                        diag.asrLatencyMs,
                        diag.polishEngineUsed,
                        diag.polishLatencyMs
                    ),
                    palette: p
                )
            }

            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("VAD Speech Probability")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                    GeometryReader { geo in
                        ZStack(alignment: .leading) {
                            Capsule(style: .continuous)
                                .fill(p.surfaceCompanion.swiftUIColor)
                            Capsule(style: .continuous)
                                .fill(vadProb >= 0.5 ? p.signalRec.swiftUIColor : p.signalPolish.swiftUIColor)
                                .frame(width: max(4, geo.size.width * CGFloat(vadProb)))
                        }
                    }
                    .frame(height: 8)
                }

                HStack(alignment: .center, spacing: 3) {
                    ForEach(0..<9, id: \.self) { idx in
                        let rawBar = idx < hud.bars.count ? hud.bars[idx] : 0.0
                        let norm = AppleDesignTokens.perceptualBarHeight(
                            barEnergy: rawBar,
                            rmsDBFS: hud.rmsDBFS.rawValue
                        )
                        Capsule(style: .continuous)
                            .fill(hud.state == .capturing ? p.signalRec.swiftUIColor : p.inkGhost.swiftUIColor)
                            .frame(width: 4, height: max(4, 24 * norm))
                    }
                }
                .frame(height: 26)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func ankerBeanTelemetryCard(palette p: VoxResolvedPalette) -> some View {
        let bean = coordinator.beanStatus
        let stats = coordinator.beanDebugStats

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Circle()
                    .fill(beanDotColor(bean.phase, palette: p))
                    .frame(width: 8, height: 8)

                Text("Anker Bean D3200 BLE")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                Spacer()

                if bean.phase.isReadyForCapture || bean.hasPairedDevice {
                    Button(bean.hotMicStandby ? "Hot-Mic On" : "Clamshell Hot-Mic") {
                        coordinator.toggleAnkerBeanHotMicFromUI()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                }

                if bean.phase == .authLocked {
                    Button("Import Key") {
                        coordinator.importAnkerBeanKeyFromClipboard()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                }

                if bean.phase == .unpaired && !bean.hasPairedDevice {
                    Button("Pair Bean") {
                        coordinator.pairAnkerBeanFromUI()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                } else {
                    Button(bean.phase.isConnectingOrPairing && !bean.hasPairedDevice ? "Cancel" : "Unpair") {
                        coordinator.unpairAnkerBeanFromUI()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                }
            }

            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                telemetryGridRow("Phase & Status", value: "\(beanPhaseTitle(bean.phase)) · \(bean.statusText)", palette: p)
                telemetryGridRow(
                    "MAC & Firmware",
                    value: "\(bean.pairedMac.isEmpty ? "Unpaired" : bean.pairedMac) · FW \(bean.firmware.isEmpty ? "N/A" : bean.firmware)",
                    palette: p
                )
                telemetryGridRow(
                    "Battery",
                    value: "Bean \(formatBattery(bean.beanBatteryPct, charging: bean.beanCharging)) · Case \(formatBattery(bean.caseBatteryPct, charging: bean.caseCharging))",
                    palette: p
                )
                telemetryGridRow(
                    "Active File & Seq",
                    value: "file_id \(stats.activeFileID.map(String.init) ?? "None") · seq \(stats.lastSequence.map(String.init) ?? "None")",
                    palette: p
                )
                telemetryGridRow(
                    "Opus Packets",
                    value: "\(stats.opusPacketsDecoded) decoded · \(stats.opusCorruptPackets) corrupt",
                    palette: p
                )
                telemetryGridRow(
                    "Raw vs Conditioned",
                    value: String(format: "Raw %.1f dBFS · Cond %.1f dBFS", stats.rawRmsDbfs, stats.conditionedRmsDbfs),
                    palette: p
                )
                telemetryGridRow(
                    "Raw Buffer",
                    value: "\(stats.bufferedRawSamples) samples @ 16 kHz",
                    palette: p
                )
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func capturedRecordingsLabSection(
        bindableStore: DebugCaptureStore,
        palette p: VoxResolvedPalette
    ) -> some View {
        let store = coordinator.debugCaptureStore

        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Captured Recordings & A/B Model Lab")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                statusBadge(
                    text: "\(store.records.count) / \(DebugCaptureStore.maxRetainedRecords)",
                    foreground: p.inkSecondary,
                    background: p.surfaceCompanion,
                    border: p.borderHairline
                )

                Spacer()

                if store.playingURL != nil {
                    Button("Stop Playback") {
                        store.stop()
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                }

                Button("Clear Captures") {
                    store.clearAll()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
                .disabled(store.records.isEmpty)
            }

            if store.records.isEmpty {
                Text("Dictate any non-secure utterance to capture 16 kHz WAV audio, compare Anker Bean raw Opus vs conditioned DSP audio, and run 1-click A/B model re-evaluations.")
                    .font(.system(size: AppleDesignTokens.microFontSizePt))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                    .padding(.vertical, 14)
            } else {
                HStack(alignment: .top, spacing: 14) {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(store.records) { record in
                            utteranceRowButton(record: record, palette: p)
                        }
                    }
                    .frame(width: 280, alignment: .leading)

                    if let selected = store.selectedRecord {
                        selectedRecordDetailPanel(record: selected, palette: p)
                    }
                }
            }
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func utteranceRowButton(
        record: DebugUtteranceRecord,
        palette p: VoxResolvedPalette
    ) -> some View {
        let isSelected = (coordinator.debugCaptureStore.selectedRecord?.id == record.id)
        let isBean = (record.source == .ankerBeanBLE)

        Button {
            coordinator.debugCaptureStore.selectedRecordID = record.id
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text("#\(record.sessionID)")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                        .foregroundStyle(p.inkPrimary.swiftUIColor)

                    if isBean {
                        statusBadge(
                            text: record.hasBeanRawWav ? "ANKER BEAN RAW+DSP" : "ANKER BEAN",
                            foreground: p.signalPolish,
                            background: p.signalPolishSoft,
                            border: p.signalPolish
                        )
                    } else {
                        statusBadge(
                            text: "MIC",
                            foreground: p.inkSecondary,
                            background: p.surfaceCard,
                            border: p.borderHairline
                        )
                    }

                    Spacer()

                    if let liveMetrics = record.liveMetrics {
                        statusBadge(
                            text: liveMetrics.zeroEdit ? "ZERO-EDIT" : String(format: "%.0f%%", liveMetrics.mer.accuracyPct),
                            foreground: liveMetrics.zeroEdit ? p.signalOk : p.signalPolish,
                            background: liveMetrics.zeroEdit ? p.signalOkSoft : p.signalPolishSoft,
                            border: liveMetrics.zeroEdit ? p.signalOk : p.signalPolish
                        )
                    }

                    Text(String(format: "%.2fs · %.0fms", record.durationSeconds, record.totalLatencyMs))
                        .font(.system(size: 10, weight: .medium).monospacedDigit())
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                }

                Text(record.polishedTranscript.isEmpty ? record.rawTranscript : record.polishedTranscript)
                    .font(.system(size: AppleDesignTokens.microFontSizePt))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                    .lineLimit(1)

                Text("\(record.appName) · \(record.contextProfile.displayTitle)")
                    .font(.system(size: 10))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                    .lineLimit(1)
            }
            .padding(8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(isSelected ? p.signalPolishSoft.swiftUIColor : p.surfaceCompanion.swiftUIColor)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(
                        isSelected ? p.signalPolish.swiftUIColor : p.borderHairline.swiftUIColor,
                        lineWidth: 1
                    )
            )
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func selectedRecordDetailPanel(
        record: DebugUtteranceRecord,
        palette p: VoxResolvedPalette
    ) -> some View {
        let store = coordinator.debugCaptureStore

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                if let beanRawURL = record.beanRawWavURL {
                    let playingBean = (store.playingURL == beanRawURL)
                    Button(playingBean ? "Stop Anker Bean Raw WAV" : "Play Anker Bean Raw WAV") {
                        store.togglePlayback(url: beanRawURL)
                    }
                    .controlSize(.small)
                    .buttonStyle(.borderedProminent)
                    .tint(p.signalPolish.swiftUIColor)
                }

                let playingPipeline = (store.playingURL == record.pipelineWavURL)
                Button(playingPipeline ? "Stop Pipeline WAV" : "Play Pipeline WAV") {
                    store.togglePlayback(url: record.pipelineWavURL)
                }
                .controlSize(.small)
                .buttonStyle(.bordered)

                Button("Reveal in Finder") {
                    store.revealInFinder(url: record.beanRawWavURL ?? record.pipelineWavURL)
                }
                .controlSize(.small)
                .buttonStyle(.bordered)

                Spacer()

                Text(
                    String(
                        format: "ASR %.1f ms · Polish %.1f ms · Total %.1f ms",
                        record.asrLatencyMs,
                        record.polishLatencyMs,
                        record.totalLatencyMs
                    )
                )
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium).monospacedDigit())
                .foregroundStyle(p.inkSecondary.swiftUIColor)
            }

            HStack(alignment: .top, spacing: 10) {
                transcriptBox(
                    heading: "Raw ASR Transcript",
                    badgeText: record.asrBackendUsed,
                    badgeColor: p.inkSecondary,
                    badgeSoft: p.surfaceCard,
                    text: record.rawTranscript,
                    palette: p
                )

                transcriptBox(
                    heading: "Polished / Qwen SLM Output",
                    badgeText: record.polishEngineUsed,
                    badgeColor: p.signalPolish,
                    badgeSoft: p.signalPolishSoft,
                    text: record.polishedTranscript,
                    palette: p
                )
            }

            HStack(spacing: 8) {
                Text("Live Override A/B Target: \(coordinator.debugASRModelChoice.shortBadge) + \(coordinator.debugQwenPolishMode.shortBadge) (\(coordinator.debugQwenBackendChoice.shortBadge))")
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                Spacer()

                if record.beanRawWavURL != nil {
                    Button(store.isReevaluatingRecord ? "Evaluating…" : "Re-run on Anker Bean Raw WAV") {
                        Task {
                            _ = await coordinator.reprocessDebugRecord(record.id, wavVariant: .ankerBeanRaw)
                        }
                    }
                    .controlSize(.small)
                    .buttonStyle(.borderedProminent)
                    .tint(p.signalPolish.swiftUIColor)
                    .disabled(store.isReevaluatingRecord)
                }

                Button(store.isReevaluatingRecord ? "Evaluating…" : "Re-run on Pipeline WAV") {
                    Task {
                        _ = await coordinator.reprocessDebugRecord(record.id, wavVariant: .conditionedPipeline)
                    }
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
                .disabled(store.isReevaluatingRecord)

                Button(coordinator.isRunningEvalMatrix ? "Running Matrix…" : "Run Multi-Model Matrix (\(coordinator.evalSelectedAsrTargets.count)x\(coordinator.evalSelectedPolishTargets.count))") {
                    Task {
                        _ = await coordinator.runMultiModelEvalOnRecord(record.id)
                    }
                }
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                .controlSize(.small)
                .buttonStyle(.borderedProminent)
                .tint(p.signalRec.swiftUIColor)
                .disabled(coordinator.isRunningEvalMatrix)
            }

            feedbackAndGroundTruthCard(record: record, palette: p)

            if !record.comparisonRuns.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("A/B Comparison Runs (\(record.comparisonRuns.count))")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                        .foregroundStyle(p.inkSecondary.swiftUIColor)

                    ForEach(record.comparisonRuns) { run in
                        comparisonRunCard(run: run, palette: p)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func transcriptBox(
        heading: String,
        badgeText: String,
        badgeColor: SRGBAColor,
        badgeSoft: SRGBAColor,
        text: String,
        palette p: VoxResolvedPalette
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(heading)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)
                Spacer()
                statusBadge(
                    text: badgeText,
                    foreground: badgeColor,
                    background: badgeSoft,
                    border: p.borderHairline
                )
            }

            Text(text.isEmpty ? "(Empty)" : text)
                .font(.system(size: AppleDesignTokens.hudFontSizePt))
                .foregroundStyle(p.inkPrimary.swiftUIColor)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, minHeight: 46, alignment: .topLeading)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(p.surfaceCompanion.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func comparisonRunCard(
        run: DebugABComparisonRun,
        palette p: VoxResolvedPalette
    ) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                statusBadge(
                    text: run.wavVariant.rawValue,
                    foreground: run.wavVariant == .ankerBeanRaw ? p.signalPolish : p.inkSecondary,
                    background: run.wavVariant == .ankerBeanRaw ? p.signalPolishSoft : p.surfaceCard,
                    border: p.borderHairline
                )
                statusBadge(
                    text: run.asrModel.shortBadge,
                    foreground: p.inkPrimary,
                    background: p.surfaceCard,
                    border: p.borderHairline
                )
                statusBadge(
                    text: "\(run.qwenMode.shortBadge) · \(run.qwenBackend.shortBadge)",
                    foreground: p.signalPolish,
                    background: p.signalPolishSoft,
                    border: p.signalPolish
                )
                Spacer()
                Text(
                    String(
                        format: "ASR %.1f ms · Polish %.1f ms · Total %.1f ms",
                        run.asrLatencyMs,
                        run.polishLatencyMs,
                        run.totalLatencyMs
                    )
                )
                .font(.system(size: 10, weight: .semibold).monospacedDigit())
                .foregroundStyle(p.inkSecondary.swiftUIColor)
            }

            Text("Raw: \(run.rawTranscript.isEmpty ? "(Empty)" : run.rawTranscript)")
                .font(.system(size: AppleDesignTokens.microFontSizePt))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
                .textSelection(.enabled)

            Text("Output: \(run.finalText.isEmpty ? "(Empty)" : run.finalText)")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(p.inkPrimary.swiftUIColor)
                .textSelection(.enabled)
        }
        .padding(9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(p.surfaceCompanion.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func telemetryGridRow(
        _ label: String,
        value: String,
        palette p: VoxResolvedPalette
    ) -> some View {
        GridRow {
            Text(label)
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
            Text(value)
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium).monospacedDigit())
                .foregroundStyle(p.inkPrimary.swiftUIColor)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private func optionalBundleInlineAction(
        bundle: DebugDownloadableModelBundle,
        store: DebugCaptureStore,
        palette p: VoxResolvedPalette
    ) -> some View {
        let state = store.bundleState(for: bundle)

        HStack(spacing: 8) {
            statusBadge(
                text: state.statusBadgeText(for: bundle),
                foreground: state.isReady ? p.signalOk : (state.isDownloading ? p.signalPolish : p.signalLocked),
                background: state.isReady ? p.signalOkSoft : (state.isDownloading ? p.signalPolishSoft : p.signalLockedSoft),
                border: state.isReady ? p.signalOk : (state.isDownloading ? p.signalPolish : p.borderHairline)
            )

            if !state.isReady {
                Button(state.isDownloading ? "Downloading…" : "Download (\(bundle.sizeLabel))") {
                    coordinator.downloadOptionalModelBundleFromUI(bundle)
                }
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium).monospacedDigit())
                .controlSize(.small)
                .buttonStyle(.bordered)
                .disabled(state.isDownloading)
            }
        }
    }

    @ViewBuilder
    private func optionalBundlesDownloadStrip(
        store: DebugCaptureStore,
        palette p: VoxResolvedPalette
    ) -> some View {
        let optionalPacks: [DebugDownloadableModelBundle] = [
            .coremlQwen3_4BAne,
            .qwen3Asr0_6BInt8,
            .qwen3Asr1_7BInt8,
            .ncnnQwen35_2BInt8,
            .ncnnQwen35_4BInt8
        ]

        VStack(alignment: .leading, spacing: 6) {
            Text("On-Demand Optional ASR & Homophone SLM Bundles")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(p.inkSecondary.swiftUIColor)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(optionalPacks) { bundle in
                        let state = store.bundleState(for: bundle)
                        HStack(spacing: 6) {
                            Text(bundle.shortTitle)
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(p.inkPrimary.swiftUIColor)

                            if state.isReady {
                                statusBadge(
                                    text: "Ready",
                                    foreground: p.signalOk,
                                    background: p.signalOkSoft,
                                    border: p.signalOk
                                )
                            } else if case .downloading(let progress) = state {
                                statusBadge(
                                    text: progress,
                                    foreground: p.signalPolish,
                                    background: p.signalPolishSoft,
                                    border: p.signalPolish
                                )
                            } else {
                                Button("Download \(bundle.sizeLabel)") {
                                    coordinator.downloadOptionalModelBundleFromUI(bundle)
                                }
                                .font(.system(size: 10, weight: .medium).monospacedDigit())
                                .controlSize(.mini)
                                .buttonStyle(.bordered)
                            }
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .background(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .fill(p.surfaceCompanion.swiftUIColor)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                        )
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func statusBadge(
        text: String,
        foreground: SRGBAColor,
        background: SRGBAColor,
        border: SRGBAColor
    ) -> some View {
        Text(text)
            .font(.system(size: 10, weight: .semibold).monospacedDigit())
            .tracking(AppleDesignTokens.microTrackingPt)
            .foregroundStyle(foreground.swiftUIColor)
            .padding(.horizontal, 7)
            .padding(.vertical, 3)
            .background(
                Capsule(style: .continuous).fill(background.swiftUIColor)
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(border.swiftUIColor, lineWidth: 1)
            )
    }

    private func beanDotColor(_ phase: BeanLifecyclePhase, palette p: VoxResolvedPalette) -> Color {
        switch phase {
        case .streamingLive, .drainingTail:
            return p.signalRec.swiftUIColor
        case .readyIdle, .startingStream:
            return p.signalOk.swiftUIColor
        case .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked:
            return p.signalLocked.swiftUIColor
        case .unpaired:
            return p.inkGhost.swiftUIColor
        }
    }

    private func beanPhaseTitle(_ phase: BeanLifecyclePhase) -> String {
        switch phase {
        case .unpaired:
            return "Unpaired"
        case .scanning:
            return "Scanning"
        case .connecting:
            return "Connecting"
        case .handshaking:
            return "Handshaking"
        case .awaitingCaseButton:
            return "Awaiting Case Button"
        case .authLocked:
            return "Auth Locked"
        case .readyIdle:
            return "Ready Idle"
        case .startingStream:
            return "Starting Stream"
        case .streamingLive:
            return "Streaming Live"
        case .drainingTail:
            return "Draining Tail"
        }
    }

    private func formatBattery(_ pct: Int?, charging: Bool) -> String {
        guard let pct else { return "N/A" }
        return charging ? "\(pct)% (Chg)" : "\(pct)%"
    }

    @ViewBuilder
    private func multiModelEvalAndParetoSection(
        bindableCoordinator: VoxFlowCoordinator,
        palette p: VoxResolvedPalette
    ) -> some View {
        @Bindable var coord = bindableCoordinator
        let selectedRecord = coordinator.debugCaptureStore.selectedRecord
        let matrixCount = coordinator.evalSelectedAsrTargets.count * coordinator.evalSelectedPolishTargets.count
        let localAsrChoices: [DebugASRModelChoice] = [
            .coremlSenseVoiceANE,
            .ncnnSenseVoiceInt8,
            .ncnnZipformerBilingual,
            .ncnnQwen3Asr0_6B,
            .ncnnQwen3Asr1_7B,
            .appleOnDeviceSpeech
        ]
        let localSlmBackends: [DebugQwenBackendChoice] = [
            .coremlQwenANE,
            .coremlQwen3_4B,
            .ncnnQwenInt8,
            .ncnnQwen35_2B,
            .ncnnQwen35_4B
        ]
        let magpiePresets: [(label: String, id: String, isAsr: Bool)] = [
            ("gpt-4o-transcribe", "openai/gpt-4o-transcribe", true),
            ("qwen3-asr-flash", "qwen-cn/qwen3-asr-flash", true),
            ("gemini-2.5-flash", "google/gemini-2.5-flash", true),
            ("doubao-seed-asr-2.0", "volcengine/doubao-seed-asr-2.0", true),
            ("gpt-4.1-mini (Polish)", "openai/gpt-4.1-mini", false)
        ]

        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("Multi-Model Eval & Pareto Benchmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                statusBadge(
                    text: "DECOUPLED FROM LIVE IME",
                    foreground: p.signalPolish,
                    background: p.signalPolishSoft,
                    border: p.signalPolish
                )

                statusBadge(
                    text: "\(coordinator.evalSelectedAsrTargets.count) ASR x \(coordinator.evalSelectedPolishTargets.count) POLISH = \(matrixCount) CELLS",
                    foreground: p.inkSecondary,
                    background: p.surfaceCompanion,
                    border: p.borderHairline
                )

                Spacer()

                Picker("Eval WAV Source", selection: $coord.evalWavVariant) {
                    Text(DebugWavVariant.conditionedPipeline.rawValue).tag(DebugWavVariant.conditionedPipeline)
                    Text(DebugWavVariant.ankerBeanRaw.rawValue).tag(DebugWavVariant.ankerBeanRaw)
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .frame(width: 195)

                Button(coordinator.isRunningEvalMatrix ? "Running…" : "Run Saved Eval Set") {
                    Task {
                        _ = await coordinator.runMultiModelEvalOnSavedEvalSet()
                    }
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
                .disabled(coordinator.isRunningEvalMatrix)

                Button(coordinator.isRunningEvalMatrix ? "Evaluating Matrix…" : "Run Selected Utterance") {
                    guard let rec = selectedRecord else { return }
                    Task {
                        _ = await coordinator.runMultiModelEvalOnRecord(rec.id, wavVariant: coordinator.evalWavVariant)
                    }
                }
                .controlSize(.small)
                .buttonStyle(.borderedProminent)
                .tint(p.signalRec.swiftUIColor)
                .disabled(coordinator.isRunningEvalMatrix || selectedRecord == nil)
            }

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Text("Magpie Gateway")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)

                    TextField(
                        VoxMagpieGatewayConfig.defaultBaseURL,
                        text: Binding(
                            get: { coordinator.evalWorkbenchConfig.magpie.baseURL },
                            set: { coordinator.updateMagpieGateway(baseURL: $0, apiKey: coordinator.evalWorkbenchConfig.magpie.apiKey) }
                        )
                    )
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: AppleDesignTokens.microFontSizePt).monospacedDigit())
                    .frame(minWidth: 210)

                    SecureField(
                        VoxMagpieGatewayConfig.defaultAPIKey,
                        text: Binding(
                            get: { coordinator.evalWorkbenchConfig.magpie.apiKey },
                            set: { coordinator.updateMagpieGateway(baseURL: coordinator.evalWorkbenchConfig.magpie.baseURL, apiKey: $0) }
                        )
                    )
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: AppleDesignTokens.microFontSizePt))
                    .frame(width: 140)

                    Button(coordinator.isDiscoveringMagpie ? "Discovering…" : "Discover Models") {
                        Task {
                            _ = await coordinator.discoverMagpieGatewayModels()
                        }
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                    .disabled(coordinator.isDiscoveringMagpie)

                    Divider()
                        .frame(height: 18)

                    TextField("provider/model-id", text: $coord.magpieQuickAddModelID)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: AppleDesignTokens.microFontSizePt))
                        .frame(minWidth: 150)

                    Button("+ ASR") {
                        let draft = coordinator.magpieQuickAddModelID
                        coordinator.addMagpieAsrModel(draft)
                        coordinator.magpieQuickAddModelID = ""
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                    .disabled(coordinator.magpieQuickAddModelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                    Button("+ Polish") {
                        let draft = coordinator.magpieQuickAddModelID
                        coordinator.addMagpiePolishModel(draft)
                        coordinator.magpieQuickAddModelID = ""
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                    .disabled(coordinator.magpieQuickAddModelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Text("Quick-Add Magpie:")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(p.inkSecondary.swiftUIColor)

                        ForEach(magpiePresets, id: \.id) { preset in
                            Button("+ \(preset.label)") {
                                if preset.isAsr {
                                    coordinator.addMagpieAsrModel(preset.id)
                                } else {
                                    coordinator.addMagpiePolishModel(preset.id)
                                }
                            }
                            .font(.system(size: 10, weight: .medium))
                            .controlSize(.mini)
                            .buttonStyle(.bordered)
                        }
                    }
                }
            }
            .padding(10)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(p.surfaceCompanion.swiftUIColor)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
            )

            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("ASR Targets (Local Pareto + Magpie Remote)")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)

                    ForEach(localAsrChoices, id: \.self) { choice in
                        let target = VoxEvalAsrTarget.local(choice)
                        evalTargetCheckboxRow(
                            title: target.displayLabel,
                            badge: choice == .coremlSenseVoiceANE ? "ANE" : (choice == .appleOnDeviceSpeech ? "OS" : "ncnn"),
                            isSelected: coordinator.isEvalAsrTargetSelected(target),
                            isCloud: false,
                            palette: p
                        ) {
                            coordinator.toggleEvalAsrTarget(target)
                        }
                    }

                    ForEach(coordinator.availableMagpieAsrModelIDs, id: \.self) { modelID in
                        let target = VoxEvalAsrTarget.magpie(modelID: modelID)
                        evalTargetCheckboxRow(
                            title: target.displayLabel,
                            badge: "MAGPIE",
                            isSelected: coordinator.isEvalAsrTargetSelected(target),
                            isCloud: true,
                            palette: p
                        ) {
                            coordinator.toggleEvalAsrTarget(target)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Divider()

                VStack(alignment: .leading, spacing: 6) {
                    Text("Polish & SLM Targets (Bypass / FastPolish / Local SLM / Magpie)")
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold))
                        .foregroundStyle(p.inkSecondary.swiftUIColor)

                    evalTargetCheckboxRow(
                        title: VoxEvalPolishTarget.bypassRaw.displayLabel,
                        badge: "0 MB",
                        isSelected: coordinator.isEvalPolishTargetSelected(.bypassRaw),
                        isCloud: false,
                        palette: p
                    ) {
                        coordinator.toggleEvalPolishTarget(.bypassRaw)
                    }

                    evalTargetCheckboxRow(
                        title: VoxEvalPolishTarget.deterministicFastPolish.displayLabel,
                        badge: "<1 ms",
                        isSelected: coordinator.isEvalPolishTargetSelected(.deterministicFastPolish),
                        isCloud: false,
                        palette: p
                    ) {
                        coordinator.toggleEvalPolishTarget(.deterministicFastPolish)
                    }

                    ForEach(localSlmBackends, id: \.self) { backend in
                        let target = VoxEvalPolishTarget.localSlm(backend)
                        evalTargetCheckboxRow(
                            title: target.displayLabel,
                            badge: (backend == .coremlQwenANE || backend == .coremlQwen3_4B) ? "ANE" : "ncnn",
                            isSelected: coordinator.isEvalPolishTargetSelected(target),
                            isCloud: false,
                            palette: p
                        ) {
                            coordinator.toggleEvalPolishTarget(target)
                        }
                    }

                    ForEach(coordinator.availableMagpiePolishModelIDs, id: \.self) { modelID in
                        let target = VoxEvalPolishTarget.magpieChat(modelID: modelID)
                        evalTargetCheckboxRow(
                            title: target.displayLabel,
                            badge: "MAGPIE",
                            isSelected: coordinator.isEvalPolishTargetSelected(target),
                            isCloud: true,
                            palette: p
                        ) {
                            coordinator.toggleEvalPolishTarget(target)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }

            if let err = coordinator.evalErrorBanner, !err.isEmpty {
                Text(err)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                    .foregroundStyle(p.signalRec.swiftUIColor)
            } else if let msg = coordinator.evalStatusBanner, !msg.isEmpty {
                Text(msg)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium).monospacedDigit())
                    .foregroundStyle(p.signalOk.swiftUIColor)
            }

            if let activeChart = selectedRecord?.evalParetoChart ?? coordinator.latestParetoChart {
                ParetoBenchmarkChartView(
                    chart: activeChart,
                    selectedMetric: $coord.evalChartYMetric,
                    palette: p,
                    onExportAndOpenHTML: {
                        _ = try? coordinator.exportParetoChartArtifacts(for: activeChart, openHTMLInBrowser: true)
                    },
                    onSaveSVG: {
                        if let exported = try? coordinator.exportParetoChartArtifacts(for: activeChart, openHTMLInBrowser: false) {
                            coordinator.debugCaptureStore.revealInFinder(url: exported.svgURL)
                        }
                    }
                )
            }

            if let matrixReport = selectedRecord?.evalMatrixReport ?? coordinator.latestUtteranceEvalReport {
                utteranceMatrixResultsTable(report: matrixReport, palette: p)
            } else if let corpusReport = coordinator.latestCorpusEvalReport {
                corpusMatrixResultsTable(report: corpusReport, palette: p)
            }
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(p.surfaceCard.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func evalTargetCheckboxRow(
        title: String,
        badge: String,
        isSelected: Bool,
        isCloud: Bool,
        palette p: VoxResolvedPalette,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: isSelected ? "checkmark.square.fill" : "square")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(
                        isSelected
                            ? (isCloud ? p.signalPolish.swiftUIColor : p.signalRec.swiftUIColor)
                            : p.inkSecondary.swiftUIColor
                    )

                Text(title)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: isSelected ? .semibold : .regular))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                    .lineLimit(1)

                Spacer()

                statusBadge(
                    text: badge,
                    foreground: isCloud ? p.signalPolish : p.inkSecondary,
                    background: isCloud ? p.signalPolishSoft : p.surfaceCompanion,
                    border: p.borderHairline
                )
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(isSelected ? p.surfaceCompanion.swiftUIColor : Color.clear)
            )
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func utteranceMatrixResultsTable(
        report: VoxUtteranceEvalReport,
        palette p: VoxResolvedPalette
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Utterance Matrix Results (\(report.cells.count) Pipelines · \(report.audioDurationMs) ms audio)")
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                .foregroundStyle(p.inkSecondary.swiftUIColor)

            ForEach(report.cells) { cell in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(cell.pipelineLabel)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(p.inkPrimary.swiftUIColor)

                        statusBadge(
                            text: cell.weights.formattedWeightLabel,
                            foreground: cell.weights.isCloudReference ? p.signalPolish : p.inkSecondary,
                            background: cell.weights.isCloudReference ? p.signalPolishSoft : p.surfaceCard,
                            border: p.borderHairline
                        )

                        if let metrics = cell.metrics {
                            statusBadge(
                                text: String(format: "100%%-MER %.1f%% · CER %.1f%% · WER %.1f%%", metrics.mer.accuracyPct, metrics.cer.errorRatePct, metrics.wer.errorRatePct),
                                foreground: metrics.zeroEdit ? p.signalOk : p.signalPolish,
                                background: metrics.zeroEdit ? p.signalOkSoft : p.signalPolishSoft,
                                border: metrics.zeroEdit ? p.signalOk : p.signalPolish
                            )

                            if metrics.zeroEdit {
                                statusBadge(
                                    text: "ZERO-EDIT",
                                    foreground: p.signalOk,
                                    background: p.signalOkSoft,
                                    border: p.signalOk
                                )
                            }
                        }

                        Spacer()

                        Text(
                            String(
                                format: "ASR %.1f ms · Polish %.1f ms · Total %.1f ms",
                                cell.asrLatencyMs,
                                cell.polishLatencyMs,
                                cell.totalLatencyMs
                            )
                        )
                        .font(.system(size: 10, weight: .semibold).monospacedDigit())
                        .foregroundStyle(
                            cell.totalLatencyMs <= 120.0
                                ? p.signalRec.swiftUIColor
                                : (cell.totalLatencyMs <= 1_000.0 ? p.signalPolish.swiftUIColor : p.signalLocked.swiftUIColor)
                        )
                    }

                    Text(cell.polishedTranscript.isEmpty ? "(Empty)" : cell.polishedTranscript)
                        .font(.system(size: 12.5))
                        .foregroundStyle(p.inkPrimary.swiftUIColor)
                        .textSelection(.enabled)
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(p.surfaceCompanion.swiftUIColor)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                )
            }
        }
    }

    @ViewBuilder
    private func corpusMatrixResultsTable(
        report: VoxCorpusEvalReport,
        palette p: VoxResolvedPalette
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Corpus Aggregate Results (\(report.clipCount) Clips · \(report.pipelines.count) Pipelines)")
                .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .semibold).monospacedDigit())
                .foregroundStyle(p.inkSecondary.swiftUIColor)

            ForEach(report.pipelines) { summary in
                HStack(spacing: 8) {
                    Text(summary.pipelineLabel)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(p.inkPrimary.swiftUIColor)

                    statusBadge(
                        text: summary.weights.formattedWeightLabel,
                        foreground: summary.weights.isCloudReference ? p.signalPolish : p.inkSecondary,
                        background: summary.weights.isCloudReference ? p.signalPolishSoft : p.surfaceCard,
                        border: p.borderHairline
                    )

                    Spacer()

                    Text(
                        String(
                            format: "100%%-MER %.2f%% · Zero-Edit %.1f%% · CER %.2f%% · WER %.2f%% · P50 %.1f ms",
                            summary.accuracyPct,
                            summary.zeroEditPct,
                            summary.corpusCerPct,
                            summary.corpusWerPct,
                            summary.p50LatencyMs
                        )
                    )
                    .font(.system(size: 10.5, weight: .semibold).monospacedDigit())
                    .foregroundStyle(p.inkPrimary.swiftUIColor)
                }
                .padding(8)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(p.surfaceCompanion.swiftUIColor)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                )
            }
        }
    }

    @ViewBuilder
    private func feedbackAndGroundTruthCard(
        record: DebugUtteranceRecord,
        palette p: VoxResolvedPalette
    ) -> some View {
        let store = coordinator.debugCaptureStore
        let isBlocked = coordinator.isFeedbackBlockedBySecureShield(for: record)

        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Text("Feedback & Build Eval Case")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                if isBlocked {
                    statusBadge(
                        text: "LOCKED BY PASSWORD SHIELD",
                        foreground: p.signalRec,
                        background: p.signalRecSoft,
                        border: p.signalRec
                    )
                } else if let metrics = record.liveMetrics {
                    statusBadge(
                        text: String(format: "100%% - MER %.1f%%", metrics.mer.accuracyPct),
                        foreground: metrics.zeroEdit ? p.signalOk : p.signalPolish,
                        background: metrics.zeroEdit ? p.signalOkSoft : p.signalPolishSoft,
                        border: metrics.zeroEdit ? p.signalOk : p.signalPolish
                    )
                    statusBadge(
                        text: String(format: "CER %.1f%% · WER %.1f%%", metrics.cer.errorRatePct, metrics.wer.errorRatePct),
                        foreground: p.inkSecondary,
                        background: p.surfaceCard,
                        border: p.borderHairline
                    )
                    statusBadge(
                        text: metrics.zeroEdit ? "ZERO-EDIT" : "EDITS \(metrics.mer.totalEdits)",
                        foreground: metrics.zeroEdit ? p.signalOk : p.signalLocked,
                        background: metrics.zeroEdit ? p.signalOkSoft : p.signalLockedSoft,
                        border: metrics.zeroEdit ? p.signalOk : p.signalLocked
                    )
                }

                Spacer()

                let playingPipe = (store.playingURL == record.pipelineWavURL)
                Button(playingPipe ? "Stop Conditioned Preview" : "Play Conditioned Preview") {
                    store.togglePlayback(url: record.pipelineWavURL)
                }
                .controlSize(.mini)
                .buttonStyle(.bordered)
                .disabled(isBlocked)

                if let beanURL = record.beanRawWavURL {
                    let playingRaw = (store.playingURL == beanURL)
                    Button(playingRaw ? "Stop Raw Preview" : "Play Raw Preview") {
                        store.togglePlayback(url: beanURL)
                    }
                    .controlSize(.mini)
                    .buttonStyle(.bordered)
                    .disabled(isBlocked)
                }
            }

            VStack(alignment: .leading, spacing: 4) {
                Text("Expected Transcript (Ground Truth · Live 100% - MER% & Zero-Edit)")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                TextField(
                    "Type exact intended transcript to score MER/CER/WER and build an eval case…",
                    text: Binding(
                        get: { record.expectedTranscript },
                        set: { coordinator.updateExpectedTranscript(for: record.id, expectedTranscript: $0) }
                    )
                )
                .textFieldStyle(.roundedBorder)
                .font(.system(size: 12.5))
                .disabled(isBlocked)
            }

            VStack(alignment: .leading, spacing: 5) {
                Text("Stage-Mapped Error Tags")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(p.inkSecondary.swiftUIColor)

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(VoxFeedbackErrorTag.primaryInspectorTags) { tag in
                            let selected = record.errorTags.contains(tag.rawValue)
                            Button {
                                store.toggleErrorTag(tag.rawValue, forRecordID: record.id)
                            } label: {
                                Text(tag.displayLabel)
                                    .font(.system(size: 10, weight: selected ? .semibold : .medium))
                                    .foregroundStyle(selected ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 4)
                                    .background(
                                        Capsule(style: .continuous)
                                            .fill(selected ? p.signalRecSoft.swiftUIColor : p.surfaceCard.swiftUIColor)
                                    )
                                    .overlay(
                                        Capsule(style: .continuous)
                                            .strokeBorder(
                                                selected ? p.signalRec.swiftUIColor : p.borderHairline.swiftUIColor,
                                                lineWidth: 1
                                            )
                                    )
                            }
                            .buttonStyle(.plain)
                            .disabled(isBlocked)
                        }
                    }
                }
            }

            HStack(spacing: 10) {
                Toggle(
                    "Include surrounding app & cursor context",
                    isOn: Binding(
                        get: { record.includeAppContext },
                        set: { store.setIncludeAppContext($0, forRecordID: record.id) }
                    )
                )
                .toggleStyle(.checkbox)
                .font(.system(size: AppleDesignTokens.microFontSizePt))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
                .disabled(isBlocked)

                Spacer()

                TextField(
                    "Auto (<hf-user>/voxflow-eval-vault)",
                    text: Binding(
                        get: { coordinator.evalWorkbenchConfig.hfDatasetRepo ?? "" },
                        set: { coordinator.updateHfDatasetRepoOverride($0) }
                    )
                )
                .textFieldStyle(.roundedBorder)
                .font(.system(size: AppleDesignTokens.microFontSizePt))
                .frame(width: 220)
                .disabled(isBlocked)

                Button(coordinator.isSavingFeedbackCase ? "Saving…" : "Save to Local Eval Set") {
                    Task {
                        _ = await coordinator.saveFeedbackCaseForRecord(record.id)
                    }
                }
                .controlSize(.small)
                .buttonStyle(.borderedProminent)
                .tint(p.signalPolish.swiftUIColor)
                .disabled(isBlocked || coordinator.isSavingFeedbackCase)

                Button(coordinator.isUploadingHfCase ? "Uploading…" : "Upload Recording via hf CLI") {
                    Task {
                        _ = await coordinator.uploadFeedbackCaseToHuggingFaceForRecord(record.id)
                    }
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
                .disabled(isBlocked || coordinator.isUploadingHfCase)
            }

            if let flacPath = record.savedFlacPath, !flacPath.isEmpty {
                HStack(spacing: 8) {
                    statusBadge(
                        text: "LOCAL EVAL FLAC",
                        foreground: p.signalOk,
                        background: p.signalOkSoft,
                        border: p.signalOk
                    )
                    Text(flacPath)
                        .font(.system(size: 10.5).monospacedDigit())
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)

                    Button("Reveal FLAC") {
                        store.revealInFinder(url: URL(fileURLWithPath: flacPath))
                    }
                    .controlSize(.mini)
                    .buttonStyle(.bordered)
                }
            }

            if let hfURLString = record.hfDatasetUrl,
               let hfURL = URL(string: hfURLString)
            {
                HStack(spacing: 8) {
                    statusBadge(
                        text: "HF PRIVATE DATASET",
                        foreground: p.signalPolish,
                        background: p.signalPolishSoft,
                        border: p.signalPolish
                    )
                    Link(hfURLString, destination: hfURL)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(p.signalPolish.swiftUIColor)
                        .lineLimit(1)
                }
            }

            if let fbErr = coordinator.feedbackErrorBanner, !fbErr.isEmpty {
                Text(fbErr)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(p.signalRec.swiftUIColor)
            } else if let fbOk = coordinator.feedbackStatusBanner, !fbOk.isEmpty {
                Text(fbOk)
                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                    .foregroundStyle(p.signalOk.swiftUIColor)
            }
        }
        .padding(10)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(p.surfaceCompanion.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }
}
