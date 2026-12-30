#!/usr/bin/env bash
# 一键交叉编译并部署到 Luckfox Pico Mini B（默认 RNDIS IP: 172.32.0.93）
set -euo pipefail

BOARD_HOST="${BOARD_HOST:-root@172.32.0.93}"
REMOTE_DIR="${REMOTE_DIR:-/root}"
TARGET="armv7-unknown-linux-musleabihf"
PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${PROJECT_DIR}/target/${TARGET}/release/luckfox-kvm"

"${PROJECT_DIR}/scripts/build_arm.sh"

echo "上传二进制与板端脚本到 ${BOARD_HOST}:${REMOTE_DIR}/ ..."
scp "${BIN}" \
  "${PROJECT_DIR}/scripts/enable_hid.sh" \
  "${PROJECT_DIR}/scripts/start_video_ms2109.sh" \
  "${PROJECT_DIR}/scripts/99-ms2109-kvm.rules" \
  "${BOARD_HOST}:${REMOTE_DIR}/"

echo "设置权限并启动 luckfox-kvm（按 Ctrl+C 停止）..."
ssh -t "${BOARD_HOST}" "chmod +x ${REMOTE_DIR}/luckfox-kvm ${REMOTE_DIR}/enable_hid.sh ${REMOTE_DIR}/start_video_ms2109.sh && ${REMOTE_DIR}/luckfox-kvm"
