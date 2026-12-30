use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::hid::keymap::{char_to_hid, code_to_hid_usage, code_to_modifier, preset_key};
use crate::hid::{DeliveryMode, HidTransport, TelemetryLog};

/// USB Boot Protocol 键盘状态机（最多支持 6 键无冲 + 8 位修饰键）
#[derive(Debug)]
struct KeyboardState {
    modifiers: u8,
    pressed: [u8; 6],
    last_activity: Instant,
}

impl Default for KeyboardState {
    fn default() -> Self {
        Self {
            modifiers: 0,
            pressed: [0; 6],
            last_activity: Instant::now(),
        }
    }
}

impl KeyboardState {
    fn to_report(&self) -> [u8; 8] {
        [
            self.modifiers,
            0x00,
            self.pressed[0],
            self.pressed[1],
            self.pressed[2],
            self.pressed[3],
            self.pressed[4],
            self.pressed[5],
        ]
    }

    fn has_any_pressed(&self) -> bool {
        self.modifiers != 0 || self.pressed.iter().any(|&k| k != 0)
    }

    fn key_down(&mut self, usage: u8) -> bool {
        if usage == 0 || self.pressed.contains(&usage) {
            return false;
        }
        for slot in &mut self.pressed {
            if *slot == 0 {
                *slot = usage;
                return true;
            }
        }
        false
    }

    fn key_up(&mut self, usage: u8) -> bool {
        let mut changed = false;
        for slot in &mut self.pressed {
            if *slot == usage {
                *slot = 0;
                changed = true;
            }
        }
        changed
    }

    fn clear(&mut self) {
        self.modifiers = 0;
        self.pressed = [0; 6];
        self.last_activity = Instant::now();
    }
}

pub struct KeyboardController {
    transport: Arc<dyn HidTransport>,
    telemetry: Arc<TelemetryLog>,
    state: Mutex<KeyboardState>,
    type_lock: Mutex<()>,
    press_duration: Duration,
    gap_duration: Duration,
}

impl KeyboardController {
    pub fn new(
        transport: Arc<dyn HidTransport>,
        telemetry: Arc<TelemetryLog>,
        press_ms: u64,
        gap_ms: u64,
    ) -> Self {
        Self {
            transport,
            telemetry,
            state: Mutex::new(KeyboardState::default()),
            type_lock: Mutex::new(()),
            press_duration: Duration::from_millis(press_ms),
            gap_duration: Duration::from_millis(gap_ms),
        }
    }

    /// 触发一次完整的「按下 -> 等待 -> 抬起」（支持单次覆盖按键延时以适配慢速 BIOS/macOS）
    /// 若含修饰键（如 ⌘Space / Shift+T），按真实键盘时序先压下修饰键再按主键、先抬主键再抬修饰键，防止丢字或误切输入法。
    pub fn tap_with_delay(
        &self,
        modifier: u8,
        keycode: u8,
        label: &str,
        press_dur: Duration,
        gap_dur: Duration,
    ) -> Result<DeliveryMode, String> {
        let mod_only_report = [modifier, 0, 0, 0, 0, 0, 0, 0];
        let press_report = [modifier, 0, keycode, 0, 0, 0, 0, 0];
        let release_report = [0u8; 8];

        if modifier != 0 && keycode != 0 && !press_dur.is_zero() {
            let _ = self.transport.send_keyboard_report(mod_only_report)?;
            let lead_ms = (press_dur.as_millis() as u64).min(12).max(4);
            thread::sleep(Duration::from_millis(lead_ms));
        }

        let delivery = self.transport.send_keyboard_report(press_report)?;
        self.telemetry
            .record("keyboard", delivery, &press_report, format!("Tap {label}"));

        if !press_dur.is_zero() {
            thread::sleep(press_dur);
        }

        if modifier != 0 && keycode != 0 && !gap_dur.is_zero() {
            let _ = self.transport.send_keyboard_report(mod_only_report)?;
            let trail_ms = (gap_dur.as_millis() as u64).min(8).max(4);
            thread::sleep(Duration::from_millis(trail_ms));
        }

        let _ = self.transport.send_keyboard_report(release_report)?;
        if !gap_dur.is_zero() {
            thread::sleep(gap_dur);
        }
        Ok(delivery)
    }

    /// 触发一次完整的「按下 -> 等待 -> 抬起」
    pub fn tap(&self, modifier: u8, keycode: u8, label: &str) -> Result<DeliveryMode, String> {
        self.tap_with_delay(modifier, keycode, label, self.press_duration, self.gap_duration)
    }

