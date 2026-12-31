import CoreMLANEBridge
import Darwin
import Foundation
import VoxFlowFFI

/// Wire transport used to submit `16 kHz` `PCM16` WAV audio to a Magpie speech or multimodal model.
public enum VoxMagpieAudioTransport: Sendable, Codable, Equatable, Hashable {
    case audioTranscriptions
    case chatInputAudio(useDataURI: Bool)

    private enum CodingKeys: String, CodingKey {
        case kind
        case useDataURI = "use_data_uri"
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "chat_input_audio":
            let useURI = try container.decodeIfPresent(Bool.self, forKey: .useDataURI) ?? false
            self = .chatInputAudio(useDataURI: useURI)
        default:
            self = .audioTranscriptions
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .audioTranscriptions:
            try container.encode("audio_transcriptions", forKey: .kind)
        case .chatInputAudio(let useDataURI):
            try container.encode("chat_input_audio", forKey: .kind)
            try container.encode(useDataURI, forKey: .useDataURI)
        }
    }

    /// Compact badge describing the selected OpenAI/Magpie HTTP endpoint.
    public var badgeLabel: String {
        switch self {
        case .audioTranscriptions:
            return "/audio/transcriptions"
        case .chatInputAudio(let useDataURI):
            return useDataURI ? "/chat (data: URI)" : "/chat (base64)"
        }
    }
}

extension DebugASRModelChoice {
    /// Exact `#[serde(rename_all = "snake_case")]` string discriminant for Rust `AsrModelSelection`.
    public var evalSerdeSnakeCase: String {
        switch self {
        case .auto:
            return "auto"
        case .coremlSenseVoiceANE:
            return "core_ml_sense_voice_ane"
        case .ncnnSenseVoiceInt8:
            return "ncnn_sense_voice_int8"
        case .ncnnZipformerBilingual:
            return "ncnn_zipformer_bilingual"
        case .appleOnDeviceSpeech:
            return "apple_on_device_speech"
        case .ncnnQwen3Asr0_6B:
            return "ncnn_qwen3_asr0_6b_int8"
        case .ncnnQwen3Asr1_7B:
            return "ncnn_qwen3_asr1_7b_int8"
        }
    }

    /// Stable slug matching Rust `AsrModelSelection::as_slug`.
    public var evalSlug: String {
        switch self {
        case .auto:
            return "auto"
        case .coremlSenseVoiceANE:
            return "coreml-sense-voice-ane"
        case .ncnnSenseVoiceInt8:
            return "ncnn-sense-voice-int8"
        case .ncnnZipformerBilingual:
            return "ncnn-zipformer-bilingual"
        case .appleOnDeviceSpeech:
            return "apple-on-device-speech"
        case .ncnnQwen3Asr0_6B:
            return "ncnn-qwen3-asr-0.6b-int8"
        case .ncnnQwen3Asr1_7B:
            return "ncnn-qwen3-asr-1.7b-int8"
        }
    }

    /// Parses a Rust `#[serde(rename_all = "snake_case")]` or CLI slug into `DebugASRModelChoice`.
    public init?(evalSerdeOrSlug raw: String) {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "auto":
            self = .auto
        case "core_ml_sense_voice_ane", "coreml-sense-voice-ane":
            self = .coremlSenseVoiceANE
        case "ncnn_sense_voice_int8", "ncnn-sense-voice-int8":
            self = .ncnnSenseVoiceInt8
        case "ncnn_zipformer_bilingual", "ncnn-zipformer-bilingual":
            self = .ncnnZipformerBilingual
        case "apple_on_device_speech", "apple-on-device-speech":
            self = .appleOnDeviceSpeech
        case "ncnn_qwen3_asr0_6b_int8", "ncnn-qwen3-asr-0.6b-int8":
            self = .ncnnQwen3Asr0_6B
        case "ncnn_qwen3_asr1_7b_int8", "ncnn-qwen3-asr-1.7b-int8":
            self = .ncnnQwen3Asr1_7B
        default:
            return nil
        }
    }
}

extension DebugQwenBackendChoice {
    /// Exact `#[serde(rename_all = "snake_case")]` string discriminant for Rust `QwenBackendSelection`.
    public var evalSerdeSnakeCase: String {
        switch self {
        case .auto:
            return "auto"
        case .coremlQwenANE:
            return "core_ml_qwen_ane"
        case .ncnnQwenInt8:
            return "ncnn_qwen_int8"
        case .coremlQwen3_4B:
            return "core_ml_qwen3_4b_ane"
        case .ncnnQwen35_2B:
            return "ncnn_qwen35_2b_int8"
        case .ncnnQwen35_4B:
            return "ncnn_qwen35_4b_int8"
        }
    }

    /// Stable slug matching Rust `QwenBackendSelection::as_slug`.
    public var evalSlug: String {
        switch self {
        case .auto:
            return "auto"
        case .coremlQwenANE:
            return "coreml-qwen3-0.6b-ane"
        case .ncnnQwenInt8:
            return "ncnn-qwen3-0.6b-int8"
        case .coremlQwen3_4B:
            return "coreml-qwen3-4b-ane"
        case .ncnnQwen35_2B:
            return "ncnn-qwen3.5-2b-int8"
        case .ncnnQwen35_4B:
            return "ncnn-qwen3.5-4b-int8"
        }
    }

    /// Parses a Rust `#[serde(rename_all = "snake_case")]` or CLI slug into `DebugQwenBackendChoice`.
    public init?(evalSerdeOrSlug raw: String) {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "auto":
            self = .auto
        case "core_ml_qwen_ane", "coreml-qwen3-0.6b-ane":
            self = .coremlQwenANE
        case "ncnn_qwen_int8", "ncnn-qwen3-0.6b-int8":
            self = .ncnnQwenInt8
        case "core_ml_qwen3_4b_ane", "coreml-qwen3-4b-ane":
            self = .coremlQwen3_4B
        case "ncnn_qwen35_2b_int8", "ncnn-qwen3.5-2b-int8":
            self = .ncnnQwen35_2B
        case "ncnn_qwen35_4b_int8", "ncnn-qwen3.5-4b-int8":
            self = .ncnnQwen35_4B
        default:
            return nil
        }
    }
}

/// ASR target evaluated in a decoupled single-utterance or multi-clip matrix run, matching Rust `EvalAsrTarget`.
public enum VoxEvalAsrTarget: Sendable, Codable, Equatable, Hashable, Identifiable {
    case local(DebugASRModelChoice)
    case magpie(modelID: String, transport: VoxMagpieAudioTransport? = nil)

    private enum CodingKeys: String, CodingKey {
        case kind
        case selection
        case modelID = "model_id"
        case transport
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "local":
            let rawSel = try container.decode(String.self, forKey: .selection)
            guard let choice = DebugASRModelChoice(evalSerdeOrSlug: rawSel) else {
                throw DecodingError.dataCorruptedError(
                    forKey: .selection,
                    in: container,
                    debugDescription: "Unrecognized AsrModelSelection '\(rawSel)'"
                )
            }
            self = .local(choice)
        case "magpie":
            let modelID = try container.decode(String.self, forKey: .modelID)
            let transport = try container.decodeIfPresent(VoxMagpieAudioTransport.self, forKey: .transport)
            self = .magpie(modelID: modelID, transport: transport)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind,
                in: container,
                debugDescription: "Unrecognized EvalAsrTarget kind '\(kind)'"
            )
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .local(let choice):
            try container.encode("local", forKey: .kind)
            try container.encode(choice.evalSerdeSnakeCase, forKey: .selection)
        case .magpie(let modelID, let transport):
            try container.encode("magpie", forKey: .kind)
            try container.encode(modelID.trimmingCharacters(in: .whitespacesAndNewlines), forKey: .modelID)
            if let transport {
                try container.encode(transport, forKey: .transport)
            }
        }
    }

    public var id: String {
        switch self {
        case .local(let choice):
            return choice.evalSlug
        case .magpie(let modelID, _):
            return "magpie-asr:\(modelID.trimmingCharacters(in: .whitespacesAndNewlines))"
        }
    }

    public var displayLabel: String {
        switch self {
        case .local(let choice):
            switch choice {
            case .auto:
                return "Auto Local ASR"
            case .coremlSenseVoiceANE:
                return "SenseVoice-INT8 ANE"
            case .ncnnSenseVoiceInt8:
                return "SenseVoice-INT8 ncnn"
            case .ncnnZipformerBilingual:
                return "Zipformer-Bilingual ncnn"
            case .appleOnDeviceSpeech:
                return "Apple On-Device Speech"
            case .ncnnQwen3Asr0_6B:
                return "Qwen3-ASR-0.6B-INT8"
            case .ncnnQwen3Asr1_7B:
                return "Qwen3-ASR-1.7B-INT8"
            }
        case .magpie(let modelID, _):
            return "Magpie · \(modelID.trimmingCharacters(in: .whitespacesAndNewlines))"
        }
    }

    public var isMagpie: Bool {
        if case .magpie = self {
            return true
        }
        return false
    }
}

/// Post-ASR polish target evaluated in a decoupled single-utterance or multi-clip matrix run, matching Rust `EvalPolishTarget`.
public enum VoxEvalPolishTarget: Sendable, Codable, Equatable, Hashable, Identifiable {
    case bypassRaw
    case deterministicFastPolish
    case localSlm(DebugQwenBackendChoice)
    case magpieChat(modelID: String)

