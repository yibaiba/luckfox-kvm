#!/bin/sh
# 阶段二：MS2109 HDMI USB 采集棒防踩坑推流桥接脚本（在 Luckfox 板端运行）
#
# 借鉴 PiKVM (ustreamer) 与 One-KVM 的 MS2109 核心避坑策略：
# 1. 先解绑与 MS2109 (534d:2109) 冲突的 snd-usb-audio 音频驱动，避免 UVC 抢占卡死。
# 2. 严格强制使用 hardware MJPEG（切勿拉取 YUYV，USB 2.0 带宽会瞬间打爆并死流）。
# 3. 通过命名管道 (FIFO) 向 luckfox-kvm 输出裸 MJPEG 流，避开 ARMv7 musl time64_t V4L2 ioctl 冲突。
# 4. 内置自动重启循环：当目标主机重启或切换 BIOS/OS 分辨率导致 MS2109 短暂掉流时自动恢复。

set -u

VIDEO_DEV="${VIDEO_DEV:-/dev/video0}"
PIPE_PATH="${PIPE_PATH:-/tmp/luckfox_mjpeg.pipe}"
RES="${RES:-1280x720}"
FPS="${FPS:-30}"

# 1. 解绑 MS2109 的 snd-usb-audio 接口（VID=534d, PID=2109）
unbind_ms2109_audio() {
  for dev_dir in /sys/bus/usb/drivers/snd-usb-audio/*; do
    [ -e "$dev_dir" ] || continue
    parent="$(dirname "$(readlink -f "$dev_dir")")"
    vid="$(cat "$parent/idVendor" 2>/dev/null || true)"
    pid="$(cat "$parent/idProduct" 2>/dev/null || true)"
    if [ "$vid" = "534d" ] && [ "$pid" = "2109" ]; then
      iface="$(basename "$dev_dir")"
      echo "[MS2109] 解绑冲突的 snd-usb-audio 接口: $iface"
      printf "%s" "$iface" > /sys/bus/usb/drivers/snd-usb-audio/unbind 2>/dev/null || true
    fi
  done
}

unbind_ms2109_audio

if [ ! -p "$PIPE_PATH" ]; then
  rm -f "$PIPE_PATH"
  mkfifo "$PIPE_PATH"
fi

echo "[MS2109] 命名管道已就绪: $PIPE_PATH"
echo "[MS2109] 请确保主程序已带参数启动：/root/luckfox-kvm --video-pipe $PIPE_PATH"

while true; do
  # 若网页端切换了画质档位，每次循环自动热读 /tmp/luckfox_video.env
  [ -f /tmp/luckfox_video.env ] && . /tmp/luckfox_video.env
  if [ ! -e "$VIDEO_DEV" ]; then
    echo "[MS2109] 等待 $VIDEO_DEV 上线..."
    sleep 1
    continue
  fi

  unbind_ms2109_audio

  if command -v ffmpeg >/dev/null 2>&1; then
    echo "[MS2109] 使用 ffmpeg 硬件 MJPEG 直通采集 ($RES @ ${FPS}fps) -> $PIPE_PATH"
    ffmpeg -hide_banner -loglevel warning \
      -f v4l2 -input_format mjpeg -video_size "$RES" -framerate "$FPS" -i "$VIDEO_DEV" \
      -c:v copy -f mjpeg - > "$PIPE_PATH" || true
  elif command -v v4l2-ctl >/dev/null 2>&1; then
    W="${RES%x*}"
    H="${RES#*x}"
    echo "[MS2109] 使用 v4l2-ctl 设置 MJPG ($RES) 并推送 -> $PIPE_PATH"
    v4l2-ctl -d "$VIDEO_DEV" --set-fmt-video="width=$W,height=$H,pixelformat=MJPG" || true
    v4l2-ctl -d "$VIDEO_DEV" --stream-mmap=4 --stream-to="$PIPE_PATH" || true
  else
    echo "错误：板端未找到 ffmpeg 或 v4l2-ctl，请在 Buildroot 中启用其一（或改用 ustreamer）。"
    exit 1
  fi

  echo "[MS2109] 采集流中断（可能为目标主机分辨率切换/重启），1 秒后自动重连..."
  sleep 1
done
