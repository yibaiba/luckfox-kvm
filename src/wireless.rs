//! 阶段二/三：SI24R1 / NRF24L01+ 2.4G 一对多多主机无线键鼠传输协议与纯 Rust Linux `spidev` 驱动
//!
//! 硬件连线（Luckfox KVM Carrier v3.4 量产版 `J4`）：
//! - SPI0_CS0  -> GPIO1_PC0 (H2 Pin 6)
//! - SPI0_CLK  -> GPIO1_PC1 (H2 Pin 7)
//! - SPI0_MOSI -> GPIO1_PC2 (H2 Pin 8)
//! - SPI0_MISO -> GPIO1_PC3 (H2 Pin 9)
//! - RF_CE     -> R17 10kΩ 上拉至 3.3V（官方 Standby-II 自动发射模式，写入 W_TX_PAYLOAD 即发包，零 GPIO 冲突）
//!
//! 多主机切换原理：
//! - 板上仅需 1 颗 SI24R1 发射模块，通过毫秒级切换 `RF_CH`（76/80/84/88，位于 2.476~2.488GHz 避开常用 Wi-Fi 信道）
//!   与 5 字节目标地址 `TX_ADDR`/`RX_ADDR_P0` (`"KVM2" + host_id`)，即可一对多切换控制 1~4 台插着 CH552G 接收器的主机。
//!
//! 无线帧格式（固定 13 字节，适合 SI24R1 32 字节 FIFO 单包发送）：
//! `[0xAA, 0x55, pkt_type, seq, payload[0..8], xor_checksum]`
//! - `pkt_type = 0x01`: 8 字节 USB Boot Keyboard 报文
//! - `pkt_type = 0x02`: 4 字节 USB Boot Relative Mouse 报文（后 4 字节补 0）
//! - `pkt_type = 0x03`: 6 字节 USB Absolute Mouse 报文（后 2 字节补 0）

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

use crate::hid::{DeliveryMode, HidHealth, HidTransport};

pub const FRAME_HEADER_0: u8 = 0xAA;
pub const FRAME_HEADER_1: u8 = 0x55;
pub const PKT_TYPE_KEYBOARD: u8 = 0x01;
pub const PKT_TYPE_REL_MOUSE: u8 = 0x02;
pub const PKT_TYPE_ABS_MOUSE: u8 = 0x03;
pub const WIRELESS_FRAME_LEN: usize = 13;
pub const MAX_RF_HOSTS: u8 = 4;

// SI24R1 / NRF24L01+ SPI 指令与寄存器常量
pub const CMD_W_REGISTER: u8 = 0x20;
pub const CMD_W_TX_PAYLOAD: u8 = 0xA0;
pub const CMD_FLUSH_TX: u8 = 0xE1;
pub const CMD_FLUSH_RX: u8 = 0xE2;

pub const REG_CONFIG: u8 = 0x00;
pub const REG_EN_AA: u8 = 0x01;
pub const REG_EN_RXADDR: u8 = 0x02;
pub const REG_SETUP_AW: u8 = 0x03;
pub const REG_SETUP_RETR: u8 = 0x04;
pub const REG_RF_CH: u8 = 0x05;
pub const REG_RF_SETUP: u8 = 0x06;
pub const REG_STATUS: u8 = 0x07;
pub const REG_RX_ADDR_P0: u8 = 0x0A;
pub const REG_TX_ADDR: u8 = 0x10;
pub const REG_RX_PW_P0: u8 = 0x11;

/// `CONFIG` 寄存器值：使能 1-byte CRC、PTX 模式、暂不上电（便于改写参数）
pub const CONFIG_POWER_DOWN_PTX: u8 = 0x08;
/// `CONFIG` 寄存器值：使能 1-byte CRC、PWR_UP=1、PRIM_RX=0（配合硬件 CE=3.3V 进入 Standby-II 自动发射）
pub const CONFIG_STANDBY_II_PTX: u8 = 0x0A;
/// `RF_SETUP`：2 Mbps 空中速率 + 0 dBm（SI24R1 为 +4 dBm），兼顾 < 1ms 低延迟与桌面穿墙余量
pub const RF_SETUP_2MBPS_0DBM: u8 = 0x0E;
/// 默认 SPI 时钟 4 MHz（SI24R1 / NRF24L01+ 支持最高 10 MHz，4 MHz 排针走线余量充足）
pub const DEFAULT_SPI_SPEED_HZ: u32 = 4_000_000;

