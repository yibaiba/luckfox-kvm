#!/usr/bin/env python3
"""
Luckfox KVM 跨平台 AI 视觉卸载服务（Windows / Linux / macOS 三端通用）

用途：
  Luckfox Pico Mini B 仅有 32.8 MB Linux 可用内存，跑不动 OCR 与图像处理。
  在你的 Windows / Linux / macOS 电脑上启动本脚本后，小板子只需传入：
      luckfox-kvm --vision-worker http://<电脑IP>:9090
  即可把 OCR 坐标框识别（kvm_ocr / kvm_click_text）与截图坐标网格/局部裁剪
  （kvm_screenshot grid=true / crop=[...]）透明卸载到电脑上执行（~100-250ms）！

支持的 OCR 引擎（--engine auto 自动按以下优先级检测）：
  1. rapidocr  : pip install rapidocr-onnxruntime pillow  （最轻量，直接跑 Paddle PP-OCRv4 ONNX，几十 MB）
  2. paddleocr : pip install paddlepaddle paddleocr pillow（百度原版，支持 PP-OCRv4/v5 及 NVIDIA GPU）
  3. vision    : macOS 原生 scripts/ocr_macos_vision.sh   （免安装依赖兜底）

用法示例：
  # 1. 启动 HTTP 服务供开发板连接（默认监听 0.0.0.0:9090）
  python3 scripts/vision_worker.py --port 9090 --engine auto
  python3 scripts/vision_worker.py --port 9090 --engine paddleocr

  # 2. 单次命令行模式（也可直接配合 --ocr-cmd 使用）
  python3 scripts/vision_worker.py --ocr snapshot.jpg
"""

import argparse
import io
import json
import os
import platform
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

SCRIPT_DIR = Path(__file__).resolve().parent

try:
    from PIL import Image, ImageDraw, ImageFont
    HAS_PILLOW = True
except Exception:
    HAS_PILLOW = False


def _polygon_to_norm_box(poly, img_w: float, img_h: float):
    """将 4 点多边形 [[x1,y1],[x2,y2],[x3,y3],[x4,y4]] 转为归一化中心坐标与宽高"""
    xs = [float(p[0]) for p in poly]
    ys = [float(p[1]) for p in poly]
    min_x, max_x = min(xs), max(xs)
    min_y, max_y = min(ys), max(ys)
    cx = max(0.0, min(1.0, ((min_x + max_x) / 2.0) / max(1.0, img_w)))
    cy = max(0.0, min(1.0, ((min_y + max_y) / 2.0) / max(1.0, img_h)))
    w = max(0.0, min(1.0, (max_x - min_x) / max(1.0, img_w)))
    h = max(0.0, min(1.0, (max_y - min_y) / max(1.0, img_h)))
    return round(cx, 4), round(cy, 4), round(w, 4), round(h, 4)


def _sort_boxes(boxes):
    """按人类阅读顺序排序（先按行从上到下，同行从左到右）"""
    # 使用 0.015 高度分桶避免同行微小垂直抖动打乱顺序
    return sorted(boxes, key=lambda b: (round(b["y_pct"] / 0.015), b["x_pct"]))


