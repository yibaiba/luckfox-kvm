//! 纯 Rust BLE 蓝牙双模引擎（零 BlueZ / D-Bus / 外部依赖）
//!
//! 驱动板载 `BL-M8821CU1` 蓝牙 4.2（Linux 内核 `btusb` -> `hci0`，直连 `AF_BLUETOOTH` 套接字），
//! 在单个 BLE 外设中同时暴露两套核心 GATT 服务：
//! 1. **无网 BLE 蓝牙配网服务 (`0xFFF0`)**：
//!    - `0xFFF1` (`WIFI_CONFIG`, Write)：手机通过浏览器 Web Bluetooth / nRF Connect / LightBlue 写入
//!      `{"ssid":"MyWiFi","psk":"12345678"}` 或 `SSID\nPSK`，板端原子更新 `wpa_supplicant.conf`
//!      并调用 `wpa_cli reconfigure` / `udhcpc` 联网；
//!    - `0xFFF2` (`WIFI_STATUS`, Read + Notify)：实时回传板子 Wi-Fi 状态、IPv4 地址与控制台 URL；
//!    - `0xFFF3` (`WIFI_SCAN`, Read)：返回周边扫描到的 Wi-Fi 热点列表。
//! 2. **反向模拟蓝牙键鼠 — BLE HID over GATT (`0x1812`, HOGP)**：
//!    - 兼容 iPadOS / iOS / macOS / Android / Windows，免插 CH552G 接收器直接无线操控平板和手机；
//!    - 暴露标准 `Report Map`（Report ID 1 = 8 字节键盘、ID 2 = 4 字节相对鼠标、ID 3 = 6 字节绝对鼠标），
//!      同时满足苹果/微软要求的 Battery Service (`0x180F`) 与 Device Info PnP ID (`0x180A`)。

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::board::read_ipv4_interfaces;
use crate::hid::{DeliveryMode, HidHealth, HidTransport};
use crate::json::{escape_json_str, parse_json};

// GATT / BLE 标准 16-bit UUID 常量
pub const UUID_PRIMARY_SERVICE: u16 = 0x2800;
pub const UUID_CHARACTERISTIC: u16 = 0x2803;
pub const UUID_CCCD: u16 = 0x2902;
pub const UUID_REPORT_REF: u16 = 0x2908;

pub const UUID_SVC_GAP: u16 = 0x1800;
pub const UUID_SVC_GATT: u16 = 0x1801;
pub const UUID_SVC_DIS: u16 = 0x180A;
pub const UUID_SVC_BATTERY: u16 = 0x180F;
pub const UUID_SVC_HID: u16 = 0x1812;
pub const UUID_SVC_WIFI_PROV: u16 = 0xFFF0;

pub const UUID_CHAR_DEVICE_NAME: u16 = 0x2A00;
pub const UUID_CHAR_APPEARANCE: u16 = 0x2A01;
pub const UUID_CHAR_PNP_ID: u16 = 0x2A50;
pub const UUID_CHAR_BATTERY_LEVEL: u16 = 0x2A19;
pub const UUID_CHAR_HID_INFO: u16 = 0x2A4A;
pub const UUID_CHAR_REPORT_MAP: u16 = 0x2A4B;
pub const UUID_CHAR_HID_CTRL: u16 = 0x2A4C;
pub const UUID_CHAR_REPORT: u16 = 0x2A4D;
pub const UUID_CHAR_PROTOCOL_MODE: u16 = 0x2A4E;

pub const UUID_CHAR_WIFI_CONFIG: u16 = 0xFFF1;
pub const UUID_CHAR_WIFI_STATUS: u16 = 0xFFF2;
pub const UUID_CHAR_WIFI_SCAN: u16 = 0xFFF3;

// ATT 协议操作码（Bluetooth Core Spec Vol 3 Part F）
pub const ATT_OP_ERROR_RSP: u8 = 0x01;
pub const ATT_OP_MTU_REQ: u8 = 0x02;
pub const ATT_OP_MTU_RSP: u8 = 0x03;
pub const ATT_OP_FIND_INFO_REQ: u8 = 0x04;
pub const ATT_OP_FIND_INFO_RSP: u8 = 0x05;
pub const ATT_OP_FIND_BY_TYPE_REQ: u8 = 0x06;
pub const ATT_OP_FIND_BY_TYPE_RSP: u8 = 0x07;
pub const ATT_OP_READ_BY_TYPE_REQ: u8 = 0x08;
pub const ATT_OP_READ_BY_TYPE_RSP: u8 = 0x09;
pub const ATT_OP_READ_REQ: u8 = 0x0A;
pub const ATT_OP_READ_RSP: u8 = 0x0B;
pub const ATT_OP_READ_BLOB_REQ: u8 = 0x0C;
pub const ATT_OP_READ_BLOB_RSP: u8 = 0x0D;
pub const ATT_OP_READ_BY_GROUP_REQ: u8 = 0x10;
pub const ATT_OP_READ_BY_GROUP_RSP: u8 = 0x11;
pub const ATT_OP_WRITE_REQ: u8 = 0x12;
pub const ATT_OP_WRITE_RSP: u8 = 0x13;
pub const ATT_OP_WRITE_CMD: u8 = 0x52;
pub const ATT_OP_HANDLE_NOTIFY: u8 = 0x1B;

pub const ATT_ERR_INVALID_HANDLE: u8 = 0x01;
pub const ATT_ERR_WRITE_NOT_PERMITTED: u8 = 0x03;
pub const ATT_ERR_REQUEST_NOT_SUPPORTED: u8 = 0x06;
pub const ATT_ERR_INVALID_OFFSET: u8 = 0x07;
pub const ATT_ERR_ATTR_NOT_FOUND: u8 = 0x0A;

// GATT 句柄固定分配（保持句柄紧凑稳定，便于手机/平板缓存服务表）
pub const HANDLE_HID_KBD_VAL: u16 = 0x0028;
pub const HANDLE_HID_KBD_CCCD: u16 = 0x0029;
pub const HANDLE_HID_REL_VAL: u16 = 0x002C;
pub const HANDLE_HID_REL_CCCD: u16 = 0x002D;
pub const HANDLE_HID_ABS_VAL: u16 = 0x0030;
pub const HANDLE_HID_ABS_CCCD: u16 = 0x0031;

pub const HANDLE_WIFI_CFG_VAL: u16 = 0x0042;
pub const HANDLE_WIFI_STATUS_VAL: u16 = 0x0044;
pub const HANDLE_WIFI_STATUS_CCCD: u16 = 0x0045;
pub const HANDLE_WIFI_SCAN_VAL: u16 = 0x0047;

/// 标准 BLE HOGP 复合 HID Report Map：
/// - Report ID 1: 8 字节标准键盘（Modifier + Reserved + 6 Keys）
/// - Report ID 2: 4 字节相对鼠标（Buttons + dX + dY + Wheel）
/// - Report ID 3: 6 字节绝对指针/触摸（Buttons + X[0..32767] + Y[0..32767] + Wheel）
pub const BLE_HID_REPORT_MAP: &[u8] = &[
    // --- Report ID 1: Keyboard (8 bytes) ---
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x85, 0x01, //   Report ID (1)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, //   Usage Minimum (Left Control)
    0x29, 0xE7, //   Usage Maximum (Right GUI)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Var, Abs)
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x01, //   Input (Const)
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x26, 0xFF, 0x00, // Logical Maximum (255)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0xFF, //   Usage Maximum (255)
    0x81, 0x00, //   Input (Data, Array)
    0xC0,       // End Collection
    // --- Report ID 2: Relative Mouse (4 bytes) ---
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x85, 0x02, //   Report ID (2)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Buttons)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x03, //     Usage Maximum (3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x01, //     Input (Const)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x03, //     Report Count (3)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0xC0,       //   End Collection
    0xC0,       // End Collection
    // --- Report ID 3: Absolute Mouse (6 bytes) ---
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x85, 0x03, //   Report ID (3)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Buttons)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x03, //     Usage Maximum (3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x01, //     Input (Const)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x15, 0x00, //     Logical Minimum (0)
    0x26, 0xFF, 0x7F, // Logical Maximum (32767)
    0x75, 0x10, //     Report Size (16)
    0x95, 0x02, //     Report Count (2)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x01, //     Report Count (1)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0xC0,       //   End Collection
    0xC0,       // End Collection
];

/// 构造标准 BLE 31 字节以内广播数据包（同时广播 HID 0x1812 + Wi-Fi 配网 0xFFF0 + 名称）
pub fn build_ble_advertising_data(device_name: &str) -> Vec<u8> {
    let mut adv = Vec::with_capacity(31);
    // Flags: LE General Discoverable (0x02) + BR/EDR Not Supported (0x04)
    adv.extend_from_slice(&[2, 0x01, 0x06]);
    // Complete List of 16-bit Service Class UUIDs: 0x1812 (HOGP HID) & 0xFFF0 (Luckfox Wi-Fi Prov)
    adv.extend_from_slice(&[5, 0x03, 0x12, 0x18, 0xF0, 0xFF]);
    // Appearance: Generic HID (0x03C0 -> iPad/Mac/Android 显示键鼠外设图标)
    adv.extend_from_slice(&[3, 0x19, 0xC0, 0x03]);
    // Complete/Shortened Local Name（裁剪保证总长度严格 <= 31 字节）
    let max_name = 31usize.saturating_sub(adv.len() + 2);
    let name_bytes = device_name.as_bytes();
    let take_len = name_bytes.len().min(max_name);
    if take_len > 0 {
        let ad_type = if take_len == name_bytes.len() {
            0x09 // Complete Local Name
        } else {
            0x08 // Shortened Local Name
        };
        adv.push((1 + take_len) as u8);
        adv.push(ad_type);
        adv.extend_from_slice(&name_bytes[..take_len]);
    }
    adv
}

