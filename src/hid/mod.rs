use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod ch9329;
pub mod dual;
pub mod keyboard;
pub mod keymap;
pub mod mouse;

/// 后端发送结果（区分真实硬件写入 vs 本地开发模拟）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryMode {
    Hardware,
    Simulated,
}

impl DeliveryMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeliveryMode::Hardware => "hardware",
            DeliveryMode::Simulated => "simulated",
        }
    }
}

/// USB HID 键盘 LED 指示灯状态（从 `/dev/hidg0` 非阻塞读取 1 字节）
/// 参考 PiKVM / NanoKVM：bit0=NumLock, bit1=CapsLock, bit2=ScrollLock
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyboardLeds {
    pub num_lock: bool,
    pub caps_lock: bool,
    pub scroll_lock: bool,
}

impl KeyboardLeds {
    pub fn from_byte(b: u8) -> Self {
        Self {
            num_lock: (b & 0x01) != 0,
            caps_lock: (b & 0x02) != 0,
            scroll_lock: (b & 0x04) != 0,
        }
    }
}

/// HID 通道健康度（参考 NanoKVM / JetKVM：捕获 EAGAIN 端点阻塞、EPIPE/ENODEV 重枚举掉线）
#[derive(Debug, Clone)]
pub struct HidHealth {
    pub state: &'static str,
    pub eagain_count: u64,
    pub disconnect_count: u64,
    pub last_error: String,
}

impl Default for HidHealth {
    fn default() -> Self {
        Self {
            state: "ok",
            eagain_count: 0,
            disconnect_count: 0,
            last_error: String::new(),
        }
    }
}

/// 单条 HID 遥测事件，便于 Web 控制台与本地 macOS 调试观察报文
#[derive(Debug, Clone)]
pub struct HidTelemetryEvent {
    pub seq: u64,
    pub timestamp_ms: u128,
    pub channel: &'static str,
    pub delivery: DeliveryMode,
    pub report_hex: String,
    pub summary: String,
}

/// HID 传输抽象层：
/// - 阶段一：`UsbGadgetTransport`（非阻塞写 `/dev/hidg0` 键盘、`/dev/hidg1` 相对鼠标、`/dev/hidg2` 绝对鼠标）
/// - v3.0 性价比集成版：`Ch9329Transport`（经 `UART4_M1` `/dev/ttyS4` 驱动 WCH CH9329 免驱复合键鼠）
/// - 阶段二/三：`Wireless24gTransport`（通过 `/dev/spidev0.0` 发往 SI24R1 -> CH552G）
pub trait HidTransport: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn keyboard_ready(&self) -> bool;
    fn rel_mouse_ready(&self) -> bool;
    fn abs_mouse_ready(&self) -> bool;
    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String>;
    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String>;
    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String>;
    fn read_keyboard_leds(&self) -> KeyboardLeds {
        KeyboardLeds::default()
    }
    fn health(&self) -> HidHealth {
        HidHealth::default()
    }
    fn force_reconnect(&self) -> Result<String, String> {
        Ok("当前传输后端无需重建句柄".to_string())
    }
    /// 当前多主机目标通道（0=有线, 1..=3=2.4G CH1~CH3, 4=BLE 蓝牙键鼠）
    fn active_rf_host(&self) -> u8 {
        0
    }
    /// 切换多主机目标通道（0=有线, 1..=3=2.4G, 4=BLE），返回 `(host, rf_ch, tx_addr)`
    fn set_rf_host(&self, _host: u8) -> Result<(u8, u8, [u8; 5]), String> {
        Err("当前 HID 后端不支持多主机切换（请以 --mode dual 或 --mode wireless 启动）".to_string())
    }
}

/// 通用 BLE HOGP 蓝牙键鼠叠加路由包装器：
/// 让任意主后端（USB Gadget / CH9329 / 2.4G / Dual / Mock）均可一键切换至 `host=4`（BLE 蓝牙键鼠直连 iPad/手机/Mac），
/// 并可无缝切回原主通道，互不干扰！
pub struct BleSwitchableTransport {
    primary: Arc<dyn HidTransport>,
    ble: Arc<dyn HidTransport>,
    ble_active: AtomicBool,
}

impl BleSwitchableTransport {
    pub fn new(primary: Arc<dyn HidTransport>, ble: Arc<dyn HidTransport>, start_ble: bool) -> Self {
        Self {
            primary,
            ble,
            ble_active: AtomicBool::new(start_ble),
        }
    }

    fn is_ble(&self) -> bool {
        self.ble_active.load(Ordering::Acquire)
    }
}

