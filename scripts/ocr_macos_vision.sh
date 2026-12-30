#!/usr/bin/env bash
# macOS 原生 Apple Vision 极速离线 OCR 脚本（v2：带归一化坐标框 JSON 输出，~50-120ms）
# 优势：离线零下载、返回每段文字的精确中心点 (x_pct, y_pct) 与边界框 (w_pct, h_pct)，
#       供 Luckfox KVM MCP 的 kvm_ocr 与 kvm_click_text 实现像素级文字点击定位。
# 用法：./scripts/ocr_macos_vision.sh <image_path> [fast|accurate] [--text]

set -euo pipefail

if [ $# -lt 1 ]; then
  echo "用法: $0 <image_path> [fast|accurate] [--text]" >&2
  exit 2
fi

IMG_PATH="$1"
# 注意：Apple Vision 仅 accurate 模式支持中文 (zh-Hans)，fast 模式仅支持拉丁字母
LEVEL="${2:-accurate}"
MODE="${3:---json}"
CACHE_BIN="/tmp/luckfox_vision_ocr_v2_bin"
SRC_FILE="/tmp/luckfox_vision_ocr_v2.swift"

if [ ! -x "$CACHE_BIN" ]; then
  cat > "$SRC_FILE" << 'EOF'
import Foundation
import Vision
import ImageIO

struct OcrBox: Encodable {
    let text: String
    let x_pct: Double
    let y_pct: Double
    let w_pct: Double
    let h_pct: Double
    let confidence: Double
}

struct OcrPayload: Encodable {
    let text: String
    let boxes: [OcrBox]
}

guard CommandLine.arguments.count >= 2 else {
    fputs("missing image path\n", stderr)
    exit(2)
}

let path = CommandLine.arguments[1]
let levelArg = CommandLine.arguments.count >= 3 ? CommandLine.arguments[2] : "fast"
let modeArg = CommandLine.arguments.count >= 4 ? CommandLine.arguments[3] : "--json"
let url = URL(fileURLWithPath: path)

guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
      let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    fputs("failed to load image: \(path)\n", stderr)
    exit(1)
}

let request = VNRecognizeTextRequest()
request.recognitionLevel = (levelArg == "accurate") ? .accurate : .fast
request.recognitionLanguages = ["zh-Hans", "en-US"]
request.usesLanguageCorrection = (levelArg == "accurate")

let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
do {
    try handler.perform([request])
    let observations = request.results ?? []
    var boxes: [OcrBox] = []
    boxes.reserveCapacity(observations.count)

    for obs in observations {
        guard let top = obs.topCandidates(1).first else { continue }
        let bb = obs.boundingBox
        // Vision boundingBox 原点在左下角，转换为屏幕左上角归一化坐标 [0.0, 1.0]
        let cx = Double(bb.origin.x + bb.size.width / 2.0)
        let cy = Double(1.0 - (bb.origin.y + bb.size.height / 2.0))
        let w = Double(bb.size.width)
        let h = Double(bb.size.height)
        boxes.append(OcrBox(
            text: top.string,
            x_pct: (cx * 10000.0).rounded() / 10000.0,
            y_pct: (cy * 10000.0).rounded() / 10000.0,
            w_pct: (w * 10000.0).rounded() / 10000.0,
            h_pct: (h * 10000.0).rounded() / 10000.0,
            confidence: (Double(top.confidence) * 1000.0).rounded() / 1000.0
        ))
    }

    // 按人类阅读顺序（先从上到下分行，同行从左到右）排序
    boxes.sort { a, b in
        if abs(a.y_pct - b.y_pct) > 0.015 {
            return a.y_pct < b.y_pct
        }
        return a.x_pct < b.x_pct
    }

    let plainText = boxes.map { $0.text }.joined(separator: "\n")
    if modeArg == "--text" {
        print(plainText)
    } else {
        let payload = OcrPayload(text: plainText, boxes: boxes)
        let encoder = JSONEncoder()
        let data = try encoder.encode(payload)
        if let str = String(data: data, encoding: .utf8) {
            print(str)
        }
    }
} catch {
    fputs("vision ocr error: \(error)\n", stderr)
    exit(1)
}
EOF
  swiftc -O "$SRC_FILE" -o "$CACHE_BIN" -framework Vision -framework ImageIO -framework Foundation
fi

exec "$CACHE_BIN" "$IMG_PATH" "$LEVEL" "$MODE"