#[derive(Debug, Clone)]
pub struct WifiProvisionResult {
    pub state: String,
    pub ssid: String,
    pub ip: String,
    pub url: String,
    pub message: String,
    pub updated_secs: u64,
}

impl Default for WifiProvisionResult {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            ssid: String::new(),
            ip: String::new(),
            url: String::new(),
            message: "等待手机 BLE 配网或网页填写 Wi-Fi".to_string(),
            updated_secs: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BleStatus {
    pub device_name: String,
    pub hci_present: bool,
    pub hci_name: String,
    pub advertising: bool,
    pub connected: bool,
    pub peer_addr: String,
    pub hogp_subscribed: bool,
    pub wifi_prov_subscribed: bool,
    pub reports_sent: u64,
    pub wifi_state: String,
    pub wifi_ssid: String,
    pub wifi_ip: String,
    pub wifi_url: String,
    pub wifi_message: String,
    pub last_error: String,
}

#[derive(Debug, Clone)]
struct GattAttr {
    handle: u16,
    uuid: u16,
    value: Vec<u8>,
    writable: bool,
}

/// 纯 Rust BLE GATT 属性表与 ATT 状态机
pub struct GattServer {
    attrs: Vec<GattAttr>,
    mtu: usize,
    pub kbd_cccd: u16,
    pub rel_cccd: u16,
    pub abs_cccd: u16,
    pub wifi_status_cccd: u16,
}

impl GattServer {
    pub fn new(device_name: &str, wifi_status_json: &str) -> Self {
        let mut attrs = Vec::new();
        let mut push = |handle: u16, uuid: u16, value: Vec<u8>, writable: bool| {
            attrs.push(GattAttr {
                handle,
                uuid,
                value,
                writable,
            });
        };

        let char_decl = |props: u8, val_h: u16, uuid: u16| -> Vec<u8> {
            let mut v = Vec::with_capacity(5);
            v.push(props);
            v.extend_from_slice(&val_h.to_le_bytes());
            v.extend_from_slice(&uuid.to_le_bytes());
            v
        };

        // 1. GAP Service (0x1800) [0x0001..0x0005]
        push(0x0001, UUID_PRIMARY_SERVICE, UUID_SVC_GAP.to_le_bytes().to_vec(), false);
        push(0x0002, UUID_CHARACTERISTIC, char_decl(0x02, 0x0003, UUID_CHAR_DEVICE_NAME), false);
        push(0x0003, UUID_CHAR_DEVICE_NAME, device_name.as_bytes().to_vec(), false);
        push(0x0004, UUID_CHARACTERISTIC, char_decl(0x02, 0x0005, UUID_CHAR_APPEARANCE), false);
        push(0x0005, UUID_CHAR_APPEARANCE, 0x03C0u16.to_le_bytes().to_vec(), false);

        // 2. GATT Service (0x1801) [0x0008..0x0008]
        push(0x0008, UUID_PRIMARY_SERVICE, UUID_SVC_GATT.to_le_bytes().to_vec(), false);

        // 3. Device Information Service (0x180A) [0x0010..0x0012]
        push(0x0010, UUID_PRIMARY_SERVICE, UUID_SVC_DIS.to_le_bytes().to_vec(), false);
        push(0x0011, UUID_CHARACTERISTIC, char_decl(0x02, 0x0012, UUID_CHAR_PNP_ID), false);
        // PnP ID: USB SIG (0x02), VID 0x1D6B (Linux Foundation), PID 0x0104, Ver 0x0100
        push(0x0012, UUID_CHAR_PNP_ID, vec![0x02, 0x6B, 0x1D, 0x04, 0x01, 0x00, 0x01], false);

        // 4. Battery Service (0x180F) [0x0018..0x001A]
        push(0x0018, UUID_PRIMARY_SERVICE, UUID_SVC_BATTERY.to_le_bytes().to_vec(), false);
        push(0x0019, UUID_CHARACTERISTIC, char_decl(0x02, 0x001A, UUID_CHAR_BATTERY_LEVEL), false);
        push(0x001A, UUID_CHAR_BATTERY_LEVEL, vec![100], false);

        // 5. HID-over-GATT Service (0x1812) [0x0020..0x0032]
        push(0x0020, UUID_PRIMARY_SERVICE, UUID_SVC_HID.to_le_bytes().to_vec(), false);
        push(0x0021, UUID_CHARACTERISTIC, char_decl(0x02, 0x0022, UUID_CHAR_HID_INFO), false);
        push(0x0022, UUID_CHAR_HID_INFO, vec![0x11, 0x01, 0x00, 0x02], false);
        push(0x0023, UUID_CHARACTERISTIC, char_decl(0x02, 0x0024, UUID_CHAR_REPORT_MAP), false);
        push(0x0024, UUID_CHAR_REPORT_MAP, BLE_HID_REPORT_MAP.to_vec(), false);
        push(0x0025, UUID_CHARACTERISTIC, char_decl(0x04, 0x0026, UUID_CHAR_HID_CTRL), false);
        push(0x0026, UUID_CHAR_HID_CTRL, vec![0x00], true);
        // Report 1: Keyboard Input (Read + Notify = 0x12)
        push(0x0027, UUID_CHARACTERISTIC, char_decl(0x12, HANDLE_HID_KBD_VAL, UUID_CHAR_REPORT), false);
        push(HANDLE_HID_KBD_VAL, UUID_CHAR_REPORT, vec![0u8; 8], false);
        push(HANDLE_HID_KBD_CCCD, UUID_CCCD, vec![0x00, 0x00], true);
        push(0x002A, UUID_REPORT_REF, vec![0x01, 0x01], false);
        // Report 2: Relative Mouse Input
        push(0x002B, UUID_CHARACTERISTIC, char_decl(0x12, HANDLE_HID_REL_VAL, UUID_CHAR_REPORT), false);
        push(HANDLE_HID_REL_VAL, UUID_CHAR_REPORT, vec![0u8; 4], false);
        push(HANDLE_HID_REL_CCCD, UUID_CCCD, vec![0x00, 0x00], true);
        push(0x002E, UUID_REPORT_REF, vec![0x02, 0x01], false);
        // Report 3: Absolute Mouse Input
        push(0x002F, UUID_CHARACTERISTIC, char_decl(0x12, HANDLE_HID_ABS_VAL, UUID_CHAR_REPORT), false);
        push(HANDLE_HID_ABS_VAL, UUID_CHAR_REPORT, vec![0u8; 6], false);
        push(HANDLE_HID_ABS_CCCD, UUID_CCCD, vec![0x00, 0x00], true);
        push(0x0032, UUID_REPORT_REF, vec![0x03, 0x01], false);
        // Protocol Mode (Report = 0x01)
        push(0x0033, UUID_CHARACTERISTIC, char_decl(0x06, 0x0034, UUID_CHAR_PROTOCOL_MODE), false);
        push(0x0034, UUID_CHAR_PROTOCOL_MODE, vec![0x01], true);

        // 6. Luckfox Zero-Config Wi-Fi Provisioning Service (0xFFF0) [0x0040..0x0047]
        push(0x0040, UUID_PRIMARY_SERVICE, UUID_SVC_WIFI_PROV.to_le_bytes().to_vec(), false);
        push(0x0041, UUID_CHARACTERISTIC, char_decl(0x0C, HANDLE_WIFI_CFG_VAL, UUID_CHAR_WIFI_CONFIG), false);
        push(HANDLE_WIFI_CFG_VAL, UUID_CHAR_WIFI_CONFIG, Vec::new(), true);
        push(0x0043, UUID_CHARACTERISTIC, char_decl(0x12, HANDLE_WIFI_STATUS_VAL, UUID_CHAR_WIFI_STATUS), false);
        push(HANDLE_WIFI_STATUS_VAL, UUID_CHAR_WIFI_STATUS, wifi_status_json.as_bytes().to_vec(), false);
        push(HANDLE_WIFI_STATUS_CCCD, UUID_CCCD, vec![0x00, 0x00], true);
        push(0x0046, UUID_CHARACTERISTIC, char_decl(0x02, HANDLE_WIFI_SCAN_VAL, UUID_CHAR_WIFI_SCAN), false);
        push(HANDLE_WIFI_SCAN_VAL, UUID_CHAR_WIFI_SCAN, b"[]".to_vec(), false);

        Self {
            attrs,
            mtu: 23,
            kbd_cccd: 0,
            rel_cccd: 0,
            abs_cccd: 0,
            wifi_status_cccd: 0,
        }
    }