/// 2.4G 目标主机对应射频信道（2400 + ch MHz：76/80/84/88，间隔 4MHz 避开 Wi-Fi 1/6/11 拥挤频段）
pub fn rf_host_channel(host: u8) -> u8 {
    let h = host.clamp(1, MAX_RF_HOSTS);
    72 + h * 4
}

/// 2.4G 目标主机 5 字节 TX/RX 管道地址（ASCII `"KVM2"` + host_id `1..=4`）
pub fn rf_host_tx_addr(host: u8) -> [u8; 5] {
    let h = host.clamp(1, MAX_RF_HOSTS);
    [0x4B, 0x56, 0x4D, 0x32, h]
}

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

/// 构造单字节写寄存器命令 `[CMD_W_REGISTER | reg, val]`
pub fn build_reg_write(reg: u8, val: u8) -> Vec<u8> {
    vec![CMD_W_REGISTER | (reg & 0x1F), val]
}

/// 构造多字节写寄存器命令（用于 5 字节 `TX_ADDR` / `RX_ADDR_P0`）
pub fn build_reg_write_multi(reg: u8, data: &[u8]) -> Vec<u8> {
    let mut cmd = Vec::with_capacity(1 + data.len());
    cmd.push(CMD_W_REGISTER | (reg & 0x1F));
    cmd.extend_from_slice(data);
    cmd
}

/// 构造首次上电完整 SI24R1 Standby-II PTX 初始化 SPI 事务序列
pub fn build_host_init_sequence(host: u8) -> Vec<Vec<u8>> {
    let ch = rf_host_channel(host);
    let addr = rf_host_tx_addr(host);
    vec![
        build_reg_write(REG_CONFIG, CONFIG_POWER_DOWN_PTX),
        build_reg_write(REG_EN_AA, 0x01),       // Pipe 0 Auto-ACK
        build_reg_write(REG_EN_RXADDR, 0x01),   // 开启 Pipe 0 接收 ACK
        build_reg_write(REG_SETUP_AW, 0x03),    // 5 字节管道地址宽度
        build_reg_write(REG_SETUP_RETR, 0x1A),  // 500us 间隔，最多重传 10 次
        build_reg_write(REG_RF_CH, ch),         // 目标主机信道 76/80/84/88
        build_reg_write(REG_RF_SETUP, RF_SETUP_2MBPS_0DBM),
        build_reg_write(REG_RX_PW_P0, WIRELESS_FRAME_LEN as u8),
        build_reg_write_multi(REG_TX_ADDR, &addr),
        build_reg_write_multi(REG_RX_ADDR_P0, &addr),
        build_reg_write(REG_STATUS, 0x70),      // 清除 RX_DR | TX_DS | MAX_RT
        vec![CMD_FLUSH_TX],
        vec![CMD_FLUSH_RX],
        build_reg_write(REG_CONFIG, CONFIG_STANDBY_II_PTX), // CE=3.3V 下进入 Standby-II 自动发射
    ]
}

/// 构造毫秒级切换目标主机（仅刷新 `RF_CH` + `TX_ADDR` + `RX_ADDR_P0` + 清 FIFO）的轻量化 SPI 事务序列
pub fn build_host_hop_sequence(host: u8) -> Vec<Vec<u8>> {
    let ch = rf_host_channel(host);
    let addr = rf_host_tx_addr(host);
    vec![
        build_reg_write(REG_STATUS, 0x70),
        vec![CMD_FLUSH_TX],
        build_reg_write(REG_RF_CH, ch),
        build_reg_write_multi(REG_TX_ADDR, &addr),
        build_reg_write_multi(REG_RX_ADDR_P0, &addr),
    ]
}