    private enum CodingKeys: String, CodingKey {
        case kind
        case backend
        case modelID = "model_id"
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "bypass_raw":
            self = .bypassRaw
        case "deterministic_fast_polish":
            self = .deterministicFastPolish
        case "local_slm":
            let rawBackend = try container.decode(String.self, forKey: .backend)
            guard let backend = DebugQwenBackendChoice(evalSerdeOrSlug: rawBackend) else {
                throw DecodingError.dataCorruptedError(
                    forKey: .backend,
                    in: container,
                    debugDescription: "Unrecognized QwenBackendSelection '\(rawBackend)'"
                )
            }
            self = .localSlm(backend)
        case "magpie_chat":
            let modelID = try container.decode(String.self, forKey: .modelID)
            self = .magpieChat(modelID: modelID)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind,
                in: container,
                debugDescription: "Unrecognized EvalPolishTarget kind '\(kind)'"
            )
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .bypassRaw:
            try container.encode("bypass_raw", forKey: .kind)
        case .deterministicFastPolish:
            try container.encode("deterministic_fast_polish", forKey: .kind)
        case .localSlm(let backend):
            try container.encode("local_slm", forKey: .kind)
            try container.encode(backend.evalSerdeSnakeCase, forKey: .backend)
        case .magpieChat(let modelID):
            try container.encode("magpie_chat", forKey: .kind)
            try container.encode(modelID.trimmingCharacters(in: .whitespacesAndNewlines), forKey: .modelID)
        }
    }

    public var id: String {
        switch self {
        case .bypassRaw:
            return "bypass-raw"
        case .deterministicFastPolish:
            return "fast-polish"
        case .localSlm(let backend):
            return backend.evalSlug
        case .magpieChat(let modelID):
            return "magpie-polish:\(modelID.trimmingCharacters(in: .whitespacesAndNewlines))"
        }
    }

    public var displayLabel: String {
        switch self {
        case .bypassRaw:
            return "Raw Bypass"
        case .deterministicFastPolish:
            return "FastPolish"
        case .localSlm(let backend):
            switch backend {
            case .auto:
                return "Auto Local Qwen"
            case .coremlQwenANE:
                return "Qwen3-0.6B-LUT6 ANE"
            case .ncnnQwenInt8:
                return "Qwen3-0.6B-INT8 ncnn"
            case .coremlQwen3_4B:
                return "Qwen3-4B-LUT4 ANE"
            case .ncnnQwen35_2B:
                return "Qwen3.5-2B-INT8"
            case .ncnnQwen35_4B:
                return "Qwen3.5-4B-INT8"
            }
        case .magpieChat(let modelID):
            return "Magpie · \(modelID.trimmingCharacters(in: .whitespacesAndNewlines))"
        }
    }

    public var isMagpie: Bool {
        if case .magpieChat = self {
            return true
        }
        return false
    }
}

/// Externally-tagged Swift mirror of Rust `AppContextProfile` for evaluation & feedback JSON payloads.
public enum VoxEvalContextProfile: Sendable, Codable, Equatable, Hashable {
    case proseDocument
    case codeIde(languageHint: String?)
    case terminalCli
    case chatMessaging
    case email
    case selectedTextCommand(selectedText: String)

    private enum VariantKeys: String, CodingKey {
        case codeIde = "CodeIde"
        case selectedTextCommand = "SelectedTextCommand"
    }

    private struct CodeIdePayload: Codable {
        let language_hint: String?
    }

    private struct SelectedTextPayload: Codable {
        let selected_text: String
    }

    public init(
        tag: VoxContextProfileTag,
        languageHint: String? = nil,
        selectedText: String? = nil
    ) {
        switch tag {
        case .proseDocument:
            self = .proseDocument
        case .codeIde:
            self = .codeIde(languageHint: languageHint)
        case .terminalCli:
            self = .terminalCli
        case .chatMessaging:
            self = .chatMessaging
        case .email:
            self = .email
        case .selectedTextCommand:
            self = .selectedTextCommand(selectedText: selectedText ?? "")
        }
    }

    public var profileTag: VoxContextProfileTag {
        switch self {
        case .proseDocument:
            return .proseDocument
        case .codeIde:
            return .codeIde
        case .terminalCli:
            return .terminalCli
        case .chatMessaging:
            return .chatMessaging
        case .email:
            return .email
        case .selectedTextCommand:
            return .selectedTextCommand
        }
    }

    public init(from decoder: any Decoder) throws {
        if let single = try? decoder.singleValueContainer(),
           let unit = try? single.decode(String.self)
        {
            switch unit {
            case "TerminalCli":
                self = .terminalCli
            case "ChatMessaging":
                self = .chatMessaging
            case "Email":
                self = .email
            case "CodeIde":
                self = .codeIde(languageHint: nil)
            default:
                self = .proseDocument
            }
            return
        }
        let keyed = try decoder.container(keyedBy: VariantKeys.self)
        if keyed.contains(.codeIde) {
            let payload = try keyed.decode(CodeIdePayload.self, forKey: .codeIde)
            self = .codeIde(languageHint: payload.language_hint)
            return
        }
        if keyed.contains(.selectedTextCommand) {
            let payload = try keyed.decode(SelectedTextPayload.self, forKey: .selectedTextCommand)
            self = .selectedTextCommand(selectedText: payload.selected_text)
            return
        }
        self = .proseDocument
    }

    public func encode(to encoder: any Encoder) throws {
        switch self {
        case .proseDocument:
            var single = encoder.singleValueContainer()
            try single.encode("ProseDocument")
        case .terminalCli:
            var single = encoder.singleValueContainer()
            try single.encode("TerminalCli")
        case .chatMessaging:
            var single = encoder.singleValueContainer()
            try single.encode("ChatMessaging")
        case .email:
            var single = encoder.singleValueContainer()
            try single.encode("Email")
        case .codeIde(let languageHint):
            var keyed = encoder.container(keyedBy: VariantKeys.self)
            try keyed.encode(CodeIdePayload(language_hint: languageHint), forKey: .codeIde)
        case .selectedTextCommand(let selectedText):
            var keyed = encoder.container(keyedBy: VariantKeys.self)
            try keyed.encode(SelectedTextPayload(selected_text: selectedText), forKey: .selectedTextCommand)
        }
    }
}

/// Connection configuration for a local or remote OpenAI-compatible `yetone/magpie` gateway.
public struct VoxMagpieGatewayConfig: Sendable, Codable, Equatable {
    public static let defaultBaseURL = "http://127.0.0.1:3425/v1"
    public static let defaultAPIKey = "magpie-voxflow"
    public static let defaultTimeoutMs: UInt64 = 45_000

    public var baseURL: String
    public var apiKey: String
    public var timeoutMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case baseURL = "base_url"
        case apiKey = "api_key"
        case timeoutMs = "timeout_ms"
    }

    public init(
        baseURL: String = Self.defaultBaseURL,
        apiKey: String = Self.defaultAPIKey,
        timeoutMs: UInt64 = Self.defaultTimeoutMs
    ) {
        self.baseURL = baseURL
        self.apiKey = apiKey
        self.timeoutMs = timeoutMs
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.baseURL = try container.decodeIfPresent(String.self, forKey: .baseURL) ?? Self.defaultBaseURL
        self.apiKey = try container.decodeIfPresent(String.self, forKey: .apiKey) ?? Self.defaultAPIKey
        self.timeoutMs = try container.decodeIfPresent(UInt64.self, forKey: .timeoutMs) ?? Self.defaultTimeoutMs
    }
}

/// Persisted Debug Workbench configuration stored at `<state_dir>/debug_workbench.json` (`0600`).
public struct VoxDebugWorkbenchConfig: Sendable, Codable, Equatable {
    public var magpie: VoxMagpieGatewayConfig
    public var selectedMagpieAsrModels: [String]
    public var selectedMagpiePolishModels: [String]
    public var hfDatasetRepo: String?

    private enum CodingKeys: String, CodingKey {
        case magpie
        case selectedMagpieAsrModels = "selected_magpie_asr_models"
        case selectedMagpiePolishModels = "selected_magpie_polish_models"
        case hfDatasetRepo = "hf_dataset_repo"
    }

    public init(
        magpie: VoxMagpieGatewayConfig = VoxMagpieGatewayConfig(),
        selectedMagpieAsrModels: [String] = [],
        selectedMagpiePolishModels: [String] = [],
        hfDatasetRepo: String? = nil
    ) {
        self.magpie = magpie
        self.selectedMagpieAsrModels = selectedMagpieAsrModels
        self.selectedMagpiePolishModels = selectedMagpiePolishModels
        self.hfDatasetRepo = hfDatasetRepo
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.magpie = try container.decodeIfPresent(VoxMagpieGatewayConfig.self, forKey: .magpie) ?? VoxMagpieGatewayConfig()
        self.selectedMagpieAsrModels = try container.decodeIfPresent([String].self, forKey: .selectedMagpieAsrModels) ?? []
        self.selectedMagpiePolishModels = try container.decodeIfPresent([String].self, forKey: .selectedMagpiePolishModels) ?? []
        self.hfDatasetRepo = try container.decodeIfPresent(String.self, forKey: .hfDatasetRepo)
    }
}

/// Discovered model entry returned by `vf_eval_discover_magpie_json`.
public struct VoxMagpieModelEntry: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let ownedBy: String?
    public let inferredTransport: VoxMagpieAudioTransport

    private enum CodingKeys: String, CodingKey {
        case id
        case ownedBy = "owned_by"
        case inferredTransport = "inferred_transport"
    }

    public init(id: String, ownedBy: String? = nil, inferredTransport: VoxMagpieAudioTransport) {
        self.id = id
        self.ownedBy = ownedBy
        self.inferredTransport = inferredTransport
    }
}

