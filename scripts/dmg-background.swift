// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

// Draws the background of the FnSpeak disk image window.
//
//   swift scripts/dmg-background.swift assets/dmg-background.tiff
//
// Writes a 660x400 point window as one TIFF holding a 1x and a 2x
// representation (so it is sharp on Retina). Uses only AppKit and the system
// font; nothing is downloaded. scripts/make-dmg.sh puts the icon centres at
// the same spots: app at (170, 175), Applications at (490, 175), in points
// from the top left of the window.
import AppKit

let size = NSSize(width: 660, height: 400)
let appCentre = CGPoint(x: 170, y: 175)
let applicationsCentre = CGPoint(x: 490, y: 175)

func render(scale: CGFloat) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = size  // points; 2x ends up as 144 dpi
    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = ctx
    let cg = ctx.cgContext
    // Flip to a top-left origin so positions read like Finder's.
    cg.translateBy(x: 0, y: size.height)
    cg.scaleBy(x: 1, y: -1)
    let flipped = NSGraphicsContext(cgContext: cg, flipped: true)
    NSGraphicsContext.current = flipped

    // Light field with a soft centre. Finder draws icon names in black in
    // both appearances and can't be told otherwise, so the background is light.
    let space = CGColorSpaceCreateDeviceRGB()
    NSColor(white: 0.86, alpha: 1).setFill()
    NSRect(origin: .zero, size: size).fill()
    let glow = CGGradient(colorsSpace: space, colors: [
        NSColor(white: 0.985, alpha: 1).cgColor, NSColor(white: 0.86, alpha: 1).cgColor] as CFArray,
        locations: [0, 1])!
    cg.drawRadialGradient(glow, startCenter: CGPoint(x: 330, y: 190), startRadius: 0,
                          endCenter: CGPoint(x: 330, y: 190), endRadius: 400, options: [.drawsAfterEndLocation])

    func text(_ s: String, size fs: CGFloat, weight: NSFont.Weight, alpha: CGFloat, centreX: CGFloat, top: CGFloat, kern: CGFloat = 0) {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: fs, weight: weight),
            .foregroundColor: NSColor(white: 0.08, alpha: alpha),
            .kern: kern,
        ]
        let a = NSAttributedString(string: s, attributes: attrs)
        let w = a.size().width
        a.draw(at: NSPoint(x: centreX - w / 2, y: top))
    }

    text("FnSpeak", size: 26, weight: .semibold, alpha: 0.9, centreX: 330, top: 34, kern: 0.3)

    // A thin arrow with a shallow arch, like a pen stroke, from the app spot
    // to the Applications spot. The head opens along the line it ends on.
    let start = CGPoint(x: 276, y: appCentre.y + 4), end = CGPoint(x: 384, y: appCentre.y + 4)
    let bend = CGPoint(x: 332, y: appCentre.y - 32)
    let arrow = NSBezierPath()
    arrow.move(to: start)
    arrow.curve(to: end,
                controlPoint1: CGPoint(x: start.x + (bend.x - start.x) * 2 / 3, y: start.y + (bend.y - start.y) * 2 / 3),
                controlPoint2: CGPoint(x: end.x + (bend.x - end.x) * 2 / 3, y: end.y + (bend.y - end.y) * 2 / 3))
    let heading = atan2(end.y - bend.y, end.x - bend.x)
    let barb: CGFloat = 20, spread: CGFloat = 0.5
    func barbEnd(_ side: CGFloat) -> CGPoint {
        CGPoint(x: end.x - barb * cos(heading + side * spread), y: end.y - barb * sin(heading + side * spread))
    }
    arrow.move(to: barbEnd(1))
    arrow.line(to: end)
    arrow.line(to: barbEnd(-1))
    arrow.lineWidth = 2.5
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    NSColor(white: 0.1, alpha: 0.75).setStroke()
    arrow.stroke()

    // The instruction, plain and quiet.
    text("Drag FnSpeak to Applications", size: 14, weight: .regular, alpha: 0.6, centreX: 330, top: 322)

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

guard CommandLine.arguments.count == 2 else {
    FileHandle.standardError.write(Data("usage: dmg-background.swift <output.tiff>\n".utf8))
    exit(2)
}
let out = URL(fileURLWithPath: CommandLine.arguments[1])
let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("fnspeak-dmg-bg-\(getpid())")
try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: tmp) }
for (name, scale) in [("bg.tiff", CGFloat(1)), ("bg@2x.tiff", CGFloat(2))] {
    let data = render(scale: scale).representation(using: .tiff, properties: [:])!
    try data.write(to: tmp.appendingPathComponent(name))
}
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/tiffutil")
p.arguments = ["-cathidpicheck", tmp.appendingPathComponent("bg.tiff").path, tmp.appendingPathComponent("bg@2x.tiff").path, "-out", out.path]
try p.run()
p.waitUntilExit()
exit(p.terminationStatus)
