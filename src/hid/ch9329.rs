use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::hid::{DeliveryMode, HidHealth, HidTransport, KeyboardLeds};

/// WCH CH9329 串口转 USB 免驱复合键鼠 HID 协议常量
///
/// 硬件对应 Luckfox KVM Carrier v3.0：
/// - Luckfox Pico Mini B `UART4_M1` (`H2 Pin 10 RX / Pin 11 TX` -> `/dev/ttyS4`)
/// - 经电平保护 (`R10 1k` + `R11 5.1k / R12 10k` 3.31V 分压) 接 CH9329 (`C2838834`)
/// - CH9329 侧由目标主机 USB-C (`J_HID`) 5V 供电，支持 9600~115200 bps，
///   默认工作模式 0（复合标准键盘 + 绝对鼠标 + 相对鼠标），免驱即插即用，兼容 BIOS/UEFI。
pub const CH9329_HEAD: [u8; 2] = [0x57, 0xAB];
pub const CH9329_ADDR: u8 = 0x00;

pub const CMD_GET_INFO: u8 = 0x01;
pub const CMD_SEND_KB_GENERAL_DATA: u8 = 0x02;
pub const CMD_SEND_MS_ABS_DATA: u8 = 0x04;
pub const CMD_SEND_MS_REL_DATA: u8 = 0x05;
pub const RESP_GET_INFO: u8 = 0x81;

pub const CH9329_ABS_MAX: u16 = 4095;
const HID_ABS_MAX: u16 = 32767;
const INFO_POLL_INTERVAL: Duration = Duration::from_secs(2);
const MAX_RX_BUF: usize = 256;

#[cfg(target_os = "linux")]
const O_NONBLOCK_FLAG: i32 = 0x800;
#[cfg(target_os = "macos")]
const O_NONBLOCK_FLAG: i32 = 0x4;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
const O_NONBLOCK_FLAG: i32 = 0x4;

#[cfg(target_os = "linux")]
const ESHUTDOWN_RAW: i32 = 108;
#[cfg(not(target_os = "linux"))]
const ESHUTDOWN_RAW: i32 = 58;

/// CH9329 8 位累加校验和：`SUM = (HEAD + ADDR + CMD + LEN + DATA) & 0xFF`
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

/// 将 `luckfox-kvm` 内部绝对坐标 (`0..=32767`) 四舍五入映射到 CH9329 绝对坐标 (`0..=4095`)
pub fn scale_abs_coord(v: u16) -> u16 {
    let clamped = v.min(HID_ABS_MAX) as u32;
    ((clamped * (CH9329_ABS_MAX as u32) + (HID_ABS_MAX as u32 / 2)) / (HID_ABS_MAX as u32)) as u16
}

/// 构造 `CMD_GET_INFO` (0x01) 查询帧，用于读取芯片版本、USB 连接态与键盘 LED (Num/Caps/Scroll)
pub fn build_get_info_frame() -> [u8; 6] {
    let mut frame = [CH9329_HEAD[0], CH9329_HEAD[1], CH9329_ADDR, CMD_GET_INFO, 0x00, 0x00];
    frame[5] = checksum(&frame[..5]);
    frame
}

/// 构造 `CMD_SEND_KB_GENERAL_DATA` (0x02) 标准 8 字节键盘报告帧（共 14 字节）
pub fn build_keyboard_frame(report: [u8; 8]) -> [u8; 14] {
    let mut frame = [0u8; 14];
    frame[0] = CH9329_HEAD[0];
    frame[1] = CH9329_HEAD[1];
    frame[2] = CH9329_ADDR;
    frame[3] = CMD_SEND_KB_GENERAL_DATA;
    frame[4] = 0x08;
    frame[5..13].copy_from_slice(&report);
    frame[13] = checksum(&frame[..13]);
    frame
}