/// Result of probing a Magpie gateway (`GET /api/hello`, `/models?kind=transcription`, `/models`).
public struct VoxMagpieDiscoveryReport: Sendable, Codable, Equatable {
    public let baseURL: String
    public let gatewayName: String?
    public let gatewayVersion: String?
    public let transcriptionModels: [VoxMagpieModelEntry]
    public let audioChatModels: [VoxMagpieModelEntry]
    public let chatModels: [VoxMagpieModelEntry]

    private enum CodingKeys: String, CodingKey {
        case baseURL = "base_url"
        case gatewayName = "gateway_name"
        case gatewayVersion = "gateway_version"
        case transcriptionModels = "transcription_models"
        case audioChatModels = "audio_chat_models"
        case chatModels = "chat_models"
    }

    /// Combined deduplicated ASR-capable models (`transcriptionModels` + `audioChatModels`).
    public var allAsrCapableModels: [VoxMagpieModelEntry] {
        var seen = Set<String>()
        var out: [VoxMagpieModelEntry] = []
        for entry in transcriptionModels + audioChatModels where seen.insert(entry.id).inserted {
            out.append(entry)
        }
        return out
    }
}

/// Levenshtein edit-distance breakdown and `100% - Error%` accuracy percentage.
public struct VoxTextErrorScore: Sendable, Codable, Equatable {
    public let substitutions: Int
    public let insertions: Int
    public let deletions: Int
    public let refLen: Int
    public let errorRatePct: Double
    public let accuracyPct: Double

    private enum CodingKeys: String, CodingKey {
        case substitutions
        case insertions
        case deletions
        case refLen = "ref_len"
        case errorRatePct = "error_rate_pct"
        case accuracyPct = "accuracy_pct"
    }

    public var totalEdits: Int {
        substitutions + insertions + deletions
    }
}

/// Complete per-utterance `CER`, `WER`, mixed CJK-Latin `MER`, `Zero-Edit` flag, and optional `Verbatim MER`.
public struct VoxUtteranceEvalMetrics: Sendable, Codable, Equatable {
    public let cer: VoxTextErrorScore
    public let wer: VoxTextErrorScore
    public let mer: VoxTextErrorScore
    public let zeroEdit: Bool
    public let verbatimMer: VoxTextErrorScore?

    private enum CodingKeys: String, CodingKey {
        case cer
        case wer
        case mer
        case zeroEdit = "zero_edit"
        case verbatimMer = "verbatim_mer"
    }
}

/// Request payload for instant `< 0.1 ms` text-only ground-truth re-scoring via `vf_eval_score_text_json`.
public struct VoxScoreTextRequest: Sendable, Codable, Equatable {
    public var hypothesis: String
    public var expectedRef: String
    public var rawTranscript: String?
    public var verbatimRef: String?

    private enum CodingKeys: String, CodingKey {
        case hypothesis
        case expectedRef = "expected_ref"
        case rawTranscript = "raw_transcript"
        case verbatimRef = "verbatim_ref"
    }

    public init(
        hypothesis: String,
        expectedRef: String,
        rawTranscript: String? = nil,
        verbatimRef: String? = nil
    ) {
        self.hypothesis = hypothesis
        self.expectedRef = expectedRef
        self.rawTranscript = rawTranscript
        self.verbatimRef = verbatimRef
    }
}

/// Combined weight measurement for an `(ASR, Polish)` pipeline cell.
public struct VoxPipelineWeightSummary: Sendable, Codable, Equatable {
    public let isCloudReference: Bool
    public let totalWeightBytes: UInt64?
    public let asrWeightBytes: UInt64?
    public let polishWeightBytes: UInt64?
    public let measuredOnDisk: Bool

    private enum CodingKeys: String, CodingKey {
        case isCloudReference = "is_cloud_reference"
        case totalWeightBytes = "total_weight_bytes"
        case asrWeightBytes = "asr_weight_bytes"
        case polishWeightBytes = "polish_weight_bytes"
        case measuredOnDisk = "measured_on_disk"
    }

    /// Formatted human-readable footprint (`"Cloud Ref"`, `"234 MB"`, or `"2.57 GiB"`).
    public var formattedWeightLabel: String {
        guard !isCloudReference, let bytes = totalWeightBytes else {
            return "Cloud Ref"
        }
        let mb = Double(bytes) / (1_024.0 * 1_024.0)
        if mb >= 1_024.0 {
            return String(format: "%.2f GiB", mb / 1_024.0)
        }
        return String(format: "%.0f MB", mb)
    }
}

/// Cached per-ASR output inside a single-utterance evaluation run.
public struct VoxAsrStageEvalResult: Sendable, Codable, Equatable, Identifiable {
    public var id: String { asrID }
    public let asrTarget: VoxEvalAsrTarget
    public let asrID: String
    public let asrLabel: String
    public let rawTranscript: String
    public let detectedLanguage: String?
    public let asrLatencyMs: Double

    private enum CodingKeys: String, CodingKey {
        case asrTarget = "asr_target"
        case asrID = "asr_id"
        case asrLabel = "asr_label"
        case rawTranscript = "raw_transcript"
        case detectedLanguage = "detected_language"
        case asrLatencyMs = "asr_latency_ms"
    }
}

/// Single `(ASR, Polish)` cell output inside `VoxUtteranceEvalReport`.
public struct VoxEvalMatrixCellResult: Sendable, Codable, Equatable, Identifiable {
    public var id: String { pipelineID }
    public let pipelineID: String
    public let pipelineLabel: String
    public let asrTarget: VoxEvalAsrTarget
    public let polishTarget: VoxEvalPolishTarget
    public let rawTranscript: String
    public let polishedTranscript: String
    public let detectedLanguage: String?
    public let asrLatencyMs: Double
    public let polishLatencyMs: Double
    public let totalLatencyMs: Double
    public let weights: VoxPipelineWeightSummary
    public var metrics: VoxUtteranceEvalMetrics?

    private enum CodingKeys: String, CodingKey {
        case pipelineID = "pipeline_id"
        case pipelineLabel = "pipeline_label"
        case asrTarget = "asr_target"
        case polishTarget = "polish_target"
        case rawTranscript = "raw_transcript"
        case polishedTranscript = "polished_transcript"
        case detectedLanguage = "detected_language"
        case asrLatencyMs = "asr_latency_ms"
        case polishLatencyMs = "polish_latency_ms"
        case totalLatencyMs = "total_latency_ms"
        case weights
        case metrics
    }
}

/// Request specification for single-utterance `(ASR x Polish)` evaluation via `vf_eval_run_utterance_json`.
public struct VoxUtteranceEvalRequest: Sendable, Codable, Equatable {
    public var clipID: String
    public var samples16k: [Float]
    public var audioPath: String?
    public var audioNeedsConditioning: Bool
    public var asrTargets: [VoxEvalAsrTarget]
    public var polishTargets: [VoxEvalPolishTarget]
    public var contextProfile: VoxEvalContextProfile
    public var locale: String
    public var selectedText: String?
    public var hotwords: [String]
    public var expectedTranscript: String?
    public var verbatimReference: String?
    public var magpieConfig: VoxMagpieGatewayConfig
    public var modelsDir: String?
    public var coremlDir: String?

    private enum CodingKeys: String, CodingKey {
        case clipID = "clip_id"
        case samples16k = "samples_16k"
        case audioPath = "audio_path"
        case audioNeedsConditioning = "audio_needs_conditioning"
        case asrTargets = "asr_targets"
        case polishTargets = "polish_targets"
        case contextProfile = "context_profile"
        case locale
        case selectedText = "selected_text"
        case hotwords
        case expectedTranscript = "expected_transcript"
        case verbatimReference = "verbatim_reference"
        case magpieConfig = "magpie_config"
        case modelsDir = "models_dir"
        case coremlDir = "coreml_dir"
    }

    public init(
        clipID: String,
        samples16k: [Float] = [],
        audioPath: String? = nil,
        audioNeedsConditioning: Bool,
        asrTargets: [VoxEvalAsrTarget],
        polishTargets: [VoxEvalPolishTarget],
        contextProfile: VoxEvalContextProfile = .proseDocument,
        locale: String = Locale.current.identifier,
        selectedText: String? = nil,
        hotwords: [String] = [],
        expectedTranscript: String? = nil,
        verbatimReference: String? = nil,
        magpieConfig: VoxMagpieGatewayConfig = VoxMagpieGatewayConfig(),
        modelsDir: String? = nil,
        coremlDir: String? = nil
    ) {
        self.clipID = clipID
        self.samples16k = samples16k
        self.audioPath = audioPath
        self.audioNeedsConditioning = audioNeedsConditioning
        self.asrTargets = asrTargets
        self.polishTargets = polishTargets
        self.contextProfile = contextProfile
        self.locale = locale
        self.selectedText = selectedText
        self.hotwords = hotwords
        self.expectedTranscript = expectedTranscript
        self.verbatimReference = verbatimReference
        self.magpieConfig = magpieConfig
        self.modelsDir = modelsDir
        self.coremlDir = coremlDir
    }
}

/// Report returned by `vf_eval_run_utterance_json`.
public struct VoxUtteranceEvalReport: Sendable, Codable, Equatable {
    public let clipID: String
    public let audioDurationMs: UInt64
    public let conditionedAudio: Bool
    public var expectedTranscript: String?
    public var verbatimReference: String?
    public let asrRuns: [VoxAsrStageEvalResult]
    public var cells: [VoxEvalMatrixCellResult]