impl HidTransport for BleSwitchableTransport {
    fn backend_name(&self) -> &'static str {
        if self.is_ble() {
            self.ble.backend_name()
        } else {
            self.primary.backend_name()
        }
    }

    fn keyboard_ready(&self) -> bool {
        if self.is_ble() {
            self.ble.keyboard_ready()
        } else {
            self.primary.keyboard_ready()
        }
    }

    fn rel_mouse_ready(&self) -> bool {
        if self.is_ble() {
            self.ble.rel_mouse_ready()
        } else {
            self.primary.rel_mouse_ready()
        }
    }

    fn abs_mouse_ready(&self) -> bool {
        if self.is_ble() {
            self.ble.abs_mouse_ready()
        } else {
            self.primary.abs_mouse_ready()
        }
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        if self.is_ble() {
            self.ble.send_keyboard_report(report)
        } else {
            self.primary.send_keyboard_report(report)
        }
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        if self.is_ble() {
            self.ble.send_rel_mouse_report(report)
        } else {
            self.primary.send_rel_mouse_report(report)
        }
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        if self.is_ble() {
            self.ble.send_abs_mouse_report(report)
        } else {
            self.primary.send_abs_mouse_report(report)
        }
    }

    fn read_keyboard_leds(&self) -> KeyboardLeds {
        if self.is_ble() {
            KeyboardLeds::default()
        } else {
            self.primary.read_keyboard_leds()
        }
    }

    fn health(&self) -> HidHealth {
        if self.is_ble() {
            self.ble.health()
        } else {
            self.primary.health()
        }
    }

    fn force_reconnect(&self) -> Result<String, String> {
        if self.is_ble() {
            self.ble.force_reconnect()
        } else {
            self.primary.force_reconnect()
        }
    }

    fn active_rf_host(&self) -> u8 {
        if self.is_ble() {
            4
        } else {
            self.primary.active_rf_host()
        }
    }

    fn set_rf_host(&self, host: u8) -> Result<(u8, u8, [u8; 5]), String> {
        if host == 4 {
            self.ble_active.store(true, Ordering::Release);
            return Ok((4, 0, [0x42, 0x4C, 0x45, 0x48, 0x04]));
        }
        match self.primary.set_rf_host(host) {
            Ok(res) => {
                self.ble_active.store(false, Ordering::Release);
                Ok(res)
            }
            Err(e) => {
                // 在单机有线/模拟模式下允许从 BLE (4) 切回有线 (0)
                if host == 0
                    && matches!(
                        self.primary.backend_name(),
                        "usb-gadget" | "ch9329" | "mock"
                    )
                {
                    self.ble_active.store(false, Ordering::Release);
                    Ok((0, 0, [0u8; 5]))
                } else {
                    Err(e)
                }
            }
        }
    }
}

/// 各平台 `O_NONBLOCK` 常量（避免引入 libc 外部依赖，保证 ARMv7 musl 静态零依赖编译）
#[cfg(target_os = "linux")]
const O_NONBLOCK_FLAG: i32 = 0x800;
#[cfg(target_os = "macos")]
const O_NONBLOCK_FLAG: i32 = 0x4;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
const O_NONBLOCK_FLAG: i32 = 0x4;

/// Linux `ESHUTDOWN` (Cannot send after transport endpoint shutdown, USB gadget 拔线/主机休眠常见)
#[cfg(target_os = "linux")]
const ESHUTDOWN_RAW: i32 = 108;
#[cfg(not(target_os = "linux"))]
const ESHUTDOWN_RAW: i32 = 58;

struct GadgetEndpoint {
    path: PathBuf,
    file: Option<File>,
}

impl GadgetEndpoint {
    fn new(path: PathBuf) -> Self {
        Self { path, file: None }
    }

    fn open_nonblocking(&mut self, read_write: bool) -> Result<&mut File, std::io::Error> {
        if self.file.is_none() {
            let mut opts = OpenOptions::new();
            opts.write(true);
            if read_write {
                opts.read(true);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(O_NONBLOCK_FLAG);
            }
            let f = opts.open(&self.path)?;
            self.file = Some(f);
        }
        Ok(self.file.as_mut().expect("file opened"))
    }

    fn close(&mut self) {
        self.file = None;
    }
}

