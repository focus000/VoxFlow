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
                capturedRecordingsLabSection(bindableStore: bindableStore, palette: p)
            }
            .padding(18)
        }
        .frame(minWidth: 880, minHeight: 660)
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
                Text("Model & Qwen SLM Controls")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(p.inkPrimary.swiftUIColor)

                Spacer()

                statusBadge(
                    text: store.isCoreMLBundleInstalled ? "CoreML ANE Ready" : "CoreML Bundle Missing",
                    foreground: store.isCoreMLBundleInstalled ? p.signalOk : p.signalLocked,
                    background: store.isCoreMLBundleInstalled ? p.signalOkSoft : p.signalLockedSoft,
                    border: store.isCoreMLBundleInstalled ? p.signalOk : p.signalLocked
                )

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
                Text("A/B Lab Target: \(coordinator.debugASRModelChoice.shortBadge) + \(coordinator.debugQwenPolishMode.shortBadge) (\(coordinator.debugQwenBackendChoice.shortBadge))")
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
            }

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
}