    pub fn set_attr_value(&mut self, handle: u16, value: Vec<u8>) {
        if let Some(attr) = self.attrs.iter_mut().find(|a| a.handle == handle) {
            attr.value = value;
        }
    }

    /// [FW-P0-3 FIXED] 连接断开时重置 ATT MTU 与全部 CCCD，杜绝跨连接状态泄漏
    pub fn reset_connection(&mut self) {
        self.mtu = 23;
        self.kbd_cccd = 0;
        self.rel_cccd = 0;
        self.abs_cccd = 0;
        self.wifi_status_cccd = 0;
        for h in [
            HANDLE_HID_KBD_CCCD,
            HANDLE_HID_REL_CCCD,
            HANDLE_HID_ABS_CCCD,
            HANDLE_WIFI_STATUS_CCCD,
        ] {
            self.set_attr_value(h, vec![0x00, 0x00]);
        }
    }

    pub fn hogp_subscribed(&self) -> bool {
        (self.kbd_cccd & 1) != 0 || (self.rel_cccd & 1) != 0 || (self.abs_cccd & 1) != 0
    }

    pub fn is_handle_subscribed(&self, handle: u16) -> bool {
        match handle {
            HANDLE_HID_KBD_VAL => (self.kbd_cccd & 1) != 0,
            HANDLE_HID_REL_VAL => (self.rel_cccd & 1) != 0,
            HANDLE_HID_ABS_VAL => (self.abs_cccd & 1) != 0,
            HANDLE_WIFI_STATUS_VAL => (self.wifi_status_cccd & 1) != 0,
            _ => false,
        }
    }

    pub fn build_notification(&self, handle: u16, payload: &[u8]) -> Vec<u8> {
        let max_val = self.mtu.saturating_sub(3);
        let take = payload.len().min(max_val);
        let mut pdu = Vec::with_capacity(3 + take);
        pdu.push(ATT_OP_HANDLE_NOTIFY);
        pdu.extend_from_slice(&handle.to_le_bytes());
        pdu.extend_from_slice(&payload[..take]);
        pdu
    }

    fn parse_att_uuid16(raw: &[u8]) -> Option<u16> {
        // 标准 Bluetooth SIG 128-bit Base UUID (LE): 0000xxxx-0000-1000-8000-00805F9B34FB
        const BT_BASE_LE_PREFIX: [u8; 12] = [
            0xFB, 0x34, 0x9B, 0x5F, 0x80, 0x00, 0x00, 0x80, 0x00, 0x10, 0x00, 0x00,
        ];
        if raw.len() == 2 {
            Some(u16::from_le_bytes([raw[0], raw[1]]))
        } else if raw.len() == 16 && raw[..12] == BT_BASE_LE_PREFIX && raw[14..16] == [0x00, 0x00] {
            Some(u16::from_le_bytes([raw[12], raw[13]]))
        } else {
            None
        }
    }

    fn service_group_end(&self, start_idx: usize) -> u16 {
        for next in self.attrs.iter().skip(start_idx + 1) {
            if next.uuid == UUID_PRIMARY_SERVICE {
                return next.handle.saturating_sub(1);
            }
        }
        self.attrs.last().map(|a| a.handle).unwrap_or(0xFFFF)
    }

    fn err_rsp(req_op: u8, handle: u16, code: u8) -> Vec<u8> {
        let mut v = vec![ATT_OP_ERROR_RSP, req_op];
        v.extend_from_slice(&handle.to_le_bytes());
        v.push(code);
        v
    }

    /// 处理一条来自手机/平板/Mac 的 ATT 请求 PDU，返回可选响应 PDU 及是否触发了 Wi-Fi 配网写入
    pub fn process_att_pdu(&mut self, req: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        if req.is_empty() {
            return (None, None);
        }
        let op = req[0];
        match op {
            ATT_OP_MTU_REQ if req.len() >= 3 => {
                let client_mtu = u16::from_le_bytes([req[1], req[2]]) as usize;
                let server_mtu = 185usize;
                self.mtu = client_mtu.min(server_mtu).max(23);
                let mut rsp = vec![ATT_OP_MTU_RSP];
                rsp.extend_from_slice(&(server_mtu as u16).to_le_bytes());
                (Some(rsp), None)
            }
            ATT_OP_READ_BY_GROUP_REQ if req.len() == 7 || req.len() == 21 => {
                let start = u16::from_le_bytes([req[1], req[2]]);
                let end = u16::from_le_bytes([req[3], req[4]]);
                if start == 0 || start > end {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_INVALID_HANDLE)), None);
                }
                let Some(uuid) = Self::parse_att_uuid16(&req[5..]) else {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None);
                };
                if uuid != UUID_PRIMARY_SERVICE {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None);
                }
                let mut rsp = vec![ATT_OP_READ_BY_GROUP_RSP, 6]; // 2(start)+2(end)+2(uuid16)
                for (i, a) in self.attrs.iter().enumerate() {
                    if a.handle >= start && a.handle <= end && a.uuid == UUID_PRIMARY_SERVICE {
                        if rsp.len() + 6 > self.mtu {
                            break;
                        }
                        let grp_end = self.service_group_end(i);
                        rsp.extend_from_slice(&a.handle.to_le_bytes());
                        rsp.extend_from_slice(&grp_end.to_le_bytes());
                        rsp.extend_from_slice(&a.value[..2.min(a.value.len())]);
                    }
                }
                if rsp.len() <= 2 {
                    (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None)
                } else {
                    (Some(rsp), None)
                }
            }
            ATT_OP_FIND_BY_TYPE_REQ if req.len() >= 9 => {
                let start = u16::from_le_bytes([req[1], req[2]]);
                let end = u16::from_le_bytes([req[3], req[4]]);
                if start == 0 || start > end {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_INVALID_HANDLE)), None);
                }
                let uuid = u16::from_le_bytes([req[5], req[6]]);
                let target_val = &req[7..];
                let mut rsp = vec![ATT_OP_FIND_BY_TYPE_RSP];
                for (i, a) in self.attrs.iter().enumerate() {
                    if a.handle >= start && a.handle <= end && a.uuid == uuid && a.value == target_val {
                        if rsp.len() + 4 > self.mtu {
                            break;
                        }
                        let grp_end = if uuid == UUID_PRIMARY_SERVICE {
                            self.service_group_end(i)
                        } else {
                            a.handle
                        };
                        rsp.extend_from_slice(&a.handle.to_le_bytes());
                        rsp.extend_from_slice(&grp_end.to_le_bytes());
                    }
                }
                if rsp.len() <= 1 {
                    (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None)
                } else {
                    (Some(rsp), None)
                }
            }
            ATT_OP_READ_BY_TYPE_REQ if req.len() == 7 || req.len() == 21 => {
                let start = u16::from_le_bytes([req[1], req[2]]);
                let end = u16::from_le_bytes([req[3], req[4]]);
                if start == 0 || start > end {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_INVALID_HANDLE)), None);
                }
                let Some(uuid) = Self::parse_att_uuid16(&req[5..]) else {
                    return (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None);
                };
                let mut rsp = vec![ATT_OP_READ_BY_TYPE_RSP, 0];
                let mut entry_len: Option<usize> = None;
                for a in &self.attrs {
                    if a.handle >= start && a.handle <= end && a.uuid == uuid {
                        let max_v = self.mtu.saturating_sub(4);
                        let val_slice = &a.value[..a.value.len().min(max_v)];
                        let this_len = 2 + val_slice.len();
                        if let Some(el) = entry_len {
                            if this_len != el || rsp.len() + this_len > self.mtu {
                                break;
                            }
                        } else {
                            entry_len = Some(this_len);
                            rsp[1] = this_len as u8;
                        }
                        rsp.extend_from_slice(&a.handle.to_le_bytes());
                        rsp.extend_from_slice(val_slice);
                    }
                }
                if entry_len.is_none() {
                    (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None)
                } else {
                    (Some(rsp), None)
                }
            }
            ATT_OP_FIND_INFO_REQ if req.len() >= 5 => {
                let start = u16::from_le_bytes([req[1], req[2]]);
                let end = u16::from_le_bytes([req[3], req[4]]);
                let mut rsp = vec![ATT_OP_FIND_INFO_RSP, 0x01]; // format=1 (16-bit UUID)
                for a in &self.attrs {
                    if a.handle >= start && a.handle <= end {
                        if rsp.len() + 4 > self.mtu {
                            break;
                        }
                        rsp.extend_from_slice(&a.handle.to_le_bytes());
                        rsp.extend_from_slice(&a.uuid.to_le_bytes());
                    }
                }
                if rsp.len() <= 2 {
                    (Some(Self::err_rsp(op, start, ATT_ERR_ATTR_NOT_FOUND)), None)
                } else {
                    (Some(rsp), None)
                }
            }
            ATT_OP_READ_REQ if req.len() >= 3 => {
                let handle = u16::from_le_bytes([req[1], req[2]]);
                if let Some(a) = self.attrs.iter().find(|a| a.handle == handle) {
                    let take = a.value.len().min(self.mtu.saturating_sub(1));
                    let mut rsp = Vec::with_capacity(1 + take);
                    rsp.push(ATT_OP_READ_RSP);
                    rsp.extend_from_slice(&a.value[..take]);
                    (Some(rsp), None)
                } else {
                    (Some(Self::err_rsp(op, handle, ATT_ERR_INVALID_HANDLE)), None)
                }
            }
            ATT_OP_READ_BLOB_REQ if req.len() >= 5 => {
                let handle = u16::from_le_bytes([req[1], req[2]]);
                let offset = u16::from_le_bytes([req[3], req[4]]) as usize;
                if let Some(a) = self.attrs.iter().find(|a| a.handle == handle) {
                    if offset > a.value.len() {
                        return (Some(Self::err_rsp(op, handle, ATT_ERR_INVALID_OFFSET)), None);
                    }
                    let slice = &a.value[offset..];
                    let take = slice.len().min(self.mtu.saturating_sub(1));
                    let mut rsp = Vec::with_capacity(1 + take);
                    rsp.push(ATT_OP_READ_BLOB_RSP);
                    rsp.extend_from_slice(&slice[..take]);
                    (Some(rsp), None)
                } else {
                    (Some(Self::err_rsp(op, handle, ATT_ERR_INVALID_HANDLE)), None)
                }
            }
            ATT_OP_WRITE_REQ | ATT_OP_WRITE_CMD if req.len() >= 3 => {
                let handle = u16::from_le_bytes([req[1], req[2]]);
                let data = &req[3..];
                let need_rsp = op == ATT_OP_WRITE_REQ;
                let Some(attr) = self.attrs.iter_mut().find(|a| a.handle == handle) else {
                    return (
                        need_rsp.then(|| Self::err_rsp(op, handle, ATT_ERR_INVALID_HANDLE)),
                        None,
                    );
                };
                if !attr.writable {
                    return (
                        need_rsp.then(|| Self::err_rsp(op, handle, ATT_ERR_WRITE_NOT_PERMITTED)),
                        None,
                    );
                }
                attr.value = data.to_vec();
                let mut wifi_payload = None;
                match handle {
                    HANDLE_HID_KBD_CCCD if data.len() >= 2 => {
                        self.kbd_cccd = u16::from_le_bytes([data[0], data[1]]);
                    }
                    HANDLE_HID_REL_CCCD if data.len() >= 2 => {
                        self.rel_cccd = u16::from_le_bytes([data[0], data[1]]);
                    }
                    HANDLE_HID_ABS_CCCD if data.len() >= 2 => {
                        self.abs_cccd = u16::from_le_bytes([data[0], data[1]]);
                    }
                    HANDLE_WIFI_STATUS_CCCD if data.len() >= 2 => {
                        self.wifi_status_cccd = u16::from_le_bytes([data[0], data[1]]);
                    }
                    HANDLE_WIFI_CFG_VAL => {
                        wifi_payload = Some(data.to_vec());
                    }
                    _ => {}
                }
                (need_rsp.then(|| vec![ATT_OP_WRITE_RSP]), wifi_payload)
            }
            _ => (Some(Self::err_rsp(op, 0, ATT_ERR_REQUEST_NOT_SUPPORTED)), None),
        }
    }
}