/// 构造 14 字节 `W_TX_PAYLOAD` SPI 发送指令（1 字节指令 `0xA0` + 13 字节无线 HID 帧）
pub fn build_tx_payload_cmd(frame: &[u8; WIRELESS_FRAME_LEN]) -> [u8; 1 + WIRELESS_FRAME_LEN] {
    let mut cmd = [0u8; 1 + WIRELESS_FRAME_LEN];
    cmd[0] = CMD_W_TX_PAYLOAD;
    cmd[1..].copy_from_slice(frame);
    cmd
}

/// Linux `include/uapi/linux/spi/spidev.h` `struct spi_ioc_transfer` (固定 32 字节 ABI，兼容 32 位 ARM 与 64 位)
#[repr(C)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Default, Clone, Copy)]
struct SpiIocTransfer {
    tx_buf: u64,
    rx_buf: u64,
    len: u32,
    speed_hz: u32,
    delay_usecs: u16,
    bits_per_word: u8,
    cs_change: u8,
    tx_nbits: u8,
    rx_nbits: u8,
    word_delay_usecs: u8,
    pad: u8,
}

#[cfg(target_os = "linux")]
mod linux_spi {
    use super::{SpiIocTransfer, DEFAULT_SPI_SPEED_HZ};
    use std::fs::{File, OpenOptions};
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    #[cfg(any(target_env = "musl", target_env = "uclibc"))]
    type IoctlReq = i32;
    #[cfg(not(any(target_env = "musl", target_env = "uclibc")))]
    type IoctlReq = usize;

    // _IOW('k', nr, size): dir=1 (write), magic='k' (0x6B)
    const SPI_IOC_WR_MODE: IoctlReq = 0x4001_6B01u32 as IoctlReq;
    const SPI_IOC_WR_BITS_PER_WORD: IoctlReq = 0x4001_6B03u32 as IoctlReq;
    const SPI_IOC_WR_MAX_SPEED_HZ: IoctlReq = 0x4004_6B04u32 as IoctlReq;
    // SPI_IOC_MESSAGE(1) = _IOW('k', 0, struct spi_ioc_transfer[32])
    const SPI_IOC_MESSAGE_1: IoctlReq = 0x4020_6B00u32 as IoctlReq;

    extern "C" {
        fn ioctl(fd: i32, request: IoctlReq, ...) -> i32;
    }

    pub struct SpiDevice {
        file: File,
        speed_hz: u32,
    }

    impl SpiDevice {
        pub fn open(path: &Path, speed_hz: u32) -> Result<Self, String> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| format!("打开 SPI 设备 {} 失败: {e}", path.display()))?;

            let fd = file.as_raw_fd();
            let mode: u8 = 0; // SPI Mode 0 (CPOL=0, CPHA=0)
            let bits: u8 = 8;
            let spd: u32 = if speed_hz == 0 {
                DEFAULT_SPI_SPEED_HZ
            } else {
                speed_hz
            };