/// 构造 `CMD_SEND_MS_REL_DATA` (0x05) 相对鼠标帧（共 11 字节）
///
/// 输入 `report`: `[buttons, dx, dy, wheel]`
/// CH9329 载荷: `[0x01, buttons & 0x07, dx, dy, wheel]`（首字节固定 `0x01`）
pub fn build_rel_mouse_frame(report: [u8; 4]) -> [u8; 11] {
    let mut frame = [0u8; 11];
    frame[0] = CH9329_HEAD[0];
    frame[1] = CH9329_HEAD[1];
    frame[2] = CH9329_ADDR;
    frame[3] = CMD_SEND_MS_REL_DATA;
    frame[4] = 0x05;
    frame[5] = 0x01; // CH9329 相对鼠标数据头固定 0x01
    frame[6] = report[0] & 0x07;
    frame[7] = report[1];
    frame[8] = report[2];
    frame[9] = report[3];
    frame[10] = checksum(&frame[..10]);
    frame
}

/// 构造 `CMD_SEND_MS_ABS_DATA` (0x04) 绝对鼠标帧（共 13 字节）
///
/// 输入 `report`: `[buttons, x_lo, x_hi, y_lo, y_hi, wheel]` (`x, y` 范围 `0..=32767`)
/// CH9329 载荷: `[0x02, buttons & 0x07, sx_lo, sx_hi, sy_lo, sy_hi, wheel]` (`sx, sy` 范围 `0..=4095`，首字节固定 `0x02`)
pub fn build_abs_mouse_frame(report: [u8; 6]) -> [u8; 13] {
    let raw_x = u16::from_le_bytes([report[1], report[2]]);
    let raw_y = u16::from_le_bytes([report[3], report[4]]);
    let sx = scale_abs_coord(raw_x).to_le_bytes();
    let sy = scale_abs_coord(raw_y).to_le_bytes();

    let mut frame = [0u8; 13];
    frame[0] = CH9329_HEAD[0];
    frame[1] = CH9329_HEAD[1];
    frame[2] = CH9329_ADDR;
    frame[3] = CMD_SEND_MS_ABS_DATA;
    frame[4] = 0x07;
    frame[5] = 0x02; // CH9329 绝对鼠标数据头固定 0x02
    frame[6] = report[0] & 0x07;
    frame[7] = sx[0];
    frame[8] = sx[1];
    frame[9] = sy[0];
    frame[10] = sy[1];
    frame[11] = report[5];
    frame[12] = checksum(&frame[..12]);
    frame
}

/// 从接收缓冲中解析 CH9329 完整应答帧，提取最新的 `GET_INFO` (0x81) 状态，
/// 并原地移除已消费或无效的字节前缀，避免内核串口 RX 缓冲溢出。
pub fn consume_rx_frames(buf: &mut Vec<u8>) -> Option<(u8, bool, KeyboardLeds)> {
    let mut latest_info = None;
    let mut idx = 0usize;

    while idx + 2 <= buf.len() {
        if buf[idx] != CH9329_HEAD[0] || buf[idx + 1] != CH9329_HEAD[1] {
            idx += 1;
            continue;
        }
        // 至少需要 5 字节头 [57 AB ADDR CMD LEN]
        if idx + 5 > buf.len() {
            break;
        }
        let cmd = buf[idx + 3];
        let len = buf[idx + 4] as usize;
        // 合法 CH9329 应答长度不会超过 64 字节；若异常则跳过当前伪同步头
        if len > 64 {
            idx += 2;
            continue;
        }
        let total = 5 + len + 1;
        if idx + total > buf.len() {
            // 半包，等待下次读取补齐
            break;
        }
        let expected_sum = checksum(&buf[idx..idx + total - 1]);
        if buf[idx + total - 1] == expected_sum {
            if cmd == RESP_GET_INFO && len >= 3 {
                let version = buf[idx + 5];
                let usb_connected = buf[idx + 6] != 0;
                let leds = KeyboardLeds::from_byte(buf[idx + 7]);
                latest_info = Some((version, usb_connected, leds));
            }
            idx += total;
        } else {
            idx += 2;
        }
    }

    if idx > 0 {
        buf.drain(..idx);
    }
    if buf.len() > MAX_RX_BUF {
        let excess = buf.len() - MAX_RX_BUF;
        buf.drain(..excess);
    }

    latest_info
}

