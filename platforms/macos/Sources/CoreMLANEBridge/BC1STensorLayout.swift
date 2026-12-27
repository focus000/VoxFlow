import CoreML
@preconcurrency import CoreVideo
import Foundation
import IOSurface

/// Rule 6 FP16 dynamic-range pre-norm clamp preventing IEEE-754 binary16 (±65504) overflow on ANE.
public let aneFP16SafeClampLimit: Float = 1.0e4

/// Rule 4 static token sequence buckets for FastPolish Edit-Tagger and ANE SLM Rewriter.
public enum PolishTokenBucket: Int, CaseIterable, Sendable, Equatable {
    case tokens64 = 64
    case tokens128 = 128
    case tokens256 = 256

    public static func select(forTokenCount count: Int) -> PolishTokenBucket {
        if count <= 64 { return .tokens64 }
        if count <= 128 { return .tokens128 }
        return .tokens256
    }
}

/// Rule 4 static audio chunk buckets for Parakeet-EOU-120M streaming preview at 16 kHz.
public enum StreamingASRChunkBucket: Int, CaseIterable, Sendable, Equatable {
    case ms160 = 160
    case ms320 = 320

    public var sampleCountAt16kHz: Int {
        (rawValue * 16_000) / 1_000
    }

    public var melFrameCount: Int {
        rawValue / 10
    }

    public static func select(forSampleCount samples: Int) -> StreamingASRChunkBucket {
        samples <= StreamingASRChunkBucket.ms160.sampleCountAt16kHz ? .ms160 : .ms320
    }
}

/// Rule 4 static audio duration windows for SenseVoiceSmall CoreML final utterance pass at 16 kHz.
public enum FinalASRWindowBucket: Int, CaseIterable, Sendable, Equatable {
    case seconds5 = 5
    case seconds15 = 15

    public var sampleCountAt16kHz: Int {
        rawValue * 16_000
    }

    public var lfrFrameCount: Int {
        (rawValue * 100 + 5) / 6
    }

    public static func select(forSampleCount samples: Int) -> FinalASRWindowBucket {
        samples <= FinalASRWindowBucket.seconds5.sampleCountAt16kHz ? .seconds5 : .seconds15
    }
}

/// Rule 2: 4D `(Batch=1, Channels=C, Height=1, Sequence=S_aligned)` shape with 64-byte / 32-FP16 alignment.
public struct BC1SShape: Sendable, Equatable, Hashable {
    public static let alignmentBytes: Int = 64
    public static let fp16ElementBytes: Int = 2
    public static let fp16StrideAlignment: Int = alignmentBytes / fp16ElementBytes

    public let channels: Int
    public let logicalSequence: Int
    public let alignedSequence: Int

    public init(channels: Int, logicalSequence: Int) {
        let safeChannels = max(1, channels)
        let safeSeq = max(1, logicalSequence)
        let remainder = safeSeq % Self.fp16StrideAlignment
        let paddedSeq = remainder == 0 ? safeSeq : (safeSeq + Self.fp16StrideAlignment - remainder)

        self.channels = safeChannels
        self.logicalSequence = safeSeq
        self.alignedSequence = paddedSeq
    }

    public var dimensions: [Int] {
        [1, channels, 1, alignedSequence]
    }

    public var nsDimensions: [NSNumber] {
        [1, NSNumber(value: channels), 1, NSNumber(value: alignedSequence)]
    }

    public var rowStrideBytes: Int {
        alignedSequence * Self.fp16ElementBytes
    }

    public var totalByteCount: Int {
        channels * rowStrideBytes
    }

    public var is64ByteAligned: Bool {
        (rowStrideBytes % Self.alignmentBytes) == 0
    }
}

/// Errors raised when allocating or locking `IOSurface`-backed `CVPixelBuffer` DMA tensors.
public enum ANETensorBufferError: Error, Sendable, Equatable {
    case pixelBufferAllocationFailed(CVReturn)
    case baseAddressLockFailed(CVReturn)
    case missingBaseAddress
    case multiArrayWrapFailed(String)
}

/// Single `IOSurface`-backed `CVPixelBuffer` + `MLMultiArray(pixelBuffer:)` zero-copy ANE DMA slot.
public final class IOSurfaceBC1SSlot {
    public let shape: BC1SShape
    public let pixelBuffer: CVPixelBuffer
    public let multiArray: MLMultiArray

