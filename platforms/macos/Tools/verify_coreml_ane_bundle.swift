import Accelerate
@preconcurrency import CoreML
import Dispatch
import Foundation

enum BundleVerifyError: Error, CustomStringConvertible {
    case usage
    case missingFile(String)
    case invalidVocabulary(String)
    case computePlanEmpty(String)
    case predictionFailed(String)

    var description: String {
        switch self {
        case .usage:
            return "Usage: swift verify_coreml_ane_bundle.swift <CoreMLModelsDir> [zh.wav] [en.wav]"
        case .missingFile(let path):
            return "Missing or empty CoreML bundle file: \(path)"
        case .invalidVocabulary(let detail):
            return "Invalid vocab.json: \(detail)"
        case .computePlanEmpty(let detail):
            return "MLComputePlan inspection failed: \(detail)"
        case .predictionFailed(let detail):
            return "CoreML prediction failed: \(detail)"
        }
    }
}

func convertFP16RowToFP32(src: UnsafePointer<UInt16>, dst: UnsafeMutablePointer<Float>, count: Int) {
    var srcBuf = vImage_Buffer(
        data: UnsafeMutableRawPointer(mutating: src),
        height: 1,
        width: vImagePixelCount(count),
        rowBytes: count * MemoryLayout<UInt16>.size
    )
    var dstBuf = vImage_Buffer(
        data: UnsafeMutableRawPointer(dst),
        height: 1,
        width: vImagePixelCount(count),
        rowBytes: count * MemoryLayout<Float>.size
    )
    vImageConvert_Planar16FtoPlanarF(&srcBuf, &dstBuf, 0)
}

func inspectComputePlan(url: URL, units: MLComputeUnits) async throws -> (aneOps: Int, totalOps: Int) {
    let config = MLModelConfiguration()
    config.computeUnits = units
    let plan = try await MLComputePlan.load(contentsOf: url, configuration: config)
    guard case let .program(program) = plan.modelStructure,
          let mainFn = program.functions["main"]
    else {
        return (0, 0)
    }
    var aneOps = 0
    var scheduledOps = 0
    for op in mainFn.block.operations {
        guard let usage = plan.deviceUsage(for: op) else { continue }
        scheduledOps += 1
        if case .neuralEngine = usage.preferred {
            aneOps += 1
        }
    }
    let total = scheduledOps > 0 ? scheduledOps : mainFn.block.operations.count
    return (aneOps, total)
}

func loadMono16kWAV(_ url: URL) throws -> [Float] {
    let data = try Data(contentsOf: url)
    guard data.count > 44 else {
        throw BundleVerifyError.predictionFailed("WAV too short: \(url.path)")
    }
    func u32(_ o: Int) -> UInt32 {
        UInt32(data[o]) | (UInt32(data[o + 1]) << 8) | (UInt32(data[o + 2]) << 16) | (UInt32(data[o + 3]) << 24)
    }
    func u16(_ o: Int) -> UInt16 {
        UInt16(data[o]) | (UInt16(data[o + 1]) << 8)
    }
    var cursor = 12
    var channels = 1
    var pcmRange: Range<Int>?
    while cursor + 8 <= data.count {
        let id = String(decoding: data[cursor..<(cursor + 4)], as: UTF8.self)
        let size = Int(u32(cursor + 4))
        let body = cursor + 8
        if id == "fmt " && size >= 16 {
            channels = max(1, Int(u16(body + 2)))
        } else if id == "data" {
            pcmRange = body..<min(data.count, body + size)
            break
        }
        cursor = body + size + (size % 2)
    }
    guard let slice = pcmRange else {
        throw BundleVerifyError.predictionFailed("Missing WAV data chunk: \(url.path)")
    }
    let stride = 2 * channels
    let count = slice.count / stride
    var out = [Float]()
    out.reserveCapacity(count)
    var idx = slice.lowerBound
    for _ in 0..<count {
        let raw = Int16(bitPattern: UInt16(data[idx]) | (UInt16(data[idx + 1]) << 8))
        out.append(Float(raw) / 32_768.0)
        idx += stride
    }
    return out
}

