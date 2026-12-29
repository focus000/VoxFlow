import Accelerate
import CoreML
import Foundation
import os

/// Generation output and timing telemetry from `CoreMLQwenANEEngine`.
public struct QwenANEGenerationResult: Sendable, Equatable {
    public let text: String
    public let promptTokens: Int
    public let generatedTokens: Int
    public let prefillMicros: UInt64
    public let decodeMicros: UInt64

    public init(
        text: String,
        promptTokens: Int,
        generatedTokens: Int,
        prefillMicros: UInt64,
        decodeMicros: UInt64
    ) {
        self.text = text
        self.promptTokens = promptTokens
        self.generatedTokens = generatedTokens
        self.prefillMicros = prefillMicros
        self.decodeMicros = decodeMicros
    }
}

/// Pure-Swift GPT-2 / Qwen3 Byte-Level BPE tokenizer loading `vocab.json` and `merges.txt`.
public final class QwenBPETokenizer: Sendable {
    public static let endOfTextID: Int32 = 151_643
    public static let imStartID: Int32 = 151_644
    public static let imEndID: Int32 = 151_645
    public static let thinkID: Int32 = 151_667
    public static let thinkEndID: Int32 = 151_668

    private static let orderedSpecialTokens: [(String, Int32)] = [
        ("<|endoftext|>", 151_643),
        ("<|im_start|>", 151_644),
        ("<|im_end|>", 151_645),
        ("<|object_ref_start|>", 151_646),
        ("<|object_ref_end|>", 151_647),
        ("<|box_start|>", 151_648),
        ("<|box_end|>", 151_649),
        ("<|quad_start|>", 151_650),
        ("<|quad_end|>", 151_651),
        ("<|vision_start|>", 151_652),
        ("<|vision_end|>", 151_653),
        ("<|vision_pad|>", 151_654),
        ("<|image_pad|>", 151_655),
        ("<|video_pad|>", 151_656),
        ("<tool_call>", 151_657),
        ("</tool_call>", 151_658),
        ("<|fim_prefix|>", 151_659),
        ("<|fim_middle|>", 151_660),
        ("<|fim_suffix|>", 151_661),
        ("<|fim_pad|>", 151_662),
        ("<|repo_name|>", 151_663),
        ("<|file_sep|>", 151_664),
        ("<tool_response>", 151_665),
        ("</tool_response>", 151_666),
        ("<think>", 151_667),
        ("</think>", 151_668)
    ]

    private let idToToken: [String]
    private let tokenToID: [String: Int32]
    private let mergeRanks: [String: Int]
    private let specialIDSet: Set<Int32>
    private let byteEncoder: [UnicodeScalar]
    private let byteDecoder: [UInt32: UInt8]
    private let bpeCache = OSAllocatedUnfairLock(initialState: [String: [String]]())

