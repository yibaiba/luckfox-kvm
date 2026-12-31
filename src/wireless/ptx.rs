//! PTX state transitions for the carrier's permanently pulled-up CE pin.
#[cfg(target_os = "linux")]
use super::*;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
const NOP: u8 = 0xff;
const TX_DS: u8 = 1 << 5;
const MAX_RT: u8 = 1 << 4;
#[cfg(target_os = "linux")]
const TX_FULL: u8 = 1;
const RESERVED: u8 = 1 << 7;
#[cfg(target_os = "linux")]
const POWER_UP: Duration = Duration::from_millis(2);
// SETUP_RETR=0x1a allows ten 500 µs retries plus airtime and scheduling.
#[cfg(target_os = "linux")]
const TX_TIMEOUT: Duration = Duration::from_millis(20);
#[cfg(target_os = "linux")]
const POLL_INTERVAL: Duration = Duration::from_micros(150);

fn acknowledged(status: u8) -> Result<bool, String> {
    if status & RESERVED != 0 || status & (TX_DS | MAX_RT) == TX_DS | MAX_RT {
        return Err(format!("无线模块 STATUS 异常 0x{status:02x}"));
    }
    if status & MAX_RT != 0 {
        return Err("无线接收器未应答 (MAX_RT)".into());
    }
    Ok(status & TX_DS != 0)
}

#[cfg(target_os = "linux")]
fn configure(dev: &linux_spi::SpiDevice, host: u8, first: bool) -> Result<(), String> {
    let commands = if first {
        build_host_init_sequence(host)
    } else {
        build_host_hop_sequence(host)
    };
    for cmd in commands {
        dev.transfer(&cmd)?;
    }
    std::thread::sleep(POWER_UP);
    verify_host(dev, host)
}

#[cfg(target_os = "linux")]
fn verify_host(dev: &linux_spi::SpiDevice, host: u8) -> Result<(), String> {
    for (reg, expected) in [
        (REG_CONFIG, CONFIG_STANDBY_II_PTX),
        (REG_EN_AA, 1),
        (REG_RF_CH, rf_host_channel(host)),
    ] {
        let value = dev.transfer(&[reg, NOP])?[1];
        if value != expected {
            return Err(format!(
                "无线寄存器 {reg:#x} 回读 {value:#x}，预期 {expected:#x}"
            ));
        }
    }
    let mut read_addr = [NOP; 6];
    read_addr[0] = REG_TX_ADDR;
    if dev.transfer(&read_addr)?[1..] != rf_host_tx_addr(host) {
        return Err("无线 TX_ADDR 回读不符".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn wait_for_ack(dev: &linux_spi::SpiDevice) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if acknowledged(dev.transfer(&[NOP])?[0])? {
            return Ok(());
        }
        if start.elapsed() >= TX_TIMEOUT {
            return Err("无线发送超时，未取得 TX_DS".into());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(target_os = "linux")]
pub(super) fn send(
    state: &SpiRadioState,
    host: u8,
    frame: &[u8; WIRELESS_FRAME_LEN],
) -> Result<(), String> {
    let dev = state.dev.as_ref().ok_or("SPI 设备未就绪")?;
    if state.configured_host != Some(host) {
        configure(dev, host, state.configured_host.is_none())?;
    }
    dev.transfer(&build_reg_write(REG_STATUS, TX_DS | MAX_RT))?;
    let status = dev.transfer(&[NOP])?[0];
    if status & (RESERVED | TX_DS | MAX_RT | TX_FULL) != 0 {
        return Err(format!("无线 FIFO 或中断状态异常 {status:#x}"));
    }
    dev.transfer(&build_tx_payload_cmd(frame))?;
    if let Err(error) = wait_for_ack(dev) {
        // With CE high, power down before clearing MAX_RT to avoid stale retransmission.
        dev.transfer(&build_reg_write(REG_CONFIG, CONFIG_POWER_DOWN_PTX))
            .and_then(|_| dev.transfer(&[CMD_FLUSH_TX]))
            .map_err(|e| format!("{error}，清空 FIFO 失败 {e}"))?;
        return Err(error);
    }
    dev.transfer(&build_reg_write(REG_STATUS, TX_DS))?;
    Ok(())
}

#[cfg(test)]
#[test]
fn status_requires_fresh_ack() {
    assert_eq!(acknowledged(0x0e), Ok(false));
    assert_eq!(acknowledged(0x2e), Ok(true));
    for status in [0xff, 0x1e, 0x3e] {
        assert!(acknowledged(status).is_err());
    }
}