/// 解析 BLE 手机发来的 Wi-Fi 配网载荷（支持 JSON `{"ssid":"...","psk":"..."}` 或两行纯文本 `SSID\nPSK`）
pub fn parse_wifi_provision_payload(raw: &[u8]) -> Result<(String, String), String> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| "Wi-Fi 配网数据不是有效 UTF-8".to_string())?
        .trim();
    if text.is_empty() {
        return Err("Wi-Fi 配网载荷为空".to_string());
    }

    let (ssid, psk) = if text.starts_with('{') {
        let v = parse_json(text)?;
        let ssid = v
            .get("ssid")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let psk = v
            .get("psk")
            .or_else(|| v.get("password"))
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        (ssid, psk)
    } else {
        let mut lines = text.lines();
        let ssid = lines.next().unwrap_or("").trim().to_string();
        let psk = lines.next().unwrap_or("").trim().to_string();
        (ssid, psk)
    };

    validate_wifi_credentials(&ssid, &psk)?;
    Ok((ssid, psk))
}

/// 严格校验 SSID / PSK 合法性，防止 `wpa_supplicant.conf` 换行/引号注入
pub fn validate_wifi_credentials(ssid: &str, psk: &str) -> Result<(), String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("Wi-Fi 名称 (SSID) 长度须在 1~32 字节之间".to_string());
    }
    if ssid
        .bytes()
        .any(|b| b < 0x20 || b == 0x7F || b == b'"' || b == b'\\')
    {
        return Err("Wi-Fi 名称包含非法控制字符或引号/反斜杠".to_string());
    }
    if !psk.is_empty() {
        if psk.len() < 8 || psk.len() > 63 {
            return Err("WPA2/WPA3 Wi-Fi 密码须为 8~63 位（开放热点可留空）".to_string());
        }
        if psk
            .bytes()
            .any(|b| !(0x20..=0x7E).contains(&b) || b == b'"' || b == b'\\')
        {
            return Err("Wi-Fi 密码须为可见 ASCII 字符且不含引号/反斜杠".to_string());
        }
    }
    Ok(())
}

/// 生成标准 Linux `wpa_supplicant.conf` 配置文本
pub fn render_wpa_supplicant_conf(ssid: &str, psk: &str) -> Result<String, String> {
    validate_wifi_credentials(ssid, psk)?;
    let body = if psk.is_empty() {
        format!(
            "ctrl_interface=/var/run/wpa_supplicant\n\
             ap_scan=1\n\
             update_config=1\n\n\
             network={{\n\
             \tssid=\"{ssid}\"\n\
             \tkey_mgmt=NONE\n\
             }}\n"
        )
    } else {
        format!(
            "ctrl_interface=/var/run/wpa_supplicant\n\
             ap_scan=1\n\
             update_config=1\n\n\
             network={{\n\
             \tssid=\"{ssid}\"\n\
             \tpsk=\"{psk}\"\n\
             \tkey_mgmt=WPA-PSK\n\
             }}\n"
        )
    };
    Ok(body)
}

#[derive(Debug, Clone)]
pub struct WifiScanEntry {
    pub ssid: String,
    pub signal_dbm: i32,
    pub freq_mhz: u32,
}

/// 解析 `wpa_cli scan_results` 输出
pub fn parse_wpa_scan_results(text: &str) -> Vec<WifiScanEntry> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let freq = cols[1].trim().parse::<u32>().unwrap_or(0);
        let sig = cols[2].trim().parse::<i32>().unwrap_or(-90);
        let ssid = cols[4].trim();
        if ssid.is_empty() || seen.contains(&ssid.to_string()) {
            continue;
        }
        seen.push(ssid.to_string());
        out.push(WifiScanEntry {
            ssid: ssid.to_string(),
            signal_dbm: sig,
            freq_mhz: freq,
        });
    }
    out.sort_by(|a, b| b.signal_dbm.cmp(&a.signal_dbm));
    out.truncate(12);
    out
}

struct BleInner {
    gatt: GattServer,
    advertising: bool,
    connected: bool,
    peer_addr: String,
    wifi: WifiProvisionResult,
    last_error: String,
    pending_notifies: VecDeque<(u16, Vec<u8>)>,
}

/// 全局 BLE 蓝牙配网 + HOGP 键鼠管理器（同时可作为 `HidTransport` 使用）
pub struct BleManager {
    device_name: String,
    hci_name: String,
    wpa_conf_path: PathBuf,
    wifi_iface: String,
    http_port: u16,
    simulated_only: bool,
    reports_sent: AtomicU64,
    daemon_running: AtomicBool,
    read_only_locked: AtomicBool,
    gpio_guard: std::sync::OnceLock<Arc<crate::system::ReadOnlyGuard>>,
    last_scan_secs: AtomicU64,
    inner: Mutex<BleInner>,
}

fn find_system_bin(candidates: &[&str]) -> Option<&'static str> {
    candidates
        .iter()
        .copied()
        .find(|p| Path::new(p).exists())
        .and_then(|p| match p {
            "/usr/sbin/wpa_supplicant" => Some("/usr/sbin/wpa_supplicant"),
            "/sbin/wpa_supplicant" => Some("/sbin/wpa_supplicant"),
            "/usr/bin/wpa_supplicant" => Some("/usr/bin/wpa_supplicant"),
            "/usr/sbin/wpa_cli" => Some("/usr/sbin/wpa_cli"),
            "/sbin/wpa_cli" => Some("/sbin/wpa_cli"),
            "/usr/bin/wpa_cli" => Some("/usr/bin/wpa_cli"),
            _ => None,
        })
}

/// 紧凑 ASCII 状态 JSON（确保在默认 BLE MTU=23..185 下不被截断破坏 JSON.parse）
fn wifi_status_notify_json(r: &WifiProvisionResult) -> String {
    format!(
        r#"{{"state":"{}","ssid":"{}","ip":"{}","url":"{}"}}"#,
        escape_json_str(&r.state),
        escape_json_str(&r.ssid),
        escape_json_str(&r.ip),
        escape_json_str(&r.url),
    )
}

