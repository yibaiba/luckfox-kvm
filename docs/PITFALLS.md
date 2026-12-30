# DIY IP KVM 开源项目踩坑汇总与本原型防御设计

本文整理了 **LuckfoxTECH/kvm (PicoKVM / JetKVM)**、**8b-is/RustyNanoKVM**、**Rust-KVM/rustkvm**、**PiKVM (`ustreamer`)**、**Sipeed NanoKVM** 与 **One-KVM** 在实战中最常见的 8 个硬件/驱动/协议大坑，并列出本 Rust 原型已经内置的防御措施。

---

## 1. `/dev/hidg*` 阻塞写死整个 KVM 服务（PiKVM / NanoKVM / JetKVM）
- **踩坑现象**：用普通阻塞模式写 `/dev/hidg0`，当目标电脑关机、休眠、未轮询 USB 或线松动时，`write_all()` 会永久挂起，整个 Web 控制台卡死。
- **本原型防御**：[src/hid/mod.rs](../src/hid/mod.rs) 统一以 **`O_NONBLOCK`** 打开 `/dev/hidg*`；遇到 `EAGAIN`（USB 端点满）仅做最多 3 次 × 4ms 的有界微退避，超时立即返回状态并上报 Web 端健康告警。

## 2. 目标主机重启触发 USB 重枚举，`EPIPE` / `ENODEV` / `ESHUTDOWN` 导致键鼠永久失效（NanoKVM / RustKVM）
- **踩坑现象**：目标主机重启或进出 BIOS 时，USB OTG 复位，已打开的文件句柄报 `EPIPE`/`ESHUTDOWN`，守护进程若不重建句柄就会永久失灵。
- **本原型防御**：[src/hid/mod.rs](../src/hid/mod.rs) 捕获 `BrokenPipe` / `NotFound` / `NotConnected` / `ESHUTDOWN` 后自动关闭陈旧 fd，并在下一次操作时透明重开；同时 [scripts/enable_hid.sh](../scripts/enable_hid.sh) 提供 `--reset` 一键重置 ConfigFS 端点。

## 3. 鼠标模式二选一陷阱：相对鼠标桌面漂移 vs 绝对鼠标 BIOS 失灵（PiKVM / NanoKVM / JetKVM）
- **踩坑现象**：只做相对鼠标，在 Windows/macOS 桌面下因系统鼠标加速导致光标漂移；只做绝对鼠标，进主板 BIOS/UEFI 时完全不能动。
- **本原型防御**：采用**双模鼠标**设计：
  - `/dev/hidg1`：4 字节相对鼠标（右侧触控板，BIOS/UEFI 通用）。
  - `/dev/hidg2`：6 字节绝对鼠标 `0..32767`（左侧视频视口 1:1 直点/拖拽，桌面零漂移）。
  - 两者报告描述符均内置于 [scripts/enable_hid.sh](../scripts/enable_hid.sh)。

## 4. 浏览器切标签/失焦/断网导致修饰键卡死（Ghosting）（PiKVM / RustKVM）
- **踩坑现象**：按下 `Ctrl` 或 `Alt` 后切出浏览器，丢失 `keyup` 事件，目标电脑一直处于按住 `Ctrl` 的诡异状态。
- **本原型防御**：三层保险：
  1. 前端监听 `window.blur`、`document.visibilitychange` 与 `beforeunload`（通过 `navigator.sendBeacon`）自动发 `/api/kbd/release`；
  2. 后端内置**防卡键看门狗线程**（默认 10 秒无后续按键活动自动释放全部按键，可由 `--stuck-timeout` 调整）；
  3. 顶栏常驻「释放全部按键」紧急按钮，并同步回读 `/dev/hidg0` 1 字节 **CapsLock / NumLock LED 状态**。

