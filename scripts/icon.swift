// Draws assets/icon.icns, the same picture as assets/icon.svg:
// swift scripts/icon.swift
// Gradients are made of plain bands. The system would add noise to them, which
// makes the file seven times as large.
import AppKit

let rgb = CGColorSpace(name: CGColorSpace.sRGB)!

func mix(_ a: [CGFloat], _ b: [CGFloat], _ t: CGFloat) -> CGColor {
    let c = (0..<3).map { i -> CGFloat in (a[i] + (b[i] - a[i]) * t) / 255 }
    return CGColor(colorSpace: rgb, components: c + [1])!
}

func draw(_ size: Int) -> Data {
    let c = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: rgb,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let scale = CGFloat(size) / 1024
    c.translateBy(x: 0, y: CGFloat(size))
    c.scaleBy(x: scale, y: -scale)

    c.saveGState()
    let body = CGRect(x: 100, y: 100, width: 824, height: 824)
    c.addPath(CGPath(roundedRect: body, cornerWidth: 186, cornerHeight: 186, transform: nil))
    c.clip()
    c.setShouldAntialias(false)
    for i in 0..<64 {
        c.setFillColor(mix([63, 74, 87], [35, 42, 50], CGFloat(i) / 63))
        c.fill(CGRect(x: 100, y: 100 + CGFloat(i) * 12.875, width: 824, height: 824))
    }
    c.restoreGState()

    c.saveGState()
    let p = CGMutablePath()
    p.move(to: CGPoint(x: 282, y: 730))
    p.addLine(to: CGPoint(x: 282, y: 294))
    p.addLine(to: CGPoint(x: 478, y: 294))
    p.addCurve(to: CGPoint(x: 628, y: 428), control1: CGPoint(x: 570, y: 294), control2: CGPoint(x: 628, y: 346))
    p.addCurve(to: CGPoint(x: 538, y: 552), control1: CGPoint(x: 628, y: 490), control2: CGPoint(x: 594, y: 534))
    p.addLine(to: CGPoint(x: 650, y: 730))
    p.addLine(to: CGPoint(x: 538, y: 730))
    p.addLine(to: CGPoint(x: 440, y: 566))
    p.addLine(to: CGPoint(x: 378, y: 566))
    p.addLine(to: CGPoint(x: 378, y: 730))
    p.closeSubpath()
    p.move(to: CGPoint(x: 378, y: 484))
    p.addLine(to: CGPoint(x: 470, y: 484))
    p.addCurve(to: CGPoint(x: 532, y: 429), control1: CGPoint(x: 510, y: 484), control2: CGPoint(x: 532, y: 464))
    p.addCurve(to: CGPoint(x: 470, y: 374), control1: CGPoint(x: 532, y: 394), control2: CGPoint(x: 510, y: 374))
    p.addLine(to: CGPoint(x: 378, y: 374))
    p.closeSubpath()
    c.addPath(p)
    c.clip()
    c.setShouldAntialias(false)
    // From the top left to the bottom right of the letter.
    let box = p.boundingBox
    for i in 0..<64 {
        let t = CGFloat(i) / 64 * 2
        c.setFillColor(mix([255, 180, 84], [240, 101, 60], CGFloat(i) / 63))
        c.move(to: CGPoint(x: box.minX + t * box.width, y: box.minY))
        c.addLine(to: CGPoint(x: box.minX + 3 * box.width, y: box.minY))
        c.addLine(to: CGPoint(x: box.minX + 3 * box.width, y: box.maxY))
        c.addLine(to: CGPoint(x: box.minX + (t - 1) * box.width, y: box.maxY))
        c.fillPath()
    }
    c.restoreGState()

    c.addPath(CGPath(roundedRect: CGRect(x: 722, y: 294, width: 28, height: 436), cornerWidth: 6, cornerHeight: 6, transform: nil))
    c.setFillColor(mix([244, 247, 250], [244, 247, 250], 0))
    c.fillPath()
    return NSBitmapImageRep(cgImage: c.makeImage()!).representation(using: .png, properties: [:])!
}

func number(_ n: Int) -> Data { withUnsafeBytes(of: UInt32(n).bigEndian) { Data($0) } }

// Pictures for screens with double resolution serve as the next size, too.
var parts = Data()
for (type, size) in [("ic11", 32), ("ic12", 64), ("ic07", 128), ("ic13", 256), ("ic14", 512), ("ic10", 1024)] {
    let png = draw(size)
    parts += type.data(using: .ascii)! + number(png.count + 8) + png
}
let icon = "icns".data(using: .ascii)! + number(parts.count + 8) + parts
try! icon.write(to: URL(fileURLWithPath: "assets/icon.icns"))
print("assets/icon.icns", icon.count)
