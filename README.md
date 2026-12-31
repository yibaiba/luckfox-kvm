# Luckfox Pico Mini B IP KVM — 纯 Rust 固件与空间玻璃控制台 (`v0.8.1`)

[![CI](https://github.com/yibaiba/luckfox-kvm/actions/workflows/ci.yml/badge.svg)](https://github.com/yibaiba/luckfox-kvm/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Pure Rust](https://img.shields.io/badge/Rust-Single%20Crate%20%7C%20Zero%20C-orange.svg)](Cargo.toml)
[![Target](https://img.shields.io/badge/Target-Luckfox%20Pico%20Mini%20B%20(RV1103)-0ea5e9.svg)](#硬件清单)

专为 **Luckfox Pico Mini B（RV1103 / 64 MB DDR2 / Linux 32.8 MB 可用 RAM）** 打造的纯 Rust IP KVM 固件与离线 Web 控制台。  
综合借鉴 **LuckfoxTECH/kvm (PicoKVM / JetKVM)**、**RustyNanoKVM**、**RustKVM**、**PiKVM (`ustreamer`)**、**Sipeed NanoKVM** 与 **One-KVM** 的实战架构与避坑经验：

- **极致轻量**：仅依赖 **1 个外部 Rust crate (`tiny_http`)**、**零 C 依赖**、**零外部 CDN**，ARMv7 musl 全静态二进制 **~1.1 MB**，实测板端常驻内存 **`VmRSS ≈ 1.1 MB`**。
- **即插即用**：一条 Type-C 线直连目标电脑，同时提供 USB 实体键盘、相对鼠标、1:1 绝对鼠标、ADB 调试、RNDIS 网卡与按需挂载的 USB 虚拟 U 盘/光驱。

> 硬件避坑与实板踩坑记录见：[docs/PITFALLS.md](docs/PITFALLS.md)

---

## 核心功能一览

1. **Apple VisionOS 液态空间玻璃双端控制台（深浅双主题 · PWA 原生全屏）**
   - **桌面端**：60fps 发光光迹触控舞台、硬件/AI 实时脉搏卡、底部悬浮操作坞（按需滑出 75% 液态玻璃实体软键盘）、视频全屏沉浸模式与 `1080p / 720p / 480p` 画质档位切换。
   - **手机端**：单屏零滚动悬浮胶囊底栏、安全区自适应（`viewport-fit=cover`）、离线 `/manifest.webmanifest` + `/sw.js`，添加到主屏幕即可全屏原生启动；支持桌面端纯离线矢量二维码（零依赖纯 Rust ISO 18004）一键扫码直连。
2. **防御式 USB HID + 多系统自适应宏面板 + 宏录制器**
   - `O_NONBLOCK` 非阻塞写入、4 步修饰键防丢字时序、CapsLock/NumLock LED 回读与 10 秒防卡键看门狗。
   - 自动识别目标主机系统（优先级：手动锁定 > 画面 OCR > USB RNDIS Ping TTL > 本机 ADB 提示），自动切换 **macOS / Windows / Linux** 三套独立宏方案。
   - 内置可视化 **宏录制器（Macro Recorder）**，默认安全空录（可选同步透传），自动捕获组合键、文本与停顿并一键保存至板端 `/userdata/kvm/deck.json`。
3. **跨设备剪贴板与三路文件快传中心**
   - **共享剪贴板**：UTF-8 多端互通；目标机不开网页也能直接用纯 USB 键盘敲入英文或 Base64 注入中文剪贴板。
   - **零落盘极速直传（推荐大文件）**：256 KB 内存环形接力，**0 字节写盘**，彻底绕过 TF 卡写入瓶颈与容量限制，支持网页下载或 `curl -OJ`。
   - **暂存中转箱**：64 KB 分块流式上传下载，自动优先 TF 卡 `/mnt/sdcard/kvm-share`，`≤ 16 KB` 文件支持纯键盘 Base64 下发。
   - **纯 Rust 零依赖 FAT16 + VFAT 中文长文件名 USB 虚拟 U 盘**：目标机断网时一键打包弹出实体 `LUCKFOX_KVM` 磁盘，弹出时自动双向回收目标机写入的新文件。
4. **原生 5 工具高内聚 AI / MCP 服务端（`POST /mcp`）**
   - 为兼容 Cursor / Windsurf / 本地模型等有工具数上限的客户端，全量能力收敛为 **5 个域工具**，并支持一键或按 URL（`?profile=minimal`）切换为 **3 工具极简模式**。
   - 配套跨平台视觉卸载服务 [scripts/vision_worker.py](scripts/vision_worker.py)（Windows / Linux / macOS 跑 PaddleOCR / RapidOCR + Pillow），让 32 MB 小板子也能实现带坐标框的中文 OCR 与精准按字点击。
5. **公网安全加固 + 板端设备管理中心**
   - Basic Auth 密码热生效 + **防暴破限流**（同 IP 60 秒输错 5 次封禁 180 秒，返回 `HTTP 429` + `Retry-After`）+ **120 条关键操作安全审计日志**（`/api/audit`）。
   - 板端分区/温度/内存体检、`/tmp/luckfox-kvm.log` 实时日志查看、**USB / HID / NPU / CMA 一键诊断**、配置一键备份恢复、以及带 ARMv7 ELF 架构校验防变砖的 **网页 OTA 固件升级**。

---

## 1. 快速上手（本地模拟 / 测试）

```bash
# 运行全部单元测试与端到端集成测试（含 CH9329 UART HID 协议校验）
cargo test

# 本地模拟模式启动（无需开发板即可体验全部界面与 MCP 接口）
cargo run -- --bind 127.0.0.1:8080 --mock

# v3.6 4 层沉金板载双频 Wi-Fi 5 + 蓝牙 4.2 满配版（侧面实体 4 档开关：有线 CH9329 | 2.4G CH1 | CH2 | CH3）
cargo run -- --mode dual --uart /dev/ttyS4 --spi /dev/spidev0.0 \
  --switch-adc /sys/bus/iio/devices/iio:device0/in_voltage1_raw --video /dev/video0 \
  --ro-gpio /sys/class/gpio/gpio54/value --atx-pwr-gpio /sys/class/gpio/gpio56/value --atx-rst-gpio /sys/class/gpio/gpio57/value
```

---

## 2. 交叉编译并部署到 Luckfox Pico Mini B

```bash
# macOS / Linux 通过 ADB 一键编译 ARMv7 静态固件、部署到 /userdata/kvm 并转发 8080
./scripts/deploy_adb.sh

# 局域网手机一键直连桥接（自动探测本机局域网 IP、登记板端扫码地址并监听 8088）
./scripts/share_lan.sh

# 或通过 USB RNDIS / 局域网 SSH 部署到 root@172.32.0.93
./scripts/deploy.sh
```

> **公网远程访问与满血 PWA 提示**：
> 1. 暴露公网前务必先在网页「设备与 MCP → 板端管理」开启管理员密码（自动联动防暴破 429 与操作审计）。
> 2. 推荐使用 **Tailscale Serve** 或 **Caddy** 反代套一层 HTTPS（`tailscale serve https / http://127.0.0.1:8080`），即可让 Android/iOS 浏览器启用完整的 PWA Service Worker 与系统剪贴板权限。

---

## 3. 跨平台 OCR 与视觉定位卸载（PaddleOCR / RapidOCR）

在同局域网电脑上启动视觉卸载服务：

```bash
# 轻量 RapidOCR（PP-OCRv4 ONNX，纯 CPU 约 100~250ms）
pip install rapidocr-onnxruntime pillow
python3 scripts/vision_worker.py --port 9090 --engine rapidocr

# 或百度原版 PaddleOCR（有 NVIDIA GPU 可加 --gpu）
pip install paddlepaddle paddleocr pillow
python3 scripts/vision_worker.py --port 9090 --engine paddleocr
```

随后在板端网页 **「设备与 MCP → 板端管理」** 填入 `http://<电脑局域网IP>:9090`，点击「测速 → 保存」即热生效。

---

## 4. MCP 工具架构（`POST /mcp`）

默认暴露 **5 个高内聚工具**（`?profile=minimal` 或控制台切换为 **3 工具极简模式**，仅暴露标 `*` 的 3 个核心工具）：

| 工具名 | 极简模式 | `action` 参数覆盖能力 |
| :--- | :---: | :--- |
| `kvm_screen` | `*` | `screenshot`（含 `grid`/`crop`/`include_ocr`）· `ocr` · `click_text` · `profile`（`1080p`/`720p`/`480p`） |
| `kvm_input` | `*` | `type` · `key` · `mouse`（支持 `return_screenshot` 确认光标）· `macro` · `release` |
| `kvm_deck` | | `list` · `run` · `get_os` · `set_os`（`auto`/`mac`/`win`/`linux`） |
| `kvm_share` | | `clip_get` · `clip_set` · `clip_inject` · `files` · `file_inject` · `usb_status` · `usb_mount` · `usb_eject` · `iso_list` · `iso_mount` · `iso_eject` |
| `kvm_system` | `*` | `status` · `power`（WoL/ATX）· `logs` · `diag`（USB/HID/NPU/CMA）· `audit` |

客户端配置示例见 [mcp_config.example.json](mcp_config.example.json)。

---

## 5. 硬件清单与开源底板 / 3D 外壳（[`hardware/`](hardware/README.md)）

| 方案 / 阶段 | 硬件 | 作用 |
| :--- | :--- | :--- |
| **阶段一（零成本起步）** | Luckfox Pico Mini B + 一根 Type-C 数据线 | 完整 USB 键鼠 HID、多系统宏面板、宏录制、剪贴板/极速直传、5 工具 MCP |
| **v3.6 4 层沉金板载双频 Wi-Fi 5 + 蓝牙 4.2 满配版（推荐，嘉立创免费券可打板+3D外壳）** | L 型 **4 层沉金 `JLC04161H-7628`** 底板（L2 实心完整 GND 地平面 + L3 三路电源平面 + **板载 `BL-M8821CU1` 2.4G/5G Wi-Fi 5 + BT 4.2 + 独立 1A LDO & 100µF 钽电容 + 50 Ω `U.FL` 内置 FPC 天线** + `D1` 肖特基防反灌 + `F1` 2.6A PTC + `U6` ±15kV ESD + 侧面 **4 档实体主机开关 `SW3`** + 4 口 `SL2.1A` + **后置双层 2× USB-A 全空余** + `CH9329` 有线 + `J4 SI24R1` 1 对多 2.4G + 双光耦 ATX + `H3` 真 NPTH 隔离 + 侧拨只读锁）+ 直插 ¥20 `MS2109` / ¥35 `MS2130` 采集棒 + `83×70×29mm` 外壳（**`3 2 1 W` 触感刻字 + 3 槽 `CH552G` 弹匣**） | **零外凸内置 5G Wi-Fi + 蓝牙、mDNS `luckfox-kvm.local` 免记 IP、USB 音频回传、OLED 状态屏、BLE 无网配网与蓝牙键鼠、盲操 20ms 硬件秒切 `有线/CH1/CH2/CH3`**，完整 4 层 Gerber/BOM/CPL/STL/STEP 见 [hardware/README.md](hardware/README.md) |
| **散件自由组合** | 外接 MS2109 采集棒 + MicroSD 卡 + 光耦/拨码开关 | 实时 MJPEG 画面、AI 视觉按字点击、ATX 开关机与硬件只读物理锁 |

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源，详见 [CHANGELOG.md](CHANGELOG.md)。