func decodeCTC(_ frameIDs: [Int], vocab: [String]) -> String {
    var raw = ""
    var prev = -1
    for id in frameIDs {
        defer { prev = id }
        guard id != 0, id != prev, id > 0, id < vocab.count else { continue }
        let piece = vocab[id]
        if piece == "<unk>" || piece == "<s>" || piece == "</s>" || piece == "<|nospeech|>" {
            continue
        }
        raw.append(piece)
    }
    return raw
        .replacingOccurrences(of: "\u{2581}", with: " ")
        .replacingOccurrences(of: "<\\|[^|]*\\|>", with: "", options: .regularExpression)
        .trimmingCharacters(in: .whitespacesAndNewlines)
}

func transcribeOnCoreMLANE(
    samples: [Float],
    preprocessor: MLModel,
    encoder: MLModel,
    vocab: [String]
) async throws -> String {
    let clamped = min(samples.count, 480_000)
    let target = max(3_200, clamped)
    let waveform = try MLMultiArray(shape: [1, NSNumber(value: target)], dataType: .float32)
    let wS1 = waveform.strides[1].intValue
    let wPtr = waveform.dataPointer.assumingMemoryBound(to: Float.self)
    for i in 0..<clamped { wPtr[i * wS1] = samples[i] * 32_768.0 }
    for i in clamped..<target { wPtr[i * wS1] = 0.0 }

    let preIn = try MLDictionaryFeatureProvider(dictionary: ["waveform": MLFeatureValue(multiArray: waveform)])
    let preOut = try await preprocessor.prediction(from: preIn)
    guard let features = preOut.featureValue(for: "features")?.multiArrayValue,
          features.shape.count == 3
    else {
        throw BundleVerifyError.predictionFailed("Preprocessor returned invalid features")
    }

    let validT = min(1_024, features.shape[1].intValue)
    let buckets = [128, 256, 512, 1_024]
    let bucket = buckets.first(where: { $0 >= validT }) ?? 1_024

    let speech = try MLMultiArray(shape: [1, NSNumber(value: bucket), 560], dataType: .float32)
    let spS1 = speech.strides[1].intValue
    let spS2 = speech.strides[2].intValue
    let spPtr = speech.dataPointer.assumingMemoryBound(to: Float.self)
    for r in 0..<bucket {
        for c in 0..<560 { spPtr[r * spS1 + c * spS2] = 0.0 }
    }
    let fS1 = features.strides[1].intValue
    let fS2 = features.strides[2].intValue
    let fPtr = features.dataPointer.assumingMemoryBound(to: Float.self)
    for r in 0..<validT {
        for c in 0..<560 {
            spPtr[r * spS1 + c * spS2] = fPtr[r * fS1 + c * fS2]
        }
    }

    func scalarI32(_ v: Int32) throws -> MLMultiArray {
        let a = try MLMultiArray(shape: [1], dataType: .int32)
        a.dataPointer.assumingMemoryBound(to: Int32.self)[0] = v
        return a
    }

    let encIn = try MLDictionaryFeatureProvider(dictionary: [
        "speech": MLFeatureValue(multiArray: speech),
        "speech_lengths": MLFeatureValue(multiArray: try scalarI32(Int32(validT))),
        "language": MLFeatureValue(multiArray: try scalarI32(0)),
        "textnorm": MLFeatureValue(multiArray: try scalarI32(14))
    ])
    let encOut = try await encoder.prediction(from: encIn)
    guard let logits = encOut.featureValue(for: "ctc_logits")?.multiArrayValue,
          logits.shape.count == 3
    else {
        throw BundleVerifyError.predictionFailed("Encoder returned no ctc_logits")
    }

    let frames = min(validT + 4, logits.shape[1].intValue)
    let vCount = min(vocab.count, logits.shape[2].intValue)
    let lS1 = logits.strides[1].intValue
    var rowFP32 = [Float](repeating: 0.0, count: vCount)
    var ids = [Int]()
    ids.reserveCapacity(frames)

    if logits.dataType == .float16 {
        let baseU16 = logits.dataPointer.assumingMemoryBound(to: UInt16.self)
        for f in 0..<frames {
            var maxVal: Float = 0.0
            var bestIdx: vDSP_Length = 0
            let nanHit = rowFP32.withUnsafeMutableBufferPointer { dst -> Bool in
                guard let dstPtr = dst.baseAddress else { return true }
                convertFP16RowToFP32(src: baseU16.advanced(by: f * lS1), dst: dstPtr, count: vCount)
                if f == 0 {
                    var sum: Float = 0.0
                    vDSP_sve(dstPtr, 1, &sum, vDSP_Length(vCount))
                    if sum.isNaN { return true }
                }
                vDSP_maxvi(dstPtr, 1, &maxVal, &bestIdx, vDSP_Length(vCount))
                return !maxVal.isFinite
            }
            if nanHit {
                throw BundleVerifyError.predictionFailed("NaN detected in FP16 ctc_logits frame \(f)")
            }
            ids.append(Int(bestIdx))
        }
    } else {
        let baseF32 = logits.dataPointer.assumingMemoryBound(to: Float.self)
        for f in 0..<frames {
            let ptr = baseF32.advanced(by: f * lS1)
            var maxVal: Float = 0.0
            var bestIdx: vDSP_Length = 0
            vDSP_maxvi(ptr, 1, &maxVal, &bestIdx, vDSP_Length(vCount))
            guard maxVal.isFinite else {
                throw BundleVerifyError.predictionFailed("NaN/Inf detected in FP32 ctc_logits frame \(f)")
            }
            ids.append(Int(bestIdx))
        }
    }

    return decodeCTC(ids, vocab: vocab)
}