    /// 发送一段 ASCII 文本，返回 `(已发送字符数, 跳过字符数, 传输方式)`
    pub fn type_text(&self, text: &str) -> Result<(usize, usize, DeliveryMode), String> {
        self.type_text_with_delay(text, None)
    }

    /// 支持自定义字符间隔的文本发送（串行化防止并发请求乱序插字）
    pub fn type_text_with_delay(
        &self,
        text: &str,
        override_delay_ms: Option<u64>,
    ) -> Result<(usize, usize, DeliveryMode), String> {
        let _guard = self.type_lock.lock().map_err(|_| "键盘发送锁异常".to_string())?;
        let press_dur = override_delay_ms
            .map(Duration::from_millis)
            .unwrap_or(self.press_duration);
        let gap_dur = override_delay_ms
            .map(Duration::from_millis)
            .unwrap_or(self.gap_duration);

        let mut sent = 0usize;
        let mut skipped = 0usize;
        let mut last_delivery = if self.transport.keyboard_ready() {
            DeliveryMode::Hardware
        } else {
            DeliveryMode::Simulated
        };

        // 归一化 CRLF，避免回车发两次
        let normalized = text.replace("\r\n", "\n");
        for ch in normalized.chars() {
            if let Some((m, k)) = char_to_hid(ch) {
                let label = if ch == '\n' {
                    "Enter".to_string()
                } else if ch == ' ' {
                    "Space".to_string()
                } else {
                    format!("'{ch}'")
                };
                last_delivery = self.tap_with_delay(m, k, &label, press_dur, gap_dur)?;
                sent += 1;
            } else {
                skipped += 1;
            }
        }

        Ok((sent, skipped, last_delivery))
    }

    /// 执行预设组合键（如 `enter`, `win_d`, `ctrl_alt_del`）
    pub fn send_preset(&self, cmd: &str) -> Result<(&'static str, DeliveryMode), String> {
        let (modifier, keycode, label) =
            preset_key(cmd).ok_or_else(|| format!("未知按键指令: {cmd}"))?;
        let delivery = self.tap(modifier, keycode, label)?;
        Ok((label, delivery))
    }

    /// 实时按键按下/抬起（对接 Web 前端 `keydown` / `keyup` 捕获模式）
    pub fn handle_key_event(&self, code: &str, down: bool) -> Result<DeliveryMode, String> {
        let report = {
            let mut st = self.state.lock().map_err(|_| "键盘状态锁异常".to_string())?;
            if let Some(mod_bit) = code_to_modifier(code) {
                if down {
                    st.modifiers |= mod_bit;
                } else {
                    st.modifiers &= !mod_bit;
                }
            } else if let Some(usage) = code_to_hid_usage(code) {
                if down {
                    st.key_down(usage);
                } else {
                    st.key_up(usage);
                }
            } else {
                return Err(format!("不支持的键码: {code}"));
            }
            st.last_activity = Instant::now();
            st.to_report()
        };

        let delivery = self.transport.send_keyboard_report(report)?;
        let action = if down { "Down" } else { "Up" };
        self.telemetry
            .record("keyboard", delivery, &report, format!("{action} {code}"));
        Ok(delivery)
    }

    /// 强制释放所有按键与修饰键（防止浏览器失焦或断网导致的卡键）
    pub fn release_all(&self) -> Result<DeliveryMode, String> {
        let report = {
            let mut st = self.state.lock().map_err(|_| "键盘状态锁异常".to_string())?;
            st.clear();
            st.to_report()
        };
        let delivery = self.transport.send_keyboard_report(report)?;
        self.telemetry
            .record("keyboard", delivery, &report, "Release All Keys");
        Ok(delivery)
    }

    /// 防卡键看门狗（参考 PiKVM / RustKVM）：若任意按键按住且超过 `timeout` 无后续事件则自动释放
    pub fn check_stuck_keys(&self, timeout: Duration) -> bool {
        if timeout.is_zero() {
            return false;
        }
        let should_release = match self.state.lock() {
            Ok(st) => st.has_any_pressed() && st.last_activity.elapsed() >= timeout,
            Err(_) => false,
        };
        if should_release {
            let _ = self.release_all();
            true
        } else {
            false
        }
    }

    pub fn has_held_keys(&self) -> bool {
        self.state
            .lock()
            .map(|st| st.has_any_pressed())
            .unwrap_or(false)
    }
}