    private enum CodingKeys: String, CodingKey {
        case clipID = "clip_id"
        case audioDurationMs = "audio_duration_ms"
        case conditionedAudio = "conditioned_audio"
        case expectedTranscript = "expected_transcript"
        case verbatimReference = "verbatim_reference"
        case asrRuns = "asr_runs"
        case cells
    }
}

/// Selectable Y-axis quality metric for the Weight-vs-Accuracy Pareto benchmark chart (`metric_tag`: `0..=2`).
public enum VoxChartYMetric: UInt32, CaseIterable, Sendable, Codable, Equatable, Identifiable {
    case accuracy = 0
    case zeroEdit = 1
    case verbatim = 2

    public var id: UInt32 { rawValue }

    public var buttonTitle: String {
        switch self {
        case .accuracy:
            return "100% - MER% 上屏准确率"
        case .zeroEdit:
            return "Zero-Edit 整句免改率"
        case .verbatim:
            return "100% - Verbatim 逐字准确率"
        }
    }

    public var axisTitle: String {
        switch self {
        case .accuracy:
            return "端到端上屏准确率 100% - MER% (%)"
        case .zeroEdit:
            return "整句零修改率 Zero-Edit Rate (%)"
        case .verbatim:
            return "纯声学逐字准确率 100% - Verbatim MER% (%)"
        }
    }
}

/// Positioned local open-weight pipeline vertex on the log10 Weight-vs-Accuracy scatter plot.
public struct VoxChartLocalPoint: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let weightBytes: UInt64
    public let weightMB: Double
    public let p50LatencyMs: Double
    public let accuracyPct: Double
    public let zeroEditPct: Double
    public let verbatimAccuracyPct: Double
    public let isParetoAccuracy: Bool
    public let isParetoZeroEdit: Bool
    public let isParetoVerbatim: Bool
    public let plotX: Double
    public let plotY: Double
    public let labelX: Double
    public let labelY: Double
    public let anchorEnd: Bool

    private enum CodingKeys: String, CodingKey {
        case id
        case label
        case weightBytes = "weight_bytes"
        case weightMB = "weight_mb"
        case p50LatencyMs = "p50_latency_ms"
        case accuracyPct = "accuracy_pct"
        case zeroEditPct = "zero_edit_pct"
        case verbatimAccuracyPct = "verbatim_accuracy_pct"
        case isParetoAccuracy = "is_pareto_accuracy"
        case isParetoZeroEdit = "is_pareto_zero_edit"
        case isParetoVerbatim = "is_pareto_verbatim"
        case plotX = "plot_x"
        case plotY = "plot_y"
        case labelX = "label_x"
        case labelY = "label_y"
        case anchorEnd = "anchor_end"
    }

    public func metricValue(_ metric: VoxChartYMetric) -> Double {
        switch metric {
        case .accuracy:
            return accuracyPct
        case .zeroEdit:
            return zeroEditPct
        case .verbatim:
            return verbatimAccuracyPct
        }
    }

    public func isPareto(for metric: VoxChartYMetric) -> Bool {
        switch metric {
        case .accuracy:
            return isParetoAccuracy
        case .zeroEdit:
            return isParetoZeroEdit
        case .verbatim:
            return isParetoVerbatim
        }
    }
}

/// Positioned remote/closed-weight model entry on the right-hand Magpie Cloud Reference Rail.
public struct VoxChartCloudRef: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let p50LatencyMs: Double
    public let accuracyPct: Double
    public let zeroEditPct: Double
    public let verbatimAccuracyPct: Double
    public let plotY: Double
    public let labelY: Double

    private enum CodingKeys: String, CodingKey {
        case id
        case label
        case p50LatencyMs = "p50_latency_ms"
        case accuracyPct = "accuracy_pct"
        case zeroEditPct = "zero_edit_pct"
        case verbatimAccuracyPct = "verbatim_accuracy_pct"
        case plotY = "plot_y"
        case labelY = "label_y"
    }

    public func metricValue(_ metric: VoxChartYMetric) -> Double {
        switch metric {
        case .accuracy:
            return accuracyPct
        case .zeroEdit:
            return zeroEditPct
        case .verbatim:
            return verbatimAccuracyPct
        }
    }
}

/// Pre-computed Pareto benchmark chart model shared across SwiftUI `Canvas`, standalone `.svg`, and interactive `.html`.
public struct VoxParetoBenchmarkChart: Sendable, Codable, Equatable {
    public static let canonicalPadLeft: Double = 68.0
    public static let canonicalPadTop: Double = 92.0
    public static let canonicalPlotWidth: Double = 766.0
    public static let canonicalPlotHeight: Double = 388.0

    public let title: String
    public let subtitle: String
    public let clipCount: Int
    public let localPoints: [VoxChartLocalPoint]
    public let cloudRefs: [VoxChartCloudRef]
    public let paretoAccuracyIDs: [String]
    public let paretoZeroEditIDs: [String]
    public let paretoVerbatimIDs: [String]

    private enum CodingKeys: String, CodingKey {
        case title
        case subtitle
        case clipCount = "clip_count"
        case localPoints = "local_points"
        case cloudRefs = "cloud_refs"
        case paretoAccuracyIDs = "pareto_accuracy_ids"
        case paretoZeroEditIDs = "pareto_zero_edit_ids"
        case paretoVerbatimIDs = "pareto_verbatim_ids"
    }

    /// Computes dynamic log10 X-axis `[minMB, maxMB]` bounds (`160 MB .. 8192 MB` nominal).
    public static func computeXBoundsMB(localMBs: [Double]) -> (minMB: Double, maxMB: Double) {
        var minMB = 160.0
        var maxMB = 8_192.0
        for raw in localMBs {
            let safe = max(1.0, raw)
            if safe < minMB {
                minMB = max(1.0, safe * 0.8)
            }
            if safe > maxMB {
                maxMB = safe * 1.15
            }
        }
        return (minMB, maxMB)
    }

    /// Computes dynamic Y-axis percentage bounds `[minY, maxY]` for the active quality metric.
    public static func computeYBounds(values: [Double]) -> (minY: Double, maxY: Double) {
        let finite = values.filter(\.isFinite)
        guard let minV = finite.min(), let maxV = finite.max() else {
            return (80.0, 100.0)
        }
        let low = min(95.0, max(0.0, floor(minV - 2.0)))
        let high = min(100.0, max(min(100.0, low + 5.0), ceil(maxV + 1.0)))
        let adjustedLow = (high - low < 4.0) ? max(0.0, high - 5.0) : low
        return (adjustedLow, high)
    }

    /// De-overlaps sorted vertical label coordinates within `[minY, maxY]` enforcing `minGap`.
    public static func deoverlapPositions(
        targets: [(index: Int, targetY: Double)],
        minGap: Double,
        minY: Double,
        maxY: Double
    ) -> [(index: Int, labelY: Double)] {
        guard !targets.isEmpty else { return [] }
        var sorted: [(index: Int, labelY: Double)] = targets
            .map { ($0.index, min(maxY, max(minY, $0.targetY))) }
            .sorted { $0.labelY < $1.labelY }

        for idx in 1..<sorted.count where sorted[idx].labelY - sorted[idx - 1].labelY < minGap {
            sorted[idx].labelY = sorted[idx - 1].labelY + minGap
        }
        if let lastIdx = sorted.indices.last, sorted[lastIdx].labelY > maxY {
            sorted[lastIdx].labelY = maxY
        }
        if sorted.count >= 2 {
            for idx in stride(from: sorted.count - 2, through: 0, by: -1)
                where sorted[idx + 1].labelY - sorted[idx].labelY < minGap
            {
                sorted[idx].labelY = max(minY, sorted[idx + 1].labelY - minGap)
            }
        }
        return sorted
    }