/// 阶段一：防御式 Linux USB Gadget ConfigFS 传输实现
///
/// 借鉴 PiKVM / NanoKVM / JetKVM / RustyNanoKVM 避坑经验：
/// 1. 始终以 `O_NONBLOCK` 打开 `/dev/hidg*`，避免目标主机休眠/关机时阻塞整个 HTTP 服务。
/// 2. 遇到 `EAGAIN` (USB 端点满) 做有界微退避（最多 3 次 × 4ms = 12ms），超时降级报错不卡死。
/// 3. 遇到 `EPIPE` / `ENODEV` / `ESHUTDOWN`（目标主机重启触发 USB 重枚举）自动关闭陈旧句柄，
///    待下次写入自动重连，无需重启 KVM 进程。
/// 4. 支持非阻塞读取 `/dev/hidg0` 的 1 字节 LED 报告（同步 CapsLock / NumLock）。
pub struct UsbGadgetTransport {
    kbd: Mutex<GadgetEndpoint>,
    rel_mouse: Mutex<GadgetEndpoint>,
    abs_mouse: Mutex<GadgetEndpoint>,
    leds: Mutex<KeyboardLeds>,
    health: Mutex<HidHealth>,
    force_mock: bool,
}

impl UsbGadgetTransport {
    pub fn new(
        kbd_path: PathBuf,
        rel_mouse_path: PathBuf,
        abs_mouse_path: PathBuf,
        force_mock: bool,
    ) -> Self {
        Self {
            kbd: Mutex::new(GadgetEndpoint::new(kbd_path)),
            rel_mouse: Mutex::new(GadgetEndpoint::new(rel_mouse_path)),
            abs_mouse: Mutex::new(GadgetEndpoint::new(abs_mouse_path)),
            leds: Mutex::new(KeyboardLeds::default()),
            health: Mutex::new(HidHealth::default()),
            force_mock,
        }
    }

    fn record_ok(&self) {
        if let Ok(mut h) = self.health.lock() {
            h.state = "ok";
        }
    }

    fn record_eagain(&self, path: &Path) {
        if let Ok(mut h) = self.health.lock() {
            h.state = "usb-busy";
            h.eagain_count += 1;
            h.last_error = format!(
                "{} 端点满 (EAGAIN)：目标主机可能未轮询 USB 或处于休眠",
                path.display()
            );
        }
    }

    fn record_disconnect(&self, path: &Path, err: &std::io::Error) {
        if let Ok(mut h) = self.health.lock() {
            h.state = "usb-disconnected";
            h.disconnect_count += 1;
            h.last_error = format!(
                "{} USB 重枚举/断开 ({})，下次输入将自动重连",
                path.display(),
                err
            );
        }
    }

    fn write_endpoint(
        &self,
        ep_mutex: &Mutex<GadgetEndpoint>,
        payload: &[u8],
        read_write: bool,
    ) -> Result<DeliveryMode, String> {
        let mut ep = ep_mutex.lock().map_err(|_| "HID 端点锁异常".to_string())?;
        if self.force_mock || !ep.path.exists() {
            ep.close();
            return Ok(DeliveryMode::Simulated);
        }

        let path_copy = ep.path.clone();

        // 有界重试：覆盖 2 个 USB FS 轮询帧（最多 6 次 × 4ms = 20ms），防止快打丢帧同时永不阻塞
        for attempt in 0..6 {
            let write_res = match ep.open_nonblocking(read_write) {
                Ok(file) => file.write_all(payload),
                Err(e) => Err(e),
            };

            match write_res {
                Ok(()) => {
                    self.record_ok();
                    return Ok(DeliveryMode::Hardware);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if attempt < 5 {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    }
                    self.record_eagain(&path_copy);
                    return Err(format!(
                        "{} 写入超时 (EAGAIN)，请检查目标电脑是否唤醒或尝试重置 HID",
                        path_copy.display()
                    ));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::BrokenPipe | ErrorKind::NotFound | ErrorKind::NotConnected
                    ) || e.raw_os_error() == Some(ESHUTDOWN_RAW) =>
                {
                    // 目标主机重启或 USB 重枚举：释放旧 fd，下次自动重开
                    ep.close();
                    self.record_disconnect(&path_copy, &e);
                    return Err(format!(
                        "{} USB 连接断开/重枚举 ({})，已重置句柄",
                        path_copy.display(),
                        e
                    ));
                }
                Err(e) => {
                    ep.close();
                    self.record_disconnect(&path_copy, &e);
                    return Err(format!("写入 {} 失败 ({})", path_copy.display(), e));
                }
            }
        }

        Ok(DeliveryMode::Hardware)
    }