impl BleManager {
    pub fn new(
        device_name: String,
        hci_name: String,
        wpa_conf_path: PathBuf,
        wifi_iface: String,
        http_port: u16,
        simulated_only: bool,
    ) -> Arc<Self> {
        let init_wifi = WifiProvisionResult::default();
        let init_json = wifi_status_notify_json(&init_wifi);
        let gatt = GattServer::new(&device_name, &init_json);
        Arc::new(Self {
            device_name,
            hci_name,
            wpa_conf_path,
            wifi_iface,
            http_port,
            simulated_only,
            reports_sent: AtomicU64::new(0),
            daemon_running: AtomicBool::new(false),
            read_only_locked: AtomicBool::new(false),
            gpio_guard: std::sync::OnceLock::new(),
            last_scan_secs: AtomicU64::new(0),
            inner: Mutex::new(BleInner {
                gatt,
                advertising: true,
                connected: false,
                peer_addr: String::new(),
                wifi: init_wifi,
                last_error: String::new(),
                pending_notifies: VecDeque::with_capacity(64),
            }),
        })
    }

    pub(crate) fn bind_guard(&self, guard: Arc<crate::system::ReadOnlyGuard>) {
        assert!(self.gpio_guard.set(guard).is_ok(), "duplicate BLE guard");
    }

    fn writes_locked(&self) -> bool {
        self.read_only_locked.load(Ordering::Acquire)
            || self.gpio_guard.get().is_some_and(|guard| guard.is_locked())
    }

    pub fn set_read_only_locked(&self, locked: bool) {
        self.read_only_locked.store(locked, Ordering::Release);
    }

    pub fn hci_present(&self) -> bool {
        !self.simulated_only && Path::new(&format!("/sys/class/bluetooth/{}", self.hci_name)).exists()
    }

    pub fn status(&self) -> BleStatus {
        let hci_present = self.hci_present();
        let Ok(g) = self.inner.lock() else {
            return BleStatus {
                device_name: self.device_name.clone(),
                hci_present,
                hci_name: self.hci_name.clone(),
                advertising: false,
                connected: false,
                peer_addr: String::new(),
                hogp_subscribed: false,
                wifi_prov_subscribed: false,
                reports_sent: self.reports_sent.load(Ordering::Relaxed),
                wifi_state: "idle".to_string(),
                wifi_ssid: String::new(),
                wifi_ip: String::new(),
                wifi_url: String::new(),
                wifi_message: String::new(),
                last_error: String::new(),
            };
        };
        BleStatus {
            device_name: self.device_name.clone(),
            hci_present,
            hci_name: self.hci_name.clone(),
            advertising: g.advertising,
            connected: g.connected,
            peer_addr: g.peer_addr.clone(),
            hogp_subscribed: g.gatt.hogp_subscribed(),
            wifi_prov_subscribed: (g.gatt.wifi_status_cccd & 1) != 0,
            reports_sent: self.reports_sent.load(Ordering::Relaxed),
            wifi_state: g.wifi.state.clone(),
            wifi_ssid: g.wifi.ssid.clone(),
            wifi_ip: g.wifi.ip.clone(),
            wifi_url: g.wifi.url.clone(),
            wifi_message: g.wifi.message.clone(),
            last_error: g.last_error.clone(),
        }
    }

    pub fn status_json(&self) -> String {
        let st = self.status();
        format!(
            r#"{{"device_name":"{}","hci_present":{},"hci_name":"{}","advertising":{},"connected":{},"peer_addr":"{}","hogp_subscribed":{},"wifi_prov_subscribed":{},"reports_sent":{},"wifi":{{"state":"{}","ssid":"{}","ip":"{}","url":"{}","message":"{}"}},"uuids":{{"wifi_service":"0xFFF0","wifi_config":"0xFFF1","wifi_status":"0xFFF2","wifi_scan":"0xFFF3","hid_service":"0x1812"}},"last_error":"{}"}}"#,
            escape_json_str(&st.device_name),
            st.hci_present,
            escape_json_str(&st.hci_name),
            st.advertising,
            st.connected,
            escape_json_str(&st.peer_addr),
            st.hogp_subscribed,
            st.wifi_prov_subscribed,
            st.reports_sent,
            escape_json_str(&st.wifi_state),
            escape_json_str(&st.wifi_ssid),
            escape_json_str(&st.wifi_ip),
            escape_json_str(&st.wifi_url),
            escape_json_str(&st.wifi_message),
            escape_json_str(&st.last_error),
        )
    }

    /// 写入 Wi-Fi 凭据、触发板端联网并回写 GATT `0xFFF2` 通知手机最新 IP
    pub fn provision_wifi(&self, ssid: &str, psk: &str) -> Result<WifiProvisionResult, String> {
        let conf = render_wpa_supplicant_conf(ssid, psk)?;
        if let Some(parent) = self.wpa_conf_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let tmp = self.wpa_conf_path.with_extension("conf.tmp");
        {
            use std::io::Write;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts
                .open(&tmp)
                .map_err(|e| format!("创建 Wi-Fi 临时配置失败: {e}"))?;
            f.write_all(conf.as_bytes())
                .map_err(|e| format!("写入 Wi-Fi 配置失败: {e}"))?;
        }
        fs::rename(&tmp, &self.wpa_conf_path)
            .map_err(|e| format!("保存 {} 失败: {e}", self.wpa_conf_path.display()))?;

        // [FW-P0-2 FIXED] 兼容 Buildroot (/usr/sbin/*) 与 Debian (/sbin/*, /usr/bin/*) 路径！
        let wpa_supp = find_system_bin(&[
            "/usr/sbin/wpa_supplicant",
            "/sbin/wpa_supplicant",
            "/usr/bin/wpa_supplicant",
        ]);
        let wpa_cli = find_system_bin(&[
            "/usr/sbin/wpa_cli",
            "/sbin/wpa_cli",
            "/usr/bin/wpa_cli",
        ]);

        let mut applied_hw = false;
        if !self.simulated_only {
            if let Some(supp_bin) = wpa_supp {
                let reconf_ok = wpa_cli
                    .and_then(|cli| {
                        Command::new(cli)
                            .args(["-i", &self.wifi_iface, "reconfigure"])
                            .status()
                            .ok()
                    })
                    .map(|s| s.success())
                    .unwrap_or(false);
                if !reconf_ok {
                    let _ = Command::new(supp_bin)
                        .args([
                            "-B",
                            "-i",
                            &self.wifi_iface,
                            "-c",
                            &self.wpa_conf_path.display().to_string(),
                        ])
                        .status();
                }
                // 延迟 2 秒等待无线关联完成后再以可回收线程触发 udhcpc（绝不产生僵尸进程或冲突参数）
                let iface_dhcp = self.wifi_iface.clone();
                let _ = thread::Builder::new()
                    .name("kvm-wifi-dhcp".to_string())
                    .stack_size(128 * 1024)
                    .spawn(move || {
                        thread::sleep(Duration::from_secs(2));
                        let _ = Command::new("killall").args(["-q", "udhcpc"]).status();
                        let _ = Command::new("udhcpc")
                            .args(["-i", &iface_dhcp, "-b", "-x", "hostname:luckfox-kvm"])
                            .status();
                    });
                applied_hw = true;
            }
        }

        // 读取当前无线或板端首选 IPv4 回传给配网手机
        let ifaces = read_ipv4_interfaces();
        let ip = ifaces
            .iter()
            .find(|i| i.iface == self.wifi_iface)
            .or_else(|| ifaces.iter().find(|i| i.iface.starts_with("wl")))
            .or_else(|| ifaces.first())
            .map(|i| i.ip.clone())
            .unwrap_or_default();
        let url = if ip.is_empty() {
            String::new()
        } else {
            format!("http://{ip}:{}", self.http_port)
        };
        let state = if !ip.is_empty() && applied_hw {
            "connected".to_string()
        } else if applied_hw {
            "connecting".to_string()
        } else {
            "saved-simulated".to_string()
        };
        let message = if applied_hw {
            if ip.is_empty() {
                format!("已写入 Wi-Fi「{ssid}」并触发连接，正在等待 DHCP 分配 IP...")
            } else {
                format!("已连接 Wi-Fi「{ssid}」，控制台地址：{url}")
            }
        } else {
            format!("已写入 Wi-Fi「{ssid}」到 {}（本地模拟模式）", self.wpa_conf_path.display())
        };

        let result = WifiProvisionResult {
            state,
            ssid: ssid.to_string(),
            ip,
            url,
            message,
            updated_secs: now_secs(),
        };

        let notify_json = wifi_status_notify_json(&result);
        if let Ok(mut g) = self.inner.lock() {
            g.wifi = result.clone();
            g.gatt
                .set_attr_value(HANDLE_WIFI_STATUS_VAL, notify_json.as_bytes().to_vec());
            if (g.gatt.wifi_status_cccd & 1) != 0 {
                g.pending_notifies
                    .push_back((HANDLE_WIFI_STATUS_VAL, notify_json.into_bytes()));
            }
        }
        Ok(result)
    }