    /// Projects a single-utterance evaluation report into a `VoxParetoBenchmarkChart` suitable for inline SwiftUI rendering and `vf_eval_render_pareto_chart` SVG/HTML export.
    public static func fromUtteranceReport(_ report: VoxUtteranceEvalReport) -> VoxParetoBenchmarkChart {
        struct LocalSeed {
            let id: String
            let label: String
            let weightBytes: UInt64
            let latencyMs: Double
            let accuracyPct: Double
            let zeroEditPct: Double
            let verbatimPct: Double
        }

        struct CloudSeed {
            let id: String
            let label: String
            let latencyMs: Double
            let accuracyPct: Double
            let zeroEditPct: Double
            let verbatimPct: Double
        }

        var localSeeds: [LocalSeed] = []
        var cloudSeeds: [CloudSeed] = []

        for cell in report.cells {
            let acc = cell.metrics?.mer.accuracyPct ?? 100.0
            let zero = cell.metrics.map { $0.zeroEdit ? 100.0 : 0.0 } ?? 100.0
            let verb = cell.metrics?.verbatimMer?.accuracyPct ?? acc
            if let wb = cell.weights.totalWeightBytes, !cell.weights.isCloudReference {
                localSeeds.append(
                    LocalSeed(
                        id: cell.pipelineID,
                        label: cell.pipelineLabel,
                        weightBytes: wb,
                        latencyMs: cell.totalLatencyMs,
                        accuracyPct: acc,
                        zeroEditPct: zero,
                        verbatimPct: verb
                    )
                )
            } else {
                cloudSeeds.append(
                    CloudSeed(
                        id: cell.pipelineID,
                        label: cell.pipelineLabel,
                        latencyMs: cell.totalLatencyMs,
                        accuracyPct: acc,
                        zeroEditPct: zero,
                        verbatimPct: verb
                    )
                )
            }
        }

        localSeeds.sort {
            if $0.weightBytes != $1.weightBytes {
                return $0.weightBytes < $1.weightBytes
            }
            if $0.accuracyPct != $1.accuracyPct {
                return $0.accuracyPct > $1.accuracyPct
            }
            return $0.latencyMs < $1.latencyMs
        }

        func computeParetoIDs(_ extract: (LocalSeed) -> Double) -> [String] {
            let ordered = localSeeds.sorted {
                if $0.weightBytes != $1.weightBytes {
                    return $0.weightBytes < $1.weightBytes
                }
                let va = extract($0)
                let vb = extract($1)
                if va != vb {
                    return va > vb
                }
                return $0.latencyMs < $1.latencyMs
            }
            var frontier: [String] = []
            var best = -Double.infinity
            for item in ordered {
                let val = extract(item)
                if val > best + 1.0e-9 {
                    frontier.append(item.id)
                    best = val
                }
            }
            return frontier
        }

        let paretoAcc = computeParetoIDs(\.accuracyPct)
        let paretoZero = computeParetoIDs(\.zeroEditPct)
        let paretoVerb = computeParetoIDs(\.verbatimPct)
        let setAcc = Set(paretoAcc)
        let setZero = Set(paretoZero)
        let setVerb = Set(paretoVerb)

        let localMBs = localSeeds.map { Double($0.weightBytes) / (1_024.0 * 1_024.0) }
        let (minMB, maxMB) = computeXBoundsMB(localMBs: localMBs)
        let allAcc = localSeeds.map(\.accuracyPct) + cloudSeeds.map(\.accuracyPct)
        let (minY, maxY) = computeYBounds(values: allAcc)

        func xOfMB(_ mb: Double) -> Double {
            let minLog = log10(max(1.0, minMB))
            let maxLog = log10(max(minMB + 1.0, maxMB))
            let curLog = log10(max(1.0, mb))
            let frac = min(1.0, max(0.0, (curLog - minLog) / (maxLog - minLog)))
            return canonicalPadLeft + frac * canonicalPlotWidth
        }

        func yOfPct(_ val: Double) -> Double {
            let span = max(1.0e-6, maxY - minY)
            let frac = min(1.0, max(0.0, (val - minY) / span))
            return canonicalPadTop + canonicalPlotHeight - frac * canonicalPlotHeight
        }

        let splitX = canonicalPadLeft + canonicalPlotWidth * 0.45
        var rawPoints: [VoxChartLocalPoint] = []
        var leftTargets: [(Int, Double)] = []
        var rightTargets: [(Int, Double)] = []

        for (idx, seed) in localSeeds.enumerated() {
            let mb = Double(seed.weightBytes) / (1_024.0 * 1_024.0)
            let px = xOfMB(mb)
            let py = yOfPct(seed.accuracyPct)
            let isAcc = setAcc.contains(seed.id)
            let anchorEnd = px > splitX
            let lx = anchorEnd ? (px - 14.0) : (px + 12.0)
            let ty = isAcc ? (py - 10.0) : (py + 14.0)
            if anchorEnd {
                rightTargets.append((idx, ty))
            } else {
                leftTargets.append((idx, ty))
            }
            rawPoints.append(
                VoxChartLocalPoint(
                    id: seed.id,
                    label: seed.label,
                    weightBytes: seed.weightBytes,
                    weightMB: mb,
                    p50LatencyMs: seed.latencyMs,
                    accuracyPct: seed.accuracyPct,
                    zeroEditPct: seed.zeroEditPct,
                    verbatimAccuracyPct: seed.verbatimPct,
                    isParetoAccuracy: isAcc,
                    isParetoZeroEdit: setZero.contains(seed.id),
                    isParetoVerbatim: setVerb.contains(seed.id),
                    plotX: px,
                    plotY: py,
                    labelX: lx,
                    labelY: ty,
                    anchorEnd: anchorEnd
                )
            )
        }

        var labelYByIndex = Dictionary(uniqueKeysWithValues: rawPoints.enumerated().map { ($0.offset, $0.element.labelY) })
        for (idx, ly) in deoverlapPositions(
            targets: leftTargets,
            minGap: 20.0,
            minY: canonicalPadTop + 16.0,
            maxY: canonicalPadTop + canonicalPlotHeight - 10.0
        ) {
            labelYByIndex[idx] = ly
        }
        for (idx, ly) in deoverlapPositions(
            targets: rightTargets,
            minGap: 22.0,
            minY: canonicalPadTop + 16.0,
            maxY: canonicalPadTop + canonicalPlotHeight - 10.0
        ) {
            labelYByIndex[idx] = ly
        }

        let positionedLocal: [VoxChartLocalPoint] = rawPoints.enumerated().map { idx, pt in
            VoxChartLocalPoint(
                id: pt.id,
                label: pt.label,
                weightBytes: pt.weightBytes,
                weightMB: pt.weightMB,
                p50LatencyMs: pt.p50LatencyMs,
                accuracyPct: pt.accuracyPct,
                zeroEditPct: pt.zeroEditPct,
                verbatimAccuracyPct: pt.verbatimAccuracyPct,
                isParetoAccuracy: pt.isParetoAccuracy,
                isParetoZeroEdit: pt.isParetoZeroEdit,
                isParetoVerbatim: pt.isParetoVerbatim,
                plotX: pt.plotX,
                plotY: pt.plotY,
                labelX: pt.labelX,
                labelY: labelYByIndex[idx] ?? pt.labelY,
                anchorEnd: pt.anchorEnd
            )
        }

        let cloudTargets: [(Int, Double)] = cloudSeeds.enumerated().map { ($0.offset, yOfPct($0.element.accuracyPct)) }
        var cloudLabelMap = Dictionary(uniqueKeysWithValues: cloudTargets)
        for (idx, ly) in deoverlapPositions(
            targets: cloudTargets,
            minGap: 18.0,
            minY: canonicalPadTop + 38.0,
            maxY: canonicalPadTop + canonicalPlotHeight - 12.0
        ) {
            cloudLabelMap[idx] = ly
        }

        let positionedCloud: [VoxChartCloudRef] = cloudSeeds.enumerated().map { idx, c in
            let py = yOfPct(c.accuracyPct)
            return VoxChartCloudRef(
                id: c.id,
                label: c.label,
                p50LatencyMs: c.latencyMs,
                accuracyPct: c.accuracyPct,
                zeroEditPct: c.zeroEditPct,
                verbatimAccuracyPct: c.verbatimPct,
                plotY: py,
                labelY: cloudLabelMap[idx] ?? py
            )
        }

        return VoxParetoBenchmarkChart(
            title: "VoxFlow 单条语音多模型评测 · \(report.clipID)",
            subtitle: "横轴为本地驻留量化权重总大小对数坐标，右侧独立参考轨锚定 Magpie 闭源模型参考线",
            clipCount: 1,
            localPoints: positionedLocal,
            cloudRefs: positionedCloud,
            paretoAccuracyIDs: paretoAcc,
            paretoZeroEditIDs: paretoZero,
            paretoVerbatimIDs: paretoVerb
        )
    }
}

/// Request specification for multi-clip corpus evaluation via `vf_eval_run_corpus_json`.
public struct VoxCorpusEvalRequest: Sendable, Codable, Equatable {
    public var title: String?
    public var subtitle: String?
    public var corpusDir: String?
    public var maxClips: Int?
    public var asrTargets: [VoxEvalAsrTarget]
    public var polishTargets: [VoxEvalPolishTarget]
    public var magpieConfig: VoxMagpieGatewayConfig
    public var modelsDir: String?
    public var coremlDir: String?
    public var svgOutPath: String?
    public var htmlOutPath: String?

    private enum CodingKeys: String, CodingKey {
        case title
        case subtitle
        case corpusDir = "corpus_dir"
        case maxClips = "max_clips"
        case asrTargets = "asr_targets"
        case polishTargets = "polish_targets"
        case magpieConfig = "magpie_config"
        case modelsDir = "models_dir"
        case coremlDir = "coreml_dir"
        case svgOutPath = "svg_out_path"
        case htmlOutPath = "html_out_path"
    }

    public init(
        title: String? = nil,
        subtitle: String? = nil,
        corpusDir: String?,
        maxClips: Int? = nil,
        asrTargets: [VoxEvalAsrTarget],
        polishTargets: [VoxEvalPolishTarget],
        magpieConfig: VoxMagpieGatewayConfig = VoxMagpieGatewayConfig(),
        modelsDir: String? = nil,
        coremlDir: String? = nil,
        svgOutPath: String? = nil,
        htmlOutPath: String? = nil
    ) {
        self.title = title
        self.subtitle = subtitle
        self.corpusDir = corpusDir
        self.maxClips = maxClips
        self.asrTargets = asrTargets
        self.polishTargets = polishTargets
        self.magpieConfig = magpieConfig
        self.modelsDir = modelsDir
        self.coremlDir = coremlDir
        self.svgOutPath = svgOutPath
        self.htmlOutPath = htmlOutPath
    }
}

/// Aggregated latency and accuracy summary for one `(ASR, Polish)` pipeline across a multi-clip corpus.
public struct VoxCorpusPipelineSummary: Sendable, Codable, Equatable, Identifiable {
    public var id: String { pipelineID }
    public let pipelineID: String
    public let pipelineLabel: String
    public let asrTarget: VoxEvalAsrTarget
    public let polishTarget: VoxEvalPolishTarget
    public let weights: VoxPipelineWeightSummary
    public let clipCount: Int
    public let p50AsrMs: Double
    public let p50PolishMs: Double
    public let p50LatencyMs: Double
    public let p95LatencyMs: Double
    public let minLatencyMs: Double
    public let maxLatencyMs: Double
    public let corpusMerPct: Double
    public let accuracyPct: Double
    public let corpusCerPct: Double
    public let corpusWerPct: Double
    public let zeroEditCount: Int
    public let zeroEditPct: Double
    public let verbatimMerPct: Double
    public let verbatimAccuracyPct: Double

