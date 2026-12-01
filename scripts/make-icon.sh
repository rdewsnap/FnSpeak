#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Render apps/mac/Support/Icon/fnspeak-icon.svg into AppIcon.icns. The art is
# an opaque tile in Apple's macOS icon shape (824 px continuous-corner square
# on a 1024 canvas) with only the margin outside it transparent; macOS 26 puts
# any icon that leaves part of that shape see-through on a grey or white
# backing, so the script refuses to write an icns that does. The 16 and 32 px
# slots come from fnspeak-icon-small.svg, which drops the quotes for a plain,
# larger fn. Needs only what ships with macOS and Xcode.
#
#   scripts/make-icon.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SVG="$ROOT/apps/mac/Support/Icon/fnspeak-icon.svg"
SMALL_SVG="$ROOT/apps/mac/Support/Icon/fnspeak-icon-small.svg"
OUT="$ROOT/apps/mac/Support/AppIcon.icns"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
SET="$WORK/AppIcon.iconset"
mkdir -p "$SET"

cat > "$WORK/render.swift" <<'SWIFT'
import AppKit

let args = CommandLine.arguments
guard let image = NSImage(contentsOfFile: args[1]) else { fatalError("can't read \(args[1])") }
for spec in args.dropFirst(3) {
    let parts = spec.split(separator: ":")
    let pixels = Int(parts[0])!
    // An explicit RGBA bitmap: anything else can come out with a white background.
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: pixels, height: pixels)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current?.imageInterpolation = .high
    image.draw(in: NSRect(x: 0, y: 0, width: pixels, height: pixels), from: .zero, operation: .copy, fraction: 1)
    NSGraphicsContext.restoreGraphicsState()
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(args[2])/\(parts[1]).png"))
}
SWIFT

swift "$WORK/render.swift" "$SMALL_SVG" "$SET" \
    16:icon_16x16 32:icon_16x16@2x 32:icon_32x32
swift "$WORK/render.swift" "$SVG" "$SET" \
    64:icon_32x32@2x \
    128:icon_128x128 256:icon_128x128@2x 256:icon_256x256 512:icon_256x256@2x \
    512:icon_512x512 1024:icon_512x512@2x

# Every pixel inside the icon shape (less a 2 px band for anti-aliasing) must
# be fully opaque at 1024 and 32 px.
cat > "$WORK/check.swift" <<'SWIFT'
import AppKit
import SwiftUI

for path in CommandLine.arguments.dropFirst() {
    let rep = NSBitmapImageRep(data: try! Data(contentsOf: URL(fileURLWithPath: path)))!
    let px = CGFloat(rep.pixelsWide), s = px / 1024, band = max(2, 2 * s)
    let shape = RoundedRectangle(cornerRadius: 185.4 * s - band, style: .continuous)
        .path(in: CGRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s).insetBy(dx: band, dy: band))
    var holes = 0
    for y in 0..<rep.pixelsHigh { for x in 0..<rep.pixelsWide
        where shape.contains(CGPoint(x: CGFloat(x) + 0.5, y: CGFloat(y) + 0.5)) {
        if rep.colorAt(x: x, y: y)!.alphaComponent < 1 { holes += 1 }
    } }
    if holes > 0 { print("\(path): \(holes) see-through pixels inside the icon shape"); exit(1) }
}
SWIFT
swift "$WORK/check.swift" "$SET/icon_512x512@2x.png" "$SET/icon_32x32.png"

iconutil -c icns "$SET" -o "$OUT"
echo "wrote $OUT"
