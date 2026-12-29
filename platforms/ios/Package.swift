// swift-tools-version: 6.0
import PackageDescription

let packageDir = Context.packageDirectory
let ffiIncludePath = "\(packageDir)/../../include"
let macUniversalLibPath = "\(packageDir)/../macos/build/universal"
let cargoReleaseLibPath = "\(packageDir)/../../target/release"

let package = Package(
    name: "VoxFlowIOS",
    platforms: [
        .iOS(.v18),
        .macOS(.v15)
    ],
    products: [
        .library(name: "VoxFlowSharedIPC", targets: ["VoxFlowSharedIPC"]),
        .library(name: "VoxFlowKeyboardExtension", targets: ["VoxFlowKeyboardExtension"]),
        .library(name: "VoxFlowApp", targets: ["VoxFlowApp"]),
        .library(name: "VoxFlowLiveActivityWidget", targets: ["VoxFlowLiveActivityWidget"])
    ],
    targets: [
        .target(
            name: "CVoxFlowSharedSHM",
            path: "Sources/VoxFlowSharedIPC",
            sources: ["voxflow_ios_shm.c"],
            publicHeadersPath: "include",
            cSettings: [
                .define("_POSIX_C_SOURCE", to: "200809L", .when(platforms: [.linux]))
            ]
        ),
        .target(
            name: "VoxFlowSharedIPC",
            dependencies: [
                "CVoxFlowSharedSHM"
            ],
            path: "Sources/VoxFlowSharedIPC",
            exclude: [
                "voxflow_ios_shm.c",
                "include"
            ],
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-L\(macUniversalLibPath)",
                    "-L\(cargoReleaseLibPath)",
                    "-lvoxflow_ffi"
                ]),
                .linkedLibrary("c++")
            ]
        ),
        .target(
            name: "VoxFlowKeyboardExtension",
            dependencies: [
                "VoxFlowSharedIPC"
            ],
            path: "Sources/VoxFlowKeyboardExtension",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ]
        ),
        .target(
            name: "VoxFlowApp",
            dependencies: [
                "VoxFlowSharedIPC"
            ],
            path: "Sources/VoxFlowApp",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .define("VOXFLOW_LIBRARY_BUILD"),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ],
            linkerSettings: [
                .linkedFramework("CoreBluetooth"),
                .unsafeFlags([
                    "-L\(macUniversalLibPath)",
                    "-L\(cargoReleaseLibPath)",
                    "-lvoxflow_ffi"
                ]),
                .linkedLibrary("c++")
            ]
        ),
        .target(
            name: "VoxFlowLiveActivityWidget",
            dependencies: [
                "VoxFlowSharedIPC"
            ],
            path: "Sources/VoxFlowLiveActivityWidget",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .define("VOXFLOW_LIBRARY_BUILD"),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ]
        ),
        .testTarget(
            name: "VoxFlowIOSTests",
            dependencies: [
                "VoxFlowSharedIPC",
                "VoxFlowKeyboardExtension",
                "VoxFlowApp",
                "VoxFlowLiveActivityWidget"
            ],
            path: "Tests/VoxFlowIOSTests",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .unsafeFlags(["-I\(ffiIncludePath)"])
            ]
        )
    ]
)