    public init(shape: BC1SShape) throws {
        self.shape = shape

        let attributes: [CFString: Any] = [
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any],
            kCVPixelBufferBytesPerRowAlignmentKey: BC1SShape.alignmentBytes
        ]

        var createdBuffer: CVPixelBuffer?
        let status = CVPixelBufferCreate(
            kCFAllocatorDefault,
            shape.alignedSequence,
            shape.channels,
            kCVPixelFormatType_OneComponent16Half,
            attributes as CFDictionary,
            &createdBuffer
        )
        guard status == kCVReturnSuccess, let pixelBuffer = createdBuffer else {
            throw ANETensorBufferError.pixelBufferAllocationFailed(status)
        }
        self.pixelBuffer = pixelBuffer

        self.multiArray = MLMultiArray(
            pixelBuffer: pixelBuffer,
            shape: shape.nsDimensions
        )
    }

    /// Writes `(activeSequence, channels)` Float32 activations into `BC1S` FP16 DMA memory with tail zeroing.
    public func writeChannelMajorFP16(
        activeSequence: Int,
        valueAt: (_ channel: Int, _ seqIndex: Int) -> Float
    ) throws {
        let lockStatus = CVPixelBufferLockBaseAddress(pixelBuffer, [])
        guard lockStatus == kCVReturnSuccess else {
            throw ANETensorBufferError.baseAddressLockFailed(lockStatus)
        }
        defer {
            CVPixelBufferUnlockBaseAddress(pixelBuffer, [])
        }

        guard let basePtr = CVPixelBufferGetBaseAddress(pixelBuffer) else {
            throw ANETensorBufferError.missingBaseAddress
        }
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
        let clampedActive = min(max(0, activeSequence), shape.alignedSequence)

        for channel in 0..<shape.channels {
            let rowRawPtr = basePtr.advanced(by: channel * bytesPerRow)
            let rowFP16Ptr = rowRawPtr.assumingMemoryBound(to: UInt16.self)
            for seq in 0..<clampedActive {
                let rawVal = valueAt(channel, seq)
                let safeVal = min(aneFP16SafeClampLimit, max(-aneFP16SafeClampLimit, rawVal))
                rowFP16Ptr[seq] = Self.float32ToFloat16Bits(safeVal)
            }
            if clampedActive < shape.alignedSequence {
                for seq in clampedActive..<shape.alignedSequence {
                    rowFP16Ptr[seq] = 0
                }
            }
        }
    }

    @inline(__always)
    private static func float32ToFloat16Bits(_ value: Float) -> UInt16 {
        #if arch(arm64)
        return Float16(value).bitPattern
        #else
        let bits = value.bitPattern
        let sign = UInt16((bits >> 16) & 0x8000)
        let exp = Int((bits >> 23) & 0xFF) - 127 + 15
        var mantissa = bits & 0x007F_FFFF
        if exp <= 0 {
            if exp < -10 {
                return sign
            }
            mantissa = (mantissa | 0x0080_0000) >> (1 - exp)
            if (mantissa & 0x0000_1000) != 0 {
                mantissa += 0x0000_2000
            }
            return sign | UInt16(mantissa >> 13)
        } else if exp >= 31 {
            return sign | 0x7C00
        }
        if (mantissa & 0x0000_1000) != 0 {
            mantissa += 0x0000_2000
            if (mantissa & 0x0080_0000) != 0 {
                mantissa = 0
                let nextExp = exp + 1
                if nextExp >= 31 {
                    return sign | 0x7C00
                }
                return sign | UInt16(nextExp << 10)
            }
        }
        return sign | UInt16(exp << 10) | UInt16(mantissa >> 13)
        #endif
    }
}

/// Rule 5: Dual-slot ping-pong `IOSurface` tensor buffer preventing async ANE DMA overwrite races.
public final class IOSurfacePingPongBuffer {
    public let shape: BC1SShape
    private let pingSlot: IOSurfaceBC1SSlot
    private let pongSlot: IOSurfaceBC1SSlot
    private var activeIndex: Int = 0

    public init(shape: BC1SShape) throws {
        self.shape = shape
        self.pingSlot = try IOSurfaceBC1SSlot(shape: shape)
        self.pongSlot = try IOSurfaceBC1SSlot(shape: shape)
    }

    /// Acquires the next ping-pong DMA slot; must be invoked exclusively on `com.voxflow.ane.serial`.
    public func nextSlot() -> IOSurfaceBC1SSlot {
        let slot = (activeIndex == 0) ? pingSlot : pongSlot
        activeIndex ^= 1
        return slot
    }
}