    public init(directory: URL) throws {
        let vocabURL = directory.appendingPathComponent("vocab.json", isDirectory: false)
        let mergesURL = directory.appendingPathComponent("merges.txt", isDirectory: false)

        let vocabData = try Data(contentsOf: vocabURL)
        guard let rawDict = try JSONSerialization.jsonObject(with: vocabData) as? [String: Int],
              !rawDict.isEmpty
        else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -10,
                userInfo: [NSLocalizedDescriptionKey: "Invalid Qwen3 vocab.json dictionary"]
            )
        }

        var maxID = rawDict.values.max() ?? 0
        for (_, spID) in Self.orderedSpecialTokens {
            maxID = max(maxID, Int(spID))
        }

        var idArr = [String](repeating: "", count: maxID + 1)
        var tokMap = [String: Int32](minimumCapacity: maxID + 32)
        for (tok, idx) in rawDict where idx >= 0 && idx < idArr.count {
            idArr[idx] = tok
            tokMap[tok] = Int32(idx)
        }

        var spSet = Set<Int32>()
        for (spTok, spID) in Self.orderedSpecialTokens {
            let idx = Int(spID)
            if idx < idArr.count {
                idArr[idx] = spTok
            }
            tokMap[spTok] = spID
            spSet.insert(spID)
        }

        let mergesText = try String(contentsOf: mergesURL, encoding: .utf8)
        var ranks = [String: Int](minimumCapacity: 160_000)
        var rank = 0
        mergesText.enumerateLines { line, _ in
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { return }
            let parts = trimmed.split(maxSplits: 1, omittingEmptySubsequences: true) {
                $0 == " " || $0 == "\t"
            }
            guard parts.count == 2 else { return }
            let key = "\(parts[0])\t\(parts[1])"
            if ranks[key] == nil {
                ranks[key] = rank
                rank += 1
            }
        }

        var enc = [UnicodeScalar](repeating: UnicodeScalar(0)!, count: 256)
        var dec = [UInt32: UInt8](minimumCapacity: 256)
        var extra: UInt32 = 0
        for b in 0..<256 {
            let printable = (b >= 33 && b <= 126) || (b >= 161 && b <= 172) || (b >= 174 && b <= 255)
            let cp: UInt32
            if printable {
                cp = UInt32(b)
            } else {
                cp = 256 + extra
                extra += 1
            }
            enc[b] = UnicodeScalar(cp)!
            dec[cp] = UInt8(b)
        }

        self.idToToken = idArr
        self.tokenToID = tokMap
        self.mergeRanks = ranks
        self.specialIDSet = spSet
        self.byteEncoder = enc
        self.byteDecoder = dec
    }

    public func isEOS(_ tokenID: Int32) -> Bool {
        tokenID == Self.imEndID || tokenID == Self.endOfTextID
    }

    public func encode(_ text: String) -> [Int32] {
        guard !text.isEmpty else { return [] }
        var out: [Int32] = []
        out.reserveCapacity(text.utf8.count / 2 + 8)

        let utf8 = Array(text.utf8)
        let specialUTF8: [([UInt8], Int32)] = Self.orderedSpecialTokens.map { (Array($0.0.utf8), $0.1) }
        var plainStart = 0
        var i = 0

        func flushPlain(upTo end: Int) {
            guard end > plainStart else { return }
            let seg = String(decoding: utf8[plainStart..<end], as: UTF8.self)
            encodePlainSegment(seg, into: &out)
        }

        while i < utf8.count {
            var matchedID: Int32?
            var matchedLen = 0
            if utf8[i] == UInt8(ascii: "<") {
                for (spBytes, spID) in specialUTF8 where spBytes.count > matchedLen && i + spBytes.count <= utf8.count {
                    if utf8[i..<(i + spBytes.count)].elementsEqual(spBytes) {
                        matchedID = spID
                        matchedLen = spBytes.count
                    }
                }
            }
            if let spID = matchedID {
                flushPlain(upTo: i)
                out.append(spID)
                i += matchedLen
                plainStart = i
            } else {
                i += 1
            }
        }
        flushPlain(upTo: utf8.count)
        return out
    }

    public func decode(_ tokenIDs: [Int32]) -> String {
        guard !tokenIDs.isEmpty else { return "" }
        var rawBytes: [UInt8] = []
        rawBytes.reserveCapacity(tokenIDs.count * 4)

        for id in tokenIDs {
            guard id >= 0, Int(id) < idToToken.count, !specialIDSet.contains(id) else {
                continue
            }
            let piece = idToToken[Int(id)]
            for scalar in piece.unicodeScalars {
                if let b = byteDecoder[scalar.value] {
                    rawBytes.append(b)
                }
            }
        }
        return String(decoding: rawBytes, as: UTF8.self)
    }

    private func encodePlainSegment(_ text: String, into out: inout [Int32]) {
        let chunks = Self.pretokenizeChunks(text)
        for chunk in chunks {
            let encoded = byteEncode(chunk)
            let pieces = bpeCached(encoded)
            for p in pieces {
                if let id = tokenToID[p] {
                    out.append(id)
                } else {
                    for scalar in p.unicodeScalars {
                        if let subID = tokenToID[String(scalar)] {
                            out.append(subID)
                        }
                    }
                }
            }
        }
    }

    private func byteEncode(_ chunk: String) -> String {
        var scalars = String.UnicodeScalarView()
        scalars.reserveCapacity(chunk.utf8.count)
        for b in chunk.utf8 {
            scalars.append(byteEncoder[Int(b)])
        }
        return String(scalars)
    }

    private func bpeCached(_ piece: String) -> [String] {
        if let hit = bpeCache.withLock({ $0[piece] }) {
            return hit
        }

        let computed = runBPE(piece)
        bpeCache.withLock { cache in
            if cache.count > 16_384 {
                cache.removeAll(keepingCapacity: true)
            }
            cache[piece] = computed
        }
        return computed
    }

    private func runBPE(_ piece: String) -> [String] {
        var symbols = piece.unicodeScalars.map { String($0) }
        if symbols.count <= 1 {
            return symbols
        }
        while symbols.count > 1 {
            var bestRank = Int.max
            var bestIdx = -1
            for idx in 0..<(symbols.count - 1) {
                let key = "\(symbols[idx])\t\(symbols[idx + 1])"
                if let r = mergeRanks[key], r < bestRank {
                    bestRank = r
                    bestIdx = idx
                }
            }
            if bestIdx < 0 {
                break
            }
            let merged = symbols[bestIdx] + symbols[bestIdx + 1]
            var next: [String] = []
            next.reserveCapacity(symbols.count - 1)
            var idx = 0
            while idx < symbols.count {
                if idx == bestIdx {
                    next.append(merged)
                    idx += 2
                } else {
                    next.append(symbols[idx])
                    idx += 1
                }
            }
            symbols = next
        }
        return symbols
    }

    private static func pretokenizeChunks(_ text: String) -> [String] {
        let bytes = Array(text.utf8)
        var chunks: [String] = []
        chunks.reserveCapacity(bytes.count / 3 + 4)
        var i = 0
        let n = bytes.count

        func isAlpha(_ b: UInt8) -> Bool {
            (b >= UInt8(ascii: "A") && b <= UInt8(ascii: "Z"))
                || (b >= UInt8(ascii: "a") && b <= UInt8(ascii: "z"))
        }

        while i < n {
            let c = bytes[i]
            if c == UInt8(ascii: "\r") || c == UInt8(ascii: "\n") {
                let start = i
                while i < n && (bytes[i] == UInt8(ascii: "\r") || bytes[i] == UInt8(ascii: "\n")) {
                    i += 1
                }
                chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                continue
            }
            if c >= UInt8(ascii: "0") && c <= UInt8(ascii: "9") {
                chunks.append(String(decoding: bytes[i..<(i + 1)], as: UTF8.self))
                i += 1
                continue
            }
            if c == UInt8(ascii: " ") && i + 1 < n {
                let nxt = bytes[i + 1]
                if isAlpha(nxt) {
                    let start = i
                    i += 2
                    while i < n && isAlpha(bytes[i]) {
                        i += 1
                    }
                    chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                    continue
                }
                if nxt >= 0x80 {
                    let start = i
                    i += 1
                    var scalars = 0
                    while i < n && bytes[i] >= 0x80 && scalars < 8 {
                        let step = utf8SequenceLength(bytes[i])
                        i = min(n, i + step)
                        scalars += 1
                    }
                    chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                    continue
                }
            }
            if isAlpha(c) {
                let start = i
                i += 1
                while i < n && isAlpha(bytes[i]) {
                    i += 1
                }
                chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                continue
            }
            if c == UInt8(ascii: " ") || c == UInt8(ascii: "\t") {
                let start = i
                while i < n && (bytes[i] == UInt8(ascii: " ") || bytes[i] == UInt8(ascii: "\t")) {
                    i += 1
                }
                chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                continue
            }
            if c >= 0x80 {
                let start = i
                var scalars = 0
                while i < n && bytes[i] >= 0x80 && scalars < 8 {
                    let step = utf8SequenceLength(bytes[i])
                    i = min(n, i + step)
                    scalars += 1
                }
                chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                continue
            }
            chunks.append(String(decoding: bytes[i..<(i + 1)], as: UTF8.self))
            i += 1
        }
        return chunks
    }

    private static func utf8SequenceLength(_ lead: UInt8) -> Int {
        if lead < 0x80 { return 1 }
        if (lead >> 5) == 0x6 { return 2 }
        if (lead >> 4) == 0xE { return 3 }
        if (lead >> 3) == 0x1E { return 4 }
        return 1
    }
}

