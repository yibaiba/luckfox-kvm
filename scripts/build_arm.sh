#!/usr/bin/env bash
# Intel macOS -> Luckfox Pico Mini B (ARMv7 musl 全静态单文件) 交叉编译脚本
set -euo pipefail

TARGET="armv7-unknown-linux-musleabihf"
PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"

if ! rustup target list --installed | grep -q "^${TARGET}$"; then
  echo "缺少 Rust 目标 ${TARGET}，请先运行："
  echo "  rustup target add ${TARGET}"
  exit 1
fi

if ! command -v zig >/dev/null 2>&1; then
  echo "未找到 zig，请先运行："
  echo "  brew install zig"
  exit 1
fi

if ! command -v cargo-zigbuild >/dev/null 2>&1; then
  echo "未找到 cargo-zigbuild，请先运行："
  echo "  cargo install --locked cargo-zigbuild"
  exit 1
fi

cd "$PROJECT_DIR"
echo "开始交叉编译 ${TARGET} (release, 全静态)..."
cargo zigbuild --release --target "${TARGET}"

BIN="${PROJECT_DIR}/target/${TARGET}/release/luckfox-kvm"
echo "编译完成："
ls -lh "${BIN}"
file "${BIN}" || true
