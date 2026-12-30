use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::hid::{DeliveryMode, HidTransport, TelemetryLog};

/// 双模 USB 鼠标控制器（借鉴 PiKVM / NanoKVM / JetKVM）：
/// 1. 相对鼠标 (`/dev/hidg1`)：4 字节 `[buttons, dx, dy, wheel]`，BIOS/UEFI 及所有系统通用
/// 2. 绝对鼠标 (`/dev/hidg2`)：6 字节 `[buttons, x_lo, x_hi, y_lo, y_hi, wheel]` (0..=32767)，
///    桌面端 1:1 零漂移映射；两个端点各自独立维护按键掩码，避免跨端点按键状态串扰。
/// 3. 内置智能 Mouse Jiggler（空闲防休眠微动）：仅在开启且超过间隔无人工操作时，交替发送 `+1/-1` 像素微动。
pub const ABS_COORD_MAX: u16 = 32767;

#[derive(Debug, Clone)]
pub struct JigglerStatus {
    pub enabled: bool,
    pub interval_secs: u64,
    pub count: u64,
}

struct JigglerState {
    enabled: bool,
    interval_secs: u64,
    next_sign: i32,
    count: u64,
    last_touch: Instant,
}

pub struct MouseController {
    transport: Arc<dyn HidTransport>,
    telemetry: Arc<TelemetryLog>,
    rel_buttons: Mutex<u8>,
    abs_buttons: Mutex<u8>,
    last_btn_touch: Mutex<Option<Instant>>,
    abs_pos: Mutex<(u16, u16)>,
    jiggler: Mutex<JigglerState>,
}

impl MouseController {
    pub fn new(transport: Arc<dyn HidTransport>, telemetry: Arc<TelemetryLog>) -> Self {
        Self {
            transport,
            telemetry,
            rel_buttons: Mutex::new(0),
            abs_buttons: Mutex::new(0),
            last_btn_touch: Mutex::new(None),
            abs_pos: Mutex::new((ABS_COORD_MAX / 2, ABS_COORD_MAX / 2)),
            jiggler: Mutex::new(JigglerState {
                enabled: false,
                interval_secs: 30,
                next_sign: 1,
                count: 0,
                last_touch: Instant::now(),
            }),
        }
    }

    fn note_user_activity(&self) {
        if let Ok(mut j) = self.jiggler.lock() {
            j.last_touch = Instant::now();
        }
    }

    fn note_button_state(&self) {
        let rel = self.rel_buttons.lock().map(|b| *b).unwrap_or(0);
        let abs = self.abs_buttons.lock().map(|b| *b).unwrap_or(0);
        if let Ok(mut t) = self.last_btn_touch.lock() {
            if (rel | abs) != 0 {
                *t = Some(Instant::now());
            } else {
                *t = None;
            }
        }
    }

    /// 鼠标防卡键看门狗：若左/右/中键持续按住超过阈值且无更新，自动释放全部鼠标按键
    pub fn check_stuck_buttons(&self, timeout: Duration) -> bool {
        let expired = self
            .last_btn_touch
            .lock()
            .ok()
            .and_then(|t| *t)
            .map(|ts| ts.elapsed() >= timeout)
            .unwrap_or(false);
        if expired {
            let _ = self.release_all();
            true
        } else {
            false
        }
    }

    pub fn configure_jiggler(&self, enabled: bool, interval_secs: Option<u64>) -> JigglerStatus {
        if let Ok(mut j) = self.jiggler.lock() {
            j.enabled = enabled;
            if let Some(sec) = interval_secs {
                j.interval_secs = sec.clamp(5, 3600);
            }
            j.last_touch = Instant::now();
            JigglerStatus {
                enabled: j.enabled,
                interval_secs: j.interval_secs,
                count: j.count,
            }
        } else {
            JigglerStatus {
                enabled: false,
                interval_secs: 30,
                count: 0,
            }
        }
    }

