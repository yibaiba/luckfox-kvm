//! 纯 Rust Linux I2C3 SSD1306 0.96 寸 128x64 OLED 状态屏驱动（零外部依赖）
//!
//! 对接 Luckfox KVM Carrier v3.5.1 载板 `J3`（I2C3_SCL = GP11 / I2C3_SDA = GP10，板载 4.7k 上拉）：
//! - 直接通过 Linux `/dev/i2c-3` + `I2C_SLAVE (0x0703)` ioctl 写入 SSD1306（默认地址 `0x3C`，可配 `0x3D`）；
//! - 实时显示：当前 Wi-Fi / 网卡 IP、当前激活主机（WIRED / CH1 / CH2 / CH3 / BLE）、
//!   RV1103 核心温度、可用内存、视频分辨率、HDMI 音频状态、只读锁状态与 BLE 状态；
//! - 同步输出精确 128x64 像素级 SVG 预览 (`GET /api/oled/preview.svg`)，方便在网页端直观查看。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::json::escape_json_str;

pub const OLED_WIDTH: usize = 128;
pub const OLED_HEIGHT: usize = 64;
pub const OLED_PAGES: usize = OLED_HEIGHT / 8;
pub const OLED_BUF_LEN: usize = OLED_WIDTH * OLED_PAGES; // 1024 bytes GDDRAM
pub const DEFAULT_OLED_ADDR: u16 = 0x3C;

/// SSD1306 128x64 标准初始化指令序列（水平寻址模式，内部电荷泵开启）
pub const SSD1306_INIT_CMDS: &[u8] = &[
    0xAE, // Display OFF
    0xD5, 0x80, // Set Display Clock Divide Ratio
    0xA8, 0x3F, // Set Multiplex Ratio (64 - 1)
    0xD3, 0x00, // Set Display Offset = 0
    0x40, // Set Display Start Line = 0
    0x8D, 0x14, // Enable Internal Charge Pump
    0x20, 0x00, // Horizontal Addressing Mode
    0xA1, // Segment Re-map (col 127 -> SEG0)
    0xC8, // COM Output Scan Direction remapped
    0xDA, 0x12, // COM Pins Hardware Configuration
    0x81, 0xCF, // Contrast Control
    0xD9, 0xF1, // Pre-charge Period
    0xDB, 0x40, // VCOMH Deselect Level
    0xA4, // Entire Display Resume from RAM
    0xA6, // Normal Display (non-inverted)
    0x2E, // Deactivate Scroll
    0xAF, // Display ON
];

/// OLED 单帧状态快照（由后台管家线程周期性采集并刷新）
#[derive(Debug, Clone, PartialEq)]
pub struct OledSnapshot {
    pub ip_addr: String,
    pub iface_name: String,
    pub host_label: String,
    pub cpu_temp_c: Option<f32>,
    pub mem_avail_mb: Option<f64>,
    pub video_label: String,
    pub audio_on: bool,
    pub read_only: bool,
    pub ble_connected: bool,
    pub ble_advertising: bool,
    pub uptime_sec: u64,
}

impl Default for OledSnapshot {
    fn default() -> Self {
        Self {
            ip_addr: "NO IP".to_string(),
            iface_name: String::new(),
            host_label: "WIRED".to_string(),
            cpu_temp_c: None,
            mem_avail_mb: None,
            video_label: "IDLE".to_string(),
            audio_on: false,
            read_only: false,
            ble_connected: false,
            ble_advertising: false,
            uptime_sec: 0,
        }
    }
}

/// 128x64 单色 GDDRAM 帧缓冲（与 SSD1306 页布局 1:1 一致：每字节垂直 8 像素，LSB 在上）
#[derive(Clone)]
pub struct OledFramebuffer {
    buf: [u8; OLED_BUF_LEN],
}

impl Default for OledFramebuffer {
    fn default() -> Self {
        Self {
            buf: [0u8; OLED_BUF_LEN],
        }
    }
}

