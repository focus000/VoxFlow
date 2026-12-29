// swift-tools-version: 6.0

import PackageDescription

let packageDir = Context.packageDirectory
let ffiIncludePath = "\(packageDir)/../../include"
let universalLibPath = "\(packageDir)/build/universal"
let cargoReleaseLibPath = "\(packageDir)/../../target/release"

let package = Package(
    name: "VoxFlowMacPackage",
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
            name: "VoxFlowMac",
            targets: ["VoxFlowMac"]
        )
    ],
    targets: [
        .target(
            name: "CoreMLANEBridge",
            path: "Sources/CoreMLANEBridge",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ],
            linkerSettings: [
                .linkedFramework("CoreML"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("IOSurface"),
                .linkedFramework("Accelerate"),
                .linkedFramework("AVFoundation"),
                .linkedFramework("Speech"),
                .linkedFramework("Carbon"),
                .unsafeFlags([
                    "-L\(universalLibPath)",
                    "-L\(cargoReleaseLibPath)",
                    "-lvoxflow_ffi"
                ]),
                .linkedLibrary("c++")
            ]
        ),
        .target(
            name: "RustCoreBridge",
            dependencies: ["CoreMLANEBridge"],
            path: "Sources/RustCoreBridge",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-L\(universalLibPath)",
                    "-L\(cargoReleaseLibPath)",
                    "-lvoxflow_ffi"
                ]),
                .linkedLibrary("c++")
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
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("SwiftUI"),
                .linkedFramework("InputMethodKit"),
                .linkedFramework("AVFoundation"),
                .linkedFramework("Speech"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("IOKit"),
                .linkedFramework("ApplicationServices"),
                .linkedFramework("Carbon"),
                .linkedFramework("CoreBluetooth")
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
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ]
        )
    ]
)