func calibrateUnifiedSileroVADProbability(_ rawUnionProbability: Float) -> Float {
    guard rawUnionProbability.isFinite else { return 0.0 }
    let u = min(1.0, max(0.0, rawUnionProbability))
    if u < 0.75 {
        let normalized = u / 0.75
        return 0.24 * normalized * normalized
    }
    if u < 0.80 {
        return 0.24 + ((u - 0.75) / 0.05) * 0.51
    }
    return min(1.0, 0.75 + ((u - 0.80) / 0.20) * 0.25)
}

func makeZeroedFloat32Array(cols: Int) throws -> MLMultiArray {
    let arr = try MLMultiArray(shape: [1, NSNumber(value: cols)], dataType: .float32)
    let s1 = arr.strides[1].intValue
    let ptr = arr.dataPointer.assumingMemoryBound(to: Float.self)
    for i in 0..<cols {
        ptr[i * s1] = 0.0
    }
    return arr
}

func evaluateUnifiedVADStreamMaxProb(
    samples: [Float],
    vadModel: MLModel
) async throws -> (maxCalibrated: Float, maxRawUnion: Float) {
    var context64 = [Float](repeating: 0.0, count: 64)
    var hidden = try makeZeroedFloat32Array(cols: 128)
    var cell = try makeZeroedFloat32Array(cols: 128)
    let audioIn = try makeZeroedFloat32Array(cols: 4_160)
    let aS1 = audioIn.strides[1].intValue
    let aPtr = audioIn.dataPointer.assumingMemoryBound(to: Float.self)

    var maxCal: Float = 0.0
    var maxRaw: Float = 0.0
    var offset = 0
    while offset + 4_096 <= samples.count {
        for i in 0..<64 {
            aPtr[i * aS1] = context64[i]
        }
        for i in 0..<4_096 {
            aPtr[(64 + i) * aS1] = samples[offset + i]
        }
        context64 = Array(samples[(offset + 4_032)..<(offset + 4_096)])
        offset += 4_096

        let provider = try MLDictionaryFeatureProvider(dictionary: [
            "audio_input": MLFeatureValue(multiArray: audioIn),
            "hidden_state": MLFeatureValue(multiArray: hidden),
            "cell_state": MLFeatureValue(multiArray: cell)
        ])
        let out = try await vadModel.prediction(from: provider)
        guard let vadArr = out.featureValue(for: "vad_output")?.multiArrayValue,
              vadArr.count > 0,
              let nextHidden = out.featureValue(for: "new_hidden_state")?.multiArrayValue,
              let nextCell = out.featureValue(for: "new_cell_state")?.multiArrayValue
        else {
            throw BundleVerifyError.predictionFailed("silero-vad-unified-256ms-v6.2.1 missing outputs")
        }
        let raw = vadArr[0].floatValue
        guard raw.isFinite, raw >= 0.0, raw <= 1.0 else {
            throw BundleVerifyError.predictionFailed("silero-vad-unified-256ms-v6.2.1 non-finite output \(raw)")
        }
        hidden = nextHidden
        cell = nextCell
        let cal = calibrateUnifiedSileroVADProbability(raw)
        if raw > maxRaw { maxRaw = raw }
        if cal > maxCal { maxCal = cal }
    }
    return (maxCal, maxRaw)
}

