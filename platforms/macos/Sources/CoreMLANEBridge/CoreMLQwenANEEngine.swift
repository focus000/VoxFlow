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

    private static func isUnicodeLetterScalar(_ scalar: UnicodeScalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter:
            return true
        default:
            return scalar.properties.isAlphabetic
        }
    }

    private static func decodeLeadingScalar(from bytes: [UInt8], at index: Int) -> (scalar: UnicodeScalar?, length: Int) {
        let n = bytes.count
        guard index < n else { return (nil, 0) }
        let step = min(n - index, utf8SequenceLength(bytes[index]))
        var iter = bytes[index..<(index + step)].makeIterator()
        var utf8Parser = UTF8()
        switch utf8Parser.decode(&iter) {
        case .scalarValue(let scalar):
            return (scalar, step)
        case .emptyInput, .error:
            return (nil, max(1, step))
        }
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
                    let (firstScalar, firstLen) = decodeLeadingScalar(from: bytes, at: i + 1)
                    if let firstScalar, isUnicodeLetterScalar(firstScalar) {
                        let start = i
                        i += 1 + firstLen
                        while i < n && bytes[i] >= 0x80 {
                            let (nextScalar, nextLen) = decodeLeadingScalar(from: bytes, at: i)
                            guard let nextScalar, isUnicodeLetterScalar(nextScalar) else { break }
                            i += nextLen
                        }
                        chunks.append(String(decoding: bytes[start..<i], as: UTF8.self))
                        continue
                    }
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
                let (firstScalar, firstLen) = decodeLeadingScalar(from: bytes, at: i)
                i += max(1, firstLen)
                if let firstScalar, isUnicodeLetterScalar(firstScalar) {
                    while i < n && bytes[i] >= 0x80 {
                        let (nextScalar, nextLen) = decodeLeadingScalar(from: bytes, at: i)
                        guard let nextScalar, isUnicodeLetterScalar(nextScalar) else { break }
                        i += nextLen
                    }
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

/// Model architecture and bundle layout descriptor for multi-chunk CoreML Apple Neural Engine Qwen3 SLMs.
public struct QwenANEModelSpec: Sendable, Equatable, Hashable {
    public let subdirectoryName: String
    public let displayName: String
    public let contextLength: Int
    public let ffnChunkNames: [String]
    public let lmHeadName: String
    public let enableHomophoneCorrection: Bool

    public init(
        subdirectoryName: String,
        displayName: String,
        contextLength: Int,
        ffnChunkNames: [String],
        lmHeadName: String,
        enableHomophoneCorrection: Bool
    ) {
        self.subdirectoryName = subdirectoryName
        self.displayName = displayName
        self.contextLength = contextLength
        self.ffnChunkNames = ffnChunkNames
        self.lmHeadName = lmHeadName
        self.enableHomophoneCorrection = enableHomophoneCorrection
    }

    /// Single-chunk `anemll-Qwen-Qwen3-0.6B-ctx512_0.3.4` (`LUT6`, `ctx512`, conservative disfluency cleanup).
    public static let qwen3_0_6b = QwenANEModelSpec(
        subdirectoryName: "qwen3-0.6b-ane",
        displayName: "CoreML ANE · Qwen3-0.6B-LUT6",
        contextLength: 512,
        ffnChunkNames: ["qwen_FFN_PF_lut6_chunk_01of01.mlmodelc"],
        lmHeadName: "qwen_lm_head_lut6.mlmodelc",
        enableHomophoneCorrection: false
    )

    /// Two-chunk `anemll-Qwen3-4B-ctx1024_0.3.0` (`LUT4` FFN + `LUT8` LM head, `ctx1024`, ASR homophone & technical-term correction).
    public static let qwen3_4b = QwenANEModelSpec(
        subdirectoryName: "qwen3-4b-ane",
        displayName: "CoreML ANE · Qwen3-4B-LUT4",
        contextLength: 1_024,
        ffnChunkNames: [
            "qwen_FFN_PF_lut4_chunk_01of02.mlmodelc",
            "qwen_FFN_PF_lut4_chunk_02of02.mlmodelc"
        ],
        lmHeadName: "qwen_lm_head_lut8.mlmodelc",
        enableHomophoneCorrection: true
    )

    /// Required non-empty files relative to `coremlRootDirectory` for a complete CoreML ANE Qwen3 bundle.
    public var requiredRelativeFiles: [String] {
        var files: [String] = [
            "\(subdirectoryName)/vocab.json",
            "\(subdirectoryName)/merges.txt"
        ]
        let bundles = ["qwen_embeddings.mlmodelc"] + ffnChunkNames + [lmHeadName]
        for bundle in bundles {
            files.append("\(subdirectoryName)/\(bundle)/coremldata.bin")
            files.append("\(subdirectoryName)/\(bundle)/model.mil")
            files.append("\(subdirectoryName)/\(bundle)/weights/weight.bin")
        }
        return files
    }
}

/// Stateful macOS 15+ Apple Neural Engine runner supporting single-chunk `Qwen3-0.6B-LUT6` and multi-chunk `Qwen3-4B-LUT4` (`prefill` + `infer`) with isolated per-call `MLState`.
@available(macOS 15.0, *)
public final class CoreMLQwenANEEngine: @unchecked Sendable {
    public static let subdirectoryName = QwenANEModelSpec.qwen3_0_6b.subdirectoryName
    public static let contextLength = QwenANEModelSpec.qwen3_0_6b.contextLength
    public static let prefillBatchSize = 64
    public static let hiddenDim = 1_024
    public static let splitLMHeadChunks = 16
    public static let chunkVocabSize = 9_496
    public static let totalVocabSize = 151_936

    public static let requiredRelativeFiles: [String] = QwenANEModelSpec.qwen3_0_6b.requiredRelativeFiles

    private struct FFNChunkModels {
        let prefill: MLModel
        let infer: MLModel
    }

    private static let fp16ZeroBits: UInt16 = 0x0000
    private static let fp16NegInfBits: UInt16 = 0xFC00

    public let spec: QwenANEModelSpec
    public let bundleDirectory: URL
    public let tokenizer: QwenBPETokenizer

    private let embedModel: MLModel
    private let ffnChunks: [FFNChunkModels]
    private let lmHeadModel: MLModel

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

    /// Verifies that all compiled `.mlmodelc` weights and BPE files for `qwen3-0.6b-ane` exist under `coremlRootDirectory`.
    public static func hasCompleteBundle(at coremlRootDirectory: URL) -> Bool {
        hasCompleteBundle(at: coremlRootDirectory, spec: .qwen3_0_6b)
    }

    /// Verifies that all compiled `.mlmodelc` weights and BPE files for `spec` exist and are non-empty under `coremlRootDirectory`.
    public static func hasCompleteBundle(
        at coremlRootDirectory: URL,
        spec: QwenANEModelSpec
    ) -> Bool {
        guard !spec.ffnChunkNames.isEmpty, spec.contextLength >= prefillBatchSize else {
            return false
        }
        let fm = FileManager.default
        for rel in spec.requiredRelativeFiles {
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

    public convenience init(
        coremlRootDirectory: URL,
        computeUnits: MLComputeUnits = .cpuAndNeuralEngine
    ) throws {
        try self.init(
            coremlRootDirectory: coremlRootDirectory,
            spec: .qwen3_0_6b,
            computeUnits: computeUnits
        )
    }

    public init(
        coremlRootDirectory: URL,
        spec: QwenANEModelSpec,
        computeUnits: MLComputeUnits = .cpuAndNeuralEngine
    ) throws {
        guard !spec.ffnChunkNames.isEmpty, spec.contextLength >= Self.prefillBatchSize else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -15,
                userInfo: [NSLocalizedDescriptionKey: "Invalid QwenANEModelSpec chunk list or contextLength"]
            )
        }
        let qwenDir = coremlRootDirectory.appendingPathComponent(spec.subdirectoryName, isDirectory: true)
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
        var loadedChunks: [FFNChunkModels] = []
        loadedChunks.reserveCapacity(spec.ffnChunkNames.count)
        for chunkName in spec.ffnChunkNames {
            let chunkURL = qwenDir.appendingPathComponent(chunkName, isDirectory: true)
            let prefill = try MLModel(contentsOf: chunkURL, configuration: prefillCfg)
            let infer = try MLModel(contentsOf: chunkURL, configuration: inferCfg)
            loadedChunks.append(FFNChunkModels(prefill: prefill, infer: infer))
        }
        let lmHeadURL = qwenDir.appendingPathComponent(spec.lmHeadName, isDirectory: true)

        self.spec = spec
        self.bundleDirectory = qwenDir
        self.tokenizer = loadedTokenizer
        self.embedModel = try MLModel(contentsOf: embedURL, configuration: baseCfg)
        self.ffnChunks = loadedChunks
        self.lmHeadModel = try MLModel(contentsOf: lmHeadURL, configuration: baseCfg)

        let ctxNum = NSNumber(value: spec.contextLength)
        self.prefillInputIDs64 = try MLMultiArray(shape: [1, 64], dataType: .int32)
        self.prefillPositionIDs64 = try MLMultiArray(shape: [64], dataType: .int32)
        self.prefillCausalMask64 = try MLMultiArray(shape: [1, 1, 64, ctxNum], dataType: .float16)
        self.prefillCurrentPos1 = try MLMultiArray(shape: [1], dataType: .int32)

        self.inferInputID1 = try MLMultiArray(shape: [1, 1], dataType: .int32)
        self.inferPositionID1 = try MLMultiArray(shape: [1], dataType: .int32)
        self.inferCausalMask1 = try MLMultiArray(shape: [1, 1, 1, ctxNum], dataType: .float16)
        self.inferCurrentPos1 = try MLMultiArray(shape: [1], dataType: .int32)

        self.fp32ChunkScratch = [Float](repeating: 0.0, count: Self.chunkVocabSize)
        self.stridedU16Scratch = [UInt16](repeating: 0, count: Self.chunkVocabSize)
    }

    /// Generates non-thinking `Qwen3` output on the Apple Neural Engine using an isolated per-call `MLState`.
    public func rewrite(
        rawText: String,
        profile: ANEPolishProfile,
        selectedText: String,
        maxNewTokens: Int = 96,
        budgetMillis: UInt64 = 3_000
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
        let systemPrompt = Self.systemPromptText(
            for: profile,
            enableHomophoneCorrection: spec.enableHomophoneCorrection
        )
        let systemTokens = tokenizer.encode("<|im_start|>system\n\(systemPrompt)<|im_end|>\n")
        let userTokens = makeUserTurnTokens(
            rawText: trimmedRaw,
            selectedText: selectedText,
            profile: profile
        )

        let allPromptTokens = systemTokens + userTokens
        let totalPromptTokens = allPromptTokens.count
        let maxContextTokens = spec.contextLength
        guard totalPromptTokens >= 2, totalPromptTokens < maxContextTokens - 4 else {
            return QwenANEGenerationResult(
                text: "",
                promptTokens: totalPromptTokens,
                generatedTokens: 0,
                prefillMicros: 0,
                decodeMicros: 0
            )
        }

        // CoreML MLState is a reference-typed IOSurface KV buffer without copy semantics; allocate a fresh unified state per call and drain each ANE prediction inside autoreleasepool to release IOSurface ports immediately.
        let state = ffnChunks[0].prefill.makeState()

        var batchPos = 0
        let prefillLimit = totalPromptTokens - 1
        while batchPos < prefillLimit {
            let currentBatchPos = batchPos
            try autoreleasepool {
                try runPrefillBatch64(
                    tokens: allPromptTokens,
                    batchPos: currentBatchPos,
                    validEnd: totalPromptTokens,
                    using: state
                )
            }
            batchPos += Self.prefillBatchSize
        }

        let cappedMaxTokens = max(1, min(maxNewTokens, maxContextTokens - totalPromptTokens - 1))
        var generatedIDs: [Int32] = []
        generatedIDs.reserveCapacity(cappedMaxTokens)
        var visibleIDs: [Int32] = []
        visibleIDs.reserveCapacity(cappedMaxTokens)

        var currentPos = totalPromptTokens - 1
        var currentInputToken = allPromptTokens[currentPos]
        var nextToken: Int32 = try autoreleasepool {
            try runSingleInferAndArgmax(
                tokenID: currentInputToken,
                position: currentPos,
                generatedHistory: generatedIDs,
                using: state
            )
        }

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

            if step + 1 >= cappedMaxTokens || currentPos + 1 >= maxContextTokens - 1 {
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
            let stepPos = currentPos
            let stepToken = currentInputToken
            let historySnapshot = generatedIDs
            nextToken = try autoreleasepool {
                try runSingleInferAndArgmax(
                    tokenID: stepToken,
                    position: stepPos,
                    generatedHistory: historySnapshot,
                    using: state
                )
            }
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

    internal static func systemPromptText(
        for profile: ANEPolishProfile,
        enableHomophoneCorrection: Bool
    ) -> String {
        if enableHomophoneCorrection {
            switch profile {
            case .proseDocument:
                return "你是本地语音输入法的ASR同音字纠错引擎。请删去口语语气词与口误自我纠正，并根据日常办公与软件技术语境把所有语音识别同音错别字、专业术语和英文技术词音译改为正确字词；严禁回答问题，保留人称（帮我保持帮我）、数字与否定语义。只输出修正后的纯文本，严禁输出任何前言、解释、引号或标签。"
            case .codeIde:
                return "你是代码编辑器语音输入法的ASR同音字纠错引擎。请删去口语语气词与口误，并根据编程与软件工程语境把所有语音识别同音错别字、开发术语和英文技术词音译改为正确字词；保留camelCase、snake_case、命令行参数、人称（帮我保持帮我）、数字与否定语义，严禁回答问题。只输出修正后的纯文本，严禁输出任何前言、解释、引号或标签。"
            case .terminalCli:
                return "你是终端命令行语音输入法的ASR同音字纠错引擎。删去语气词与口误，还原被同音误识或中文音译的CLI命令与参数（如给特改为git、给特哈布改为github、瑞丽斯改为release）；保留参数、路径、管道符、数字、否定和大小写，句尾不加句号，严禁回答问题。只输出最终命令，严禁输出任何前言、解释或引号。"
            case .chatMessaging:
                return "你是办公与技术沟通语音输入法的ASR同音字纠错引擎。请删去口语语气词与口误，并根据软件工程与工作沟通语境把所有语音识别同音错别字、开发术语和英文技术词音译改为正确字词；保留问句、人称（帮我保持帮我）、数字与否定语义，严禁回复或回答问题。只输出修正后的纯文本，严禁输出任何前言、解释、引号或标签。"
            case .email:
                return "你是商务与技术邮件语音输入法的ASR同音字纠错引擎。请删去口语语气词与口误自我纠正，规范标点，并根据办公与软件技术语境把所有语音识别同音错别字和英文技术词音译改为正确字词；严禁回答问题，保留人称（帮我保持帮我）、事实、数字、时间与否定语义。只输出修正后的纯文本，严禁输出任何前言、解释、引号或标签。"
            case .selectedTextCommand:
                return "严格按照<instruction>改写或转换<selected_text>，同时修正语音识别同音错别字与技术词音译（如借口文档改为接口文档、磨型改为模型、云端西埃改为云端CI、给特哈布改为GitHub、瑞丽斯改为Release）。完整保留所有明确的截止日期、时间、数字与否定含义。只输出最终文本，严禁输出任何前言、解释、引号或XML标签。"
            }
        }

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

    private func makeUserTurnTokens(
        rawText: String,
        selectedText: String,
        profile: ANEPolishProfile
    ) -> [Int32] {
        let payload: String
        if profile == .selectedTextCommand {
            let assistantLead = spec.enableHomophoneCorrection
                ? "<|im_start|>assistant\n<think>\n\n</think>\n\n"
                : "<|im_start|>assistant\n<think>\n\n</think>\n"
            payload = "<|im_start|>user\n<selected_text>\n\(selectedText)\n</selected_text>\n<instruction>\n\(rawText)\n</instruction><|im_end|>\n\(assistantLead)"
        } else if spec.enableHomophoneCorrection {
            payload = "<|im_start|>user\n<selected_text>\n\(rawText)\n</selected_text>\n<instruction>\n结合上下文修正所有语音识别同音错别字、近音开发术语与中英技术词音译（例如磨型改为模型、校果或笑果改为效果、借口文档改为接口文档、云端西埃改为云端CI、给特哈布改为GitHub、瑞丽斯改为Release），并删去口语语气词（如嗯、呃、那个）与口误重复；严禁回答问题，严禁改变人称（帮我保持帮我），保留数字与否定语义，直接输出修正后的纯文本，不要任何说明或引号。\n</instruction><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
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
        guard var currentHidden = embedOut.featureValue(for: "hidden_states")?.multiArrayValue else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -11,
                userInfo: [NSLocalizedDescriptionKey: "qwen_embeddings prefill returned no hidden_states"]
            )
        }

        for (chunkIndex, chunk) in ffnChunks.enumerated() {
            let prefillProvider = try MLDictionaryFeatureProvider(dictionary: [
                "hidden_states": MLFeatureValue(multiArray: currentHidden),
                "position_ids": MLFeatureValue(multiArray: prefillPositionIDs64),
                "causal_mask": MLFeatureValue(multiArray: prefillCausalMask64),
                "current_pos": MLFeatureValue(multiArray: prefillCurrentPos1)
            ])
            let prefillOut = try chunk.prefill.prediction(from: prefillProvider, using: state)
            if chunkIndex + 1 < ffnChunks.count {
                guard let nextHidden = prefillOut.featureValue(for: "output_hidden_states")?.multiArrayValue else {
                    throw NSError(
                        domain: "com.voxflow.coreml.qwen",
                        code: -14,
                        userInfo: [NSLocalizedDescriptionKey: "qwen_FFN chunk \(chunkIndex + 1) prefill returned no output_hidden_states"]
                    )
                }
                currentHidden = nextHidden
            }
        }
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
        guard var currentHidden = embedOut.featureValue(for: "hidden_states")?.multiArrayValue else {
            throw NSError(
                domain: "com.voxflow.coreml.qwen",
                code: -12,
                userInfo: [NSLocalizedDescriptionKey: "qwen_embeddings infer returned no hidden_states"]
            )
        }

        for (chunkIndex, chunk) in ffnChunks.enumerated() {
            let inferProvider = try MLDictionaryFeatureProvider(dictionary: [
                "hidden_states": MLFeatureValue(multiArray: currentHidden),
                "position_ids": MLFeatureValue(multiArray: inferPositionID1),
                "causal_mask": MLFeatureValue(multiArray: inferCausalMask1),
                "current_pos": MLFeatureValue(multiArray: inferCurrentPos1)
            ])
            let inferOut = try chunk.infer.prediction(from: inferProvider, using: state)
            guard let nextHidden = inferOut.featureValue(for: "output_hidden_states")?.multiArrayValue else {
                throw NSError(
                    domain: "com.voxflow.coreml.qwen",
                    code: -13,
                    userInfo: [NSLocalizedDescriptionKey: "qwen_FFN chunk \(chunkIndex + 1) infer returned no output_hidden_states"]
                )
            }
            currentHidden = nextHidden
        }

        let lmProvider = try MLDictionaryFeatureProvider(dictionary: [
            "hidden_states": MLFeatureValue(multiArray: currentHidden)
        ])
        let lmOut = try lmHeadModel.prediction(from: lmProvider)
        return argmaxSplitLMHead(from: lmOut, generatedHistory: generatedHistory)
    }

    private func fillPrefillCausalMask(batchPos: Int) {
        let ctxLen = spec.contextLength
        let s2 = prefillCausalMask64.strides[2].intValue
        let s3 = prefillCausalMask64.strides[3].intValue
        let ptr = prefillCausalMask64.dataPointer.assumingMemoryBound(to: UInt16.self)

        for row in 0..<Self.prefillBatchSize {
            let rowBase = row * s2
            let maxAllowedCol = min(ctxLen - 1, batchPos + row)
            if s3 == 1 {
                for col in 0...maxAllowedCol {
                    ptr[rowBase + col] = Self.fp16ZeroBits
                }
                if maxAllowedCol + 1 < ctxLen {
                    for col in (maxAllowedCol + 1)..<ctxLen {
                        ptr[rowBase + col] = Self.fp16NegInfBits
                    }
                }
            } else {
                for col in 0..<ctxLen {
                    ptr[rowBase + col * s3] = (col <= maxAllowedCol) ? Self.fp16ZeroBits : Self.fp16NegInfBits
                }
            }
        }
    }

    private func fillInferCausalMask(position: Int) {
        let ctxLen = spec.contextLength
        let s3 = inferCausalMask1.strides[3].intValue
        let ptr = inferCausalMask1.dataPointer.assumingMemoryBound(to: UInt16.self)
        let clampedPos = min(ctxLen - 1, max(0, position))
        if s3 == 1 {
            for col in 0...clampedPos {
                ptr[col] = Self.fp16ZeroBits
            }
            if clampedPos + 1 < ctxLen {
                for col in (clampedPos + 1)..<ctxLen {
                    ptr[col] = Self.fp16NegInfBits
                }
            }
        } else {
            for col in 0..<ctxLen {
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