    private enum CodingKeys: String, CodingKey {
        case pipelineID = "pipeline_id"
        case pipelineLabel = "pipeline_label"
        case asrTarget = "asr_target"
        case polishTarget = "polish_target"
        case weights
        case clipCount = "clip_count"
        case p50AsrMs = "p50_asr_ms"
        case p50PolishMs = "p50_polish_ms"
        case p50LatencyMs = "p50_latency_ms"
        case p95LatencyMs = "p95_latency_ms"
        case minLatencyMs = "min_latency_ms"
        case maxLatencyMs = "max_latency_ms"
        case corpusMerPct = "corpus_mer_pct"
        case accuracyPct = "accuracy_pct"
        case corpusCerPct = "corpus_cer_pct"
        case corpusWerPct = "corpus_wer_pct"
        case zeroEditCount = "zero_edit_count"
        case zeroEditPct = "zero_edit_pct"
        case verbatimMerPct = "verbatim_mer_pct"
        case verbatimAccuracyPct = "verbatim_accuracy_pct"
    }
}

/// Full multi-clip corpus benchmark report including pre-computed `VoxParetoBenchmarkChart`.
public struct VoxCorpusEvalReport: Sendable, Codable, Equatable {
    public let clipCount: Int
    public let pipelines: [VoxCorpusPipelineSummary]
    public let perClipReports: [VoxUtteranceEvalReport]
    public let chart: VoxParetoBenchmarkChart

    private enum CodingKeys: String, CodingKey {
        case clipCount = "clip_count"
        case pipelines
        case perClipReports = "per_clip_reports"
        case chart
    }
}

/// Pipeline-attributed bad-case error taxonomy tags matching Rust `FeedbackErrorTag`.
public enum VoxFeedbackErrorTag: String, CaseIterable, Sendable, Codable, Equatable, Hashable, Identifiable {
    case homophone = "homophone"
    case techTerm = "tech_term"
    case zhEnCodeSwitch = "zh_en_code_switch"
    case vadCutoff = "vad_cutoff"
    case selfCorrectionMissed = "self_correction_missed"
    case polishOverEdit = "polish_over_edit"
    case hallucination = "hallucination"
    case micNoiseGain = "mic_noise_gain"
    case accentWhisper = "accent_whisper"
    case punctuationItn = "punctuation_itn"
    case wrongToneProfile = "wrong_tone_profile"

    public var id: String { rawValue }

    /// Primary error taxonomy tags surfaced in the Debug Inspector Feedback panel.
    public static let primaryInspectorTags: [VoxFeedbackErrorTag] = [
        .homophone,
        .techTerm,
        .zhEnCodeSwitch,
        .vadCutoff,
        .selfCorrectionMissed,
        .polishOverEdit,
        .hallucination,
        .micNoiseGain
    ]

    public var displayLabel: String {
        switch self {
        case .homophone:
            return "homophone · 同音字"
        case .techTerm:
            return "tech_term · 专有名词"
        case .zhEnCodeSwitch:
            return "zh_en_code_switch · 中英混说"
        case .vadCutoff:
            return "vad_cutoff · 起止截断"
        case .selfCorrectionMissed:
            return "self_correction_missed · 改口未修"
        case .polishOverEdit:
            return "polish_over_edit · 过度改写"
        case .hallucination:
            return "hallucination · 幻觉"
        case .micNoiseGain:
            return "mic_noise_gain · 底噪增益"
        case .accentWhisper:
            return "accent_whisper · 口音轻声"
        case .punctuationItn:
            return "punctuation_itn · 标点数字"
        case .wrongToneProfile:
            return "wrong_tone_profile · 场景语调"
        }
    }
}

/// Request payload for saving a non-secure dictation feedback case via `vf_eval_save_feedback_case_json`.
public struct VoxSaveEvalCaseRequest: Sendable, Codable, Equatable {
    public var evalSetDir: String?
    public var caseID: String?
    public var isSecureField: Bool
    public var includeAppContext: Bool
    public var dspPcm16k: [Float]
    public var dspAudioPath: String?
    public var rawMicPcm16k: [Float]?
    public var rawMicAudioPath: String?
    public var rawTranscript: String
    public var polishedOutput: String
    public var expectedExact: String
    public var errorTags: [VoxFeedbackErrorTag]
    public var notes: String
    public var lang: String
    public var contextProfile: VoxEvalContextProfile
    public var appName: String
    public var appID: String
    public var windowTitle: String
    public var cursorBefore: String
    public var cursorAfter: String
    public var selectedText: String?
    public var screenContext: String?
    public var hotwords: [String]
    public var asrModelID: String
    public var slmModelID: String?
    public var asrLatencyMs: Double?
    public var polishLatencyMs: Double?

    private enum CodingKeys: String, CodingKey {
        case evalSetDir = "eval_set_dir"
        case caseID = "case_id"
        case isSecureField = "is_secure_field"
        case includeAppContext = "include_app_context"
        case dspPcm16k = "dsp_pcm_16k"
        case dspAudioPath = "dsp_audio_path"
        case rawMicPcm16k = "raw_mic_pcm_16k"
        case rawMicAudioPath = "raw_mic_audio_path"
        case rawTranscript = "raw_transcript"
        case polishedOutput = "polished_output"
        case expectedExact = "expected_exact"
        case errorTags = "error_tags"
        case notes
        case lang
        case contextProfile = "context_profile"
        case appName = "app_name"
        case appID = "app_id"
        case windowTitle = "window_title"
        case cursorBefore = "cursor_before"
        case cursorAfter = "cursor_after"
        case selectedText = "selected_text"
        case screenContext = "screen_context"
        case hotwords
        case asrModelID = "asr_model_id"
        case slmModelID = "slm_model_id"
        case asrLatencyMs = "asr_latency_ms"
        case polishLatencyMs = "polish_latency_ms"
    }

    public init(
        evalSetDir: String? = nil,
        caseID: String? = nil,
        isSecureField: Bool,
        includeAppContext: Bool,
        dspPcm16k: [Float] = [],
        dspAudioPath: String? = nil,
        rawMicPcm16k: [Float]? = nil,
        rawMicAudioPath: String? = nil,
        rawTranscript: String,
        polishedOutput: String,
        expectedExact: String,
        errorTags: [VoxFeedbackErrorTag] = [],
        notes: String = "",
        lang: String = Locale.current.identifier,
        contextProfile: VoxEvalContextProfile = .proseDocument,
        appName: String = "",
        appID: String = "",
        windowTitle: String = "",
        cursorBefore: String = "",
        cursorAfter: String = "",
        selectedText: String? = nil,
        screenContext: String? = nil,
        hotwords: [String] = [],
        asrModelID: String = "",
        slmModelID: String? = nil,
        asrLatencyMs: Double? = nil,
        polishLatencyMs: Double? = nil
    ) {
        self.evalSetDir = evalSetDir
        self.caseID = caseID
        self.isSecureField = isSecureField
        self.includeAppContext = includeAppContext
        self.dspPcm16k = dspPcm16k
        self.dspAudioPath = dspAudioPath
        self.rawMicPcm16k = rawMicPcm16k
        self.rawMicAudioPath = rawMicAudioPath
        self.rawTranscript = rawTranscript
        self.polishedOutput = polishedOutput
        self.expectedExact = expectedExact
        self.errorTags = errorTags
        self.notes = notes
        self.lang = lang
        self.contextProfile = contextProfile
        self.appName = appName
        self.appID = appID
        self.windowTitle = windowTitle
        self.cursorBefore = cursorBefore
        self.cursorAfter = cursorAfter
        self.selectedText = selectedText
        self.screenContext = screenContext
        self.hotwords = hotwords
        self.asrModelID = asrModelID
        self.slmModelID = slmModelID
        self.asrLatencyMs = asrLatencyMs
        self.polishLatencyMs = polishLatencyMs
    }
}

/// Sanitized on-disk `case.json` stored inside `<eval_set_dir>/user_cases/<case_id>/case.json`.
public struct VoxSavedEvalCaseMetadata: Sendable, Codable, Equatable, Identifiable {
    public var id: String { caseID }
    public let schemaVersion: UInt32
    public let caseID: String
    public let createdUnixMs: UInt64
    public let isSecureField: Bool
    public let includeAppContext: Bool
    public let dspAudioFile: String
    public let dspAudioSha256: String
    public let rawMicAudioFile: String?
    public let rawMicAudioSha256: String?
    public let durationMs: UInt64
    public let lang: String
    public let contextProfile: VoxEvalContextProfile
    public let appName: String
    public let appID: String
    public let windowTitle: String
    public let cursorBefore: String
    public let cursorAfter: String
    public let selectedText: String?
    public let screenContext: String?
    public let hotwords: [String]
    public let rawTranscript: String
    public let polishedOutput: String
    public let expectedExact: String
    public let errorTags: [VoxFeedbackErrorTag]
    public let notes: String
    public let asrModelID: String
    public let slmModelID: String?
    public let asrLatencyMs: Double?
    public let polishLatencyMs: Double?