    pub fn jiggler_status(&self) -> JigglerStatus {
        self.jiggler
            .lock()
            .map(|j| JigglerStatus {
                enabled: j.enabled,
                interval_secs: j.interval_secs,
                count: j.count,
            })
            .unwrap_or(JigglerStatus {
                enabled: false,
                interval_secs: 30,
                count: 0,
            })
    }

    /// 由后台管家线程周期性调用：若开启 Jiggler 且已空闲达到阈值，则执行一次极微小 `+1/-1` 位移
    pub fn tick_jiggler(&self) -> bool {
        let dx = {
            let Ok(mut j) = self.jiggler.lock() else {
                return false;
            };
            if !j.enabled || j.last_touch.elapsed() < Duration::from_secs(j.interval_secs) {
                return false;
            }
            let step = j.next_sign;
            j.next_sign = -j.next_sign;
            j.last_touch = Instant::now();
            j.count += 1;
            step
        };

        let report = Self::build_rel_report(0, dx, 0, 0);
        if let Ok(delivery) = self.transport.send_rel_mouse_report(report) {
            self.telemetry.record(
                "jiggler",
                delivery,
                &report,
                format!("Jiggler micro-move dx={dx}"),
            );
            true
        } else {
            false
        }
    }

    /// 构造 4 字节 HID 相对鼠标报文，自动把超出 `i8` 的移动量钳位到 [-127, 127]
    pub fn build_rel_report(buttons: u8, dx: i32, dy: i32, wheel: i32) -> [u8; 4] {
        let dx_clamped = dx.clamp(-127, 127) as i8 as u8;
        let dy_clamped = dy.clamp(-127, 127) as i8 as u8;
        let wheel_clamped = wheel.clamp(-127, 127) as i8 as u8;
        [buttons & 0x07, dx_clamped, dy_clamped, wheel_clamped]
    }

    /// 构造 6 字节 HID 绝对坐标鼠标报文（小端 u16: 0..=32767）
    pub fn build_abs_report(buttons: u8, x: i32, y: i32, wheel: i32) -> [u8; 6] {
        let x_u16 = x.clamp(0, ABS_COORD_MAX as i32) as u16;
        let y_u16 = y.clamp(0, ABS_COORD_MAX as i32) as u16;
        let wheel_clamped = wheel.clamp(-127, 127) as i8 as u8;
        let [x_lo, x_hi] = x_u16.to_le_bytes();
        let [y_lo, y_hi] = y_u16.to_le_bytes();
        [buttons & 0x07, x_lo, x_hi, y_lo, y_hi, wheel_clamped]
    }

    pub fn move_rel(&self, dx: i32, dy: i32, wheel: i32) -> Result<DeliveryMode, String> {
        self.note_user_activity();
        let buttons = *self
            .rel_buttons
            .lock()
            .map_err(|_| "相对鼠标状态锁异常".to_string())?;
        let report = Self::build_rel_report(buttons, dx, dy, wheel);
        let delivery = self.transport.send_rel_mouse_report(report)?;
        self.telemetry.record(
            "mouse-rel",
            delivery,
            &report,
            format!("Rel dx={dx} dy={dy} wheel={wheel} btn=0x{buttons:02X}"),
        );
        Ok(delivery)
    }

    pub fn last_abs_pos(&self) -> (u16, u16) {
        self.abs_pos
            .lock()
            .map(|p| *p)
            .unwrap_or((ABS_COORD_MAX / 2, ABS_COORD_MAX / 2))
    }

    pub fn last_abs_pos_pct(&self) -> (f64, f64) {
        let (x, y) = self.last_abs_pos();
        (
            x as f64 / ABS_COORD_MAX as f64,
            y as f64 / ABS_COORD_MAX as f64,
        )
    }

