# Changelog

All notable changes to **Luckfox KVM** are documented in this file.

## Hardware v3.6.2 prototype - 2026-12-31

- Feed the Mini B through a switched USB-C jumper and leave the carrier's U1 pin 1 open.
- Qualify the 5 V input using CC, add controlled startup and group current limiting for the three USB-A sockets, and revise the SL2.1A supply and crystal circuit.
- Update the enclosure and assembly files. See [hardware checks and outstanding fit tests](hardware/v3.6.2/README.md).

## [0.8.2] - 2026-12-31

- See the [v3.6.1 prototype report](hardware/v3.6.1/README.md) for revised connector slots, switch, UART translator, USB routing and enclosure.
- Check the physical lock on BLE writes, report GPIO errors, and wait for ATX release before reporting success.
- Report missing HID devices and radio transmission failures. RF hosts 3 and 4 require updated receiver channels.
- Keep MS2109 USB audio bound, select the UVC node by identity and start ALSA capture after preparation and recovery.

## [0.7.1] - 2026-12-30

面向真机日常操控稳定性的补丁发行版（22 / 22 自动化测试全绿）：

### Fixes & Improvements
- **消灭中宽窗口（`681px ~ 860px`）软键盘断层**：统一移动端双层软键盘响应断点至 `<= 860px`，半屏/平板窗口切到「键鼠」页即刻显示完整 6 行软键盘。
- **「视频画面」页新增「75% 软键盘」快捷入口**：桌面大屏可在「控制台」与「视频画面」双页面一键滑出/收起悬浮 75% 液态玻璃软键盘。
- **彻底根治本机（`127.0.0.1` / `localhost`）鼠标自控正反馈漂移与拖拽锁死**：
  - 仅在 `127.0.0.1` / `localhost` 访问时默认启用 **「防本机回环」**（同步显示于「控制台」触控板底栏与「视频画面」工具栏，手机局域网访问不受影响，SSH 隧道控别台主机可一键解锁）。
  - 轻点模拟点击与双击拖拽锁（`dragLock`）改为仅对触屏/手写笔生效；失焦、丢失指针捕获、切标签或按 `Esc` 立即中止拖拽并归零位移队列。
- **补齐后端鼠标防卡死看门狗**：`MouseController::check_stuck_buttons` 接入后台管家线程，网络异常断开导致鼠标按键滞留时超时自动释放全部鼠标按键。

## [0.7.0] - 2026-12-30

首个公开发布版本：单文件 ~1.1 MB 全静态 ARMv7 Rust 固件（仅依赖 1 个外部 crate `tiny_http`，零 C 依赖、零外部 CDN，实测板端常驻内存 `VmRSS ≈ 1.1 MB`）。

### Highlights
- **Apple VisionOS 液态空间玻璃双端控制台（深浅双外观 · PWA 原生全屏）**
  - 桌面端 60fps 光迹触控舞台、按需浮出 75% 液态玻璃实体软键盘、硬件/AI 脉冲遥测卡与底部悬浮空间操作坞。
  - 手机端零滚动悬浮胶囊底栏、`viewport-fit=cover` 刘海安全区适配与完整离线 PWA（`/manifest.webmanifest`、`/icon.svg`、`/sw.js`）。
  - 视频全屏沉浸模式（原生 Fullscreen API + 悬浮微控条）与 `1080p / 720p / 480p` 画质档位切换。
- **原生 5 工具高内聚 MCP 架构（`POST /mcp`）**
  - 针对工具数受限的 AI 客户端收敛为 5 个域工具（`kvm_screen` / `kvm_input` / `kvm_deck` / `kvm_share` / `kvm_system`），并支持一键或通过 `?profile=minimal` 切换 3 工具极简模式。
  - 配套跨平台 [vision_worker.py](scripts/vision_worker.py)（PaddleOCR / RapidOCR + Pillow），让 32 MB 小板子也能按文字坐标框精准点击。
- **防御式 USB HID + 多系统自适应宏面板 + 宏录制器**
  - `O_NONBLOCK` 写入 + 4 步修饰键防丢字时序 + Caps/Num LED 回读 + 10 秒防卡键看门狗。
  - 自动识别目标主机 OS（手动 > 画面 OCR > USB RNDIS TTL > 本机 ADB 提示）并独立保存 macOS / Windows / Linux 宏方案，内置可视化宏录制器。
- **跨设备剪贴板与三路文件快传**
  - UTF-8 共享剪贴板 + 纯 USB 键盘 Base64 中文/小文件终端注入。
  - 256 KB 内存环形缓冲「零落盘极速直传管道」，绕过 TF 卡写盘速度与容量上限。
  - 纯 Rust 零依赖 FAT16 + VFAT 中文长文件名 USB 虚拟 U 盘（打包挂载 + 弹出双向回收）。
- **纯离线二维码 + 公网安全加固 + 板端运维中心**
  - 零依赖纯 Rust ISO/IEC 18004 二维码（`/api/qr.svg`）+ 一键手机局域网桥接脚本 [share_lan.sh](scripts/share_lan.sh)。
  - Basic Auth 热生效 + 同 IP 60s/5次防暴破 `HTTP 429` 限流 + 120 条关键操作安全审计日志（`/api/audit`）。
  - 板端系统体检、`/tmp/luckfox-kvm.log` 日志查看、USB/HID/NPU/CMA 一键诊断（`/api/board/diag`）、配置备份恢复与 ARMv7 ELF 校验网页 OTA 升级。