class VisionEngine:
    def __init__(self, preferred: str = "auto", use_gpu: bool = False):
        self.preferred = preferred
        self.use_gpu = use_gpu
        self.ocr_kind = "none"
        self._ocr_instance = None
        self._ocr_lock = threading.Lock()
        self._init_ocr()

    def _init_ocr(self):
        candidates = (
            ["rapidocr", "paddleocr", "vision"]
            if self.preferred == "auto"
            else [self.preferred]
        )
        errors = []
        for kind in candidates:
            if kind == "rapidocr":
                try:
                    from rapidocr_onnxruntime import RapidOCR  # type: ignore
                    self._ocr_instance = RapidOCR()
                    self.ocr_kind = "rapidocr"
                    return
                except Exception as e:
                    errors.append(f"rapidocr: {e}")
            elif kind == "paddleocr":
                try:
                    from paddleocr import PaddleOCR  # type: ignore
                    # 兼容 PaddleOCR v2 与 v3 参数差异
                    try:
                        self._ocr_instance = PaddleOCR(
                            use_angle_cls=False, lang="ch", use_gpu=self.use_gpu, show_log=False
                        )
                    except TypeError:
                        self._ocr_instance = PaddleOCR(lang="ch")
                    self.ocr_kind = "paddleocr"
                    return
                except Exception as e:
                    errors.append(f"paddleocr: {e}")
            elif kind == "vision":
                sh = SCRIPT_DIR / "ocr_macos_vision.sh"
                if platform.system() == "Darwin" and sh.is_file():
                    self._ocr_instance = str(sh)
                    self.ocr_kind = "apple-vision"
                    return
                errors.append("vision: only available on macOS")

        print("[VisionWorker] 警告：未检测到可用 OCR 引擎（仅网格/裁剪可用）。原因：", "; ".join(errors))

    def _jpeg_size(self, jpeg_bytes: bytes):
        if HAS_PILLOW:
            with Image.open(io.BytesIO(jpeg_bytes)) as im:
                return float(im.width), float(im.height)
        return 1920.0, 1080.0

    def run_ocr(self, jpeg_bytes: bytes) -> dict:
        t0 = time.time()
        if self.ocr_kind == "none":
            raise RuntimeError(
                "未安装 OCR 引擎。请执行 `pip install rapidocr-onnxruntime pillow` 或 `pip install paddlepaddle paddleocr pillow`"
            )

        if self.ocr_kind == "apple-vision":
            with tempfile.NamedTemporaryFile(suffix=".jpg", delete=False) as tf:
                tf.write(jpeg_bytes)
                tmp_path = tf.name
            try:
                out = subprocess.check_output([self._ocr_instance, tmp_path], timeout=30)
                parsed = json.loads(out.decode("utf-8"))
                parsed["engine"] = "apple-vision"
                parsed["elapsed_ms"] = int((time.time() - t0) * 1000)
                return parsed
            finally:
                try:
                    os.remove(tmp_path)
                except OSError:
                    pass

        img_w, img_h = self._jpeg_size(jpeg_bytes)
        boxes = []

        with self._ocr_lock:
            if self.ocr_kind == "rapidocr":
                result, _ = self._ocr_instance(jpeg_bytes)
                if result:
                    for item in result:
                        poly, text, conf = item[0], str(item[1]), float(item[2])
                        cx, cy, w, h = _polygon_to_norm_box(poly, img_w, img_h)
                        boxes.append({
                            "text": text,
                            "x_pct": cx,
                            "y_pct": cy,
                            "w_pct": w,
                            "h_pct": h,
                            "confidence": round(conf, 3),
                        })
            elif self.ocr_kind == "paddleocr":
                with tempfile.NamedTemporaryFile(suffix=".jpg", delete=False) as tf:
                    tf.write(jpeg_bytes)
                    tmp_path = tf.name
                try:
                    if hasattr(self._ocr_instance, "predict") and not hasattr(self._ocr_instance, "ocr"):
                        res = self._ocr_instance.predict(tmp_path)
                        for page in res or []:
                            texts = page.get("rec_texts", []) if isinstance(page, dict) else []
                            scores = page.get("rec_scores", []) if isinstance(page, dict) else []
                            polys = page.get("dt_polys", []) if isinstance(page, dict) else []
                            for poly, txt, sc in zip(polys, texts, scores):
                                cx, cy, w, h = _polygon_to_norm_box(poly, img_w, img_h)
                                boxes.append({
                                    "text": str(txt),
                                    "x_pct": cx,
                                    "y_pct": cy,
                                    "w_pct": w,
                                    "h_pct": h,
                                    "confidence": round(float(sc), 3),
                                })
                    else:
                        res = self._ocr_instance.ocr(tmp_path, cls=False)
                        for page in res or []:
                            if not page:
                                continue
                            # 兼容 PaddleOCR v3 ocr() 返回 dict 列表
                            if isinstance(page, dict) and "rec_texts" in page:
                                for poly, txt, sc in zip(
                                    page.get("dt_polys", []),
                                    page.get("rec_texts", []),
                                    page.get("rec_scores", []),
                                ):
                                    cx, cy, w, h = _polygon_to_norm_box(poly, img_w, img_h)
                                    boxes.append({
                                        "text": str(txt),
                                        "x_pct": cx,
                                        "y_pct": cy,
                                        "w_pct": w,
                                        "h_pct": h,
                                        "confidence": round(float(sc), 3),
                                    })
                            else:
                                # 经典 PaddleOCR v2: [[poly, (text, conf)], ...]
                                for line in page:
                                    poly = line[0]
                                    text, conf = line[1][0], float(line[1][1])
                                    cx, cy, w, h = _polygon_to_norm_box(poly, img_w, img_h)
                                    boxes.append({
                                        "text": str(text),
                                        "x_pct": cx,
                                        "y_pct": cy,
                                        "w_pct": w,
                                        "h_pct": h,
                                        "confidence": round(conf, 3),
                                    })
                finally:
                    try:
                        os.remove(tmp_path)
                    except OSError:
                        pass

        boxes = _sort_boxes(boxes)
        return {
            "engine": self.ocr_kind,
            "elapsed_ms": int((time.time() - t0) * 1000),
            "text": "\n".join(b["text"] for b in boxes),
            "boxes": boxes,
        }

    def annotate(
        self,
        jpeg_bytes: bytes,
        grid: bool = True,
        crop=(0.0, 0.0, 1.0, 1.0),
        cursor=None,
    ) -> bytes:
        x1, y1, x2, y2 = crop
        x1 = max(0.0, min(0.98, float(x1)))
        y1 = max(0.0, min(0.98, float(y1)))
        x2 = max(x1 + 0.02, min(1.0, float(x2)))
        y2 = max(y1 + 0.02, min(1.0, float(y2)))

        if HAS_PILLOW:
            with Image.open(io.BytesIO(jpeg_bytes)) as src_im:
                im = src_im.convert("RGB")
                full_w, full_h = im.size
                left = int(round(x1 * full_w))
                top = int(round(y1 * full_h))
                right = max(left + 16, int(round(x2 * full_w)))
                bottom = max(top + 16, int(round(y2 * full_h)))
                im = im.crop((left, top, min(full_w, right), min(full_h, bottom)))
                out_w, out_h = im.size

                overlay = Image.new("RGBA", (out_w, out_h), (0, 0, 0, 0))
                draw = ImageDraw.Draw(overlay)
                span_x = x2 - x1
                span_y = y2 - y1

                if grid:
                    try:
                        font = ImageFont.load_default()
                    except Exception:
                        font = None
                    for i in range(1, 10):
                        frac = i / 10.0
                        px = int(round(frac * out_w))
                        py = int(round(frac * out_h))
                        draw.line([(px, 0), (px, out_h)], fill=(0, 230, 255, 115), width=1)
                        draw.line([(0, py), (out_w, py)], fill=(0, 230, 255, 115), width=1)

                        gx = x1 + frac * span_x
                        gy = y1 + frac * span_y
                        lx = f"{gx:.2f}"
                        ly = f"{gy:.2f}"
                        draw.rectangle([px + 2, 2, px + 34, 16], fill=(0, 0, 0, 165))
                        draw.text((px + 4, 3), lx, fill=(255, 245, 60, 255), font=font)
                        draw.rectangle([2, py + 2, 34, py + 16], fill=(0, 0, 0, 165))
                        draw.text((4, py + 3), ly, fill=(255, 245, 60, 255), font=font)

                if cursor is not None:
                    cx, cy = cursor
                    if x1 <= cx <= x2 and y1 <= cy <= y2:
                        px = int(round(((cx - x1) / span_x) * out_w))
                        py = int(round(((cy - y1) / span_y) * out_h))
                        r = 12
                        red = (255, 50, 65, 240)
                        draw.ellipse([px - r, py - r, px + r, py + r], outline=red, width=2)
                        draw.line([(px - r - 4, py), (px + r + 4, py)], fill=red, width=2)
                        draw.line([(px, py - r - 4), (px, py + r + 4)], fill=red, width=2)

                merged = Image.alpha_composite(im.convert("RGBA"), overlay).convert("RGB")
                buf = io.BytesIO()
                merged.save(buf, format="JPEG", quality=86)
                return buf.getvalue()

        # macOS 未装 Pillow 时自动回退到原生 CoreGraphics 脚本
        mac_sh = SCRIPT_DIR / "annotate_macos.sh"
        if platform.system() == "Darwin" and mac_sh.is_file():
            with tempfile.NamedTemporaryFile(suffix=".jpg", delete=False) as tf_in, \
                 tempfile.NamedTemporaryFile(suffix=".jpg", delete=False) as tf_out:
                tf_in.write(jpeg_bytes)
                in_p, out_p = tf_in.name, tf_out.name
            try:
                cmd = [str(mac_sh), in_p, out_p, "1" if grid else "0", f"{x1:.4f}", f"{y1:.4f}", f"{x2:.4f}", f"{y2:.4f}"]
                if cursor is not None:
                    cmd.extend([f"{cursor[0]:.4f}", f"{cursor[1]:.4f}"])
                subprocess.check_call(cmd, timeout=15)
                return Path(out_p).read_bytes()
            finally:
                for p in (in_p, out_p):
                    try:
                        os.remove(p)
                    except OSError:
                        pass

        raise RuntimeError("未安装 Pillow，无法裁剪或叠绘网格。请执行 `pip install pillow`")