    /// 扫描周边 Wi-Fi 热点（实板走 `wpa_cli scan_results`，兼容 `/usr/sbin/wpa_cli`）
    pub fn scan_wifi(&self) -> Vec<WifiScanEntry> {
        if self.simulated_only {
            return Vec::new();
        }
        let Some(wpa_cli) = find_system_bin(&[
            "/usr/sbin/wpa_cli",
            "/sbin/wpa_cli",
            "/usr/bin/wpa_cli",
        ]) else {
            return Vec::new();
        };
        let _ = Command::new(wpa_cli)
            .args(["-i", &self.wifi_iface, "scan"])
            .output();
        thread::sleep(Duration::from_millis(250));
        let Ok(out) = Command::new(wpa_cli)
            .args(["-i", &self.wifi_iface, "scan_results"])
            .output()
        else {
            return Vec::new();
        };
        let entries = parse_wpa_scan_results(&String::from_utf8_lossy(&out.stdout));
        let scan_json = wifi_scan_to_json(&entries);
        self.last_scan_secs.store(now_secs(), Ordering::Release);
        if let Ok(mut g) = self.inner.lock() {
            g.gatt
                .set_attr_value(HANDLE_WIFI_SCAN_VAL, scan_json.into_bytes());
        }
        entries
    }

    /// 刷新板端最新 IP 到 BLE `0xFFF2` 特征（支持复用已采集的 IPv4 列表，零重复 fork）
    pub fn refresh_ip_for_gatt(&self) {
        let ifaces = read_ipv4_interfaces();
        self.refresh_ip_from_ifaces(&ifaces);
    }

    pub fn refresh_ip_from_ifaces(&self, ifaces: &[crate::board::NetIface]) {
        let ip = ifaces
            .iter()
            .find(|i| i.iface == self.wifi_iface)
            .or_else(|| ifaces.iter().find(|i| i.iface.starts_with("wl")))
            .or_else(|| ifaces.first())
            .map(|i| i.ip.clone())
            .unwrap_or_default();
        if ip.is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.lock() {
            if g.wifi.ip != ip {
                g.wifi.ip = ip.clone();
                g.wifi.url = format!("http://{ip}:{}", self.http_port);
                if g.wifi.state == "connecting" {
                    g.wifi.state = "connected".to_string();
                    g.wifi.message = format!("已获取 IP：{}", g.wifi.url);
                }
                let js = wifi_status_notify_json(&g.wifi);
                g.gatt
                    .set_attr_value(HANDLE_WIFI_STATUS_VAL, js.as_bytes().to_vec());
                if (g.gatt.wifi_status_cccd & 1) != 0 {
                    g.pending_notifies
                        .push_back((HANDLE_WIFI_STATUS_VAL, js.into_bytes()));
                }
            }
        }
    }

    /// 开关 BLE 广播状态（供网页一键开启配网/键鼠配对广播）
    pub fn set_advertising(&self, enable: bool) -> Result<bool, String> {
        #[cfg(target_os = "linux")]
        if self.hci_present() {
            let dev_id = parse_hci_index(&self.hci_name).unwrap_or(0);
            let adv_data = build_ble_advertising_data(&self.device_name);
            linux_ble::configure_le_advertising(dev_id, &adv_data, enable)?;
        }
        if let Ok(mut g) = self.inner.lock() {
            g.advertising = enable;
            g.last_error.clear();
        }
        Ok(enable)
    }

    /// 后台启动纯 Rust Linux `AF_BLUETOOTH` L2CAP ATT 服务线程（仅在存在真实 `hci0` 时激活）
    pub fn spawn_background_daemon(self: &Arc<Self>) {
        if self.simulated_only
            || self
                .daemon_running
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        let mgr = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("kvm-ble-gatt".to_string())
            .spawn(move || {
                #[cfg(target_os = "linux")]
                {
                    let dev_id = parse_hci_index(&mgr.hci_name).unwrap_or(0);
                    loop {
                        if !mgr.hci_present() {
                            thread::sleep(Duration::from_secs(3));
                            continue;
                        }
                        let want_adv = mgr.inner.lock().map(|g| g.advertising).unwrap_or(true);
                        if want_adv {
                            let adv = build_ble_advertising_data(&mgr.device_name);
                            if let Err(e) = linux_ble::configure_le_advertising(dev_id, &adv, true) {
                                if let Ok(mut g) = mgr.inner.lock() {
                                    g.last_error = e;
                                }
                                thread::sleep(Duration::from_secs(4));
                                continue;
                            }
                            if let Ok(mut g) = mgr.inner.lock() {
                                g.last_error.clear();
                            }
                        }
                        if let Err(e) = linux_ble::run_att_l2cap_server(&mgr, dev_id) {
                            if let Ok(mut g) = mgr.inner.lock() {
                                g.connected = false;
                                g.gatt.reset_connection();
                                g.last_error = e;
                            }
                            thread::sleep(Duration::from_secs(2));
                        }
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = mgr;
                }
            });
    }

    /// 将键盘/鼠标 HID 报告入队发往已配对的 BLE HOGP 设备（严格校验 CCCD 订阅位！）
    fn enqueue_hid_notify(&self, handle: u16, report: &[u8]) -> Result<DeliveryMode, String> {
        let mut g = self
            .inner
            .lock()
            .map_err(|_| "BLE 状态锁异常".to_string())?;
        g.gatt.set_attr_value(handle, report.to_vec());
        self.reports_sent.fetch_add(1, Ordering::Relaxed);
        if g.connected && self.hci_present() {
            // [FW-P0-4 FIXED] 遵循 Bluetooth Core Spec Vol 3 Part G §3.3.3.3，仅在客户端订阅对应 CCCD 时发 Notify
            if g.gatt.is_handle_subscribed(handle) {
                if g.pending_notifies.len() >= 64 {
                    g.pending_notifies.pop_front();
                }
                g.pending_notifies.push_back((handle, report.to_vec()));
            }
            Ok(DeliveryMode::Hardware)
        } else {
            Ok(DeliveryMode::Simulated)
        }
    }

    /// 供单元测试或内部 ATT 通道直接喂入一条 ATT PDU
    pub fn handle_att_pdu_bytes(&self, req: &[u8]) -> Option<Vec<u8>> {
        // [FW-P1-8 FIXED] 手机读 0xFFF3 时按需刷新 Wi-Fi 扫描结果（10 秒缓存防抖）
        if req.len() >= 3
            && (req[0] == ATT_OP_READ_REQ || req[0] == ATT_OP_READ_BLOB_REQ)
            && u16::from_le_bytes([req[1], req[2]]) == HANDLE_WIFI_SCAN_VAL
            && now_secs().saturating_sub(self.last_scan_secs.load(Ordering::Acquire)) >= 10
        {
            let _ = self.scan_wifi();
        }

        // [FW-P0-5 FIXED] 物理/软件只读锁激活时拒绝通过 BLE 0xFFF1 覆盖 Wi-Fi 配置
        if req.len() >= 3
            && (req[0] == ATT_OP_WRITE_REQ || req[0] == ATT_OP_WRITE_CMD)
            && u16::from_le_bytes([req[1], req[2]]) == HANDLE_WIFI_CFG_VAL
            && self.writes_locked()
        {
            return (req[0] == ATT_OP_WRITE_REQ)
                .then(|| GattServer::err_rsp(req[0], HANDLE_WIFI_CFG_VAL, ATT_ERR_WRITE_NOT_PERMITTED));
        }

        let (rsp, wifi_write) = {
            let Ok(mut g) = self.inner.lock() else {
                return None;
            };
            g.gatt.process_att_pdu(req)
        };
        if let Some(raw_wifi) = wifi_write {
            match parse_wifi_provision_payload(&raw_wifi) {
                Ok((ssid, psk)) => {
                    let _ = self.provision_wifi(&ssid, &psk);
                }
                Err(e) => {
                    if let Ok(mut g) = self.inner.lock() {
                        g.wifi.state = "error".to_string();
                        g.wifi.message = e;
                        let js = wifi_status_notify_json(&g.wifi);
                        g.gatt
                            .set_attr_value(HANDLE_WIFI_STATUS_VAL, js.into_bytes());
                    }
                }
            }
        }
        rsp
    }
}

impl HidTransport for BleManager {
    fn backend_name(&self) -> &'static str {
        "ble-hogp"
    }

    fn keyboard_ready(&self) -> bool {
        self.hci_present() && self.inner.lock().map(|g| g.connected).unwrap_or(false)
    }

    fn rel_mouse_ready(&self) -> bool {
        self.keyboard_ready()
    }

    fn abs_mouse_ready(&self) -> bool {
        self.keyboard_ready()
    }

    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        self.enqueue_hid_notify(HANDLE_HID_KBD_VAL, &report)
    }

    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        self.enqueue_hid_notify(HANDLE_HID_REL_VAL, &report)
    }

    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        self.enqueue_hid_notify(HANDLE_HID_ABS_VAL, &report)
    }

    fn health(&self) -> HidHealth {
        if let Ok(g) = self.inner.lock() {
            if !g.last_error.is_empty() {
                return HidHealth {
                    state: "degraded",
                    last_error: g.last_error.clone(),
                    ..HidHealth::default()
                };
            }
        }
        HidHealth::default()
    }

    fn active_rf_host(&self) -> u8 {
        4 // 统一约定 host=4 表示 BLE 蓝牙键鼠目标
    }
}

