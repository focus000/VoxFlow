// swift-tools-version: 6.2
import PackageDescription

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
        .systemLibrary(
            name: "VoxFlowFFI",
            path: "../../include"
        ),
        .target(
            name: "CVoxFlowSharedSHM",
            path: "Sources/VoxFlowSharedIPC",
            sources: ["voxflow_ios_shm.c"],
            publicHeadersPath: "include",
            cSettings: [
                .define("_POSIX_C_SOURCE", to: "200809L")
            ]
        ),
        .target(
            name: "VoxFlowSharedIPC",
            dependencies: [
                "CVoxFlowSharedSHM",
                "VoxFlowFFI"
            ],
            path: "Sources/VoxFlowSharedIPC",
            exclude: [
                "voxflow_ios_shm.c",
                "include"
            ],
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .enableUpcomingFeature("NonisolatedNonsendingByDefault")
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
                .defaultIsolation(MainActor.self),
                .enableUpcomingFeature("NonisolatedNonsendingByDefault")
            ]
        ),
        .target(
            name: "VoxFlowApp",
            dependencies: [
                "VoxFlowSharedIPC",
                "VoxFlowFFI"
            ],
            path: "Sources/VoxFlowApp",
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .defaultIsolation(MainActor.self),
                .enableUpcomingFeature("NonisolatedNonsendingByDefault"),
                .define("VOXFLOW_LIBRARY_BUILD")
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
                .defaultIsolation(MainActor.self),
                .enableUpcomingFeature("NonisolatedNonsendingByDefault"),
                .define("VOXFLOW_LIBRARY_BUILD")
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
                .enableUpcomingFeature("NonisolatedNonsendingByDefault")
            ]
        )
    ]
)