    private enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case caseID = "case_id"
        case createdUnixMs = "created_unix_ms"
        case isSecureField = "is_secure_field"
        case includeAppContext = "include_app_context"
        case dspAudioFile = "dsp_audio_file"
        case dspAudioSha256 = "dsp_audio_sha256"
        case rawMicAudioFile = "raw_mic_audio_file"
        case rawMicAudioSha256 = "raw_mic_audio_sha256"
        case durationMs = "duration_ms"
        case lang
        case contextProfile = "context_profile"
        case appName = "app_name"
        case appID = "app_id"
        case windowTitle = "window_title"
        case cursorBefore = "cursor_before"
        case cursorAfter = "cursor_after"
        case selectedText = "selected_text"
        case screenContext = "screen_context"
        case hotwords
        case rawTranscript = "raw_transcript"
        case polishedOutput = "polished_output"
        case expectedExact = "expected_exact"
        case errorTags = "error_tags"
        case notes
        case asrModelID = "asr_model_id"
        case slmModelID = "slm_model_id"
        case asrLatencyMs = "asr_latency_ms"
        case polishLatencyMs = "polish_latency_ms"
    }
}

/// Receipt returned by `vf_eval_save_feedback_case_json`.
public struct VoxSavedEvalCaseReceipt: Sendable, Codable, Equatable {
    public let caseID: String
    public let caseDir: String
    public let dspAudioPath: String
    public let rawMicAudioPath: String?
    public let caseJsonPath: String
    public let manifestPath: String
    public let metadata: VoxSavedEvalCaseMetadata

    private enum CodingKeys: String, CodingKey {
        case caseID = "case_id"
        case caseDir = "case_dir"
        case dspAudioPath = "dsp_audio_path"
        case rawMicAudioPath = "raw_mic_audio_path"
        case caseJsonPath = "case_json_path"
        case manifestPath = "manifest_path"
        case metadata
    }
}

/// Receipt returned by `vf_eval_upload_hf_case_json`.
public struct VoxHfUploadReceipt: Sendable, Codable, Equatable {
    public let repoID: String
    public let caseID: String
    public let remotePath: String
    public let datasetURL: String

    private enum CodingKeys: String, CodingKey {
        case repoID = "repo_id"
        case caseID = "case_id"
        case remotePath = "remote_path"
        case datasetURL = "dataset_url"
    }
}

private struct SavedCasesListEnvelope: Decodable {
    let cases: [VoxSavedEvalCaseMetadata]
}

private final class EvalHostBridgeTrampolineContext {
    let runner: CoreMLANERunner
    private let lock = NSLock()
    private var cachedOverflow: (key: String, text: String, latencyMs: Double)?
    private var lastFailureDetail: String?

    init(runner: CoreMLANERunner) {
        self.runner = runner
    }

    func recordFailure(_ detail: String) {
        lock.lock()
        lastFailureDetail = detail
        lock.unlock()
    }

    func takeLastFailure() -> String? {
        lock.lock()
        defer { lock.unlock() }
        let msg = lastFailureDetail
        lastFailureDetail = nil
        return msg
    }

    func takeCachedOverflow(forKey key: String) -> (text: String, latencyMs: Double)? {
        lock.lock()
        defer { lock.unlock() }
        guard let cached = cachedOverflow, cached.key == key else {
            return nil
        }
        cachedOverflow = nil
        return (cached.text, cached.latencyMs)
    }

    func storeCachedOverflow(key: String, text: String, latencyMs: Double) {
        lock.lock()
        cachedOverflow = (key: key, text: text, latencyMs: latencyMs)
        lock.unlock()
    }
}

