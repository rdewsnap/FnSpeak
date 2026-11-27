// swift-tools-version:6.0
// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import PackageDescription

// Build with scripts/build-mac.sh: it compiles the Rust core, generates the
// UniFFI bindings into Sources/, and assembles FnSpeak.app.
let rustLibDir = Context.packageDirectory + "/.rust-libs"

let package = Package(
    name: "FnSpeak",
    platforms: [.macOS(.v14)],
    targets: [
        .systemLibrary(name: "fnspeak_ffiFFI", path: "Sources/fnspeak_ffiFFI"),
        // The one thing Swift can't do: catch an Objective-C exception.
        .target(name: "ObjCGuard", path: "Sources/ObjCGuard"),
        .executableTarget(
            name: "FnSpeak",
            dependencies: ["fnspeak_ffiFFI", "ObjCGuard"],
            path: "Sources/FnSpeak",
            linkerSettings: [
                .unsafeFlags([
                    "-L", rustLibDir, "-lfnspeak_ffi",
                    "-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks",
                ]),
            ]
        ),
        // Run with `swift test --package-path apps/mac` after scripts/build-mac.sh
        // has put the Rust library in .rust-libs.
        .testTarget(
            name: "FnSpeakTests",
            dependencies: ["FnSpeak"],
            path: "Tests/FnSpeakTests",
            linkerSettings: [
                .unsafeFlags(["-L", rustLibDir, "-lfnspeak_ffi", "-Xlinker", "-rpath", "-Xlinker", rustLibDir]),
            ]
        ),
    ],
    swiftLanguageModes: [.v5]
)
