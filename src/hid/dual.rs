use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use crate::hid::ch9329::Ch9329Transport;
use crate::hid::{DeliveryMode, HidHealth, HidTransport, KeyboardLeds};
use crate::wireless::{rf_host_channel, rf_host_tx_addr, Wireless24gTransport};

/// v3.6.1~v3.6.3 侧面实体 4 档拨动开关 (`SW3 C&K SK-14D01-G`) 对应的 4 个目标主机档位
///
/// Mini B 的 SARADC_IN1 上拉为板载 R8 10kΩ 与 (R12 10Ω + 载板 R18 5.1kΩ) 并联（等效上拉 ≈ 3.382kΩ）。
/// - 档位 0 (`Wired`): `T1 -> GND`                                       => 理论 ADC = `0`            (判定区间 `0..=200`)
/// - 档位 1 (`RfCh1`): `T2 -> R19 2.2kΩ (v3.6.3) / 3.3kΩ (v3.6.1~3.6.2)` => 理论 ADC ≈ `403` / `505` (判定区间 `201..=539`)
/// - 档位 2 (`RfCh2`): `T3 -> R20 6.8kΩ (v3.6.3) / 10kΩ  (v3.6.1~3.6.2)` => 理论 ADC ≈ `683` / `764` (判定区间 `540..=849`)
/// - 档位 3 (`RfCh3`): `T4 -> 悬空 1.8V`                                 => 理论 ADC = `1023`         (判定区间 `850..=1023`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTarget {
    Wired = 0,
    RfCh1 = 1,
    RfCh2 = 2,
    RfCh3 = 3,
}

impl HostTarget {
    pub fn from_adc_raw(raw: u16) -> Self {
        match raw {
            0..=200 => HostTarget::Wired,
            201..=539 => HostTarget::RfCh1,
            540..=849 => HostTarget::RfCh2,
            _ => HostTarget::RfCh3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(HostTarget::Wired),
            1 => Some(HostTarget::RfCh1),
            2 => Some(HostTarget::RfCh2),
            3 => Some(HostTarget::RfCh3),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn label(self) -> &'static str {
        match self {
            HostTarget::Wired => "wired-ch9329",
            HostTarget::RfCh1 => "rf-ch1",
            HostTarget::RfCh2 => "rf-ch2",
            HostTarget::RfCh3 => "rf-ch3",
        }
    }
}

/// 2 次连续采样硬件消抖器（过滤实体拨动开关滑动瞬间的接触弹跳与中间态分压噪声）
#[derive(Debug, Default)]
pub struct AdcSwitchDebouncer {
    pending: Option<HostTarget>,
    stable: Option<HostTarget>,
    read_failed: bool,
}

impl AdcSwitchDebouncer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一次 10-bit ADC 原始值；仅当连续 2 次采样落入同一新档位时返回 `Some(new_target)`
    pub fn feed_raw(&mut self, raw: u16) -> Option<HostTarget> {
        let sample = HostTarget::from_adc_raw(raw);
        if self.pending == Some(sample) {
            if self.stable != Some(sample) {
                self.stable = Some(sample);
                return Some(sample);
            }
        } else {
            self.pending = Some(sample);
        }
        None
    }

    /// 读取 Linux IIO sysfs 节点（如 `/sys/bus/iio/devices/iio:device0/in_voltage1_raw`）
    pub fn poll_file(&mut self, path: &Path) -> Option<HostTarget> {
        let sample = fs::read_to_string(path).and_then(|text| {
            text.trim()
                .parse::<u16>()
                .ok()
                .filter(|v| *v <= 1023)
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "预期 10 位 ADC 读数")
                })
        });
        match sample {
            Ok(raw) => {
                self.read_failed = false;
                self.feed_raw(raw)
            }
            Err(err) => {
                if !self.read_failed {
                    eprintln!("SW3 {} 读取失败 {err}", path.display());
                }
                self.read_failed = true;
                self.pending = None;
                None
            }
        }
    }
}