/// Type-safe Swift 6 boundary over `vf_eval_*` C99 FFI symbols and `VfEvalHostBridgeVTable`.
public enum VoxEvalBridge {
    /// Loads `<state_dir>/debug_workbench.json` (returning default Magpie config when absent).
    public static func loadWorkbenchConfig(
        stateDirectory: URL? = nil
    ) throws -> VoxDebugWorkbenchConfig {
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 4_096) { outPtr, outCap, outRequired in
            withOptionalCString(stateDirectory?.path) { dirPtr in
                vf_eval_load_workbench_config_json(dirPtr, outPtr, outCap, outRequired)
            }
        }
        return try JSONDecoder().decode(VoxDebugWorkbenchConfig.self, from: Data(jsonString.utf8))
    }

    /// Atomically saves `VoxDebugWorkbenchConfig` with `0600` permissions to `<state_dir>/debug_workbench.json`.
    public static func saveWorkbenchConfig(
        _ config: VoxDebugWorkbenchConfig,
        stateDirectory: URL? = nil
    ) throws {
        let payload = try JSONEncoder().encode(config)
        let rc: Int32 = withOptionalCString(stateDirectory?.path) { dirPtr in
            payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_eval_save_workbench_config_json(dirPtr, ptr, rawBuf.count)
            }
        }
        try VoxCoreSession.checkFFIStatus(rc)
    }

    /// Probes `GET /api/hello`, `GET /v1/models?kind=transcription`, and `GET /v1/models` on a Magpie gateway.
    public static func discoverMagpieModels(
        config: VoxMagpieGatewayConfig
    ) throws -> VoxMagpieDiscoveryReport {
        let payload = try JSONEncoder().encode(config)
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 16_384) { outPtr, outCap, outRequired in
            payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_eval_discover_magpie_json(ptr, rawBuf.count, outPtr, outCap, outRequired)
            }
        }
        return try JSONDecoder().decode(VoxMagpieDiscoveryReport.self, from: Data(jsonString.utf8))
    }

    /// Evaluates a single utterance across an `(ASR x Polish)` matrix, bridging CoreML ANE and Apple Speech via `VfEvalHostBridgeVTable`.
    public static func runUtteranceMatrix(
        _ request: VoxUtteranceEvalRequest,
        aneRunner: CoreMLANERunner?
    ) throws -> VoxUtteranceEvalReport {
        let payload = try JSONEncoder().encode(request)
        let jsonString = try withHostBridgeVTable(aneRunner: aneRunner) { vtablePtr, ctxBox in
            do {
                return try callDynamicUTF8FFI(initialCapacity: 32_768) { outPtr, outCap, outRequired in
                    payload.withUnsafeBytes { rawBuf in
                        let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                        return vf_eval_run_utterance_json(
                            ptr,
                            rawBuf.count,
                            vtablePtr,
                            outPtr,
                            outCap,
                            outRequired
                        )
                    }
                }
            } catch let ffiErr as VoxCoreFFIError {
                if let hostDetail = ctxBox?.takeLastFailure(), !hostDetail.isEmpty {
                    throw VoxCoreFFIError(rawCode: ffiErr.rawCode, detail: "\(ffiErr.detail) (\(hostDetail))")
                }
                throw ffiErr
            }
        }
        return try JSONDecoder().decode(VoxUtteranceEvalReport.self, from: Data(jsonString.utf8))
    }

    /// Evaluates a multi-clip dataset across `(ASR x Polish)` and produces a `VoxCorpusEvalReport` + `VoxParetoBenchmarkChart`.
    public static func runCorpusMatrix(
        _ request: VoxCorpusEvalRequest,
        aneRunner: CoreMLANERunner?
    ) throws -> VoxCorpusEvalReport {
        let payload = try JSONEncoder().encode(request)
        let jsonString = try withHostBridgeVTable(aneRunner: aneRunner) { vtablePtr, ctxBox in
            do {
                return try callDynamicUTF8FFI(initialCapacity: 65_536) { outPtr, outCap, outRequired in
                    payload.withUnsafeBytes { rawBuf in
                        let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                        return vf_eval_run_corpus_json(
                            ptr,
                            rawBuf.count,
                            vtablePtr,
                            outPtr,
                            outCap,
                            outRequired
                        )
                    }
                }
            } catch let ffiErr as VoxCoreFFIError {
                if let hostDetail = ctxBox?.takeLastFailure(), !hostDetail.isEmpty {
                    throw VoxCoreFFIError(rawCode: ffiErr.rawCode, detail: "\(ffiErr.detail) (\(hostDetail))")
                }
                throw ffiErr
            }
        }
        return try JSONDecoder().decode(VoxCorpusEvalReport.self, from: Data(jsonString.utf8))
    }

    /// Recomputes `CER`, `WER`, mixed CJK-Latin `MER`, and `Zero-Edit` in `< 0.1 ms` for live ground-truth editing.
    public static func scoreText(
        _ request: VoxScoreTextRequest
    ) throws -> VoxUtteranceEvalMetrics {
        let payload = try JSONEncoder().encode(request)
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 2_048) { outPtr, outCap, outRequired in
            payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_eval_score_text_json(ptr, rawBuf.count, outPtr, outCap, outRequired)
            }
        }
        return try JSONDecoder().decode(VoxUtteranceEvalMetrics.self, from: Data(jsonString.utf8))
    }

    /// Renders `VoxParetoBenchmarkChart` as standalone `.svg` (`asInteractiveHTML == false`) or self-contained interactive `.html` (`asInteractiveHTML == true`).
    public static func renderParetoChart(
        _ chart: VoxParetoBenchmarkChart,
        metric: VoxChartYMetric = .accuracy,
        asInteractiveHTML: Bool
    ) throws -> String {
        let payload = try JSONEncoder().encode(chart)
        return try callDynamicUTF8FFI(initialCapacity: 65_536) { outPtr, outCap, outRequired in
            payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_eval_render_pareto_chart(
                    ptr,
                    rawBuf.count,
                    metric.rawValue,
                    asInteractiveHTML,
                    outPtr,
                    outCap,
                    outRequired
                )
            }
        }
    }

    /// Saves a non-secure dictation feedback case (`dsp_in_16k.flac` + `case.json` + `manifest.jsonl`) via `vf_eval_save_feedback_case_json`.
    public static func saveFeedbackCase(
        _ request: VoxSaveEvalCaseRequest
    ) throws -> VoxSavedEvalCaseReceipt {
        let payload = try JSONEncoder().encode(request)
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 8_192) { outPtr, outCap, outRequired in
            payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_eval_save_feedback_case_json(ptr, rawBuf.count, outPtr, outCap, outRequired)
            }
        }
        return try JSONDecoder().decode(VoxSavedEvalCaseReceipt.self, from: Data(jsonString.utf8))
    }

    /// Uploads a saved local feedback case directory to a private HuggingFace Dataset repo via `hf` CLI (`vf_eval_upload_hf_case_json`).
    public static func uploadFeedbackCaseToHuggingFace(
        caseDirectory: URL,
        repoOverride: String? = nil
    ) throws -> VoxHfUploadReceipt {
        let cleanRepo = repoOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let nonEmptyRepo = (cleanRepo?.isEmpty == false) ? cleanRepo : nil
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 4_096) { outPtr, outCap, outRequired in
            caseDirectory.path.withCString { caseDirPtr in
                withOptionalCString(nonEmptyRepo) { repoPtr in
                    vf_eval_upload_hf_case_json(caseDirPtr, repoPtr, outPtr, outCap, outRequired)
                }
            }
        }
        return try JSONDecoder().decode(VoxHfUploadReceipt.self, from: Data(jsonString.utf8))
    }

    /// Lists all saved non-secure user feedback cases in `<eval_set_dir>/user_cases/`.
    public static func listSavedFeedbackCases(
        evalSetDirectory: URL? = nil
    ) throws -> [VoxSavedEvalCaseMetadata] {
        let jsonString = try callDynamicUTF8FFI(initialCapacity: 16_384) { outPtr, outCap, outRequired in
            withOptionalCString(evalSetDirectory?.path) { dirPtr in
                vf_eval_list_cases_json(dirPtr, outPtr, outCap, outRequired)
            }
        }
        let decoded = try JSONDecoder().decode(SavedCasesListEnvelope.self, from: Data(jsonString.utf8))
        return decoded.cases
    }

    private static func callDynamicUTF8FFI(
        initialCapacity: Int,
        invoke: (_ outPtr: UnsafeMutablePointer<CChar>?, _ outCap: Int, _ outRequired: UnsafeMutablePointer<Int>) -> Int32
    ) throws -> String {
        var capacity = max(64, initialCapacity)
        var buffer = [CChar](repeating: 0, count: capacity)
        var requiredLen: Int = 0

        var rc: Int32 = buffer.withUnsafeMutableBufferPointer { slice in
            invoke(slice.baseAddress, slice.count, &requiredLen)
        }

        if rc == VoxFFIStatus.bufferTooSmall.rawValue && requiredLen > 0 {
            vf_clear_last_error()
            capacity = requiredLen + 2
            buffer = [CChar](repeating: 0, count: capacity)
            requiredLen = 0
            rc = buffer.withUnsafeMutableBufferPointer { slice in
                invoke(slice.baseAddress, slice.count, &requiredLen)
            }
        }

        try VoxCoreSession.checkFFIStatus(rc)
        let safeCount = min(requiredLen, buffer.count)
        guard safeCount > 0 else { return "" }
        let bytes = buffer.prefix(safeCount).map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func withOptionalCString<T>(
        _ value: String?,
        _ body: (UnsafePointer<CChar>?) -> T
    ) -> T {
        guard let value, !value.isEmpty else {
            return body(nil)
        }
        return value.withCString(body)
    }

    private static func decodeUTF8Slice(_ ptr: UnsafePointer<CChar>?, length: Int) -> String {
        guard let ptr, length > 0 else { return "" }
        let rawPtr = UnsafeRawPointer(ptr).assumingMemoryBound(to: UInt8.self)
        let buffer = UnsafeBufferPointer(start: rawPtr, count: length)
        let trimmedCount = (buffer.last == 0) ? (length - 1) : length
        guard trimmedCount > 0 else { return "" }
        return String(decoding: buffer.prefix(trimmedCount), as: UTF8.self)
    }

    private static func writeCallbackOutput(
        key: String,
        text: String,
        latencyMs: Double,
        context: EvalHostBridgeTrampolineContext,
        outBuffer: UnsafeMutablePointer<CChar>?,
        outCapacity: Int,
        outWritten: UnsafeMutablePointer<Int>?,
        outLatencyMs: UnsafeMutablePointer<Double>?
    ) -> Int32 {
        let utf8 = Array(text.utf8)
        outWritten?.pointee = utf8.count
        outLatencyMs?.pointee = latencyMs
        if utf8.isEmpty {
            if let outBuffer, outCapacity > 0 {
                outBuffer[0] = 0
            }
            return VoxFFIStatus.ok.rawValue
        }
        guard let outBuffer, outCapacity > utf8.count else {
            context.storeCachedOverflow(key: key, text: text, latencyMs: latencyMs)
            return VoxFFIStatus.bufferTooSmall.rawValue
        }
        for (idx, byte) in utf8.enumerated() {
            outBuffer[idx] = CChar(bitPattern: byte)
        }
        outBuffer[utf8.count] = 0
        return VoxFFIStatus.ok.rawValue
    }

    private static func withHostBridgeVTable<T>(
        aneRunner: CoreMLANERunner?,
        _ body: (UnsafePointer<VfEvalHostBridgeVTable>?, EvalHostBridgeTrampolineContext?) throws -> T
    ) throws -> T {
        guard let aneRunner else {
            return try body(nil, nil)
        }
        let contextBox = EvalHostBridgeTrampolineContext(runner: aneRunner)
        return try withExtendedLifetime(contextBox) {
            let opaqueUser = Unmanaged.passUnretained(contextBox).toOpaque()
            var vtable = VfEvalHostBridgeVTable(
                user_data: opaqueUser,
                transcribe_asr: { userData, asrTag, pcmPtr, sampleCount, hwPtr, hwLen, outBuf, outCap, outWritten, outLatency in
                    guard let userData else {
                        return VoxFFIStatus.invalidValue.rawValue
                    }
                    let ctx = Unmanaged<EvalHostBridgeTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                    let firstSampleBits: UInt32 = (pcmPtr != nil && sampleCount > 0) ? pcmPtr![0].bitPattern : 0
                    let cacheKey = "asr:\(asrTag):\(sampleCount):\(firstSampleBits)"
                    if let cached = ctx.takeCachedOverflow(forKey: cacheKey) {
                        return VoxEvalBridge.writeCallbackOutput(
                            key: cacheKey,
                            text: cached.text,
                            latencyMs: cached.latencyMs,
                            context: ctx,
                            outBuffer: outBuf,
                            outCapacity: outCap,
                            outWritten: outWritten,
                            outLatencyMs: outLatency
                        )
                    }
                    let samples: [Float]
                    if let pcmPtr, sampleCount > 0 {
                        samples = Array(UnsafeBufferPointer(start: pcmPtr, count: sampleCount))
                    } else {
                        samples = []
                    }
                    let hotwordsJSON = VoxEvalBridge.decodeUTF8Slice(hwPtr, length: hwLen)
                    switch ctx.runner.evaluateHostASRForEval(
                        samples16k: samples,
                        asrModelTag: asrTag,
                        hotwordsJSON: hotwordsJSON
                    ) {
                    case .success(let output):
                        return VoxEvalBridge.writeCallbackOutput(
                            key: cacheKey,
                            text: output.transcript,
                            latencyMs: output.latencyMs,
                            context: ctx,
                            outBuffer: outBuf,
                            outCapacity: outCap,
                            outWritten: outWritten,
                            outLatencyMs: outLatency
                        )
                    case .failure(let error):
                        ctx.recordFailure(error.localizedDescription)
                        return VoxFFIStatus.modelLoad.rawValue
                    }
                },
                polish_slm: { userData, backendTag, rawPtr, rawLen, profileTag, selPtr, selLen, outBuf, outCap, outWritten, outLatency in
                    guard let userData else {
                        return VoxFFIStatus.invalidValue.rawValue
                    }
                    let ctx = Unmanaged<EvalHostBridgeTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                    let rawText = VoxEvalBridge.decodeUTF8Slice(rawPtr, length: rawLen)
                    let selectedText = VoxEvalBridge.decodeUTF8Slice(selPtr, length: selLen)
                    let cacheKey = "slm:\(backendTag):\(profileTag):\(rawText.hashValue):\(selectedText.hashValue)"
                    if let cached = ctx.takeCachedOverflow(forKey: cacheKey) {
                        return VoxEvalBridge.writeCallbackOutput(
                            key: cacheKey,
                            text: cached.text,
                            latencyMs: cached.latencyMs,
                            context: ctx,
                            outBuffer: outBuf,
                            outCapacity: outCap,
                            outWritten: outWritten,
                            outLatencyMs: outLatency
                        )
                    }
                    switch ctx.runner.evaluateHostSLMForEval(
                        rawText: rawText,
                        qwenBackendTag: backendTag,
                        profileTag: profileTag,
                        selectedText: selectedText
                    ) {
                    case .success(let output):
                        return VoxEvalBridge.writeCallbackOutput(
                            key: cacheKey,
                            text: output.polishedText,
                            latencyMs: output.latencyMs,
                            context: ctx,
                            outBuffer: outBuf,
                            outCapacity: outCap,
                            outWritten: outWritten,
                            outLatencyMs: outLatency
                        )
                    case .failure(let error):
                        ctx.recordFailure(error.localizedDescription)
                        return VoxFFIStatus.modelLoad.rawValue
                    }
                }
            )
            return try withUnsafePointer(to: &vtable) { ptr in
                try body(ptr, contextBox)
            }
        }
    }
}