/// Stateful macOS 15+ Apple Neural Engine runner for `anemll-Qwen-Qwen3-0.6B-ctx512_0.3.4` (`LUT6` multifunction `prefill` + `infer` with frozen 64-token `MLState` system-prompt snapshots).
@available(macOS 15.0, *)
public final class CoreMLQwenANEEngine: @unchecked Sendable {
    public static let subdirectoryName = "qwen3-0.6b-ane"
    public static let contextLength = 512
    public static let prefillBatchSize = 64
    public static let hiddenDim = 1_024
    public static let splitLMHeadChunks = 16
    public static let chunkVocabSize = 9_496
    public static let totalVocabSize = 151_936

    public static let requiredRelativeFiles: [String] = [
        "qwen3-0.6b-ane/vocab.json",
        "qwen3-0.6b-ane/merges.txt",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights/weight.bin",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights/weight.bin",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights/weight.bin"
    ]

    private static let fp16ZeroBits: UInt16 = 0x0000
    private static let fp16NegInfBits: UInt16 = 0xFC00

    public let bundleDirectory: URL
    public let tokenizer: QwenBPETokenizer

    private let embedModel: MLModel
    private let prefillModel: MLModel
    private let inferModel: MLModel
    private let lmHeadModel: MLModel
    private let newlineTokenID: Int32