impl OledFramebuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.buf.fill(0);
    }

    pub fn as_bytes(&self) -> &[u8; OLED_BUF_LEN] {
        &self.buf
    }

    pub fn set_pixel(&mut self, x: usize, y: usize, on: bool) {
        if x >= OLED_WIDTH || y >= OLED_HEIGHT {
            return;
        }
        let idx = (y / 8) * OLED_WIDTH + x;
        let bit = 1u8 << (y % 8);
        if on {
            self.buf[idx] |= bit;
        } else {
            self.buf[idx] &= !bit;
        }
    }

    pub fn get_pixel(&self, x: usize, y: usize) -> bool {
        if x >= OLED_WIDTH || y >= OLED_HEIGHT {
            return false;
        }
        let idx = (y / 8) * OLED_WIDTH + x;
        let bit = 1u8 << (y % 8);
        (self.buf[idx] & bit) != 0
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, on: bool) {
        for yy in y..(y + h).min(OLED_HEIGHT) {
            for xx in x..(x + w).min(OLED_WIDTH) {
                self.set_pixel(xx, yy, on);
            }
        }
    }

    pub fn draw_hline(&mut self, x: usize, y: usize, w: usize, on: bool) {
        for xx in x..(x + w).min(OLED_WIDTH) {
            self.set_pixel(xx, y, on);
        }
    }

    /// 使用内置 5x7 像素字库绘制单行文本（字符步进 6px，最多 21 字符/行）
    pub fn draw_text(&mut self, x: usize, y: usize, text: &str, inverted: bool) {
        let mut cursor_x = x;
        for ch in text.chars() {
            if cursor_x + 5 > OLED_WIDTH {
                break;
            }
            let glyph = glyph_5x7(ch);
            for (col, &bits) in glyph.iter().enumerate() {
                for row in 0..7 {
                    let fg = (bits & (1 << row)) != 0;
                    let px = if inverted { !fg } else { fg };
                    self.set_pixel(cursor_x + col, y + row, px);
                }
            }
            if inverted && cursor_x + 5 < OLED_WIDTH {
                for row in 0..7 {
                    self.set_pixel(cursor_x + 5, y + row, true);
                }
            }
            cursor_x += 6;
        }
    }

    /// 按 SSD1306 双色区结构渲染整帧状态（顶部 0..15 黄区标题+IP，下方 16..63 蓝区状态参数）
    pub fn render_status(&mut self, snap: &OledSnapshot) {
        self.clear();

        // 顶部反色标题栏（Y = 0..10）
        self.fill_rect(0, 0, OLED_WIDTH, 11, true);
        self.draw_text(2, 2, "LUCKFOX KVM", true);
        let lock_badge = if snap.read_only { "LOCK" } else { "RW" };
        let badge_x = OLED_WIDTH.saturating_sub(lock_badge.len() * 6 + 2);
        self.draw_text(badge_x, 2, lock_badge, true);

        // 第 1 行（Y = 16）：当前板端 IP 地址（与 0.96 寸 SSD1306 物理黄蓝分界线 Y=16 完美对齐）
        let ip_line = if snap.ip_addr.is_empty() || snap.ip_addr == "NO IP" {
            if snap.ble_advertising {
                "IP:OFFLINE [BLE]".to_string()
            } else {
                "IP:OFFLINE".to_string()
            }
        } else {
            format!("IP:{}", snap.ip_addr)
        };
        self.draw_text(1, 16, &ip_line, false);
        self.draw_hline(0, 24, OLED_WIDTH, true);

        // 第 2 行（Y = 26）：当前激活目标主机 + BLE 状态标记
        let bt_tag = if snap.ble_connected {
            "BT:OK"
        } else if snap.ble_advertising {
            "BT:AD"
        } else {
            "BT:--"
        };
        let host_line = format!("H:{:<9} {}", trim_chars(&snap.host_label, 9), bt_tag);
        self.draw_text(1, 26, &host_line, false);

        // 第 3 行（Y = 37）：视频画质与 HDMI 音频状态
        let aud_tag = if snap.audio_on { "ON" } else { "OFF" };
        let vid_line = format!("V:{:<8} AUD:{}", trim_chars(&snap.video_label, 8), aud_tag);
        self.draw_text(1, 37, &vid_line, false);

        // 第 4 行（Y = 48）：SoC 核心温度与可用内存
        let temp_s = snap
            .cpu_temp_c
            .map(|t| format!("{t:.1}C"))
            .unwrap_or_else(|| "--.-C".to_string());
        let ram_s = snap
            .mem_avail_mb
            .map(|m| format!("{:.0}M", m))
            .unwrap_or_else(|| "--M".to_string());
        let sys_line = format!("T:{:<7} RAM:{}", temp_s, ram_s);
        self.draw_text(1, 48, &sys_line, false);

        // 底部动态心跳条（Y = 59..62），每 2 秒流动指示固件存活
        self.draw_hline(0, 58, OLED_WIDTH, false);
        let bar_x = ((snap.uptime_sec as usize / 2) * 16) % (OLED_WIDTH - 24);
        self.fill_rect(bar_x, 60, 24, 2, true);
    }

    /// 导出 128x64 像素级 OLED 实时预览 SVG（双色黄蓝分区还原经典 0.96 寸 SSD1306 观感）
    pub fn to_preview_svg(&self) -> String {
        let mut svg = String::with_capacity(8192);
        svg.push_str(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 128" shape-rendering="crispEdges">"##,
        );
        svg.push_str(r##"<rect width="256" height="128" rx="8" fill="#050811"/>"##);

        let mut path_top = String::new();
        let mut path_bot = String::new();
        for y in 0..OLED_HEIGHT {
            let mut x = 0;
            while x < OLED_WIDTH {
                if !self.get_pixel(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < OLED_WIDTH && self.get_pixel(x, y) {
                    x += 1;
                }
                let w = (x - start) * 2;
                let cmd = format!("M{},{}h{}v2h-{}z", start * 2, y * 2, w, w);
                if y < 16 {
                    path_top.push_str(&cmd);
                } else {
                    path_bot.push_str(&cmd);
                }
            }
        }
        if !path_top.is_empty() {
            svg.push_str(&format!(r##"<path fill="#facc15" d="{path_top}"/>"##));
        }
        if !path_bot.is_empty() {
            svg.push_str(&format!(r##"<path fill="#38bdf8" d="{path_bot}"/>"##));
        }
        svg.push_str("</svg>");
        svg
    }

    pub fn hash64(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in &self.buf {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
}

fn trim_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// SSD1306 I2C 控制器管理（线程安全，带帧哈希去重，避免无效刷屏）
struct OledInner {
    fb: OledFramebuffer,
    last_snap: OledSnapshot,
    last_hash: u64,
    initialized: bool,
    hardware_ok: bool,
    last_error: String,
    #[cfg(target_os = "linux")]
    dev: Option<linux_i2c::I2cOledDevice>,
}

pub struct OledManager {
    i2c_path: PathBuf,
    addr: u16,
    simulated_only: bool,
    frames_flushed: AtomicU64,
    inner: Mutex<OledInner>,
}

impl OledManager {
    pub fn new(i2c_path: PathBuf, addr: u16, simulated_only: bool) -> Self {
        let snap = OledSnapshot::default();
        let mut fb = OledFramebuffer::new();
        fb.render_status(&snap);
        let h = fb.hash64();
        Self {
            i2c_path,
            addr,
            simulated_only,
            frames_flushed: AtomicU64::new(0),
            inner: Mutex::new(OledInner {
                fb,
                last_snap: snap,
                last_hash: h,
                initialized: false,
                hardware_ok: false,
                last_error: String::new(),
                #[cfg(target_os = "linux")]
                dev: None,
            }),
        }
    }

    pub fn device_present(&self) -> bool {
        !self.simulated_only && self.i2c_path.exists()
    }

    /// 根据最新整机状态重绘帧缓冲；若内容变化则刷新至真实 I2C3 SSD1306
    pub fn update(&self, snap: OledSnapshot) {
        let Ok(mut g) = self.inner.lock() else {
            return;
        };
        g.fb.render_status(&snap);
        let new_hash = g.fb.hash64();
        g.last_snap = snap;

        let hw_available = !self.simulated_only && self.i2c_path.exists();
        if new_hash == g.last_hash && (!hw_available || g.initialized) {
            return;
        }
        g.last_hash = new_hash;
        self.frames_flushed.fetch_add(1, Ordering::Relaxed);

        #[cfg(target_os = "linux")]
        {
            if self.simulated_only || !self.i2c_path.exists() {
                g.hardware_ok = false;
                return;
            }
            if g.dev.is_none() {
                match linux_i2c::I2cOledDevice::open(&self.i2c_path, self.addr) {
                    Ok(dev) => {
                        g.dev = Some(dev);
                        g.initialized = false;
                        g.last_error.clear();
                    }
                    Err(e) => {
                        g.hardware_ok = false;
                        g.last_error = e;
                        return;
                    }
                }
            }
            let frame_copy = *g.fb.as_bytes();
            let need_init = !g.initialized;
            let flush_res = if let Some(ref mut dev) = g.dev {
                if need_init {
                    dev.init_ssd1306().and_then(|()| dev.flush_gddram(&frame_copy))
                } else {
                    dev.flush_gddram(&frame_copy)
                }
            } else {
                Err("I2C 句柄未初始化".to_string())
            };
            match flush_res {
                Ok(()) => {
                    g.initialized = true;
                    g.hardware_ok = true;
                    g.last_error.clear();
                }
                Err(e) => {
                    g.dev = None;
                    g.initialized = false;
                    g.hardware_ok = false;
                    g.last_error = e;
                }
            }
        }
    }

    pub fn preview_svg(&self) -> String {
        self.inner
            .lock()
            .map(|g| g.fb.to_preview_svg())
            .unwrap_or_else(|_| OledFramebuffer::new().to_preview_svg())
    }

    pub fn status_json(&self) -> String {
        let present = self.device_present();
        let flushed = self.frames_flushed.load(Ordering::Relaxed);
        let (hw_ok, last_err, snap) = self
            .inner
            .lock()
            .map(|g| (g.hardware_ok, g.last_error.clone(), g.last_snap.clone()))
            .unwrap_or_else(|_| (false, String::new(), OledSnapshot::default()));
        format!(
            r#"{{"i2c_dev":"{}","i2c_addr":"0x{:02X}","device_present":{},"hardware_ok":{},"frames_flushed":{},"ip":"{}","host":"{}","video":"{}","audio_on":{},"read_only":{},"last_error":"{}"}}"#,
            escape_json_str(&self.i2c_path.display().to_string()),
            self.addr,
            present,
            hw_ok,
            flushed,
            escape_json_str(&snap.ip_addr),
            escape_json_str(&snap.host_label),
            escape_json_str(&snap.video_label),
            snap.audio_on,
            snap.read_only,
            escape_json_str(&last_err),
        )
    }

    pub fn i2c_path(&self) -> &Path {
        &self.i2c_path
    }
}

/// 精简 5x7 像素点阵字库（自动大写兼容，覆盖全部数字、字母与状态符号）
pub fn glyph_5x7(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x00, 0x00, 0x5F, 0x00, 0x00],
        '%' => [0x23, 0x13, 0x08, 0x64, 0x62],
        '(' => [0x00, 0x1C, 0x22, 0x41, 0x00],
        ')' => [0x00, 0x41, 0x22, 0x1C, 0x00],
        '*' => [0x14, 0x08, 0x3E, 0x08, 0x14],
        '+' => [0x08, 0x08, 0x3E, 0x08, 0x08],
        '-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        '.' => [0x00, 0x60, 0x60, 0x00, 0x00],
        '/' => [0x20, 0x10, 0x08, 0x04, 0x02],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7F, 0x40, 0x00],
        '2' => [0x42, 0x61, 0x51, 0x49, 0x46],
        '3' => [0x21, 0x41, 0x45, 0x4B, 0x31],
        '4' => [0x18, 0x14, 0x12, 0x7F, 0x10],
        '5' => [0x27, 0x45, 0x45, 0x45, 0x39],
        '6' => [0x3C, 0x4A, 0x49, 0x49, 0x30],
        '7' => [0x01, 0x71, 0x09, 0x05, 0x03],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x29, 0x1E],
        ':' => [0x00, 0x36, 0x36, 0x00, 0x00],
        '?' => [0x02, 0x01, 0x51, 0x09, 0x06],
        'A' => [0x7E, 0x11, 0x11, 0x11, 0x7E],
        'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        'F' => [0x7F, 0x09, 0x09, 0x09, 0x01],
        'G' => [0x3E, 0x41, 0x49, 0x49, 0x7A],
        'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        'J' => [0x20, 0x40, 0x41, 0x3F, 0x01],
        'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        'L' => [0x7F, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7F, 0x02, 0x0C, 0x02, 0x7F],
        'N' => [0x7F, 0x04, 0x08, 0x10, 0x7F],
        'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        'P' => [0x7F, 0x09, 0x09, 0x09, 0x06],
        'Q' => [0x3E, 0x41, 0x51, 0x21, 0x5E],
        'R' => [0x7F, 0x09, 0x19, 0x29, 0x46],
        'S' => [0x46, 0x49, 0x49, 0x49, 0x31],
        'T' => [0x01, 0x01, 0x7F, 0x01, 0x01],
        'U' => [0x3F, 0x40, 0x40, 0x40, 0x3F],
        'V' => [0x1F, 0x20, 0x40, 0x20, 0x1F],
        'W' => [0x3F, 0x40, 0x38, 0x40, 0x3F],
        'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        'Y' => [0x07, 0x08, 0x70, 0x08, 0x07],
        'Z' => [0x61, 0x51, 0x49, 0x45, 0x43],
        '[' => [0x00, 0x7F, 0x41, 0x41, 0x00],
        ']' => [0x00, 0x41, 0x41, 0x7F, 0x00],
        '_' => [0x40, 0x40, 0x40, 0x40, 0x40],
        '|' => [0x00, 0x00, 0x7F, 0x00, 0x00],
        _ => [0x36, 0x49, 0x55, 0x22, 0x50],
    }
}

#[cfg(target_os = "linux")]
mod linux_i2c {
    use super::{OLED_BUF_LEN, SSD1306_INIT_CMDS};
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    #[cfg(any(target_env = "musl", target_env = "uclibc"))]
    type IoctlReq = i32;
    #[cfg(not(any(target_env = "musl", target_env = "uclibc")))]
    type IoctlReq = usize;

    const I2C_SLAVE: IoctlReq = 0x0703;

    extern "C" {
        fn ioctl(fd: i32, request: IoctlReq, ...) -> i32;
    }

    pub struct I2cOledDevice {
        file: File,
    }

    impl I2cOledDevice {
        pub fn open(path: &Path, addr: u16) -> Result<Self, String> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| format!("打开 I2C 设备 {} 失败: {e}", path.display()))?;
            let rc = unsafe { ioctl(file.as_raw_fd(), I2C_SLAVE, addr as usize) };
            if rc < 0 {
                return Err(format!(
                    "设置 I2C 从机地址 0x{addr:02X} 失败: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self { file })
        }

        fn send_cmds(&mut self, cmds: &[u8]) -> Result<(), String> {
            let mut pkt = Vec::with_capacity(1 + cmds.len());
            pkt.push(0x00); // Control byte: Co=0, D/C#=0 (Command stream)
            pkt.extend_from_slice(cmds);
            self.file
                .write_all(&pkt)
                .map_err(|e| format!("发送 SSD1306 指令失败: {e}"))
        }

        pub fn init_ssd1306(&mut self) -> Result<(), String> {
            self.send_cmds(SSD1306_INIT_CMDS)
        }

        pub fn flush_gddram(&mut self, frame: &[u8; OLED_BUF_LEN]) -> Result<(), String> {
            // 设置列范围 0..127、页范围 0..7
            self.send_cmds(&[0x21, 0x00, 0x7F, 0x22, 0x00, 0x07])?;
            // 按 64 字节分片发送，兼容所有 Rockchip I2C 控制器 FIFO 上限
            let mut pkt = [0u8; 65];
            pkt[0] = 0x40; // Control byte: Co=0, D/C#=1 (GDDRAM Data)
            for chunk in frame.chunks(64) {
                pkt[1..1 + chunk.len()].copy_from_slice(chunk);
                self.file
                    .write_all(&pkt[..1 + chunk.len()])
                    .map_err(|e| format!("刷新 SSD1306 显存失败: {e}"))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_oled_framebuffer_rendering_and_svg_preview() {
        let mut fb = OledFramebuffer::new();
        let snap = OledSnapshot {
            ip_addr: "192.168.1.88".to_string(),
            iface_name: "wlan0".to_string(),
            host_label: "RF-CH1".to_string(),
            cpu_temp_c: Some(38.4),
            mem_avail_mb: Some(41.2),
            video_label: "720p".to_string(),
            audio_on: true,
            read_only: true,
            ble_connected: true,
            ble_advertising: true,
            uptime_sec: 12,
        };
        fb.render_status(&snap);

        assert_eq!(fb.as_bytes().len(), 1024);
        // 顶部标题条背景应为反色亮像素
        assert!(fb.get_pixel(0, 0));
        // 正文区域应有绘制文字像素
        let lit_body: usize = (12..64)
            .flat_map(|y| (0..OLED_WIDTH).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y))
            .count();
        assert!(lit_body > 200, "expected visible OLED status pixels, got {lit_body}");

        let svg = fb.to_preview_svg();
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("#facc15"));
        assert!(svg.contains("#38bdf8"));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn test_oled_manager_dedup_hash_and_status_json() {
        let mgr = OledManager::new(PathBuf::from("/dev/nonexistent_i2c_3"), DEFAULT_OLED_ADDR, true);
        let snap = OledSnapshot {
            ip_addr: "10.0.0.5".to_string(),
            host_label: "BLE-HID".to_string(),
            audio_on: true,
            ..OledSnapshot::default()
        };
        mgr.update(snap.clone());
        let js = mgr.status_json();
        assert!(js.contains("\"i2c_addr\":\"0x3C\""));
        assert!(js.contains("\"ip\":\"10.0.0.5\""));
        assert!(js.contains("\"host\":\"BLE-HID\""));
        assert!(js.contains("\"audio_on\":true"));
    }
}
