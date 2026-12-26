import CoreML
import Foundation

/// Rule 3 & Rule 5: Input-Transcript Prompt-Lookup Speculative Decoding (`PLD K=8`) value-type engine.
public struct PromptLookupDraftEngine: Sendable, Equatable {
    public static let defaultDraftK: Int = 8

    private struct TrigramKey: Hashable, Sendable {
        let t0: Int32
        let t1: Int32
        let t2: Int32
    }

    private struct BigramKey: Hashable, Sendable {
        let t0: Int32
        let t1: Int32
    }

    public let draftK: Int
    private let sourceTokens: [Int32]
    private var trigramContinuation: [TrigramKey: Int]
    private var bigramContinuation: [BigramKey: Int]
    private var unigramContinuation: [Int32: Int]

    public init(sourceTokens: [Int32], draftK: Int = PromptLookupDraftEngine.defaultDraftK) {
        self.draftK = max(1, draftK)
        self.sourceTokens = sourceTokens
        self.trigramContinuation = [:]
        self.bigramContinuation = [:]
        self.unigramContinuation = [:]

        let count = sourceTokens.count
        if count > 3 {
            trigramContinuation.reserveCapacity(count - 3)
            for idx in 0..<(count - 3) {
                let key = TrigramKey(
                    t0: sourceTokens[idx],
                    t1: sourceTokens[idx + 1],
                    t2: sourceTokens[idx + 2]
                )
                if trigramContinuation[key] == nil {
                    trigramContinuation[key] = idx + 3
                }
            }
        }
        if count > 2 {
            bigramContinuation.reserveCapacity(count - 2)
            for idx in 0..<(count - 2) {
                let key = BigramKey(t0: sourceTokens[idx], t1: sourceTokens[idx + 1])
                if bigramContinuation[key] == nil {
                    bigramContinuation[key] = idx + 2
                }
            }
        }
        if count > 1 {
            unigramContinuation.reserveCapacity(count - 1)
            for idx in 0..<(count - 1) {
                let key = sourceTokens[idx]
                if unigramContinuation[key] == nil {
                    unigramContinuation[key] = idx + 1
                }
            }
        }
    }

    /// Proposes up to `K = 8` continuation tokens from the raw input transcript in `O(1)` hash lookup time.
    public func proposeDraft(forGeneratedPrefix prefix: [Int32]) -> [Int32] {
        guard !sourceTokens.isEmpty, !prefix.isEmpty else {
            return []
        }

        var continuationStart: Int?
        let n = prefix.count
        if n >= 3 {
            let key = TrigramKey(t0: prefix[n - 3], t1: prefix[n - 2], t2: prefix[n - 1])
            continuationStart = trigramContinuation[key]
        }
        if continuationStart == nil, n >= 2 {
            let key = BigramKey(t0: prefix[n - 2], t1: prefix[n - 1])
            continuationStart = bigramContinuation[key]
        }
        if continuationStart == nil {
            continuationStart = unigramContinuation[prefix[n - 1]]
        }

        guard let start = continuationStart, start < sourceTokens.count else {
            return []
        }
        let end = min(start + draftK, sourceTokens.count)
        return Array(sourceTokens[start..<end])
    }

    /// Verifies `K` draft tokens against `K + 1` parallel ANE target predictions, preserving greedy equivalence.
    public static func verifyDraftBatch(
        draftTokens: [Int32],
        targetPredictions: [Int32],
        eosToken: Int32
    ) -> (acceptedTokens: [Int32], hitEOS: Bool) {
        guard !targetPredictions.isEmpty else {
            return ([], false)
        }
        var committed: [Int32] = []
        committed.reserveCapacity(draftTokens.count + 1)

        for (index, draftToken) in draftTokens.enumerated() {
            guard index < targetPredictions.count else { break }
            let verified = targetPredictions[index]
            committed.append(verified)
            if verified == eosToken {
                return (committed, true)
            }
            if verified != draftToken {
                return (committed, false)
            }
        }

        if draftTokens.count < targetPredictions.count {
            let bonus = targetPredictions[draftTokens.count]
            committed.append(bonus)
            if bonus == eosToken {
                return (committed, true)
            }
        }
        return (committed, false)
    }
}

/// Per-chunk `[localMaxIndex, maxLogitValue]` pair produced by an ANE in-model `argmax` head.
public struct ArgmaxChunkCandidate: Sendable, Equatable {
    public let chunkIndex: Int
    public let localArgmax: Int
    public let maxLogit: Float

    public init(chunkIndex: Int, localArgmax: Int, maxLogit: Float) {
        self.chunkIndex = chunkIndex
        self.localArgmax = localArgmax
        self.maxLogit = maxLogit
    }
}

/// Rule 5: Host reducer over fused in-model chunked `argmax` outputs (`64 B` DMA instead of `303 KB` logits).
public enum InModelArgmaxReducer {
    public static func selectGlobalWinner(
        chunks: [ArgmaxChunkCandidate],
        chunkVocabularySpan: Int,
        totalVocabularySize: Int
    ) -> (tokenID: Int32, logit: Float) {
        guard !chunks.isEmpty, chunkVocabularySpan > 0, totalVocabularySize > 0 else {
            return (0, -.infinity)
        }
        var bestIndex: Int = 0
        var bestValue: Float = -.infinity

        for candidate in chunks {
            let globalIndex = candidate.chunkIndex * chunkVocabularySpan + candidate.localArgmax
            guard globalIndex >= 0, globalIndex < totalVocabularySize else {
                continue
            }
            if candidate.maxLogit > bestValue {
                bestValue = candidate.maxLogit
                bestIndex = globalIndex
            }
        }
        return (Int32(bestIndex), bestValue)
    }

    /// Decodes a `(2, numChunks)` or `(numChunks, 2)` CoreML `MLMultiArray` pair `[max_idx, max_val]`.
    public static func decodeFromMultiArrays(
        indicesArray: MLMultiArray,
        valuesArray: MLMultiArray,
        chunkVocabularySpan: Int,
        totalVocabularySize: Int
    ) -> Int32 {
        let count = min(indicesArray.count, valuesArray.count)
        var candidates: [ArgmaxChunkCandidate] = []
        candidates.reserveCapacity(count)

        for idx in 0..<count {
            let localIdx = indicesArray[idx].intValue
            let maxVal = valuesArray[idx].floatValue
            candidates.append(
                ArgmaxChunkCandidate(chunkIndex: idx, localArgmax: localIdx, maxLogit: maxVal)
            )
        }
        return selectGlobalWinner(
            chunks: candidates,
            chunkVocabularySpan: chunkVocabularySpan,
            totalVocabularySize: totalVocabularySize
        ).tokenID
    }
}

/// Tier-2 single-pass non-autoregressive token edit & punctuation classification tags (`16` classes).
public enum ANEEditTag: UInt8, Sendable, Equatable, CaseIterable {
    case keep = 0
    case deleteDisfluency = 1
    case deleteRepair = 2
    case appendComma = 3
    case appendPeriod = 4
    case appendQuestion = 5
    case appendExclamation = 6
    case newlineBullet = 7
    case newlineNumbered = 8
    case upperFirst = 9
    case lowerFirst = 10
    case cjkSpaceBefore = 11
    case cjkSpaceAfter = 12
    case codeBacktickWrap = 13
    case appendColon = 14
    case appendSemicolon = 15
}