    private let prefillInputIDs64: MLMultiArray
    private let prefillPositionIDs64: MLMultiArray
    private let prefillCausalMask64: MLMultiArray
    private let prefillCurrentPos1: MLMultiArray

    private let inferInputID1: MLMultiArray
    private let inferPositionID1: MLMultiArray
    private let inferCausalMask1: MLMultiArray
    private let inferCurrentPos1: MLMultiArray

    private let executionLock = NSLock()
    private var fp32ChunkScratch: [Float]
    private var stridedU16Scratch: [UInt16]
    private var frozenProfileStates: [ANEPolishProfile: MLState] = [:]

    /// Verifies that all compiled `.mlmodelc` weights and BPE files for `qwen3-0.6b-ane` exist under `coremlRootDirectory`.
    public static func hasCompleteBundle(at coremlRootDirectory: URL) -> Bool {
        let fm = FileManager.default
        for rel in requiredRelativeFiles {
            let url = coremlRootDirectory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: url.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    public init(coremlRootDirectory: URL, computeUnits: MLComputeUnits = .cpuAndNeuralEngine) throws {
        let qwenDir = coremlRootDirectory.appendingPathComponent(Self.subdirectoryName, isDirectory: true)
        let loadedTokenizer = try QwenBPETokenizer(directory: qwenDir)

        let baseCfg = MLModelConfiguration()
        baseCfg.computeUnits = computeUnits

        let prefillCfg = MLModelConfiguration()
        prefillCfg.computeUnits = computeUnits
        prefillCfg.functionName = "prefill"

        let inferCfg = MLModelConfiguration()
        inferCfg.computeUnits = computeUnits
        inferCfg.functionName = "infer"

        let embedURL = qwenDir.appendingPathComponent("qwen_embeddings.mlmodelc", isDirectory: true)
        let ffnURL = qwenDir.appendingPathComponent("qwen_FFN_PF_lut6_chunk_01of01.mlmodelc", isDirectory: true)
        let lmHeadURL = qwenDir.appendingPathComponent("qwen_lm_head_lut6.mlmodelc", isDirectory: true)

        self.bundleDirectory = qwenDir
        self.tokenizer = loadedTokenizer
        self.embedModel = try MLModel(contentsOf: embedURL, configuration: baseCfg)
        self.prefillModel = try MLModel(contentsOf: ffnURL, configuration: prefillCfg)
        self.inferModel = try MLModel(contentsOf: ffnURL, configuration: inferCfg)
        self.lmHeadModel = try MLModel(contentsOf: lmHeadURL, configuration: baseCfg)
        self.newlineTokenID = loadedTokenizer.encode("\n").first ?? 198

        self.prefillInputIDs64 = try MLMultiArray(shape: [1, 64], dataType: .int32)
        self.prefillPositionIDs64 = try MLMultiArray(shape: [64], dataType: .int32)
        self.prefillCausalMask64 = try MLMultiArray(shape: [1, 1, 64, 512], dataType: .float16)
        self.prefillCurrentPos1 = try MLMultiArray(shape: [1], dataType: .int32)

        self.inferInputID1 = try MLMultiArray(shape: [1, 1], dataType: .int32)
        self.inferPositionID1 = try MLMultiArray(shape: [1], dataType: .int32)
        self.inferCausalMask1 = try MLMultiArray(shape: [1, 1, 1, 512], dataType: .float16)
        self.inferCurrentPos1 = try MLMultiArray(shape: [1], dataType: .int32)

        self.fp32ChunkScratch = [Float](repeating: 0.0, count: Self.chunkVocabSize)
        self.stridedU16Scratch = [UInt16](repeating: 0, count: Self.chunkVocabSize)
    }

    public func evictStates() {
        executionLock.lock()
        defer { executionLock.unlock() }
        frozenProfileStates.removeAll()
    }

    /// Generates non-thinking `Qwen3-0.6B-LUT6` output on the Apple Neural Engine, optionally reusing the frozen 64-token system-prompt `MLState` snapshot per `ANEPolishProfile`.
    public func rewrite(
        rawText: String,
        profile: ANEPolishProfile,
        selectedText: String,
        maxNewTokens: Int = 96,
        budgetMillis: UInt64 = 3_000,
        useFrozenProfileState: Bool = true
    ) throws -> QwenANEGenerationResult {
        executionLock.lock()
        defer { executionLock.unlock() }
        let trimmedRaw = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty else {
            return QwenANEGenerationResult(
                text: "",
                promptTokens: 0,
                generatedTokens: 0,
                prefillMicros: 0,
                decodeMicros: 0
            )
        }

        let startNanos = DispatchTime.now().uptimeNanoseconds
        let systemBlockTokens = makeAligned64SystemTokens(for: profile)
        let userTokens = makeUserTurnTokens(
            rawText: trimmedRaw,
            selectedText: selectedText,
            profile: profile
        )

        let totalPromptTokens = systemBlockTokens.count + userTokens.count
        guard totalPromptTokens >= 2, totalPromptTokens < Self.contextLength - 4 else {
            return QwenANEGenerationResult(
                text: "",
                promptTokens: totalPromptTokens,
                generatedTokens: 0,
                prefillMicros: 0,
                decodeMicros: 0
            )
        }

        let state: MLState
        let prefillStartBatchPos: Int
        let allPromptTokens = systemBlockTokens + userTokens

        if useFrozenProfileState, systemBlockTokens.count == Self.prefillBatchSize {
            if let cachedState = frozenProfileStates[profile] {
                state = cachedState
                prefillStartBatchPos = Self.prefillBatchSize
            } else {
                let freshState = prefillModel.makeState()
                try runPrefillBatch64(
                    tokens: allPromptTokens,
                    batchPos: 0,
                    validEnd: Self.prefillBatchSize,
                    using: freshState
                )
                frozenProfileStates[profile] = freshState
                state = freshState
                prefillStartBatchPos = Self.prefillBatchSize
            }
        } else {
            state = prefillModel.makeState()
            prefillStartBatchPos = 0
        }

        var batchPos = prefillStartBatchPos
        let prefillLimit = totalPromptTokens - 1
        while batchPos < prefillLimit {
            try runPrefillBatch64(
                tokens: allPromptTokens,
                batchPos: batchPos,
                validEnd: totalPromptTokens,
                using: state
            )
            batchPos += Self.prefillBatchSize
        }

        let cappedMaxTokens = max(1, min(maxNewTokens, Self.contextLength - totalPromptTokens - 1))
        var generatedIDs: [Int32] = []
        generatedIDs.reserveCapacity(cappedMaxTokens)
        var visibleIDs: [Int32] = []
        visibleIDs.reserveCapacity(cappedMaxTokens)

        var currentPos = totalPromptTokens - 1
        var currentInputToken = allPromptTokens[currentPos]
        var nextToken = try runSingleInferAndArgmax(
            tokenID: currentInputToken,
            position: currentPos,
            generatedHistory: generatedIDs,
            using: state
        )

        let afterPrefillNanos = DispatchTime.now().uptimeNanoseconds
        let prefillMicros = (afterPrefillNanos - startNanos) / 1_000
        var inThinking = false

        for step in 0..<cappedMaxTokens {
            if tokenizer.isEOS(nextToken) {
                break
            }
            generatedIDs.append(nextToken)

            if nextToken == QwenBPETokenizer.thinkID {
                inThinking = true
            } else if nextToken == QwenBPETokenizer.thinkEndID {
                inThinking = false
            } else if !inThinking {
                visibleIDs.append(nextToken)
            }

            if step + 1 >= cappedMaxTokens || currentPos + 1 >= Self.contextLength - 1 {
                break
            }

            if budgetMillis > 0 {
                let elapsedMs = (DispatchTime.now().uptimeNanoseconds - startNanos) / 1_000_000
                if elapsedMs >= budgetMillis {
                    return QwenANEGenerationResult(
                        text: "",
                        promptTokens: totalPromptTokens,
                        generatedTokens: generatedIDs.count,
                        prefillMicros: prefillMicros,
                        decodeMicros: (elapsedMs * 1_000) - min(elapsedMs * 1_000, prefillMicros)
                    )
                }
            }

            currentPos += 1
            currentInputToken = nextToken
            nextToken = try runSingleInferAndArgmax(
                tokenID: currentInputToken,
                position: currentPos,
                generatedHistory: generatedIDs,
                using: state
            )
        }

        let endNanos = DispatchTime.now().uptimeNanoseconds
        let decodeMicros = (endNanos - afterPrefillNanos) / 1_000
        let decoded = tokenizer.decode(visibleIDs).trimmingCharacters(in: .whitespacesAndNewlines)

        return QwenANEGenerationResult(
            text: decoded,
            promptTokens: totalPromptTokens,
            generatedTokens: generatedIDs.count,
            prefillMicros: prefillMicros,
            decodeMicros: decodeMicros
        )
    }

    private static func systemPromptText(for profile: ANEPolishProfile) -> String {
        switch profile {
        case .proseDocument:
            return "You are a speech dictation cleanup engine. Remove spoken fillers and earlier aborted phrases when the speaker self-corrects mid-sentence. Never answer questions, never translate, and preserve all facts, numbers, names, and Chinese/English words verbatim. Output ONLY cleaned text."
        case .codeIde:
            return "You are a code IDE dictation cleanup engine. Remove fillers and mid-sentence self-corrections while preserving camelCase, snake_case, CLI flags, symbols, numbers, and Chinese/English words verbatim. Never answer questions. Output ONLY cleaned text."
        case .terminalCli:
            return "You are a shell command dictation cleanup engine. Remove fillers and self-corrections while preserving CLI binaries, flags, paths, pipes, hyphens, and casing verbatim. Never add trailing periods. Output ONLY the command."
        case .chatMessaging:
            return "You are a chat dictation cleanup engine. Remove spoken fillers and earlier aborted phrases when the speaker self-corrects mid-sentence. Preserve casual tone, questions, numbers, and Chinese/English words verbatim. Never reply. Output ONLY cleaned text."
        case .email:
            return "You are an email dictation cleanup engine. Remove fillers and mid-sentence self-corrections, punctuate clearly, and preserve all facts, numbers, names, and spoken language verbatim. Never answer questions. Output ONLY cleaned text."
        case .selectedTextCommand:
            return "Transform <selected_text> strictly per <instruction>. Preserve every explicit deadline, date, time, number, and technical term verbatim without softening concrete deadlines into vague words. Output ONLY the transformed text with no greeting, explanation, quotes, or XML tags."
        }
    }

    private func makeAligned64SystemTokens(for profile: ANEPolishProfile) -> [Int32] {
        var base = tokenizer.encode("<|im_start|>system\n\(Self.systemPromptText(for: profile))")
        let suffix: [Int32] = [QwenBPETokenizer.imEndID, newlineTokenID]
        let targetPrefixCount = Self.prefillBatchSize - suffix.count
        if base.count < targetPrefixCount {
            base.append(contentsOf: repeatElement(newlineTokenID, count: targetPrefixCount - base.count))
        } else if base.count > targetPrefixCount {
            base = Array(base.prefix(targetPrefixCount))
        }
        base.append(contentsOf: suffix)
        return base
    }

    private func makeUserTurnTokens(
        rawText: String,
        selectedText: String,
        profile: ANEPolishProfile
    ) -> [Int32] {
        let payload: String
        if profile == .selectedTextCommand {
            payload = "<|im_start|>user\n<selected_text>\n\(selectedText)\n</selected_text>\n<instruction>\n\(rawText)\n</instruction><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n"
        } else {
            payload = "<|im_start|>user\n<transcript>\n\(rawText)\n</transcript><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n"
        }
        return tokenizer.encode(payload)
    }

    private func runPrefillBatch64(
        tokens: [Int32],
        batchPos: Int,
        validEnd: Int,
        using state: MLState
    ) throws {
        let idStride = prefillInputIDs64.strides[1].intValue
        let idPtr = prefillInputIDs64.dataPointer.assumingMemoryBound(to: Int32.self)
        let posStride = prefillPositionIDs64.strides[0].intValue
        let posPtr = prefillPositionIDs64.dataPointer.assumingMemoryBound(to: Int32.self)

        for i in 0..<Self.prefillBatchSize {
            let globalIdx = batchPos + i
            let tok: Int32 = (globalIdx < validEnd && globalIdx < tokens.count) ? tokens[globalIdx] : 0
            idPtr[i * idStride] = tok
            posPtr[i * posStride] = Int32(globalIdx)
        }

        fillPrefillCausalMask(batchPos: batchPos)
        prefillCurrentPos1.dataPointer.assumingMemoryBound(to: Int32.self)[0] = Int32(batchPos)

        let embedProvider = try MLDictionaryFeatureProvider(dictionary: [
            "input_ids": MLFeatureValue(multiArray: prefillInputIDs64)
        ])
        let embedOut = try embedModel.prediction(from: embedProvider)
        guard let hidden = embedOut.featureValue(for: "hidden_states")?.multiArrayValue else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -11,
                userInfo: [NSLocalizedDescriptionKey: "qwen_embeddings prefill returned no hidden_states"]
            )
        }

        let prefillProvider = try MLDictionaryFeatureProvider(dictionary: [
            "hidden_states": MLFeatureValue(multiArray: hidden),
            "position_ids": MLFeatureValue(multiArray: prefillPositionIDs64),
            "causal_mask": MLFeatureValue(multiArray: prefillCausalMask64),
            "current_pos": MLFeatureValue(multiArray: prefillCurrentPos1)
        ])
        _ = try prefillModel.prediction(from: prefillProvider, using: state)
    }

