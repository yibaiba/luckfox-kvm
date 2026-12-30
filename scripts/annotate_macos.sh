#!/usr/bin/env bash
# macOS 原生 CoreGraphics 截图局部裁剪与归一化坐标标尺叠绘脚本（首次自动编译缓存，~30ms）
# 用于给 AI 多模态视觉定位叠加 0.1~0.9 坐标标尺、局部放大裁剪与当前光标红圈。
# 用法：./scripts/annotate_macos.sh <in.jpg> <out.jpg> <grid:0|1> <x1> <y1> <x2> <y2> [cursor_x] [cursor_y]

set -euo pipefail

if [ $# -lt 7 ]; then
  echo "用法: $0 <in.jpg> <out.jpg> <grid:0|1> <x1> <y1> <x2> <y2> [cursor_x] [cursor_y]" >&2
  exit 2
fi

CACHE_BIN="/tmp/luckfox_annotate_v1_bin"
SRC_FILE="/tmp/luckfox_annotate_v1.swift"

if [ ! -x "$CACHE_BIN" ]; then
  cat > "$SRC_FILE" << 'EOF'
import Foundation
import CoreGraphics
import ImageIO
import AppKit

guard CommandLine.arguments.count >= 8 else {
    fputs("missing args\n", stderr)
    exit(2)
}

let inPath = CommandLine.arguments[1]
let outPath = CommandLine.arguments[2]
let drawGrid = CommandLine.arguments[3] == "1" || CommandLine.arguments[3] == "true"
let x1 = max(0.0, min(1.0, Double(CommandLine.arguments[4]) ?? 0.0))
let y1 = max(0.0, min(1.0, Double(CommandLine.arguments[5]) ?? 0.0))
let x2 = max(x1 + 0.02, min(1.0, Double(CommandLine.arguments[6]) ?? 1.0))
let y2 = max(y1 + 0.02, min(1.0, Double(CommandLine.arguments[7]) ?? 1.0))
let cursorX: Double? = CommandLine.arguments.count >= 9 ? Double(CommandLine.arguments[8]) : nil
let cursorY: Double? = CommandLine.arguments.count >= 10 ? Double(CommandLine.arguments[9]) : nil

let inUrl = URL(fileURLWithPath: inPath)
guard let src = CGImageSourceCreateWithURL(inUrl as CFURL, nil),
      let fullImg = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    fputs("failed to load image\n", stderr)
    exit(1)
}

let fullW = Double(fullImg.width)
let fullH = Double(fullImg.height)
let cropRect = CGRect(
    x: (x1 * fullW).rounded(),
    y: (y1 * fullH).rounded(),
    width: max(16.0, ((x2 - x1) * fullW).rounded()),
    height: max(16.0, ((y2 - y1) * fullH).rounded())
)

guard let cropped = fullImg.cropping(to: cropRect) else {
    fputs("crop failed\n", stderr)
    exit(1)
}

let outW = cropped.width
let outH = cropped.height
guard let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil,
    pixelsWide: outW,
    pixelsHigh: outH,
    bitsPerSample: 8,
    samplesPerPixel: 4,
    hasAlpha: true,
    isPlanar: false,
    colorSpaceName: .deviceRGB,
    bytesPerRow: 0,
    bitsPerPixel: 0
) else {
    fputs("bitmap init failed\n", stderr)
    exit(1)
}

NSGraphicsContext.saveGraphicsState()
guard let nsCtx = NSGraphicsContext(bitmapImageRep: rep) else {
    fputs("graphics context failed\n", stderr)
    exit(1)
}
NSGraphicsContext.current = nsCtx
let cg = nsCtx.cgContext
cg.draw(cropped, in: CGRect(x: 0, y: 0, width: outW, height: outH))

let spanX = x2 - x1
let spanY = y2 - y1

// 绘制全局归一化标尺网格（即使裁剪放大，刻度依然显示全屏 x_pct/y_pct，AI 可直接拿去点！）
if drawGrid {
    let steps = 10
    let fontSize = max(11.0, min(18.0, Double(min(outW, outH)) / 42.0))
    let attrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.monospacedSystemFont(ofSize: fontSize, weight: .bold),
        .foregroundColor: NSColor(calibratedRed: 1.0, green: 0.96, blue: 0.2, alpha: 0.95),
        .backgroundColor: NSColor(calibratedWhite: 0.0, alpha: 0.62)
    ]

    cg.setStrokeColor(CGColor(red: 0.0, green: 0.9, blue: 1.0, alpha: 0.42))
    cg.setLineWidth(1.0)

    for i in 1..<steps {
        let frac = Double(i) / Double(steps)
        let px = CGFloat(frac * Double(outW))
        let py = CGFloat((1.0 - frac) * Double(outH)) // CoreGraphics y=0 在底部

        // 竖线
        cg.move(to: CGPoint(x: px, y: 0))
        cg.addLine(to: CGPoint(x: px, y: CGFloat(outH)))
        // 横线
        cg.move(to: CGPoint(x: 0, y: py))
        cg.addLine(to: CGPoint(x: CGFloat(outW), y: py))
        cg.strokePath()

        let gx = x1 + frac * spanX
        let gy = y1 + frac * spanY
        let lx = NSString(format: "%.2f", gx)
        let ly = NSString(format: "%.2f", gy)
        lx.draw(at: NSPoint(x: px + 2, y: CGFloat(outH) - fontSize - 6), withAttributes: attrs)
        ly.draw(at: NSPoint(x: 4, y: py + 2), withAttributes: attrs)
    }
}

// 绘制当前鼠标指针参考准星（若在裁剪区域内）
if let cx = cursorX, let cy = cursorY, cx >= x1 && cx <= x2 && cy >= y1 && cy <= y2 {
    let px = CGFloat(((cx - x1) / spanX) * Double(outW))
    let py = CGFloat((1.0 - (cy - y1) / spanY) * Double(outH))
    let r: CGFloat = 12.0
    cg.setStrokeColor(CGColor(red: 1.0, green: 0.2, blue: 0.25, alpha: 0.95))
    cg.setLineWidth(2.5)
    cg.strokeEllipse(in: CGRect(x: px - r, y: py - r, width: r * 2, height: r * 2))
    cg.move(to: CGPoint(x: px - r - 4, y: py))
    cg.addLine(to: CGPoint(x: px + r + 4, y: py))
    cg.move(to: CGPoint(x: px, y: py - r - 4))
    cg.addLine(to: CGPoint(x: px, y: py + r + 4))
    cg.strokePath()
}

NSGraphicsContext.restoreGraphicsState()

guard let jpgData = rep.representation(using: .jpeg, properties: [.compressionFactor: 0.85]) else {
    fputs("jpeg encode failed\n", stderr)
    exit(1)
}
do {
    try jpgData.write(to: URL(fileURLWithPath: outPath))
} catch {
    fputs("write failed: \(error)\n", stderr)
    exit(1)
}
EOF
  swiftc -O "$SRC_FILE" -o "$CACHE_BIN" -framework CoreGraphics -framework ImageIO -framework AppKit -framework Foundation
fi

exec "$CACHE_BIN" "$@"
