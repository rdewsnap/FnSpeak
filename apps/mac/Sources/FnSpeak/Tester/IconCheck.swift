// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import AppKit

/// Whether macOS shows the app's icon as drawn or boxes it in a plate of
/// its own (macOS 26 does that to icons it doesn't take as its shape).
/// Compares the icon the system hands out for the app with the icns in the
/// bundle, by numbers only: where each turns opaque along the middle row,
/// and the colour a little way in from the edge.
enum IconCheck {
    struct Profile: Equatable {
        /// Fraction of the width from the left edge to the first opaque
        /// pixel on the middle row; nil if the row is all transparent.
        var opaqueFrom: Double?
        /// RGBA (0–255) at 5% and 12% in from the left, on the middle row.
        var at5: [Int]
        var at12: [Int]
    }

    static let side = 256

    /// The image drawn into a 256-pixel square, then measured.
    static func profile(of image: NSImage) -> Profile? {
        guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8,
                                         samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                         bytesPerRow: side * 4, bitsPerPixel: 32),
              let context = NSGraphicsContext(bitmapImageRep: rep) else { return nil }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        NSColor.clear.set()
        NSRect(x: 0, y: 0, width: side, height: side).fill(using: .copy)
        image.draw(in: NSRect(x: 0, y: 0, width: side, height: side), from: .zero, operation: .sourceOver, fraction: 1)
        NSGraphicsContext.restoreGraphicsState()
        guard let data = rep.bitmapData else { return nil }
        return profile(rgba: data, side: side)
    }

    /// From raw RGBA rows, `side` pixels square.
    static func profile(rgba: UnsafePointer<UInt8>, side: Int) -> Profile {
        let row = side / 2
        func pixel(_ x: Int) -> [Int] { (0..<4).map { Int(rgba[(row * side + x) * 4 + $0]) } }
        let first = (0..<side).first { pixel($0)[3] > 200 }
        return Profile(opaqueFrom: first.map { Double($0) / Double(side) },
                       at5: pixel(side * 5 / 100), at12: pixel(side * 12 / 100))
    }

    /// Close enough to call the same picture: alpha and colour within a
    /// small margin at both points, and the edge within 2% of the width.
    static func same(_ a: Profile, _ b: Profile) -> Bool {
        func near(_ x: [Int], _ y: [Int]) -> Bool { zip(x, y).allSatisfy { abs($0 - $1) <= 24 } }
        let edge: Bool
        switch (a.opaqueFrom, b.opaqueFrom) {
        case let (x?, y?): edge = abs(x - y) <= 0.02
        case (nil, nil): edge = true
        default: edge = false
        }
        return edge && near(a.at5, b.at5) && near(a.at12, b.at12)
    }

    static func describe(_ p: Profile?) -> String {
        guard let p else { return "couldn't draw it" }
        let from = p.opaqueFrom.map { String(format: "%.1f%%", $0 * 100) } ?? "never"
        return "opaque from \(from) in, RGBA at 5% \(p.at5.map(String.init).joined(separator: ",")), at 12% \(p.at12.map(String.init).joined(separator: ","))"
    }

    /// Lines for the problem report.
    static func reportLines() -> [(String, String)] {
        let info = Bundle.main.infoDictionary ?? [:]
        let resources = Bundle.main.resourceURL
        var lines: [(String, String)] = [
            ("CFBundleIconFile", info["CFBundleIconFile"] as? String ?? "not set"),
            ("CFBundleIconName", info["CFBundleIconName"] as? String ?? "not set"),
            ("Assets.car", resources.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent("Assets.car").path) ? "present" : "absent" } ?? "?"),
        ]
        let bundled = Bundle.main.url(forResource: "AppIcon", withExtension: "icns").flatMap(NSImage.init(contentsOf:)).flatMap(profile(of:))
        let shown = profile(of: NSWorkspace.shared.icon(forFile: Bundle.main.bundlePath))
        lines.append(("Icon in the app", describe(bundled)))
        lines.append(("Icon as macOS shows it", describe(shown)))
        if let bundled, let shown {
            lines.append(("Shown as drawn", same(bundled, shown) ? "yes" : "no (macOS changed it, likely boxed in its own plate)"))
        }
        return lines
    }
}
#endif