## 5. ARMv7 32 位 `musl` 静态编译的 V4L2 `time64_t` ABI 隐藏大坑（Luckfox / 嵌入式 Rust）
- **踩坑现象**：`armv7-unknown-linux-musleabihf`（musl 1.2+）默认使用 64 位 `time_t`，手写 32 位 `struct v4l2_buffer` 调用 `VIDIOC_QBUF/DQBUF` 极易因结构体尺寸不匹配导致 `ENOTTY`/`EINVAL`；同时直接 FFI 链接瑞芯微 `uClibc` 闭源库也会冲突。
- **本原型防御**：为彻底规避交叉 ABI 风险，主服务保持**零 C 依赖纯 Rust 静态编译**，视频帧通过命名管道（`--video-pipe`）或 `POST /api/video/ingest` 接入原生 `ffmpeg` / `v4l2-ctl` / `ustreamer` 或未来 `uClibc` RKMPI 编码子进程。

## 6. MS2109 的 `snd-usb-audio` 抢占与 `YUYV` 带宽爆死（PiKVM / One-KVM）
- **踩坑现象**：廉价 MS2109 (`534d:2109`) 同时上报视频与音频接口，Linux 音频驱动抢占会导致 `/dev/video0` 冻屏；若误拉未压缩 `YUYV`，USB 2.0 带宽会瞬间打满死流。
- **本原型防御**：提供 [scripts/99-ms2109-kvm.rules](../scripts/99-ms2109-kvm.rules) 与 [scripts/start_video_ms2109.sh](../scripts/start_video_ms2109.sh)，自动解绑 `snd-usb-audio`，强制硬件 `MJPEG` 直通并在 HDMI 分辨率切换断流后自动重连。

## 7. MS2109 偶发半帧/坏帧与慢速客户端延迟螺旋 / 64MB RAM OOM（ustreamer / RustyNanoKVM）
- **踩坑现象**：MS2109 在静态画面或切分辨率时可能吐出不完整 JPEG；如果服务器按队列缓存历史帧，慢网络会导致延迟滚雪球到几秒甚至撑爆 64MB 内存。
- **本原型防御**：[src/video.rs](../src/video.rs) 内置：
  - `MjpegStreamParser` 严格校验 `FF D8 ... FF D9` 与单帧 `<= 512KB` 上限，直接丢弃损坏帧；
  - **Drop-Oldest 单槽最新帧广播**：内存永远只驻留最新 1 帧，绝不积压延迟；
  - 并发推流人数上限（默认 `3`，超限返回 `503`），且 `/api/stream` 独立分流不占用 HID 控制线程池。

## 8. ConfigFS 改配置中途报错导致 RNDIS 掉线锁死 SSH（Luckfox 单 USB 口）
- **踩坑现象**：阶段一仅靠一个 Type-C 口同时跑 RNDIS 网卡和 HID，`enable_hid.sh` 解绑 UDC 后若某行出错退出，板子网卡消失且无法 SSH 救回。
- **本原型防御**：[scripts/enable_hid.sh](../scripts/enable_hid.sh) 通过 `trap restore_udc EXIT` 保证无论成功或报错，脚本退出前都会重新写入 UDC 恢复 RNDIS 连接。

## 9. Luckfox Pico Mini B 实机大坑：UBIFS + 复合 Gadget 强挂 `mass_storage.0` 导致 `dwc3` USB 掉线（实测发现）
- **踩坑现象**：在 Mini B 出厂 Linux 5.10 内核上，同时挂载 `rndis + adb + hid0/1/2 + mass_storage.0` 并将内置 UBIFS 分区（`/userdata/isos/*.iso`）写入 `mass_storage.0/lun.0/file` 后，macOS 发起 SCSI 读取瞬间会导致板端 USB 控制器 (`dwc3`) 掉线卡死（板子出厂 `S50usbdevice` 亦标注 `For VBUS_ALWAYS_ON usb otg is not support ums`）。
- **本原型防御**：
  - [scripts/S99luckfox-kvm](../scripts/S99luckfox-kvm) 默认保持 `ENABLE_MASS_STORAGE=0`，优先确保键鼠 HID + ADB/RNDIS 绝对稳定；
  - 确实需要虚拟光驱装系统时，建议改用背面 **TF 卡 (`vfat`/`ext4`)** 或 **纯 `mass_storage + hid` 精简模式（关闭 RNDIS/ADB）**，不要把 UBIFS 上的镜像直接暴露给 6 端点复合 Gadget。