    pub fn move_abs(
        &self,
        x: i32,
        y: i32,
        buttons_override: Option<u8>,
        wheel: i32,
    ) -> Result<DeliveryMode, String> {
        self.note_user_activity();
        let buttons = {
            let mut b = self
                .abs_buttons
                .lock()
                .map_err(|_| "绝对鼠标状态锁异常".to_string())?;
            if let Some(mask) = buttons_override {
                *b = mask & 0x07;
            }
            *b
        };
        let x_clamped = x.clamp(0, ABS_COORD_MAX as i32) as u16;
        let y_clamped = y.clamp(0, ABS_COORD_MAX as i32) as u16;
        if let Ok(mut pos) = self.abs_pos.lock() {
            *pos = (x_clamped, y_clamped);
        }

        let report = Self::build_abs_report(buttons, x_clamped as i32, y_clamped as i32, wheel);
        let delivery = self.transport.send_abs_mouse_report(report)?;
        self.telemetry.record(
            "mouse-abs",
            delivery,
            &report,
            format!("Abs x={x_clamped} y={y_clamped} wheel={wheel} btn=0x{buttons:02X}"),
        );
        Ok(delivery)
    }

    pub fn set_button(&self, mask: u8, pressed: bool, use_abs: bool) -> Result<DeliveryMode, String> {
        self.note_user_activity();
        let state = if pressed { "Down" } else { "Up" };

        if use_abs {
            let buttons = {
                let mut b = self
                    .abs_buttons
                    .lock()
                    .map_err(|_| "绝对鼠标状态锁异常".to_string())?;
                if pressed {
                    *b |= mask & 0x07;
                } else {
                    *b &= !(mask & 0x07);
                }
                *b
            };
            let (x, y) = self
                .abs_pos
                .lock()
                .map(|p| *p)
                .unwrap_or((ABS_COORD_MAX / 2, ABS_COORD_MAX / 2));
            let report = Self::build_abs_report(buttons, x as i32, y as i32, 0);
            let delivery = self.transport.send_abs_mouse_report(report)?;
            self.note_button_state();
            self.telemetry.record(
                "mouse-abs",
                delivery,
                &report,
                format!("AbsBtn 0x{mask:02X} {state} @({x},{y})"),
            );
            Ok(delivery)
        } else {
            let buttons = {
                let mut b = self
                    .rel_buttons
                    .lock()
                    .map_err(|_| "相对鼠标状态锁异常".to_string())?;
                if pressed {
                    *b |= mask & 0x07;
                } else {
                    *b &= !(mask & 0x07);
                }
                *b
            };
            let report = Self::build_rel_report(buttons, 0, 0, 0);
            let delivery = self.transport.send_rel_mouse_report(report)?;
            self.note_button_state();
            self.telemetry.record(
                "mouse-rel",
                delivery,
                &report,
                format!("RelBtn 0x{mask:02X} {state} (mask=0x{buttons:02X})"),
            );
            Ok(delivery)
        }
    }

    pub fn click(&self, mask: u8, use_abs: bool) -> Result<DeliveryMode, String> {
        self.set_button(mask, true, use_abs)?;
        self.set_button(mask, false, use_abs)
    }

    pub fn release_all(&self) -> Result<DeliveryMode, String> {
        if let Ok(mut b) = self.rel_buttons.lock() {
            *b = 0;
        }
        if let Ok(mut b) = self.abs_buttons.lock() {
            *b = 0;
        }
        if let Ok(mut t) = self.last_btn_touch.lock() {
            *t = None;
        }
        let rel_report = [0u8; 4];
        let delivery = self.transport.send_rel_mouse_report(rel_report)?;
        if self.transport.abs_mouse_ready() {
            let (x, y) = self
                .abs_pos
                .lock()
                .map(|p| *p)
                .unwrap_or((ABS_COORD_MAX / 2, ABS_COORD_MAX / 2));
            let _ = self
                .transport
                .send_abs_mouse_report(Self::build_abs_report(0, x as i32, y as i32, 0));
        }
        self.telemetry
            .record("mouse", delivery, &rel_report, "Release All Mouse Buttons");
        Ok(delivery)
    }
}
