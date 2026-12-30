#!/bin/sh
# Luckfox Pico Mini B (Buildroot 5.10) 板端 USB HID 键鼠开启脚本（实机适配 + 防断连安全版）
#
# 实机适配说明：
# 1. Luckfox 出厂 S50usbdevice 会预先创建空目录 functions/hid.usb0 (report_length=0)，
#    因此必须先判断/解绑后强制写入 protocol/subclass/report_length/report_desc。
# 2. 为节省 RV1103 DWC2 USB 硬件端点（RNDIS+ADB 已占用多个端点），鼠标端点启用 no_out_endpoint=1。
# 3. 通过 trap 保证异常退出时必定重新绑定 UDC，防止 ADB/RNDIS 掉线。
# 4. 支持：
#    - /dev/hidg0 : 标准 8 字节 Boot 键盘
#    - /dev/hidg1 : 标准 4 字节相对鼠标（ENABLE_REL_MOUSE=1）
#    - /dev/hidg2 : 标准 6 字节绝对鼠标 0..32767（ENABLE_ABS_MOUSE=1）
#    - mass_storage.0 : 可选虚拟光驱（ENABLE_MASS_STORAGE=1）

set -e

RESET_MODE=0
if [ "${1:-}" = "--reset" ]; then
  RESET_MODE=1
fi

ENABLE_REL_MOUSE="${ENABLE_REL_MOUSE:-1}"
ENABLE_ABS_MOUSE="${ENABLE_ABS_MOUSE:-1}"
ENABLE_MASS_STORAGE="${ENABLE_MASS_STORAGE:-0}"
GADGET_ROOT="/sys/kernel/config/usb_gadget"
GADGET_DIR="${GADGET_DIR:-$GADGET_ROOT/rockchip}"

if [ ! -d "$GADGET_DIR" ]; then
  FIRST_GADGET=$(find "$GADGET_ROOT" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | head -n 1 || true)
  if [ -n "$FIRST_GADGET" ]; then
    GADGET_DIR="$FIRST_GADGET"
  else
    echo "错误：未在 $GADGET_ROOT 下找到 USB Gadget 目录。"
    exit 1
  fi
fi

CFG_DIR=$(find "$GADGET_DIR/configs" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | head -n 1 || true)
if [ -z "$CFG_DIR" ]; then
  echo "错误：未找到 $GADGET_DIR/configs/* 配置目录。"
  exit 1
fi

UDC_NAME=$(cat "$GADGET_DIR/UDC")
if [ -z "$UDC_NAME" ] || [ "$UDC_NAME" = "none" ]; then
  UDC_NAME=$(ls /sys/class/udc | head -n 1 || true)
fi

if [ -z "$UDC_NAME" ]; then
  echo "错误：未检测到 UDC 控制器（请确认处于 USB Device 模式）。"
  exit 1
fi

restore_udc() {
  CURRENT_UDC=$(cat "$GADGET_DIR/UDC" 2>/dev/null || true)
  if [ -z "$CURRENT_UDC" ] || [ "$CURRENT_UDC" = "none" ]; then
    echo "$UDC_NAME" > "$GADGET_DIR/UDC" 2>/dev/null || true
  fi
}
trap restore_udc EXIT

echo "使用 Gadget: $GADGET_DIR (config: $CFG_DIR, UDC: $UDC_NAME)"

# 临时解绑 UDC
echo "" > "$GADGET_DIR/UDC" 2>/dev/null || echo "none" > "$GADGET_DIR/UDC"

if [ "$RESET_MODE" = "1" ]; then
  echo "执行 --reset：清理已有 HID 配置..."
  rm -f "$CFG_DIR/hid.usb0" "$CFG_DIR/hid.usb1" "$CFG_DIR/hid.usb2" "$CFG_DIR/mass_storage.0"
  rmdir "$GADGET_DIR/functions/hid.usb1" "$GADGET_DIR/functions/hid.usb2" 2>/dev/null || true
fi

# 1. 配置并挂载 HID 键盘 (/dev/hidg0, 8 字节 Boot 协议)
mkdir -p "$GADGET_DIR/functions/hid.usb0"
rm -f "$CFG_DIR/hid.usb0"
echo 1 > "$GADGET_DIR/functions/hid.usb0/protocol"
echo 1 > "$GADGET_DIR/functions/hid.usb0/subclass"
echo 8 > "$GADGET_DIR/functions/hid.usb0/report_length"
printf '\x05\x01\x09\x06\xa1\x01\x05\x07\x19\xe0\x29\xe7\x15\x00\x25\x01\x75\x01\x95\x08\x81\x02\x95\x01\x75\x08\x81\x03\x95\x05\x75\x01\x05\x08\x19\x01\x29\x05\x91\x02\x95\x01\x75\x03\x91\x03\x95\x06\x75\x08\x15\x00\x25\x65\x05\x07\x19\x00\x29\x65\x81\x00\xc0' > "$GADGET_DIR/functions/hid.usb0/report_desc"
ln -sf "$GADGET_DIR/functions/hid.usb0" "$CFG_DIR/hid.usb0"