    private func runSingleInferAndArgmax(
        tokenID: Int32,
        position: Int,
        generatedHistory: [Int32],
        using state: MLState
    ) throws -> Int32 {
        inferInputID1.dataPointer.assumingMemoryBound(to: Int32.self)[0] = tokenID
        inferPositionID1.dataPointer.assumingMemoryBound(to: Int32.self)[0] = Int32(position)
        inferCurrentPos1.dataPointer.assumingMemoryBound(to: Int32.self)[0] = Int32(position)
        fillInferCausalMask(position: position)

        let embedProvider = try MLDictionaryFeatureProvider(dictionary: [
            "input_ids": MLFeatureValue(multiArray: inferInputID1)
        ])
        let embedOut = try embedModel.prediction(from: embedProvider)
        guard let embedHidden = embedOut.featureValue(for: "hidden_states")?.multiArrayValue else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -12,
                userInfo: [NSLocalizedDescriptionKey: "qwen_embeddings infer returned no hidden_states"]
            )
        }

        let inferProvider = try MLDictionaryFeatureProvider(dictionary: [
            "hidden_states": MLFeatureValue(multiArray: embedHidden),
            "position_ids": MLFeatureValue(multiArray: inferPositionID1),
            "causal_mask": MLFeatureValue(multiArray: inferCausalMask1),
            "current_pos": MLFeatureValue(multiArray: inferCurrentPos1)
        ])
        let inferOut = try inferModel.prediction(from: inferProvider, using: state)
        guard let ffnHidden = inferOut.featureValue(for: "output_hidden_states")?.multiArrayValue else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -13,
                userInfo: [NSLocalizedDescriptionKey: "qwen_FFN infer returned no output_hidden_states"]
            )
        }

        let lmProvider = try MLDictionaryFeatureProvider(dictionary: [
            "hidden_states": MLFeatureValue(multiArray: ffnHidden)
        ])
        let lmOut = try lmHeadModel.prediction(from: lmProvider)
        return argmaxSplitLMHead(from: lmOut, generatedHistory: generatedHistory)
    }

    private func fillPrefillCausalMask(batchPos: Int) {
        let s2 = prefillCausalMask64.strides[2].intValue
        let s3 = prefillCausalMask64.strides[3].intValue
        let ptr = prefillCausalMask64.dataPointer.assumingMemoryBound(to: UInt16.self)

        for row in 0..<Self.prefillBatchSize {
            let rowBase = row * s2
            let maxAllowedCol = min(Self.contextLength - 1, batchPos + row)
            if s3 == 1 {
                for col in 0...maxAllowedCol {
                    ptr[rowBase + col] = Self.fp16ZeroBits
                }
                if maxAllowedCol + 1 < Self.contextLength {
                    for col in (maxAllowedCol + 1)..<Self.contextLength {
                        ptr[rowBase + col] = Self.fp16NegInfBits
                    }
                }
            } else {
                for col in 0..<Self.contextLength {
                    ptr[rowBase + col * s3] = (col <= maxAllowedCol) ? Self.fp16ZeroBits : Self.fp16NegInfBits
                }
            }
        }
    }

    private func fillInferCausalMask(position: Int) {
        let s3 = inferCausalMask1.strides[3].intValue
        let ptr = inferCausalMask1.dataPointer.assumingMemoryBound(to: UInt16.self)
        let clampedPos = min(Self.contextLength - 1, max(0, position))
        if s3 == 1 {
            for col in 0...clampedPos {
                ptr[col] = Self.fp16ZeroBits
            }
            if clampedPos + 1 < Self.contextLength {
                for col in (clampedPos + 1)..<Self.contextLength {
                    ptr[col] = Self.fp16NegInfBits
                }
            }
        } else {
            for col in 0..<Self.contextLength {
                ptr[col * s3] = (col <= clampedPos) ? Self.fp16ZeroBits : Self.fp16NegInfBits
            }
        }
    }

    private func argmaxSplitLMHead(
        from output: MLFeatureProvider,
        generatedHistory: [Int32]
    ) -> Int32 {
        var cycleBan: [Int32] = []
        let n = generatedHistory.count
        if n >= 2 {
            for cycleLen in 1...min(16, n / 2) where cycleBan.count < 8 {
                var repeated = true
                for k in 0..<cycleLen {
                    if generatedHistory[n - 1 - k] != generatedHistory[n - 1 - cycleLen - k] {
                        repeated = false
                        break
                    }
                }
                if repeated {
                    cycleBan.append(generatedHistory[n - cycleLen])
                }
            }
        }

        var globalBestVal: Float = -.infinity
        var globalBestID: Int32 = 0

        for chunkIdx in 0..<Self.splitLMHeadChunks {
            let key = "logits\(chunkIdx + 1)"
            guard let arr = output.featureValue(for: key)?.multiArrayValue,
                  arr.count >= Self.chunkVocabSize
            else {
                continue
            }
            let baseTokenID = chunkIdx * Self.chunkVocabSize
            let validCount = min(Self.chunkVocabSize, max(0, Self.totalVocabSize - baseTokenID))
            guard validCount > 0 else { break }

            let lastDimIdx = arr.shape.count - 1
            let stride = arr.strides[lastDimIdx].intValue

            switch arr.dataType {
            case .float16:
                let srcU16 = arr.dataPointer.assumingMemoryBound(to: UInt16.self)
                if stride == 1 {
                    fp32ChunkScratch.withUnsafeMutableBufferPointer { dstBuf in
                        guard let dstPtr = dstBuf.baseAddress else { return }
                        var srcImg = vImage_Buffer(
                            data: UnsafeMutableRawPointer(mutating: srcU16),
                            height: 1,
                            width: vImagePixelCount(validCount),
                            rowBytes: validCount * MemoryLayout<UInt16>.size
                        )
                        var dstImg = vImage_Buffer(
                            data: UnsafeMutableRawPointer(dstPtr),
                            height: 1,
                            width: vImagePixelCount(validCount),
                            rowBytes: validCount * MemoryLayout<Float>.size
                        )
                        vImageConvert_Planar16FtoPlanarF(&srcImg, &dstImg, 0)
                    }
                } else {
                    for i in 0..<validCount {
                        stridedU16Scratch[i] = srcU16[i * stride]
                    }
                    stridedU16Scratch.withUnsafeBufferPointer { srcBuf in
                        fp32ChunkScratch.withUnsafeMutableBufferPointer { dstBuf in
                            guard let sPtr = srcBuf.baseAddress, let dPtr = dstBuf.baseAddress else { return }
                            var srcImg = vImage_Buffer(
                                data: UnsafeMutableRawPointer(mutating: sPtr),
                                height: 1,
                                width: vImagePixelCount(validCount),
                                rowBytes: validCount * MemoryLayout<UInt16>.size
                            )
                            var dstImg = vImage_Buffer(
                                data: UnsafeMutableRawPointer(dPtr),
                                height: 1,
                                width: vImagePixelCount(validCount),
                                rowBytes: validCount * MemoryLayout<Float>.size
                            )
                            vImageConvert_Planar16FtoPlanarF(&srcImg, &dstImg, 0)
                        }
                    }
                }
            case .float32:
                let srcF32 = arr.dataPointer.assumingMemoryBound(to: Float.self)
                if stride == 1 {
                    fp32ChunkScratch.withUnsafeMutableBufferPointer { dstBuf in
                        if let dPtr = dstBuf.baseAddress {
                            memcpy(dPtr, srcF32, validCount * MemoryLayout<Float>.size)
                        }
                    }
                } else {
                    for i in 0..<validCount {
                        fp32ChunkScratch[i] = srcF32[i * stride]
                    }
                }
            default:
                for i in 0..<validCount {
                    fp32ChunkScratch[i] = arr[i].floatValue
                }
            }

            for banned in cycleBan {
                let rel = Int(banned) - baseTokenID
                if rel >= 0 && rel < validCount {
                    let v = fp32ChunkScratch[rel]
                    fp32ChunkScratch[rel] = (v < 0.0) ? (v * 2.0) : (v * 0.5)
                }
            }

            var chunkMax: Float = -.infinity
            var chunkIdxWinner: vDSP_Length = 0
            fp32ChunkScratch.withUnsafeBufferPointer { buf in
                if let ptr = buf.baseAddress {
                    vDSP_maxvi(ptr, 1, &chunkMax, &chunkIdxWinner, vDSP_Length(validCount))
                }
            }

            if chunkMax.isFinite && chunkMax > globalBestVal {
                globalBestVal = chunkMax
                globalBestID = Int32(baseTokenID + Int(chunkIdxWinner))
            }
        }

        return globalBestID
    }
}
