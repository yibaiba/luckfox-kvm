#!/usr/bin/env bash
# 一键手机局域网桥接脚本（零外部依赖，支持 macOS / Linux）
# 作用：
#   1. 确保 ADB 8080 端口转发连通板端 luckfox-kvm
#   2. 自动探测本机局域网 IPv4，并将手机访问地址登记到板端（网页点击「扫码连手机」即刻出码，无需手输）
#   3. 启动多线程零依赖 Python TCP 中继 (0.0.0.0:8088 -> 127.0.0.1:8080)
#
# 用法：
#   ./scripts/share_lan.sh                # 默认 8088 端口启动桥接并登记扫码地址
#   LAN_PORT=9088 ./scripts/share_lan.sh  # 自定义端口
#   ./scripts/share_lan.sh --push-only    # 仅刷新登记局域网扫码地址（不重复监听端口）

set -euo pipefail

export PATH="$HOME/.local/bin:$PATH"
LOCAL_PORT="${LOCAL_PORT:-8080}"
LAN_PORT="${LAN_PORT:-8088}"
PUSH_ONLY=0
if [ "${1:-}" = "--push-only" ]; then
  PUSH_ONLY=1
fi

detect_lan_ip() {
  if [ -n "${LAN_IP:-}" ]; then
    echo "$LAN_IP"
    return
  fi
  if command -v ipconfig >/dev/null 2>&1; then
    for iface in en0 en1 en2 en3; do
      ip=$(ipconfig getifaddr "$iface" 2>/dev/null || true)
      if [ -n "$ip" ]; then
        echo "$ip"
        return
      fi
    done
  fi
  if command -v hostname >/dev/null 2>&1; then
    ip=$(hostname -I 2>/dev/null | awk '{print $1}' || true)
    if [ -n "$ip" ]; then
      echo "$ip"
      return
    fi
  fi
  python3 - <<'PY'
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.connect(("192.168.1.1", 80))
    print(s.getsockname()[0])
except Exception:
    print("127.0.0.1")
finally:
    s.close()
PY
}

if command -v adb >/dev/null 2>&1; then
  adb forward "tcp:${LOCAL_PORT}" "tcp:8080" >/dev/null 2>&1 || true
fi

HOST_IP="$(detect_lan_ip)"
LAN_URL="http://${HOST_IP}:${LAN_PORT}"

# 自动向板端登记手机扫码地址（开启密码保护时可传 AUTH="admin:密码" 环境变量）
push_lan_url() {
  if [ -n "${AUTH:-}" ]; then
    curl -sS --max-time 3 -u "$AUTH" \
      -X POST "http://127.0.0.1:${LOCAL_PORT}/api/board/settings" \
      -H 'Content-Type: application/json' \
      -d "{\"lan_url\":\"${LAN_URL}\"}" >/dev/null 2>&1
  else
    curl -sS --max-time 3 \
      -X POST "http://127.0.0.1:${LOCAL_PORT}/api/board/settings" \
      -H 'Content-Type: application/json' \
      -d "{\"lan_url\":\"${LAN_URL}\"}" >/dev/null 2>&1
  fi
}
if push_lan_url; then
  echo "已向板端登记手机扫码地址: ${LAN_URL}"
else
  echo "提示：暂未向板端登记 lan_url（可能开启了密码保护，可传 AUTH=admin:你的密码 后重试）"
fi

echo "================================================"
echo "  Luckfox KVM 局域网桥接就绪"
echo "  电脑控制台 : http://127.0.0.1:${LOCAL_PORT}"
echo "  手机局域网 : ${LAN_URL}"
echo "  电脑端点击「扫码连手机」即可直接扫码打开"
echo "================================================"

if [ "$PUSH_ONLY" -eq 1 ]; then
  exit 0
fi

exec python3 - "$LOCAL_PORT" "$LAN_PORT" <<'PY'
import socket, sys, threading

local_port = int(sys.argv[1])
lan_port = int(sys.argv[2])

def pipe(src, dst):
    try:
        while True:
            data = src.recv(65536)
            if not data:
                break
            dst.sendall(data)
    except Exception:
        pass
    finally:
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except Exception:
                pass
            try:
                s.close()
            except Exception:
                pass

def handle(client):
    try:
        upstream = socket.create_connection(("127.0.0.1", local_port), timeout=5)
        upstream.settimeout(None)
    except Exception:
        client.close()
        return
    threading.Thread(target=pipe, args=(client, upstream), daemon=True).start()
    threading.Thread(target=pipe, args=(upstream, client), daemon=True).start()

srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("0.0.0.0", lan_port))
srv.listen(64)
print(f"[share_lan] 正在监听 0.0.0.0:{lan_port} -> 127.0.0.1:{local_port}（按 Ctrl+C 停止）", flush=True)
try:
    while True:
        conn, _ = srv.accept()
        threading.Thread(target=handle, args=(conn,), daemon=True).start()
except KeyboardInterrupt:
    print("\n[share_lan] 已停止桥接")
PY