# 2. 配置并挂载 HID 相对鼠标 (/dev/hidg1, 4 字节)
if [ "$ENABLE_REL_MOUSE" = "1" ]; then
  mkdir -p "$GADGET_DIR/functions/hid.usb1"
  rm -f "$CFG_DIR/hid.usb1"
  echo 2 > "$GADGET_DIR/functions/hid.usb1/protocol"
  echo 1 > "$GADGET_DIR/functions/hid.usb1/subclass"
  echo 4 > "$GADGET_DIR/functions/hid.usb1/report_length"
  [ -w "$GADGET_DIR/functions/hid.usb1/no_out_endpoint" ] && echo 1 > "$GADGET_DIR/functions/hid.usb1/no_out_endpoint" || true
  printf '\x05\x01\x09\x02\xa1\x01\x09\x01\xa1\x00\x05\x09\x19\x01\x29\x03\x15\x00\x25\x01\x95\x03\x75\x01\x81\x02\x95\x01\x75\x05\x81\x03\x05\x01\x09\x30\x09\x31\x09\x38\x15\x81\x25\x7f\x75\x08\x95\x03\x81\x06\xc0\xc0' > "$GADGET_DIR/functions/hid.usb1/report_desc"
  ln -sf "$GADGET_DIR/functions/hid.usb1" "$CFG_DIR/hid.usb1"
fi

# 3. 配置并挂载 HID 绝对鼠标 (/dev/hidg2, 6 字节, 0..32767)
if [ "$ENABLE_ABS_MOUSE" = "1" ]; then
  mkdir -p "$GADGET_DIR/functions/hid.usb2"
  rm -f "$CFG_DIR/hid.usb2"
  echo 0 > "$GADGET_DIR/functions/hid.usb2/protocol"
  echo 0 > "$GADGET_DIR/functions/hid.usb2/subclass"
  echo 6 > "$GADGET_DIR/functions/hid.usb2/report_length"
  [ -w "$GADGET_DIR/functions/hid.usb2/no_out_endpoint" ] && echo 1 > "$GADGET_DIR/functions/hid.usb2/no_out_endpoint" || true
  printf '\x05\x01\x09\x02\xa1\x01\x09\x01\xa1\x00\x05\x09\x19\x01\x29\x03\x15\x00\x25\x01\x95\x03\x75\x01\x81\x02\x95\x01\x75\x05\x81\x03\x05\x01\x09\x30\x09\x31\x15\x00\x26\xff\x7f\x35\x00\x46\xff\x7f\x75\x10\x95\x02\x81\x02\x09\x38\x15\x81\x25\x7f\x35\x00\x45\x00\x75\x08\x95\x01\x81\x06\xc0\xc0' > "$GADGET_DIR/functions/hid.usb2/report_desc"
  ln -sf "$GADGET_DIR/functions/hid.usb2" "$CFG_DIR/hid.usb2"
fi

# 4. 可选：虚拟 U 盘 / 虚拟光驱 (ENABLE_MASS_STORAGE=1, 默认可读写 U 盘模式 cdrom=0)
MASS_STORAGE_CDROM="${MASS_STORAGE_CDROM:-0}"
if [ "$ENABLE_MASS_STORAGE" = "1" ]; then
  mkdir -p "$GADGET_DIR/functions/mass_storage.0/lun.0"
  rm -f "$CFG_DIR/mass_storage.0"
  echo 1 > "$GADGET_DIR/functions/mass_storage.0/lun.0/removable" 2>/dev/null || true
  echo "$MASS_STORAGE_CDROM" > "$GADGET_DIR/functions/mass_storage.0/lun.0/cdrom" 2>/dev/null || true
  echo "$MASS_STORAGE_CDROM" > "$GADGET_DIR/functions/mass_storage.0/lun.0/ro" 2>/dev/null || true
  ln -sf "$GADGET_DIR/functions/mass_storage.0" "$CFG_DIR/mass_storage.0"
fi

# 重新绑定 UDC（若端点数量超限导致失败，按优先级自动降级保底不丢 ADB/键盘/光驱）
if ! echo "$UDC_NAME" > "$GADGET_DIR/UDC" 2>/dev/null; then
  echo "警告：端点总数超限，尝试先卸下 hid.usb2 保底 键盘+相对鼠+光驱..."
  rm -f "$CFG_DIR/hid.usb2"
  if ! echo "$UDC_NAME" > "$GADGET_DIR/UDC" 2>/dev/null; then
    echo "警告：继续降级为 键盘+光驱..."
    rm -f "$CFG_DIR/hid.usb1"
    if ! echo "$UDC_NAME" > "$GADGET_DIR/UDC" 2>/dev/null; then
      echo "警告：回退为 仅键盘 (/dev/hidg0)..."
      rm -f "$CFG_DIR/mass_storage.0"
      echo "$UDC_NAME" > "$GADGET_DIR/UDC"
    fi
  fi
fi

echo "HID / Virtual Media 设备已挂载："
ls -l /dev/hidg* 2>/dev/null || echo "警告：未检测到 /dev/hidg*"
[ -e "$CFG_DIR/mass_storage.0" ] && echo "Virtual CD-ROM 已启用: $GADGET_DIR/functions/mass_storage.0/lun.0/file" || true