/// v3.3 双模自动切换 HID 传输器：
/// - 档位 0 (`Wired`): 走 `UART4` -> `CH9329` 有线 USB-C 免驱键鼠
/// - 档位 1~3 (`CH1/CH2/CH3`): 走 `SPI0` -> `SI24R1` 2.4G 一对多多主机无线键鼠
///
/// 支持侧面实体 4 档开关 `SW3` (20ms 轮询，两次消抖) 与 `POST /api/rf/host` 软件切换无缝联动。
pub struct DualModeTransport {
    wired: Ch9329Transport,
    wireless: Wireless24gTransport,
    active_target: AtomicU8,
}

impl DualModeTransport {
    pub fn new(uart_path: PathBuf, baud: u32, spi_path: PathBuf, force_mock: bool) -> Self {
        Self {
            wired: Ch9329Transport::new(uart_path, baud, force_mock),
            wireless: Wireless24gTransport::new(spi_path),
            active_target: AtomicU8::new(HostTarget::Wired.code()),
        }
    }

    pub fn current_target(&self) -> HostTarget {
        HostTarget::from_code(self.active_target.load(Ordering::Relaxed))
            .unwrap_or(HostTarget::Wired)
    }

    pub fn select_target(&self, target: HostTarget) -> bool {
        let prev = self.active_target.swap(target.code(), Ordering::Relaxed);
        if target != HostTarget::Wired {
            let _ = self.wireless.select_host(target.code());
        }
        prev != target.code()
    }
}