    /// 尝试非阻塞读取 `/dev/hidg0` 的 1 字节键盘 LED 报告（不阻塞、无数据直接保持上次状态）
    fn poll_keyboard_leds(&self) -> KeyboardLeds {
        if !self.force_mock {
            if let Ok(mut ep) = self.kbd.lock() {
                if ep.path.exists() {
                    if let Ok(file) = ep.open_nonblocking(true) {
                        let mut buf = [0u8; 4];
                        match file.read(&mut buf) {
                            Ok(n) if n > 0 => {
                                let leds = KeyboardLeds::from_byte(buf[n - 1]);
                                if let Ok(mut guard) = self.leds.lock() {
                                    *guard = leds;
                                }
                            }
                            Err(e) if e.kind() != ErrorKind::WouldBlock => {
                                ep.close();
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        self.leds.lock().map(|g| *g).unwrap_or_default()
    }
}

impl HidTransport for UsbGadgetTransport {
    fn backend_name(&self) -> &'static str {
        if self.force_mock {
            "mock"
        } else {
            "usb-gadget"
        }
    }

    fn keyboard_ready(&self) -> bool {
        !self.force_mock
            && self
                .kbd
                .lock()
                .map(|ep| ep.path.exists())
                .unwrap_or(false)
    }

    fn rel_mouse_ready(&self) -> bool {
        !self.force_mock
            && self
                .rel_mouse
                .lock()
                .map(|ep| ep.path.exists())
                .unwrap_or(false)
    }

    fn abs_mouse_ready(&self) -> bool {
        !self.force_mock
            && self
                .abs_mouse
                .lock()
                .map(|ep| ep.path.exists())
                .unwrap_or(false)
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        self.write_endpoint(&self.kbd, &report, true)
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        self.write_endpoint(&self.rel_mouse, &report, false)
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        self.write_endpoint(&self.abs_mouse, &report, false)
    }

    fn read_keyboard_leds(&self) -> KeyboardLeds {
        self.poll_keyboard_leds()
    }

    fn health(&self) -> HidHealth {
        self.health
            .lock()
            .map(|h| h.clone())
            .unwrap_or_default()
    }

    fn force_reconnect(&self) -> Result<String, String> {
        if let Ok(mut ep) = self.kbd.lock() {
            ep.close();
        }
        if let Ok(mut ep) = self.rel_mouse.lock() {
            ep.close();
        }
        if let Ok(mut ep) = self.abs_mouse.lock() {
            ep.close();
        }
        self.record_ok();
        if self.force_mock {
            return Ok("已重置模拟 HID 句柄".to_string());
        }
        // 主动发送全零释放报文触发非阻塞重连并核验通道
        let _ = self.send_keyboard_report([0u8; 8]);
        let _ = self.send_rel_mouse_report([0u8; 4]);
        Ok(format!(
            "已重新连接 USB HID 句柄 (kbd={}, rel={}, abs={})",
            self.keyboard_ready(),
            self.rel_mouse_ready(),
            self.abs_mouse_ready()
        ))
    }
}

/// 线程安全的遥测环形缓冲区
pub struct TelemetryLog {
    capacity: usize,
    inner: Mutex<(u64, VecDeque<HidTelemetryEvent>)>,
}

impl TelemetryLog {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(8),
            inner: Mutex::new((0, VecDeque::with_capacity(capacity.max(8)))),
        }
    }

    pub fn record(
        &self,
        channel: &'static str,
        delivery: DeliveryMode,
        report: &[u8],
        summary: impl Into<String>,
    ) {
        let summary_str = summary.into();
        let report_hex = format_hex(report);

        if delivery == DeliveryMode::Simulated {
            println!("[HID 模拟/{channel}] {summary_str} -> [{report_hex}]");
        }

        if let Ok(mut guard) = self.inner.lock() {
            guard.0 += 1;
            let seq = guard.0;
            if guard.1.len() >= self.capacity {
                guard.1.pop_front();
            }
            guard.1.push_back(HidTelemetryEvent {
                seq,
                timestamp_ms: now_millis(),
                channel,
                delivery,
                report_hex,
                summary: summary_str,
            });
        }
    }

    pub fn snapshot(&self, limit: usize) -> Vec<HidTelemetryEvent> {
        if let Ok(guard) = self.inner.lock() {
            let len = guard.1.len();
            let start = len.saturating_sub(limit);
            guard.1.iter().skip(start).cloned().collect()
        } else {
            Vec::new()
        }
    }

    pub fn total_events(&self) -> u64 {
        self.inner.lock().map(|g| g.0).unwrap_or(0)
    }
}

pub fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02X}"));
    }
    out
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
