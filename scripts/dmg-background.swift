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
// Top of the white plates that sit behind the icon names.
let labelTop: CGFloat = 247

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

    // Near-black field with a faint lift toward the middle.
    let space = CGColorSpaceCreateDeviceRGB()
    NSColor(white: 0.055, alpha: 1).setFill()
    NSRect(origin: .zero, size: size).fill()
    let glow = CGGradient(colorsSpace: space, colors: [
        NSColor(white: 0.16, alpha: 1).cgColor, NSColor(white: 0.055, alpha: 0).cgColor] as CFArray,
        locations: [0, 1])!
    cg.drawRadialGradient(glow, startCenter: CGPoint(x: 330, y: 190), startRadius: 0,
                          endCenter: CGPoint(x: 330, y: 190), endRadius: 380, options: [])

    // Hairline rim, like the dictation pill's.
    let rim = NSBezierPath(roundedRect: NSRect(x: 10, y: 10, width: 640, height: 380), xRadius: 18, yRadius: 18)
    NSColor.white.withAlphaComponent(0.14).setStroke()
    rim.lineWidth = 0.5
    rim.stroke()

    func text(_ s: String, size fs: CGFloat, weight: NSFont.Weight, alpha: CGFloat, centreX: CGFloat, top: CGFloat, kern: CGFloat = 0) {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: fs, weight: weight),
            .foregroundColor: NSColor.white.withAlphaComponent(alpha),
            .kern: kern,
        ]
        let a = NSAttributedString(string: s, attributes: attrs)
        let w = a.size().width
        a.draw(at: NSPoint(x: centreX - w / 2, y: top))
    }

    text("FnSpeak", size: 26, weight: .semibold, alpha: 0.95, centreX: 330, top: 34, kern: 0.3)

    // Solid block arrow from the app spot to the Applications spot: a flat
    // shaft and a taller triangular head, straight edges and sharp points.
    let y = appCentre.y
    let x0: CGFloat = 256, x1: CGFloat = 404
    let shaftH: CGFloat = 13, headH: CGFloat = 32, headW: CGFloat = 24
    let arrow = NSBezierPath()
    arrow.move(to: CGPoint(x: x0, y: y - shaftH / 2))
    arrow.line(to: CGPoint(x: x1 - headW, y: y - shaftH / 2))
    arrow.line(to: CGPoint(x: x1 - headW, y: y - headH / 2))
    arrow.line(to: CGPoint(x: x1, y: y))
    arrow.line(to: CGPoint(x: x1 - headW, y: y + headH / 2))
    arrow.line(to: CGPoint(x: x1 - headW, y: y + shaftH / 2))
    arrow.line(to: CGPoint(x: x0, y: y + shaftH / 2))
    arrow.close()
    NSColor.white.withAlphaComponent(0.92).setFill()
    arrow.fill()

    // Finder draws icon names in black whatever the appearance, so each name
    // sits on a white capsule (the record button's look) to stay readable.
    for cx in [appCentre.x, applicationsCentre.x] {
        let plate = NSBezierPath(roundedRect: NSRect(x: cx - 62, y: labelTop, width: 124, height: 24), xRadius: 12, yRadius: 12)
        NSColor.white.withAlphaComponent(0.94).setFill()
        plate.fill()
    }

    // Instruction in a pill with the same black fill and hairline rim.
    let line = "Drag FnSpeak to Applications"
    let pill = NSBezierPath(roundedRect: NSRect(x: 330 - 150, y: 322, width: 300, height: 38), xRadius: 19, yRadius: 19)
    NSColor.black.setFill()
    pill.fill()
    NSColor.white.withAlphaComponent(0.9).setStroke()
    pill.lineWidth = 0.5
    pill.stroke()
    text(line, size: 15, weight: .medium, alpha: 1, centreX: 330, top: 331)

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
