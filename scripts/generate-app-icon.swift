// Run with swift scripts/generate-app-icon.swift on macOS.
import AppKit

func png(_ image: NSImage, at size: Int) throws -> Data {
    guard let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0
    ), let context = NSGraphicsContext(bitmapImageRep: bitmap) else {
        throw CocoaError(.fileWriteUnknown)
    }

    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    NSGraphicsContext.current = context
    let bounds = NSRect(x: 0, y: 0, width: size, height: size)
    NSColor.clear.setFill()
    bounds.fill(using: .copy)
    image.draw(in: bounds)
    guard let data = bitmap.representation(using: .png, properties: [:]) else {
        throw CocoaError(.fileWriteUnknown)
    }
    return data
}

func generate() throws {
    let files = FileManager.default
    let bundle = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("native/bundle")
    let source = bundle.appendingPathComponent("AppIcon.svg")
    guard let image = NSImage(contentsOf: source) else {
        throw CocoaError(.fileReadCorruptFile, userInfo: [NSURLErrorKey: source])
    }

    let temporary = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let iconset = temporary.appendingPathComponent("AppIcon.iconset")
    try files.createDirectory(at: iconset, withIntermediateDirectories: true)
    defer { try? files.removeItem(at: temporary) }

    let sizes: [(Int, [String])] = [
        (16, ["16x16"]),
        (32, ["16x16@2x", "32x32"]),
        (64, ["32x32@2x"]),
        (128, ["128x128"]),
        (256, ["128x128@2x", "256x256"]),
        (512, ["256x256@2x", "512x512"]),
        (1024, ["512x512@2x"]),
    ]
    for (size, names) in sizes {
        let data = try png(image, at: size)
        for name in names {
            try data.write(to: iconset.appendingPathComponent("icon_\(name).png"))
        }
    }

    let output = temporary.appendingPathComponent("AppIcon.icns")
    let iconutil = Process()
    iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
    iconutil.arguments = ["--convert", "icns", "--output", output.path, iconset.path]
    try iconutil.run()
    iconutil.waitUntilExit()
    guard iconutil.terminationStatus == 0 else { throw CocoaError(.fileWriteUnknown) }
    try Data(contentsOf: output).write(to: bundle.appendingPathComponent("AppIcon.icns"), options: .atomic)
}

try generate()