def make_handler(engine: VisionEngine):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            print(f"[VisionWorker] {self.address_string()} - {fmt % args}")

        def _send_json(self, status: int, obj: dict):
            data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            parsed = urlparse(self.path)
            if parsed.path in ("/", "/health"):
                self._send_json(200, {
                    "ok": True,
                    "ocr_engine": engine.ocr_kind,
                    "pillow": HAS_PILLOW,
                    "platform": platform.system(),
                })
            else:
                self._send_json(404, {"ok": False, "error": "Not Found"})

        def do_POST(self):
            parsed = urlparse(self.path)
            length = int(self.headers.get("Content-Length", "0"))
            if length <= 0 or length > 8 * 1024 * 1024:
                self._send_json(400, {"ok": False, "error": "invalid body length"})
                return
            body = self.rfile.read(length)

            if parsed.path == "/ocr":
                try:
                    res = engine.run_ocr(body)
                    self._send_json(200, res)
                except Exception as e:
                    self._send_json(500, {"ok": False, "error": str(e)})
            elif parsed.path == "/annotate":
                qs = parse_qs(parsed.query)
                grid = qs.get("grid", ["1"])[0] in ("1", "true", "True")
                x1 = float(qs.get("x1", ["0.0"])[0])
                y1 = float(qs.get("y1", ["0.0"])[0])
                x2 = float(qs.get("x2", ["1.0"])[0])
                y2 = float(qs.get("y2", ["1.0"])[0])
                cursor = None
                if "cx" in qs and "cy" in qs:
                    cursor = (float(qs["cx"][0]), float(qs["cy"][0]))
                try:
                    out_jpg = engine.annotate(body, grid=grid, crop=(x1, y1, x2, y2), cursor=cursor)
                    self.send_response(200)
                    self.send_header("Content-Type", "image/jpeg")
                    self.send_header("Content-Length", str(len(out_jpg)))
                    self.end_headers()
                    self.wfile.write(out_jpg)
                except Exception as e:
                    self._send_json(500, {"ok": False, "error": str(e)})
            else:
                self._send_json(404, {"ok": False, "error": "Not Found"})

    return Handler


