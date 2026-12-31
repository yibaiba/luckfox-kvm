#!/bin/sh
# Keep UAC bound. Only auto-select MS2109 UVC capture interfaces, never ISP nodes.
set -eu
PIPE_PATH=${PIPE_PATH:-/tmp/luckfox_mjpeg.pipe}
RES=${RES:-1280x720}
FPS=${FPS:-30}
requested=${VIDEO_DEV:-}

find_camera() {
  for entry in /sys/class/video4linux/video*; do
    [ -r "$entry/index" ] && [ "$(cat "$entry/index")" = 0 ] || continue
    iface=$(readlink -f "$entry/device") || continue
    [ "$(basename "$(readlink -f "$iface/driver")")" = uvcvideo ] || continue
    node="/dev/${entry##*/}"
    [ -c "$node" ] || continue
    if [ -n "$requested" ]; then
      [ "$node" = "$(readlink -f "$requested")" ] || continue
    else
      [ "$(cat "$iface/../idVendor")" = 534d ] || continue
      [ "$(cat "$iface/../idProduct")" = 2109 ] || continue
    fi
    printf '%s\n' "$node"
    return 0
  done
  return 1
}

read_profile() {
  [ -f /tmp/luckfox_video.env ] || return 0
  while IFS='=' read -r key value; do
    case "$key=$value" in
      RES=1920x1080|RES=1280x720|RES=640x480) RES=$value ;;
      FPS=15|FPS=30) FPS=$value ;;
      *) echo "无效的视频配置项" >&2; return 1 ;;
    esac
  done < /tmp/luckfox_video.env
}

capture() {
  if command -v ffmpeg >/dev/null 2>&1; then
    exec ffmpeg -nostdin -hide_banner -loglevel warning -f v4l2 -input_format mjpeg \
      -video_size "$RES" -framerate "$FPS" -i "$VIDEO_DEV" -c:v copy -f mjpeg - > "$PIPE_PATH"
  else
    exec v4l2-ctl -d "$VIDEO_DEV" --set-fmt-video="width=${RES%x*},height=${RES#*x},pixelformat=MJPG" \
      --set-parm="$FPS" --stream-mmap=4 --stream-to="$PIPE_PATH"
  fi
}

# Restart only the process launched by this bridge on a profile change.
run_stream() {
  profile="$RES/$FPS"
  capture &
  child=$!
  trap 'kill "$child"; exit 1' HUP INT TERM
  while kill -0 "$child" 2>/dev/null; do
    sleep 1
    if ! read_profile; then
      kill "$child"
      exit 1
    fi
    if [ "$profile" != "$RES/$FPS" ]; then
      kill "$child"
      break
    fi
  done
  trap - HUP INT TERM
  wait "$child" || echo "[UVC] 采集进程退出，退出码 $?" >&2
}

if [ "${1:-}" = --detect ]; then
  find_camera || { echo "未找到匹配的 USB UVC 采集节点" >&2; exit 1; }
  exit 0
fi
command -v ffmpeg >/dev/null 2>&1 || command -v v4l2-ctl >/dev/null 2>&1 || {
  echo "需要 ffmpeg 或 v4l2-ctl" >&2
  exit 1
}
[ -p "$PIPE_PATH" ] || mkfifo -m 600 "$PIPE_PATH"
while true; do
  read_profile
  if VIDEO_DEV=$(find_camera); then
    echo "[UVC] $VIDEO_DEV $RES @ $FPS -> $PIPE_PATH"
    run_stream
  else
    echo "[UVC] 等待 ${requested:-534d:2109} 上线" >&2
  fi
  sleep 1
done