impl HidTransport for DualModeTransport {
    fn backend_name(&self) -> &'static str {
        match self.current_target() {
            HostTarget::Wired => "dual-wired-ch9329",
            HostTarget::RfCh1 => "dual-2.4g-ch1",
            HostTarget::RfCh2 => "dual-2.4g-ch2",
            HostTarget::RfCh3 => "dual-2.4g-ch3",
        }
    }

    fn keyboard_ready(&self) -> bool {
        match self.current_target() {
            HostTarget::Wired => self.wired.keyboard_ready(),
            _ => self.wireless.keyboard_ready(),
        }
    }

    fn rel_mouse_ready(&self) -> bool {
        match self.current_target() {
            HostTarget::Wired => self.wired.rel_mouse_ready(),
            _ => self.wireless.rel_mouse_ready(),
        }
    }

    fn abs_mouse_ready(&self) -> bool {
        match self.current_target() {
            HostTarget::Wired => self.wired.abs_mouse_ready(),
            _ => self.wireless.abs_mouse_ready(),
        }
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        match self.current_target() {
            HostTarget::Wired => self.wired.send_keyboard_report(report),
            _ => self.wireless.send_keyboard_report(report),
        }
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        match self.current_target() {
            HostTarget::Wired => self.wired.send_rel_mouse_report(report),
            _ => self.wireless.send_rel_mouse_report(report),
        }
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        match self.current_target() {
            HostTarget::Wired => self.wired.send_abs_mouse_report(report),
            _ => self.wireless.send_abs_mouse_report(report),
        }
    }

    fn read_keyboard_leds(&self) -> KeyboardLeds {
        match self.current_target() {
            HostTarget::Wired => self.wired.read_keyboard_leds(),
            _ => KeyboardLeds::default(),
        }
    }

    fn health(&self) -> HidHealth {
        match self.current_target() {
            HostTarget::Wired => self.wired.health(),
            _ => self.wireless.health(),
        }
    }

    fn force_reconnect(&self) -> Result<String, String> {
        match self.current_target() {
            HostTarget::Wired => self.wired.force_reconnect(),
            _ => self.wireless.force_reconnect(),
        }
    }

    fn active_rf_host(&self) -> u8 {
        self.active_target.load(Ordering::Relaxed)
    }

    fn set_rf_host(&self, host: u8) -> Result<(u8, u8, [u8; 5]), String> {
        if host == 0 {
            self.select_target(HostTarget::Wired);
            return Ok((0, 0, [0u8; 5]));
        }
        let target = HostTarget::from_code(host).ok_or_else(|| {
            format!("双模开关支持 0(有线CH9329) 或 1..=3(无线2.4G CH1~CH3)，收到 {host}")
        })?;
        self.select_target(target);
        Ok((host, rf_host_channel(host), rf_host_tx_addr(host)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_adc_4pos_ladder_thresholds() {
        assert_eq!(HostTarget::from_adc_raw(0), HostTarget::Wired);
        assert_eq!(HostTarget::from_adc_raw(120), HostTarget::Wired);
        assert_eq!(HostTarget::from_adc_raw(200), HostTarget::Wired);

        assert_eq!(HostTarget::from_adc_raw(201), HostTarget::RfCh1);
        assert_eq!(HostTarget::from_adc_raw(402), HostTarget::RfCh1);
        assert_eq!(HostTarget::from_adc_raw(491), HostTarget::RfCh1);
        assert_eq!(HostTarget::from_adc_raw(539), HostTarget::RfCh1);

        assert_eq!(HostTarget::from_adc_raw(540), HostTarget::RfCh2);
        assert_eq!(HostTarget::from_adc_raw(678), HostTarget::RfCh2);
        assert_eq!(HostTarget::from_adc_raw(849), HostTarget::RfCh2);

        assert_eq!(HostTarget::from_adc_raw(850), HostTarget::RfCh3);
        assert_eq!(HostTarget::from_adc_raw(1023), HostTarget::RfCh3);
    }

    #[test]
    fn mini_b_sw3_resistor_tolerance_windows() {
        // Mini B R8 10k ±5%, R12 10R and carrier resistors ±1%:
        // - v3.6.3 (2.2k / 6.8k): nominal 403 (394..=413), 683 (673..=694) -> >128 counts margin!
        // - v3.6.1/v3.6.2 (3.3k / 10k): nominal 505 (496..=514), 764 (758..=772).
        for (codes, target) in [
            (394..=413, HostTarget::RfCh1),
            (496..=514, HostTarget::RfCh1),
            (673..=694, HostTarget::RfCh2),
            (758..=772, HostTarget::RfCh2),
        ] {
            for code in codes {
                assert_eq!(HostTarget::from_adc_raw(code), target, "ADC {code}");
            }
        }
    }

    #[test]
    fn test_adc_debouncer_rejects_transient_slide_glitches() {
        let mut deb = AdcSwitchDebouncer::new();
        // 首次上电稳定在 Wired (0)
        assert_eq!(deb.feed_raw(2), None);
        assert_eq!(deb.feed_raw(4), Some(HostTarget::Wired));
        assert_eq!(deb.feed_raw(1), None);

        // 拨钮路过 CH1 的单帧毛刺不触发切换，落稳在 CH2 (764) 后连续 2 次才触发
        assert_eq!(deb.feed_raw(505), None);
        assert_eq!(deb.feed_raw(761), None);
        assert_eq!(deb.feed_raw(766), Some(HostTarget::RfCh2));
        assert_eq!(deb.feed_raw(765), None);
    }

    #[test]
    fn test_dual_mode_transport_dynamic_switching_and_adc_file_poll() {
        let transport = DualModeTransport::new(
            PathBuf::from("/dev/nonexistent_dual_uart"),
            9600,
            PathBuf::from("/dev/nonexistent_dual_spi"),
            true,
        );
        assert_eq!(transport.backend_name(), "dual-wired-ch9329");
        assert_eq!(transport.active_rf_host(), 0);

        let tmp_adc =
            std::env::temp_dir().join(format!("luckfox_kvm_adc_sw3_{}.raw", std::process::id()));
        fs::write(&tmp_adc, "764\n").unwrap();
        let mut deb = AdcSwitchDebouncer::new();
        assert_eq!(deb.poll_file(&tmp_adc), None);
        let switched = deb.poll_file(&tmp_adc).expect("second sample locks CH2");
        assert_eq!(switched, HostTarget::RfCh2);
        let _ = fs::remove_file(&tmp_adc);

        assert!(transport.select_target(switched));
        assert_eq!(transport.backend_name(), "dual-2.4g-ch2");
        assert_eq!(transport.active_rf_host(), 2);
        assert!(transport.send_keyboard_report([0u8; 8]).is_err());

        let (h, ch, _) = transport.set_rf_host(0).unwrap();
        assert_eq!((h, ch), (0, 0));
        assert_eq!(transport.backend_name(), "dual-wired-ch9329");
    }
}