def main():
    parser = argparse.ArgumentParser(description="Luckfox KVM 跨平台 OCR 与截图网格标注服务")
    parser.add_argument("--host", default="0.0.0.0", help="监听地址（默认 0.0.0.0）")
    parser.add_argument("--port", type=int, default=9090, help="监听端口（默认 9090）")
    parser.add_argument(
        "--engine",
        choices=["auto", "rapidocr", "paddleocr", "vision"],
        default="auto",
        help="OCR 引擎选择（默认 auto：rapidocr -> paddleocr -> macOS vision）",
    )
    parser.add_argument("--gpu", action="store_true", help="使用 PaddleOCR 时启用 CUDA GPU 加速")
    parser.add_argument("--ocr", metavar="IMAGE", help="单次命令行 OCR 模式，直接输出 JSON 到 stdout")
    parser.add_argument(
        "--annotate",
        nargs="+",
        metavar="ARG",
        help="单次命令行标注模式：<in.jpg> <out.jpg> <grid:0|1> <x1> <y1> <x2> <y2> [cx] [cy]",
    )
    args = parser.parse_args()

    engine = VisionEngine(preferred=args.engine, use_gpu=args.gpu)

    if args.ocr:
        img_bytes = Path(args.ocr).read_bytes()
        print(json.dumps(engine.run_ocr(img_bytes), ensure_ascii=False))
        return

    if args.annotate:
        a = args.annotate
        if len(a) < 7:
            raise SystemExit("用法: --annotate <in.jpg> <out.jpg> <grid:0|1> <x1> <y1> <x2> <y2> [cx] [cy]")
        cursor = (float(a[7]), float(a[8])) if len(a) >= 9 else None
        out = engine.annotate(
            Path(a[0]).read_bytes(),
            grid=(a[2] in ("1", "true", "True")),
            crop=(float(a[3]), float(a[4]), float(a[5]), float(a[6])),
            cursor=cursor,
        )
        Path(a[1]).write_bytes(out)
        return

    server = ThreadingHTTPServer((args.host, args.port), make_handler(engine))
    print(f"[VisionWorker] 已启动: http://{args.host}:{args.port} (OCR={engine.ocr_kind}, Pillow={HAS_PILLOW})")
    print(f"[VisionWorker] 开发板启动参数示例: luckfox-kvm --vision-worker http://<本机局域网IP>:{args.port}")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\n[VisionWorker] 已退出")


if __name__ == "__main__":
    main()
