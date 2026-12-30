#!/usr/bin/env bash
# macOS 免 RNDIS 驱动一键部署脚本：交叉编译 -> ADB 推送到 /userdata/kvm -> 启用 HID -> 启动并转发 8080
set -euo pipefail

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
TARGET="armv7-unknown-linux-musleabihf"
PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${PROJECT_DIR}/target/${TARGET}/release/luckfox-kvm"
REMOTE_DIR="${REMOTE_DIR:-/userdata/kvm}"

"${PROJECT_DIR}/scripts/build_arm.sh"

echo "检查 ADB 连接..."
adb wait-for-device
adb shell "mkdir -p ${REMOTE_DIR} /userdata/isos"

echo "停止旧进程并推送新二进制到 ${REMOTE_DIR}..."
adb shell "killall luckfox-kvm 2>/dev/null || true"
adb push "${BIN}" "${REMOTE_DIR}/luckfox-kvm"
adb push "${PROJECT_DIR}/scripts/enable_hid.sh" "${REMOTE_DIR}/enable_hid.sh"
adb push "${PROJECT_DIR}/scripts/start_video_ms2109.sh" "${REMOTE_DIR}/start_video_ms2109.sh"
adb push "${PROJECT_DIR}/scripts/S99luckfox-kvm" "/etc/init.d/S99luckfox-kvm"
adb shell "chmod +x ${REMOTE_DIR}/luckfox-kvm ${REMOTE_DIR}/enable_hid.sh ${REMOTE_DIR}/start_video_ms2109.sh /etc/init.d/S99luckfox-kvm && sync"

if ! adb shell "test -e /dev/hidg0"; then
  echo "挂载 /dev/hidg0~/dev/hidg2（USB 会短暂重枚举 ~1 秒）..."
  adb shell "setsid sh -c '${REMOTE_DIR}/enable_hid.sh >/tmp/enable_hid.log 2>&1' </dev/null >/dev/null 2>&1 &" || true
  sleep 2
  adb wait-for-device
fi

echo "后台启动 luckfox-kvm（日志落盘至 /tmp/luckfox-kvm.log）..."
adb shell ': >/tmp/luckfox-kvm.log; start-stop-daemon -S -b -m -p /tmp/luckfox-kvm.pid -x /bin/sh -- -c "exec '"${REMOTE_DIR}"'/luckfox-kvm --iso-dir /userdata/isos >>/tmp/luckfox-kvm.log 2>&1"'
sleep 1
adb forward tcp:8080 tcp:8080

echo "部署成功！请打开："
echo "  Web 控制台 : http://127.0.0.1:8080"
echo "  MCP 端点   : http://127.0.0.1:8080/mcp"