@main
struct VerifyCoreMLANEBundleCLI {
    static func main() async throws {
        let args = CommandLine.arguments
        guard args.count >= 2 else {
            throw BundleVerifyError.usage
        }
        let bundleDir = URL(fileURLWithPath: args[1], isDirectory: true)
        let vadBundleName = "silero-vad-unified-256ms-v6.2.1.mlmodelc"
        let required = [
            "SenseVoicePreprocessor.mlmodelc/coremldata.bin",
            "SenseVoicePreprocessor.mlmodelc/model.mil",
            "SenseVoicePreprocessor.mlmodelc/weights/weight.bin",
            "SenseVoiceSmall_int8.mlmodelc/coremldata.bin",
            "SenseVoiceSmall_int8.mlmodelc/model.mil",
            "SenseVoiceSmall_int8.mlmodelc/weights/weight.bin",
            "\(vadBundleName)/coremldata.bin",
            "\(vadBundleName)/metadata.json",
            "\(vadBundleName)/model.mil",
            "\(vadBundleName)/weights/weight.bin",
            "qwen3-0.6b-ane/vocab.json",
            "qwen3-0.6b-ane/merges.txt",
            "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights/weight.bin",
            "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights/weight.bin",
            "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights/weight.bin",
            "vocab.json",
            "ATTRIBUTION.txt"
        ]
        let fm = FileManager.default
        for rel in required {
            let p = bundleDir.appendingPathComponent(rel).path
            guard let attrs = try? fm.attributesOfItem(atPath: p),
                  let sz = attrs[.size] as? NSNumber,
                  sz.int64Value > 0
            else {
                throw BundleVerifyError.missingFile(p)
            }
        }

        let vocabData = try Data(contentsOf: bundleDir.appendingPathComponent("vocab.json"))
        guard let vocab = try JSONSerialization.jsonObject(with: vocabData) as? [String],
              vocab.count == 25_055,
              vocab[0] == "<unk>"
        else {
            throw BundleVerifyError.invalidVocabulary("expected 25055 tokens starting with <unk>")
        }

        let hasANE = MLModel.availableComputeDevices.contains {
            if case .neuralEngine = $0 { return true }
            return false
        }

        let preURL = bundleDir.appendingPathComponent("SenseVoicePreprocessor.mlmodelc", isDirectory: true)
        let encURL = bundleDir.appendingPathComponent("SenseVoiceSmall_int8.mlmodelc", isDirectory: true)
        let vadURL = bundleDir.appendingPathComponent(vadBundleName, isDirectory: true)

        let encPlan = try await inspectComputePlan(url: encURL, units: .cpuAndNeuralEngine)
        let vadPlan = try await inspectComputePlan(url: vadURL, units: .cpuAndNeuralEngine)
        print("[COREML-BUNDLE-PLAN] hasANE=\(hasANE) SenseVoiceSmall_int8_default_shape_ops=\(encPlan.aneOps)/\(encPlan.totalOps) silero_vad_unified_ops=\(vadPlan.aneOps)/\(vadPlan.totalOps)")
        guard encPlan.totalOps > 100, vadPlan.totalOps > 10 else {
            throw BundleVerifyError.computePlanEmpty("unexpectedly low op counts enc=\(encPlan.totalOps) vad=\(vadPlan.totalOps)")
        }

        let cpuCfg = MLModelConfiguration()
        cpuCfg.computeUnits = .cpuOnly
        let preModel = try await MLModel.load(contentsOf: preURL, configuration: cpuCfg)

        let tinyWaveform = try MLMultiArray(shape: [1, 3_200], dataType: .float32)
        let twPtr = tinyWaveform.dataPointer.assumingMemoryBound(to: Float.self)
        for i in 0..<640 { twPtr[i] = sinf(Float(i) * 0.15) * 4_096.0 }
        for i in 640..<3_200 { twPtr[i] = 0.0 }
        let preOut = try await preModel.prediction(
            from: MLDictionaryFeatureProvider(dictionary: ["waveform": MLFeatureValue(multiArray: tinyWaveform)])
        )
        guard let feats = preOut.featureValue(for: "features")?.multiArrayValue,
              feats.shape.count == 3,
              feats.shape[1].intValue >= 1,
              feats.shape[2].intValue == 560
        else {
            throw BundleVerifyError.predictionFailed("SenseVoicePreprocessor output shape mismatch")
        }

        let vadCfg = MLModelConfiguration()
        vadCfg.computeUnits = hasANE ? .cpuAndNeuralEngine : .cpuOnly
        let vadModel = try await MLModel.load(contentsOf: vadURL, configuration: vadCfg)
        let twoSecondSilence = [Float](repeating: 0.0, count: 32_768)
        let silenceEval = try await evaluateUnifiedVADStreamMaxProb(samples: twoSecondSilence, vadModel: vadModel)
        guard silenceEval.maxCalibrated < 0.10 else {
            throw BundleVerifyError.predictionFailed(
                "silero-vad-unified-256ms-v6.2.1 silence probability \(silenceEval.maxCalibrated) >= 0.10 (raw=\(silenceEval.maxRawUnion))"
            )
        }

        var speechProbSummary = ""
        var cachedZhSamples: [Float]?
        if args.count >= 3 {
            let zhAll = try loadMono16kWAV(URL(fileURLWithPath: args[2]))
            let zhSamples: [Float]
            if zhAll.count > 16_000 * 15 {
                let start = min(29 * 16_000, max(0, zhAll.count - 6 * 16_000))
                zhSamples = Array(zhAll[start..<min(start + 6 * 16_000, zhAll.count)])
            } else {
                zhSamples = zhAll
            }
            cachedZhSamples = zhSamples
            let speechEval = try await evaluateUnifiedVADStreamMaxProb(samples: zhSamples, vadModel: vadModel)
            guard speechEval.maxCalibrated > 0.50 else {
                throw BundleVerifyError.predictionFailed(
                    "silero-vad-unified-256ms-v6.2.1 speech probability \(speechEval.maxCalibrated) <= 0.50 (raw=\(speechEval.maxRawUnion))"
                )
            }
            speechProbSummary = " silero_vad_speech_prob=\(String(format: "%.4f", speechEval.maxCalibrated))"
        }

        print("[COREML-BUNDLE-VERIFY] preprocessor_lfr_frames=\(feats.shape[1].intValue) silero_vad_silence_prob=\(String(format: "%.4f", silenceEval.maxCalibrated)) silero_vad_raw_silence=\(String(format: "%.4f", silenceEval.maxRawUnion))\(speechProbSummary) vocab=\(vocab.count)")

        if hasANE {
            let aneCfg = MLModelConfiguration()
            aneCfg.computeUnits = .cpuAndNeuralEngine
            let encModel = try await MLModel.load(contentsOf: encURL, configuration: aneCfg)
            _ = try await transcribeOnCoreMLANE(
                samples: [Float](repeating: 0.0, count: 3_200),
                preprocessor: preModel,
                encoder: encModel,
                vocab: vocab
            )

            if let zhSamples = cachedZhSamples {
                var latencies = [Double]()
                var zhText = ""
                for _ in 0..<5 {
                    let t0 = DispatchTime.now().uptimeNanoseconds
                    zhText = try await transcribeOnCoreMLANE(
                        samples: zhSamples,
                        preprocessor: preModel,
                        encoder: encModel,
                        vocab: vocab
                    )
                    latencies.append(Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0)
                }
                latencies.sort()
                print("[COREML-ANE-CLI zh.wav N=5] median=\(String(format: "%.2f", latencies[2]))ms min=\(String(format: "%.2f", latencies[0]))ms max=\(String(format: "%.2f", latencies[4]))ms text='\(zhText)'")
                guard zhText.unicodeScalars.contains(where: { (0x4E00...0x9FFF).contains($0.value) }) else {
                    throw BundleVerifyError.predictionFailed("Expected Mandarin Hanzi in '\(zhText)'")
                }
            }
            if args.count >= 4 {
                let enAll = try loadMono16kWAV(URL(fileURLWithPath: args[3]))
                let start = min(36 * 16_000, max(0, enAll.count - 7 * 16_000))
                let enWindow = Array(enAll[start..<min(start + 7 * 16_000, enAll.count)])
                let t0 = DispatchTime.now().uptimeNanoseconds
                let enText = try await transcribeOnCoreMLANE(
                    samples: enWindow,
                    preprocessor: preModel,
                    encoder: encModel,
                    vocab: vocab
                )
                let dtMs = Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0
                print("[COREML-ANE-CLI Obama.wav] latency=\(String(format: "%.2f", dtMs))ms text='\(enText)'")
                guard enText.lowercased().utf8.filter({ $0 >= 97 && $0 <= 122 }).count >= 15 else {
                    throw BundleVerifyError.predictionFailed("Expected English transcript in '\(enText)'")
                }
            }
        }
    }
}