            // SAFETY: 参数指针与 spidev ioctl 协议类型严格匹配，fd 为有效打开的文件描述符
            unsafe {
                if ioctl(fd, SPI_IOC_WR_MODE, &mode) < 0 {
                    return Err(format!(
                        "配置 SPI_IOC_WR_MODE 失败: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                if ioctl(fd, SPI_IOC_WR_BITS_PER_WORD, &bits) < 0 {
                    return Err(format!(
                        "配置 SPI_IOC_WR_BITS_PER_WORD 失败: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                if ioctl(fd, SPI_IOC_WR_MAX_SPEED_HZ, &spd) < 0 {
                    return Err(format!(
                        "配置 SPI_IOC_WR_MAX_SPEED_HZ 失败: {}",
                        std::io::Error::last_os_error()
                    ));
                }
            }

            Ok(Self {
                file,
                speed_hz: spd,
            })
        }

        pub fn transfer(&self, tx: &[u8]) -> Result<Vec<u8>, String> {
            let mut rx = vec![0u8; tx.len()];
            let xfer = SpiIocTransfer {
                tx_buf: tx.as_ptr() as u64,
                rx_buf: rx.as_mut_ptr() as u64,
                len: tx.len() as u32,
                speed_hz: self.speed_hz,
                bits_per_word: 8,
                ..SpiIocTransfer::default()
            };
            let fd = self.file.as_raw_fd();
            // SAFETY: tx 与 rx 切片在 ioctl 调用期间保持有效且长度等于 xfer.len
            let rc = unsafe { ioctl(fd, SPI_IOC_MESSAGE_1, &xfer) };
            if rc < 0 {
                return Err(format!(
                    "SPI_IOC_MESSAGE 传输失败: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(rx)
        }
    }
}

#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct SpiRadioState {
    #[cfg(target_os = "linux")]
    dev: Option<linux_spi::SpiDevice>,
    initialized: bool,
    configured_host: Option<u8>,
    last_error: Option<String>,
}

/// SI24R1 / NRF24L01+ SPI 一对多多主机 2.4G 无线 HID 传输器
pub struct Wireless24gTransport {
    spi_path: PathBuf,
    seq: AtomicU8,
    active_host: AtomicU8,
    radio: Mutex<SpiRadioState>,
}

impl Wireless24gTransport {
    pub fn new(spi_path: PathBuf) -> Self {
        Self {
            spi_path,
            seq: AtomicU8::new(0),
            active_host: AtomicU8::new(1),
            radio: Mutex::new(SpiRadioState::default()),
        }
    }

    fn next_seq(&self) -> u8 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    pub fn select_host(&self, host: u8) -> Result<(u8, u8, [u8; 5]), String> {
        if !(1..=MAX_RF_HOSTS).contains(&host) {
            return Err(format!("无效的 2.4G 主机编号 {host}，支持 1..={MAX_RF_HOSTS}"));
        }
        self.active_host.store(host, Ordering::Relaxed);
        Ok((host, rf_host_channel(host), rf_host_tx_addr(host)))
    }

    fn transmit_frame(&self, frame: [u8; WIRELESS_FRAME_LEN]) -> Result<DeliveryMode, String> {
        let host = self.active_host.load(Ordering::Relaxed).clamp(1, MAX_RF_HOSTS);

        #[cfg(target_os = "linux")]
        {
            if !self.spi_path.exists() {
                return Ok(DeliveryMode::Simulated);
            }
            let mut st = self.radio.lock().map_err(|_| "SPI 状态锁异常".to_string())?;
            if st.dev.is_none() {
                match linux_spi::SpiDevice::open(&self.spi_path, DEFAULT_SPI_SPEED_HZ) {
                    Ok(dev) => {
                        st.dev = Some(dev);
                        st.initialized = false;
                        st.configured_host = None;
                        st.last_error = None;
                    }
                    Err(e) => {
                        st.last_error = Some(e.clone());
                        return Err(e);
                    }
                }
            }

            let need_init = !st.initialized;
            let need_hop = st.configured_host != Some(host);
            let tx_res: Result<(), String> = (|| {
                let dev = st.dev.as_ref().ok_or_else(|| "SPI 设备未就绪".to_string())?;
                if need_init {
                    for cmd in build_host_init_sequence(host) {
                        dev.transfer(&cmd)?;
                    }
                } else if need_hop {
                    for cmd in build_host_hop_sequence(host) {
                        dev.transfer(&cmd)?;
                    }
                }
                // 清除上次 TX_DS / MAX_RT 标志，确保 CE=3.3V Standby-II 自动触发新一次发包
                dev.transfer(&build_reg_write(REG_STATUS, 0x70))?;
                let payload_cmd = build_tx_payload_cmd(&frame);
                dev.transfer(&payload_cmd)?;
                Ok(())
            })();

            match tx_res {
                Ok(()) => {
                    st.initialized = true;
                    st.configured_host = Some(host);
                    st.last_error = None;
                    return Ok(DeliveryMode::Hardware);
                }
                Err(e) => {
                    // 传输失败后复位句柄，下次发送自动重开与重初始化
                    st.dev = None;
                    st.initialized = false;
                    st.configured_host = None;
                    st.last_error = Some(e.clone());
                    return Err(e);
                }
            }
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = (host, frame, &self.spi_path, &self.radio);
            Ok(DeliveryMode::Simulated)
        }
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

    fn health(&self) -> HidHealth {
        if let Ok(st) = self.radio.lock() {
            if let Some(err) = &st.last_error {
                return HidHealth {
                    state: "degraded",
                    last_error: err.clone(),
                    ..HidHealth::default()
                };
            }
        }
        HidHealth::default()
    }

    fn active_rf_host(&self) -> u8 {
        self.active_host.load(Ordering::Relaxed)
    }

    fn set_rf_host(&self, host: u8) -> Result<(u8, u8, [u8; 5]), String> {
        self.select_host(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_multi_host_rf_channel_and_address_switching() {
        let t = Wireless24gTransport::new(PathBuf::from("/dev/nonexistent_spidev0.0"));
        assert_eq!(t.active_rf_host(), 1);
        assert_eq!(rf_host_channel(1), 76);
        assert_eq!(rf_host_channel(2), 80);
        assert_eq!(rf_host_channel(3), 84);
        assert_eq!(rf_host_channel(4), 88);

        let (h, ch, addr) = t.set_rf_host(3).expect("switch to CH3");
        assert_eq!(h, 3);
        assert_eq!(ch, 84);
        assert_eq!(addr, [0x4B, 0x56, 0x4D, 0x32, 0x03]);
        assert_eq!(t.active_rf_host(), 3);

        assert!(t.set_rf_host(0).is_err());
        assert!(t.set_rf_host(5).is_err());
        assert_eq!(
            t.send_keyboard_report([0u8; 8]).unwrap(),
            DeliveryMode::Simulated
        );
    }

    #[test]
    fn test_si24r1_spidev_register_init_and_hop_sequences() {
        // 核验 Linux spidev ABI 结构体大小严格等于 32 字节（兼容 ARM32 与 64 位）
        assert_eq!(std::mem::size_of::<SpiIocTransfer>(), 32);

        let init = build_host_init_sequence(2);
        // 首条下电配置，末条 PWR_UP=1 Standby-II 自动发包
        assert_eq!(init.first().unwrap(), &vec![CMD_W_REGISTER | REG_CONFIG, CONFIG_POWER_DOWN_PTX]);
        assert_eq!(init.last().unwrap(), &vec![CMD_W_REGISTER | REG_CONFIG, CONFIG_STANDBY_II_PTX]);
        assert!(init.contains(&vec![CMD_W_REGISTER | REG_RF_CH, 80]));
        assert!(init.contains(&vec![CMD_W_REGISTER | REG_TX_ADDR, 0x4B, 0x56, 0x4D, 0x32, 0x02]));
        assert!(init.contains(&vec![CMD_W_REGISTER | REG_RX_ADDR_P0, 0x4B, 0x56, 0x4D, 0x32, 0x02]));
        assert!(init.contains(&vec![CMD_W_REGISTER | REG_RX_PW_P0, WIRELESS_FRAME_LEN as u8]));

        let hop = build_host_hop_sequence(3);
        assert_eq!(hop[0], vec![CMD_W_REGISTER | REG_STATUS, 0x70]);
        assert_eq!(hop[1], vec![CMD_FLUSH_TX]);
        assert_eq!(hop[2], vec![CMD_W_REGISTER | REG_RF_CH, 84]);
        assert_eq!(hop[3], vec![CMD_W_REGISTER | REG_TX_ADDR, 0x4B, 0x56, 0x4D, 0x32, 0x03]);
        assert_eq!(hop[4], vec![CMD_W_REGISTER | REG_RX_ADDR_P0, 0x4B, 0x56, 0x4D, 0x32, 0x03]);

        let frame = encode_wireless_frame(PKT_TYPE_KEYBOARD, 7, [0x02, 0, 0x04, 0, 0, 0, 0, 0]);
        assert!(verify_wireless_frame(&frame));
        let cmd = build_tx_payload_cmd(&frame);
        assert_eq!(cmd.len(), 14);
        assert_eq!(cmd[0], CMD_W_TX_PAYLOAD);
        assert_eq!(&cmd[1..], &frame);
    }
}