/// 零外部依赖串口配置：调用系统/BusyBox `stty` 将串口设为 Raw 8N1、无回显、无流控
fn configure_uart_stty(path: &Path, baud: u32) {
    let path_str = match path.to_str() {
        Some(s) => s,
        None => return,
    };
    let baud_str = baud.to_string();

    #[cfg(target_os = "macos")]
    let flag = "-f";
    #[cfg(not(target_os = "macos"))]
    let flag = "-F";

    // 优先使用兼容 BusyBox 与 GNU coreutils 的精简参数集
    let ok = Command::new("stty")
        .args([
            flag,
            path_str,
            &baud_str,
            "raw",
            "-echo",
            "cs8",
            "-cstopb",
            "-parenb",
            "-crtscts",
            "-ixon",
            "-ixoff",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !ok {
        let _ = Command::new("stty")
            .args([flag, path_str, &baud_str, "raw", "-echo"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

struct UartPort {
    path: PathBuf,
    baud: u32,
    file: Option<File>,
    configured: bool,
    rx_buf: Vec<u8>,
    last_info_poll: Option<Instant>,
    usb_connected: Option<bool>,
}

impl UartPort {
    fn new(path: PathBuf, baud: u32) -> Self {
        Self {
            path,
            baud,
            file: None,
            configured: false,
            rx_buf: Vec::with_capacity(64),
            last_info_poll: None,
            usb_connected: None,
        }
    }

    fn open_nonblocking(&mut self) -> Result<&mut File, std::io::Error> {
        if self.file.is_none() {
            if !self.configured {
                configure_uart_stty(&self.path, self.baud);
                self.configured = true;
            }
            let mut opts = OpenOptions::new();
            opts.read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(O_NONBLOCK_FLAG);
            }
            let f = opts.open(&self.path)?;
            self.file = Some(f);
        }
        Ok(self.file.as_mut().expect("uart opened"))
    }

    fn close(&mut self) {
        self.file = None;
        self.configured = false;
        self.rx_buf.clear();
    }

    /// 非阻塞排空 CH9329 返回的 ACK / GET_INFO 报文
    fn drain_rx(&mut self) -> Option<(u8, bool, KeyboardLeds)> {
        let file = match self.file.as_mut() {
            Some(f) => f,
            None => return None,
        };
        let mut tmp = [0u8; 64];
        for _ in 0..4 {
            match file.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    self.rx_buf.extend_from_slice(&tmp[..n]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        if self.rx_buf.is_empty() {
            return None;
        }
        let info = consume_rx_frames(&mut self.rx_buf);
        if let Some((_, connected, _)) = info {
            self.usb_connected = Some(connected);
        }
        info
    }
}

/// WCH CH9329 UART-to-HID 传输后端（专用于 Luckfox KVM Carrier v3.0 性价比集成版）
///
/// 优势：
/// 1. 彻底释放 Luckfox 唯一 USB-C 接口给 `Host` 模式（挂载 20 元 MS2109 / 35 元 MS2130 USB 采集棒 + 扩展网卡）。
/// 2. CH9329 直接通过 `UART4_M1` (`/dev/ttyS4`) 驱动目标主机免驱键鼠，目标机无需装驱动、BIOS/UEFI 100% 兼容。
/// 3. 单一 UART 同时复用标准键盘、绝对坐标鼠标（1:1 零漂移）和相对鼠标，零外部 crate 依赖。
pub struct Ch9329Transport {
    uart: Mutex<UartPort>,
    leds: Mutex<KeyboardLeds>,
    health: Mutex<HidHealth>,
    force_mock: bool,
}

impl Ch9329Transport {
    pub fn new(uart_path: PathBuf, baud: u32, force_mock: bool) -> Self {
        Self {
            uart: Mutex::new(UartPort::new(uart_path, baud)),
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

    fn record_busy(&self, path: &Path) {
        if let Ok(mut h) = self.health.lock() {
            h.state = "uart-busy";
            h.eagain_count += 1;
            h.last_error = format!("{} 串口发送缓冲满 (EAGAIN)", path.display());
        }
    }

    fn record_disconnect(&self, path: &Path, err: &std::io::Error) {
        if let Ok(mut h) = self.health.lock() {
            h.state = "uart-disconnected";
            h.disconnect_count += 1;
            h.last_error = format!("{} 串口写入异常 ({})，下次输入将自动重连", path.display(), err);
        }
    }

    fn update_leds_from_info(&self, info: Option<(u8, bool, KeyboardLeds)>) {
        if let Some((_, connected, leds)) = info {
            if let Ok(mut g) = self.leds.lock() {
                *g = leds;
            }
            if !connected {
                if let Ok(mut h) = self.health.lock() {
                    h.state = "usb-disconnected";
                    h.last_error = "CH9329 串口正常，但目标主机 USB 未枚举/未接入".to_string();
                }
            } else {
                self.record_ok();
            }
        }
    }

    fn write_frame(&self, frame: &[u8]) -> Result<DeliveryMode, String> {
        let mut port = self.uart.lock().map_err(|_| "CH9329 串口锁异常".to_string())?;
        if self.force_mock || !port.path.exists() {
            port.close();
            return Ok(DeliveryMode::Simulated);
        }

        let path_copy = port.path.clone();

        for attempt in 0..6 {
            let write_res = match port.open_nonblocking() {
                Ok(file) => file.write_all(frame),
                Err(e) => Err(e),
            };

            match write_res {
                Ok(()) => {
                    let info = port.drain_rx();
                    drop(port);
                    self.record_ok();
                    self.update_leds_from_info(info);
                    return Ok(DeliveryMode::Hardware);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if attempt < 5 {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    }
                    self.record_busy(&path_copy);
                    return Err(format!("{} 串口写入超时 (EAGAIN)", path_copy.display()));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::BrokenPipe | ErrorKind::NotFound | ErrorKind::NotConnected
                    ) || e.raw_os_error() == Some(ESHUTDOWN_RAW) =>
                {
                    port.close();
                    self.record_disconnect(&path_copy, &e);
                    return Err(format!("{} 串口断开 ({})，已重置句柄", path_copy.display(), e));
                }
                Err(e) => {
                    port.close();
                    self.record_disconnect(&path_copy, &e);
                    return Err(format!("写入 CH9329 串口 {} 失败 ({})", path_copy.display(), e));
                }
            }
        }

        Ok(DeliveryMode::Hardware)
    }

    fn is_port_present(&self) -> bool {
        !self.force_mock
            && self
                .uart
                .lock()
                .map(|p| p.path.exists())
                .unwrap_or(false)
    }
}

impl HidTransport for Ch9329Transport {
    fn backend_name(&self) -> &'static str {
        if self.force_mock {
            "ch9329-mock"
        } else {
            "ch9329-uart"
        }
    }

    fn keyboard_ready(&self) -> bool {
        self.is_port_present()
    }

    fn rel_mouse_ready(&self) -> bool {
        self.is_port_present()
    }

    fn abs_mouse_ready(&self) -> bool {
        self.is_port_present()
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        let frame = build_keyboard_frame(report);
        self.write_frame(&frame)
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        let frame = build_rel_mouse_frame(report);
        self.write_frame(&frame)
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        let frame = build_abs_mouse_frame(report);
        self.write_frame(&frame)
    }

    fn read_keyboard_leds(&self) -> KeyboardLeds {
        if !self.force_mock {
            let mut parsed_info = None;
            if let Ok(mut port) = self.uart.lock() {
                if port.path.exists() {
                    if port.open_nonblocking().is_ok() {
                        parsed_info = port.drain_rx();
                        let should_poll = port
                            .last_info_poll
                            .map(|t| t.elapsed() >= INFO_POLL_INTERVAL)
                            .unwrap_or(true);
                        if should_poll {
                            port.last_info_poll = Some(Instant::now());
                            let req = build_get_info_frame();
                            if let Some(file) = port.file.as_mut() {
                                let _ = file.write_all(&req);
                            }
                        }
                    }
                }
            }
            self.update_leds_from_info(parsed_info);
        }
        self.leds.lock().map(|g| *g).unwrap_or_default()
    }

    fn health(&self) -> HidHealth {
        self.health.lock().map(|h| h.clone()).unwrap_or_default()
    }

    fn force_reconnect(&self) -> Result<String, String> {
        let (path_display, baud) = {
            let mut port = self.uart.lock().map_err(|_| "CH9329 串口锁异常".to_string())?;
            port.close();
            (port.path.display().to_string(), port.baud)
        };
        self.record_ok();
        if self.force_mock {
            return Ok("已重置 CH9329 模拟句柄".to_string());
        }
        let _ = self.send_keyboard_report([0u8; 8]);
        let _ = self.send_rel_mouse_report([0u8; 4]);
        let _ = self.write_frame(&build_get_info_frame());
        Ok(format!(
            "已重连 CH9329 串口 ({} @ {} bps, ready={})",
            path_display,
            baud,
            self.is_port_present()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ch9329_get_info_frame_matches_datasheet() {
        let frame = build_get_info_frame();
        assert_eq!(frame, [0x57, 0xAB, 0x00, 0x01, 0x00, 0x03]);
    }

    #[test]
    fn test_ch9329_keyboard_frame_key_a_matches_datasheet() {
        // WCH CH9329 官方协议示例：按下 'A' (HID Usage 0x04)
        let frame = build_keyboard_frame([0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            frame,
            [0x57, 0xAB, 0x00, 0x02, 0x08, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10]
        );
    }

    #[test]
    fn test_ch9329_rel_mouse_frame_matches_datasheet() {
        // 右移 +10 (0x0A)，上移 -10 (0xF6)，左键按下 (0x01)，滚轮 -1 (0xFF)
        let frame = build_rel_mouse_frame([0x01, 0x0A, (-10i8) as u8, (-1i8) as u8]);
        assert_eq!(frame[0..6], [0x57, 0xAB, 0x00, 0x05, 0x05, 0x01]);
        assert_eq!(frame[6..10], [0x01, 0x0A, 0xF6, 0xFF]);
        assert_eq!(frame[10], checksum(&frame[..10]));
    }

    #[test]
    fn test_ch9329_abs_coord_scaling_and_frame() {
        assert_eq!(scale_abs_coord(0), 0);
        assert_eq!(scale_abs_coord(16384), 2048);
        assert_eq!(scale_abs_coord(32767), 4095);
        assert_eq!(scale_abs_coord(65535), 4095);

        // 原点 (0, 0) 无按键无滚轮：官方标准帧 57 AB 00 04 07 02 00 00 00 00 00 00 0F
        let origin = build_abs_mouse_frame([0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            origin,
            [0x57, 0xAB, 0x00, 0x04, 0x07, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0F]
        );

        // 右下角 (32767, 32767) -> (4095 = 0x0FFF, 4095 = 0x0FFF)
        let max_bytes = 32767u16.to_le_bytes();
        let corner = build_abs_mouse_frame([0x01, max_bytes[0], max_bytes[1], max_bytes[0], max_bytes[1], 0x02]);
        assert_eq!(corner[5], 0x02);
        assert_eq!(corner[6], 0x01);
        assert_eq!(u16::from_le_bytes([corner[7], corner[8]]), 4095);
        assert_eq!(u16::from_le_bytes([corner[9], corner[10]]), 4095);
        assert_eq!(corner[11], 0x02);
        assert_eq!(corner[12], checksum(&corner[..12]));
    }

    #[test]
    fn test_consume_rx_frames_parses_leds_and_skips_acks_and_noise() {
        // 前缀噪声 + 正常键盘 ACK (CMD 0x82) + GET_INFO 回复 (ver=0x30, usb=1, Caps+Num=0x03) + 半包残留
        let mut rx = vec![0xFF, 0x00];
        let mut ack = vec![0x57, 0xAB, 0x00, 0x82, 0x01, 0x00];
        ack.push(checksum(&ack));
        rx.extend_from_slice(&ack);

        let mut info = vec![0x57, 0xAB, 0x00, 0x81, 0x08, 0x30, 0x01, 0x03, 0, 0, 0, 0, 0];
        info.push(checksum(&info));
        rx.extend_from_slice(&info);

        // 尾部未收完的半包必须保留
        rx.extend_from_slice(&[0x57, 0xAB, 0x00]);

        let parsed = consume_rx_frames(&mut rx).expect("should parse GET_INFO");
        assert_eq!(parsed.0, 0x30);
        assert!(parsed.1);
        assert_eq!(
            parsed.2,
            KeyboardLeds {
                num_lock: true,
                caps_lock: true,
                scroll_lock: false,
            }
        );
        assert_eq!(rx, vec![0x57, 0xAB, 0x00]);
    }

    #[test]
    fn test_ch9329_missing_uart_falls_back_to_simulated() {
        let t = Ch9329Transport::new(PathBuf::from("/dev/nonexistent_ch9329_tty"), 9600, false);
        assert_eq!(t.backend_name(), "ch9329-uart");
        assert!(!t.keyboard_ready());
        assert_eq!(t.send_keyboard_report([0u8; 8]).unwrap(), DeliveryMode::Simulated);
        assert_eq!(t.send_rel_mouse_report([0u8; 4]).unwrap(), DeliveryMode::Simulated);
        assert_eq!(t.send_abs_mouse_report([0u8; 6]).unwrap(), DeliveryMode::Simulated);
    }

    #[test]
    fn test_ch9329_writes_exact_binary_frames_to_device_file() {
        let tmp_path = std::env::temp_dir().join(format!(
            "luckfox_kvm_ch9329_test_{}.bin",
            std::process::id()
        ));
        let _ = std::fs::File::create(&tmp_path).expect("create temp uart file");

        let t = Ch9329Transport::new(tmp_path.clone(), 9600, false);
        assert!(t.keyboard_ready());
        assert!(t.rel_mouse_ready());
        assert!(t.abs_mouse_ready());

        let kb_rep = [0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
        let rel_rep = [0x01, 0x0A, (-10i8) as u8, 0x00];
        let abs_rep = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

        assert_eq!(t.send_keyboard_report(kb_rep).unwrap(), DeliveryMode::Hardware);
        assert_eq!(t.send_rel_mouse_report(rel_rep).unwrap(), DeliveryMode::Hardware);
        assert_eq!(t.send_abs_mouse_report(abs_rep).unwrap(), DeliveryMode::Hardware);
        assert_eq!(t.health().state, "ok");

        let written = std::fs::read(&tmp_path).expect("read written frames");
        let _ = std::fs::remove_file(&tmp_path);

        let mut expected = Vec::new();
        expected.extend_from_slice(&build_keyboard_frame(kb_rep));
        expected.extend_from_slice(&build_rel_mouse_frame(rel_rep));
        expected.extend_from_slice(&build_abs_mouse_frame(abs_rep));
        assert_eq!(written, expected);
    }
}
