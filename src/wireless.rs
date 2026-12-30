//! 阶段二/三：SI24R1 2.4G 无线键鼠传输协议与抽象（核心板 SPI0M0 -> CH552G 接收端）
//!
//! 硬件连线参考项目文档 3.5 节：
//! - SPI0_CS0  -> GPIO1_PC0
//! - SPI0_CLK  -> GPIO1_PC1
//! - SPI0_MOSI -> GPIO1_PC2
//! - SPI0_MISO -> GPIO1_PC3
//!
//! 无线帧格式（固定 13 字节，适合 SI24R1 32 字节 FIFO 单包发送）：
//! `[0xAA, 0x55, pkt_type, seq, payload[0..8], xor_checksum]`
//! - `pkt_type = 0x01`: 8 字节 USB Boot Keyboard 报文
//! - `pkt_type = 0x02`: 4 字节 USB Boot Relative Mouse 报文（后 4 字节补 0）
//! - `pkt_type = 0x03`: 6 字节 USB Absolute Mouse 报文（后 2 字节补 0）

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::hid::{DeliveryMode, HidTransport};

pub const FRAME_HEADER_0: u8 = 0xAA;
pub const FRAME_HEADER_1: u8 = 0x55;
pub const PKT_TYPE_KEYBOARD: u8 = 0x01;
pub const PKT_TYPE_REL_MOUSE: u8 = 0x02;
pub const PKT_TYPE_ABS_MOUSE: u8 = 0x03;
pub const WIRELESS_FRAME_LEN: usize = 13;

/// 构造带 XOR 校验的 13 字节 2.4G 无线 HID 数据帧
pub fn encode_wireless_frame(pkt_type: u8, seq: u8, payload: [u8; 8]) -> [u8; WIRELESS_FRAME_LEN] {
    let mut frame = [0u8; WIRELESS_FRAME_LEN];
    frame[0] = FRAME_HEADER_0;
    frame[1] = FRAME_HEADER_1;
    frame[2] = pkt_type;
    frame[3] = seq;
    frame[4..12].copy_from_slice(&payload);

    let mut xor = pkt_type ^ seq;
    for b in payload {
        xor ^= b;
    }
    frame[12] = xor;
    frame
}

/// 校验 13 字节 2.4G 无线帧头与 XOR 校验和
pub fn verify_wireless_frame(frame: &[u8; WIRELESS_FRAME_LEN]) -> bool {
    if frame[0] != FRAME_HEADER_0 || frame[1] != FRAME_HEADER_1 {
        return false;
    }
    let mut xor = frame[2] ^ frame[3];
    for &b in &frame[4..12] {
        xor ^= b;
    }
    frame[12] == xor
}

/// SI24R1 SPI 无线 HID 传输器（阶段一默认模拟输出帧；阶段二接入 `/dev/spidev0.0` 驱动）
pub struct Wireless24gTransport {
    spi_path: PathBuf,
    seq: AtomicU8,
}

impl Wireless24gTransport {
    pub fn new(spi_path: PathBuf) -> Self {
        Self {
            spi_path,
            seq: AtomicU8::new(0),
        }
    }

    fn next_seq(&self) -> u8 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn transmit_frame(&self, frame: [u8; WIRELESS_FRAME_LEN]) -> Result<DeliveryMode, String> {
        // 阶段二接好 SI24R1 与 CH552G 后，可在此通过 Linux SPI_IOC_MESSAGE 写入 W_TX_PAYLOAD (0xA0)
        let _ = frame;
        Ok(DeliveryMode::Simulated)
    }
}

impl HidTransport for Wireless24gTransport {
    fn backend_name(&self) -> &'static str {
        "wireless-2.4g"
    }

    fn keyboard_ready(&self) -> bool {
        self.spi_path.exists()
    }

    fn rel_mouse_ready(&self) -> bool {
        self.spi_path.exists()
    }

    fn abs_mouse_ready(&self) -> bool {
        self.spi_path.exists()
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        let frame = encode_wireless_frame(PKT_TYPE_KEYBOARD, self.next_seq(), report);
        self.transmit_frame(frame)
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        let mut payload = [0u8; 8];
        payload[..4].copy_from_slice(&report);
        let frame = encode_wireless_frame(PKT_TYPE_REL_MOUSE, self.next_seq(), payload);
        self.transmit_frame(frame)
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        let mut payload = [0u8; 8];
        payload[..6].copy_from_slice(&report);
        let frame = encode_wireless_frame(PKT_TYPE_ABS_MOUSE, self.next_seq(), payload);
        self.transmit_frame(frame)
    }
}
