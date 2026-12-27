import AppKit
import CoreGraphics
import Foundation

func drawAppIcon(in ctx: CGContext, pixelSize: CGFloat) {
    let rect = CGRect(x: 0, y: 0, width: pixelSize, height: pixelSize)
    ctx.clear(rect)

    let inset = pixelSize * 0.08
    let bgRect = rect.insetBy(dx: inset, dy: inset)
    let corner = bgRect.width * 0.225
    let bgPath = CGPath(roundedRect: bgRect, cornerWidth: corner, cornerHeight: corner, transform: nil)

    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    ctx.saveGState()
    ctx.addPath(bgPath)
    ctx.clip()

    let gradientColors = [
        CGColor(colorSpace: colorSpace, components: [0.125, 0.138, 0.165, 1.0])!,
        CGColor(colorSpace: colorSpace, components: [0.078, 0.086, 0.102, 1.0])!
    ] as CFArray
    let locations: [CGFloat] = [0.0, 1.0]
    if let gradient = CGGradient(colorsSpace: colorSpace, colors: gradientColors, locations: locations) {
        ctx.drawLinearGradient(
            gradient,
            start: CGPoint(x: bgRect.midX, y: bgRect.maxY),
            end: CGPoint(x: bgRect.midX, y: bgRect.minY),
            options: []
        )
    }
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(bgPath)
    ctx.setStrokeColor(CGColor(colorSpace: colorSpace, components: [1.0, 1.0, 1.0, 0.16])!)
    ctx.setLineWidth(max(1.0, pixelSize * 0.012))
    ctx.strokePath()
    ctx.restoreGState()

    let barHeights: [CGFloat] = [0.24, 0.48, 0.82, 0.62, 0.34]
    let barWidth = bgRect.width * 0.072
    let barSpacing = bgRect.width * 0.048
    let totalBarsW = CGFloat(barHeights.count) * barWidth + CGFloat(barHeights.count - 1) * barSpacing
    let startX = bgRect.midX - totalBarsW * 0.5
    let maxBarH = bgRect.height * 0.48

    for (index, normH) in barHeights.enumerated() {
        let barH = max(barWidth, maxBarH * normH)
        let x = startX + CGFloat(index) * (barWidth + barSpacing)
        let y = bgRect.midY - barH * 0.5
        let barRect = CGRect(x: x, y: y, width: barWidth, height: barH)
        let barPath = CGPath(roundedRect: barRect, cornerWidth: barWidth * 0.5, cornerHeight: barWidth * 0.5, transform: nil)
        ctx.addPath(barPath)
        if index == 2 {
            ctx.setFillColor(CGColor(colorSpace: colorSpace, components: [0.960, 0.336, 0.240, 1.0])!)
        } else {
            ctx.setFillColor(CGColor(colorSpace: colorSpace, components: [0.956, 0.952, 0.944, 0.94])!)
        }
        ctx.fillPath()
    }
}

func writePNG(pixelSize: Int, to url: URL) throws {
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: pixelSize,
        pixelsHigh: pixelSize,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .calibratedRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    ) else {
        throw NSError(domain: "com.voxflow.icon", code: 1)
    }

    NSGraphicsContext.saveGraphicsState()
    guard let nsCtx = NSGraphicsContext(bitmapImageRep: rep) else {
        NSGraphicsContext.restoreGraphicsState()
        throw NSError(domain: "com.voxflow.icon", code: 2)
    }
    NSGraphicsContext.current = nsCtx
    drawAppIcon(in: nsCtx.cgContext, pixelSize: CGFloat(pixelSize))
    NSGraphicsContext.restoreGraphicsState()

    guard let pngData = rep.representation(using: .png, properties: [:]) else {
        throw NSError(domain: "com.voxflow.icon", code: 3)
    }
    try pngData.write(to: url, options: .atomic)
}

func writeMenuBarTemplatePDF(to url: URL) throws {
    var mediaBox = CGRect(x: 0, y: 0, width: 18, height: 18)
    guard let pdfCtx = CGContext(url as CFURL, mediaBox: &mediaBox, nil) else {
        throw NSError(domain: "com.voxflow.icon", code: 4)
    }
    pdfCtx.beginPDFPage(nil)
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    pdfCtx.setFillColor(CGColor(colorSpace: colorSpace, components: [0.0, 0.0, 0.0, 1.0])!)

    let heights: [CGFloat] = [5.0, 10.0, 14.0, 9.0, 5.0]
    let barW: CGFloat = 1.8
    let gap: CGFloat = 1.4
    let totalW = CGFloat(heights.count) * barW + CGFloat(heights.count - 1) * gap
    let originX = (18.0 - totalW) * 0.5

    for (idx, h) in heights.enumerated() {
        let x = originX + CGFloat(idx) * (barW + gap)
        let y = (18.0 - h) * 0.5
        let rect = CGRect(x: x, y: y, width: barW, height: h)
        let path = CGPath(roundedRect: rect, cornerWidth: barW * 0.5, cornerHeight: barW * 0.5, transform: nil)
        pdfCtx.addPath(path)
        pdfCtx.fillPath()
    }
    pdfCtx.endPDFPage()
    pdfCtx.closePDF()
}

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write(Data("Usage: generate_macos_icons.swift <ResourcesDir>\n".utf8))
    exit(1)
}

let resourcesDir = URL(fileURLWithPath: args[1], isDirectory: true)
try FileManager.default.createDirectory(at: resourcesDir, withIntermediateDirectories: true)

let iconsetDir = resourcesDir.appendingPathComponent("AppIcon.iconset", isDirectory: true)
try? FileManager.default.removeItem(at: iconsetDir)
try FileManager.default.createDirectory(at: iconsetDir, withIntermediateDirectories: true)

let specs: [(String, Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024)
]

for (filename, pixels) in specs {
    try writePNG(pixelSize: pixels, to: iconsetDir.appendingPathComponent(filename))
}

let icnsOut = resourcesDir.appendingPathComponent("AppIcon.icns")
let proc = Process()
proc.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
proc.arguments = ["-c", "icns", iconsetDir.path, "-o", icnsOut.path]
try proc.run()
proc.waitUntilExit()
try? FileManager.default.removeItem(at: iconsetDir)
guard proc.terminationStatus == 0 else {
    FileHandle.standardError.write(Data("iconutil failed generating AppIcon.icns\n".utf8))
    exit(2)
}

try writeMenuBarTemplatePDF(to: resourcesDir.appendingPathComponent("VoxFlowInputIcon.pdf"))
