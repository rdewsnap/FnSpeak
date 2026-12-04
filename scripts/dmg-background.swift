// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

// Draws the background of the FnSpeak disk image window.
//
//   swift scripts/dmg-background.swift assets/dmg-background.tiff
//
// Writes a 660x400 point window as one TIFF holding a 1x and a 2x
// representation (so it is sharp on Retina). Uses only AppKit and the system
// font; nothing is downloaded. scripts/make-dmg.sh puts the icon centres at
// the same spots: app at (150, 175), Applications at (510, 175), in points
// from the top left of the window.
import AppKit

let size = NSSize(width: 660, height: 400)
let appCentre = CGPoint(x: 150, y: 175)
let applicationsCentre = CGPoint(x: 510, y: 175)
// Icons are 112 pt; the names are drawn below where Finder puts its labels.
let nameTop: CGFloat = 268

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

    // Pure black, so Finder's own black icon labels (it offers no way to
    // colour them) disappear into it.
    NSColor.black.setFill()
    NSRect(origin: .zero, size: size).fill()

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
    let x0: CGFloat = 264, x1: CGFloat = 396
    let shaftH: CGFloat = 16, headH: CGFloat = 38, headW: CGFloat = 26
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

    // The icon names people read. Finder draws its own labels in black just
    // under each icon (about 243-257 pt down); on the black field they can't
    // be seen, and these sit clear below them.
    text("FnSpeak", size: 15, weight: .medium, alpha: 0.95, centreX: appCentre.x, top: nameTop)
    text("Applications", size: 15, weight: .medium, alpha: 0.95, centreX: applicationsCentre.x, top: nameTop)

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
