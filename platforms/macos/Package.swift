// swift-tools-version: 6.3

import PackageDescription

let package = Package(
    name: "VoxFlowMac",
    platforms: [
        .macOS(.v15)
    ],
    products: [
        .library(
            name: "CoreMLANEBridge",
            targets: ["CoreMLANEBridge"]
        ),
        .library(
            name: "RustCoreBridge",
            targets: ["RustCoreBridge"]
        ),
        .executable(
            name: "VoxFlow",
            targets: ["VoxFlowMac"]
        )
    ],
    targets: [
        .target(
            name: "CoreMLANEBridge",
            path: "Sources/CoreMLANEBridge",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ],
            linkerSettings: [
                .linkedFramework("CoreML"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("IOSurface"),
                .linkedFramework("Accelerate")
            ]
        ),
        .target(
            name: "RustCoreBridge",
            dependencies: ["CoreMLANEBridge"],
            path: "Sources/RustCoreBridge",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I", "../../include"])
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-L", "build/universal",
                    "-L", "../../target/release",
                    "-lvoxflow_ffi"
                ])
            ]
        ),
        .executableTarget(
            name: "VoxFlowMac",
            dependencies: [
                "CoreMLANEBridge",
                "RustCoreBridge"
            ],
            path: "Sources/VoxFlowMac",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .defaultIsolation(MainActor.self),
                .unsafeFlags(["-I", "../../include"])
            ],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("SwiftUI"),
                .linkedFramework("InputMethodKit"),
                .linkedFramework("AVFoundation"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("IOKit"),
                .linkedFramework("ApplicationServices"),
                .linkedFramework("Carbon")
            ]
        ),
        .testTarget(
            name: "VoxFlowMacTests",
            dependencies: [
                "CoreMLANEBridge",
                "RustCoreBridge",
                "VoxFlowMac"
            ],
            path: "Tests/VoxFlowMacTests",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I", "../../include"])
            ]
        )
    ]
)