pub fn wifi_status_to_json(w: &WifiProvisionResult) -> String {
    format!(
        r#"{{"state":"{}","ssid":"{}","ip":"{}","url":"{}","message":"{}"}}"#,
        escape_json_str(&w.state),
        escape_json_str(&w.ssid),
        escape_json_str(&w.ip),
        escape_json_str(&w.url),
        escape_json_str(&w.message),
    )
}

pub fn wifi_scan_to_json(entries: &[WifiScanEntry]) -> String {
    let mut out = String::from("[");
    for (idx, e) in entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            r#"{{"ssid":"{}","signal_dbm":{},"freq_mhz":{}}}"#,
            escape_json_str(&e.ssid),
            e.signal_dbm,
            e.freq_mhz
        ));
    }
    out.push(']');
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_hci_index(name: &str) -> Option<u16> {
    name.trim().strip_prefix("hci")?.parse::<u16>().ok()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// =============================================================================
// 纯 Rust Linux 内核 AF_BLUETOOTH (BTPROTO_HCI + BTPROTO_L2CAP CID 4) 直驱
// =============================================================================
#[cfg(target_os = "linux")]
mod linux_ble {
    use super::BleManager;
    use std::mem;
    use std::thread;
    use std::time::Duration;

    const AF_BLUETOOTH: i32 = 31;
    const SOCK_RAW: i32 = 3;
    const SOCK_SEQPACKET: i32 = 5;
    const MSG_DONTWAIT: i32 = 0x40; // [FW-P0-1 FIXED] Linux recv() 非阻塞标志必须是 MSG_DONTWAIT (0x40)，而非 SOCK_NONBLOCK (0x800)!
    const SOL_BLUETOOTH: i32 = 274;
    const BT_SECURITY: i32 = 4;
    const BT_SECURITY_MEDIUM: u8 = 2; // Just Works SMP 加密，兼容 iOS/iPadOS/macOS/Windows HOGP
    const BTPROTO_L2CAP: i32 = 0;
    const BTPROTO_HCI: i32 = 1;
    const BDADDR_LE_PUBLIC: u8 = 1;
    const ATT_CID: u16 = 4;

    #[repr(C)]
    struct BtSecurity {
        level: u8,
        key_size: u8,
    }

    #[cfg(any(target_env = "musl", target_env = "uclibc"))]
    type IoctlReq = i32;
    #[cfg(not(any(target_env = "musl", target_env = "uclibc")))]
    type IoctlReq = usize;

    // _IOW('H', 201, int)
    const HCIDEVUP: IoctlReq = 0x4004_48C9u32 as IoctlReq;

    #[repr(C)]
    struct SockAddrHci {
        hci_family: u16,
        hci_dev: u16,
        hci_channel: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SockAddrL2 {
        l2_family: u16,
        l2_psm: u16,
        l2_bdaddr: [u8; 6],
        l2_cid: u16,
        l2_bdaddr_type: u8,
    }

    extern "C" {
        fn socket(domain: i32, ty: i32, protocol: i32) -> i32;
        fn setsockopt(fd: i32, level: i32, optname: i32, optval: *const u8, optlen: u32) -> i32;
        fn bind(fd: i32, addr: *const u8, addrlen: u32) -> i32;
        fn listen(fd: i32, backlog: i32) -> i32;
        fn accept(fd: i32, addr: *mut u8, addrlen: *mut u32) -> i32;
        fn send(fd: i32, buf: *const u8, len: usize, flags: i32) -> isize;
        fn recv(fd: i32, buf: *mut u8, len: usize, flags: i32) -> isize;
        fn ioctl(fd: i32, req: IoctlReq, ...) -> i32;
        fn close(fd: i32) -> i32;
    }

    fn send_hci_cmd(fd: i32, opcode: u16, params: &[u8]) -> Result<(), String> {
        let mut pkt = Vec::with_capacity(4 + params.len());
        pkt.push(0x01); // HCI_COMMAND_PKT
        pkt.extend_from_slice(&opcode.to_le_bytes());
        pkt.push(params.len() as u8);
        pkt.extend_from_slice(params);
        let n = unsafe { send(fd, pkt.as_ptr(), pkt.len(), 0) };
        if n < 0 {
            return Err(format!(
                "发送 HCI 命令 0x{opcode:04X} 失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// 打开 `hci{dev_id}` 并下发 LE 广播参数、广播载荷与广播使能
    pub fn configure_le_advertising(dev_id: u16, adv_data: &[u8], enable: bool) -> Result<(), String> {
        let fd = unsafe { socket(AF_BLUETOOTH, SOCK_RAW, BTPROTO_HCI) };
        if fd < 0 {
            return Err(format!(
                "创建 AF_BLUETOOTH HCI 套接字失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        let res = (|| {
            // 确保 hci0 处于 UP 状态（EALREADY 忽略）
            let rc = unsafe { ioctl(fd, HCIDEVUP, dev_id as usize) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(114) {
                    // 114 = EALREADY
                    return Err(format!("HCIDEVUP hci{dev_id} 失败: {err}"));
                }
            }
            let addr = SockAddrHci {
                hci_family: AF_BLUETOOTH as u16,
                hci_dev: dev_id,
                hci_channel: 0,
            };
            if unsafe {
                bind(
                    fd,
                    &addr as *const SockAddrHci as *const u8,
                    mem::size_of::<SockAddrHci>() as u32,
                )
            } < 0
            {
                return Err(format!(
                    "绑定 hci{dev_id} 失败: {}",
                    std::io::Error::last_os_error()
                ));
            }

            // 1. 先停广播，再配置参数与数据
            let _ = send_hci_cmd(fd, 0x200A, &[0x00]);
            if !enable {
                return Ok(());
            }
            // 2. LE Set Advertising Parameters (interval 100ms, ADV_IND, ch 37/38/39)
            let params = [
                0xA0, 0x00, 0xA0, 0x00, // min/max = 100ms
                0x00, // ADV_IND (connectable undirected)
                0x00, // own addr = public
                0x00, // peer addr type
                0, 0, 0, 0, 0, 0, // peer addr
                0x07, // channels 37, 38, 39
                0x00, // allow scan & connect from any
            ];
            send_hci_cmd(fd, 0x2006, &params)?;

            // 3. LE Set Advertising Data (len + 31-byte zero-padded payload)
            let mut ad_param = [0u8; 32];
            let take = adv_data.len().min(31);
            ad_param[0] = take as u8;
            ad_param[1..1 + take].copy_from_slice(&adv_data[..take]);
            send_hci_cmd(fd, 0x2008, &ad_param)?;

            // 4. LE Set Advertise Enable = 1
            send_hci_cmd(fd, 0x200A, &[0x01])?;
            Ok(())
        })();
        unsafe { close(fd) };
        res
    }

    /// 监听 Linux 内核 BLE ATT 固定通道（L2CAP CID = 0x0004）并处理配网与 HOGP 通知
    pub fn run_att_l2cap_server(mgr: &BleManager, dev_id: u16) -> Result<(), String> {
        let srv = unsafe { socket(AF_BLUETOOTH, SOCK_SEQPACKET, BTPROTO_L2CAP) };
        if srv < 0 {
            return Err(format!(
                "创建 L2CAP ATT 监听套接字失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        // [FW-P0-4 FIXED] 请求 BT_SECURITY_MEDIUM 以支持 Apple/Windows BLE HOGP 加密配对
        let sec = BtSecurity {
            level: BT_SECURITY_MEDIUM,
            key_size: 0,
        };
        unsafe {
            let _ = setsockopt(
                srv,
                SOL_BLUETOOTH,
                BT_SECURITY,
                &sec as *const BtSecurity as *const u8,
                mem::size_of::<BtSecurity>() as u32,
            );
        }
        let local = SockAddrL2 {
            l2_family: AF_BLUETOOTH as u16,
            l2_psm: 0,
            l2_bdaddr: [0u8; 6],
            l2_cid: ATT_CID.to_le(),
            l2_bdaddr_type: BDADDR_LE_PUBLIC,
        };
        if unsafe {
            bind(
                srv,
                &local as *const SockAddrL2 as *const u8,
                mem::size_of::<SockAddrL2>() as u32,
            )
        } < 0
        {
            let e = format!("绑定 L2CAP ATT CID=4 失败: {}", std::io::Error::last_os_error());
            unsafe { close(srv) };
            return Err(e);
        }
        if unsafe { listen(srv, 1) } < 0 {
            let e = format!("监听 L2CAP ATT 失败: {}", std::io::Error::last_os_error());
            unsafe { close(srv) };
            return Err(e);
        }

        loop {
            let mut peer = SockAddrL2::default();
            let mut peer_len = mem::size_of::<SockAddrL2>() as u32;
            let cli = unsafe {
                accept(
                    srv,
                    &mut peer as *mut SockAddrL2 as *mut u8,
                    &mut peer_len,
                )
            };
            if cli < 0 {
                let err = std::io::Error::last_os_error();
                unsafe { close(srv) };
                return Err(format!("accept L2CAP ATT 失败: {err}"));
            }

            let peer_str = format!(
                "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                peer.l2_bdaddr[5],
                peer.l2_bdaddr[4],
                peer.l2_bdaddr[3],
                peer.l2_bdaddr[2],
                peer.l2_bdaddr[1],
                peer.l2_bdaddr[0]
            );
            if let Ok(mut g) = mgr.inner.lock() {
                g.gatt.reset_connection();
                g.connected = true;
                g.peer_addr = peer_str;
                g.pending_notifies.clear();
            }

            // 非阻塞双向轮询：MSG_DONTWAIT 收 ATT 请求 + 发 HOGP 键鼠/配网 IP 通知
            let mut buf = [0u8; 256];
            loop {
                let n = unsafe { recv(cli, buf.as_mut_ptr(), buf.len(), MSG_DONTWAIT) };
                if n > 0 {
                    if let Some(rsp) = mgr.handle_att_pdu_bytes(&buf[..n as usize]) {
                        let wn = unsafe { send(cli, rsp.as_ptr(), rsp.len(), 0) };
                        if wn < 0 {
                            break;
                        }
                    }
                } else if n == 0 {
                    break;
                } else {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::WouldBlock {
                        break;
                    }
                }

                // 排空待发 Notification（HOGP 键盘/鼠标报文与 Wi-Fi 状态更新）
                let notifies: Vec<Vec<u8>> = {
                    if let Ok(mut g) = mgr.inner.lock() {
                        let mut out = Vec::new();
                        while let Some((h, payload)) = g.pending_notifies.pop_front() {
                            out.push(g.gatt.build_notification(h, &payload));
                        }
                        out
                    } else {
                        Vec::new()
                    }
                };
                let mut broken = false;
                for pdu in notifies {
                    if unsafe { send(cli, pdu.as_ptr(), pdu.len(), 0) } < 0 {
                        broken = true;
                        break;
                    }
                }
                if broken {
                    break;
                }
                thread::sleep(Duration::from_millis(4));
            }

            unsafe { close(cli) };
            // [FW-P0-3 FIXED] 断开后重置 MTU/CCCD 并自动重新开启 LE 广播，防止蓝牙永久隐身！
            let want_adv = if let Ok(mut g) = mgr.inner.lock() {
                g.connected = false;
                g.peer_addr.clear();
                g.pending_notifies.clear();
                g.gatt.reset_connection();
                g.advertising
            } else {
                false
            };
            if want_adv {
                let adv = super::build_ble_advertising_data(&mgr.device_name);
                let _ = configure_le_advertising(dev_id, &adv, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ble_advertising_packet_within_31_bytes_and_contains_both_uuids() {
        let adv = build_ble_advertising_data("Luckfox-KVM");
        assert!(adv.len() <= 31, "BLE ADV exceeded 31 bytes: {}", adv.len());
        // 包含 HID 0x1812 与 Wi-Fi Prov 0xFFF0
        assert!(adv.windows(2).any(|w| w == [0x12, 0x18]));
        assert!(adv.windows(2).any(|w| w == [0xF0, 0xFF]));
        assert!(adv.windows(11).any(|w| w == b"Luckfox-KVM"));
    }

    #[test]
    fn test_ble_gatt_discovery_hogp_and_wifi_provisioning_roundtrip() {
        let tmp_wpa = std::env::temp_dir().join(format!(
            "luckfox_kvm_test_wpa_{}.conf",
            std::process::id()
        ));
        let mgr = BleManager::new(
            "Luckfox-KVM".to_string(),
            "hci0".to_string(),
            tmp_wpa.clone(),
            "wlan0".to_string(),
            8080,
            true,
        );

        // 1. Exchange MTU Request (client MTU 185)
        let mtu_rsp = mgr
            .handle_att_pdu_bytes(&[ATT_OP_MTU_REQ, 185, 0])
            .expect("MTU rsp");
        assert_eq!(mtu_rsp[0], ATT_OP_MTU_RSP);

        // 2. Discover Primary Services (Read By Group Type 0x2800)
        let disc = mgr
            .handle_att_pdu_bytes(&[ATT_OP_READ_BY_GROUP_REQ, 0x01, 0x00, 0xFF, 0xFF, 0x00, 0x28])
            .expect("service discovery rsp");
        assert_eq!(disc[0], ATT_OP_READ_BY_GROUP_RSP);
        // 确认包含 HID (0x1812) 与 Wi-Fi Provisioning (0xFFF0)
        assert!(disc.windows(2).any(|w| w == [0x12, 0x18]));
        assert!(disc.windows(2).any(|w| w == [0xF0, 0xFF]));

        // 3. Subscribe HOGP Keyboard CCCD + send report
        let mut wr_cccd = vec![ATT_OP_WRITE_REQ];
        wr_cccd.extend_from_slice(&HANDLE_HID_KBD_CCCD.to_le_bytes());
        wr_cccd.extend_from_slice(&[0x01, 0x00]);
        assert_eq!(mgr.handle_att_pdu_bytes(&wr_cccd), Some(vec![ATT_OP_WRITE_RSP]));
        assert!(mgr.status().hogp_subscribed);

        assert_eq!(
            mgr.send_keyboard_report([0x02, 0, 0x04, 0, 0, 0, 0, 0]).unwrap(),
            DeliveryMode::Simulated
        );
        assert_eq!(mgr.status().reports_sent, 1);

        // 4. Write Wi-Fi credentials to 0xFFF1 via BLE ATT Write Request
        let payload = br#"{"ssid":"Cafe5G","psk":"secret1234"}"#;
        let mut wr_wifi = vec![ATT_OP_WRITE_REQ];
        wr_wifi.extend_from_slice(&HANDLE_WIFI_CFG_VAL.to_le_bytes());
        wr_wifi.extend_from_slice(payload);
        let gpio = tmp_wpa.with_extension("gpio");
        let guard = Arc::new(crate::system::ReadOnlyGuard::new(Some(gpio.clone()), true));
        mgr.bind_guard(guard.clone());
        let denied = GattServer::err_rsp(ATT_OP_WRITE_REQ, HANDLE_WIFI_CFG_VAL, ATT_ERR_WRITE_NOT_PERMITTED);
        fs::write(&gpio, "0").unwrap();
        assert_eq!(mgr.handle_att_pdu_bytes(&wr_wifi), Some(denied.clone()));
        fs::remove_file(&gpio).unwrap();
        assert_eq!(mgr.handle_att_pdu_bytes(&wr_wifi), Some(denied.clone()));
        fs::write(&gpio, "1").unwrap();
        guard.set_software_lock(true);
        assert_eq!(mgr.handle_att_pdu_bytes(&wr_wifi), Some(denied));
        assert!(!tmp_wpa.exists());
        guard.set_software_lock(false);
        assert_eq!(mgr.handle_att_pdu_bytes(&wr_wifi), Some(vec![ATT_OP_WRITE_RSP]));

        let conf = fs::read_to_string(&tmp_wpa).expect("wpa conf written");
        assert!(conf.contains("ssid=\"Cafe5G\""));
        assert!(conf.contains("psk=\"secret1234\""));
        fs::remove_file(gpio).unwrap();
        let _ = fs::remove_file(&tmp_wpa);

        // 5. Read back 0xFFF2 Wi-Fi Status via ATT Read Request
        let mut rd_st = vec![ATT_OP_READ_REQ];
        rd_st.extend_from_slice(&HANDLE_WIFI_STATUS_VAL.to_le_bytes());
        let st_rsp = mgr.handle_att_pdu_bytes(&rd_st).expect("read status");
        assert_eq!(st_rsp[0], ATT_OP_READ_RSP);
        let st_str = std::str::from_utf8(&st_rsp[1..]).unwrap();
        assert!(st_str.contains("\"ssid\":\"Cafe5G\""));
    }

    #[test]
    fn test_wifi_credential_injection_rejection() {
        assert!(validate_wifi_credentials("HomeWiFi_5G", "password123").is_ok());
        assert!(validate_wifi_credentials("OpenGuest", "").is_ok());
        assert!(validate_wifi_credentials("Bad\"Quote", "password123").is_err());
        assert!(validate_wifi_credentials("Bad\nInject", "password123").is_err());
        assert!(validate_wifi_credentials("ShortPass", "12345").is_err());
        // Non-ASCII PSK rejected for WPA2-PSK compatibility
        assert!(validate_wifi_credentials("HomeWiFi", "中文密码1234").is_err());
    }

    #[test]
    fn test_ble_gatt_reset_connection_clears_cccd_and_mtu() {
        let mut gatt = GattServer::new("Luckfox-KVM", "{}");
        gatt.mtu = 185;
        gatt.kbd_cccd = 1;
        gatt.rel_cccd = 1;
        gatt.abs_cccd = 1;
        gatt.wifi_status_cccd = 1;
        gatt.reset_connection();
        assert_eq!(gatt.mtu, 23);
        assert_eq!(gatt.kbd_cccd, 0);
        assert_eq!(gatt.rel_cccd, 0);
        assert_eq!(gatt.abs_cccd, 0);
        assert_eq!(gatt.wifi_status_cccd, 0);
    }
}
