//! 多系统自适应自定义宏面板（Stream Deck）与目标主机 OS 自动识别模块
//!
//! - 内置 macOS / Windows / Linux 三套独立高频宏方案，并可在网页分别增删改
//! - 自动识别目标主机系统（优先级：手动锁定 > 画面 OCR 特征 > USB RNDIS 对端 TTL > 本机 ADB 桌面提示 > 默认回退）
//! - 向后兼容 v1 纯数组 `deck.json` 与 `/api/deck` 旧接口，原子写盘到 `/userdata/kvm/deck.json`

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use crate::json::{escape_json_str, parse_json, JsonValue};

pub const MAX_DECK_BYTES: usize = 64 * 1024;
pub const MAX_DECK_PADS: usize = 36;

/// 目标主机操作系统类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Mac,
    Win,
    Linux,
}

impl TargetOs {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mac" | "macos" | "darwin" | "osx" => Some(Self::Mac),
            "win" | "windows" | "win32" | "win64" => Some(Self::Win),
            "linux" | "ubuntu" | "debian" | "fedora" | "arch" => Some(Self::Linux),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Win => "win",
            Self::Linux => "linux",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Mac => "macOS",
            Self::Win => "Windows",
            Self::Linux => "Linux",
        }
    }

    pub fn default_deck_json(&self) -> &'static str {
        match self {
            Self::Mac => DEFAULT_MAC_DECK_JSON,
            Self::Win => DEFAULT_WIN_DECK_JSON,
            Self::Linux => DEFAULT_LINUX_DECK_JSON,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsMode {
    Auto,
    Manual,
}

impl OsMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OsSnapshot {
    pub os: TargetOs,
    pub mode: OsMode,
    pub source: String,
    pub detail: String,
}

/// 兼容导出：默认 macOS 宏方案
pub const DEFAULT_DECK_JSON: &str = DEFAULT_MAC_DECK_JSON;

/// macOS 高频默认 8 键
pub const DEFAULT_MAC_DECK_JSON: &str = r#"[
  {"id":"spotlight","title":"聚焦搜索","subtitle":"⌘Space","color":"blue","steps":[{"op":"key","preset":"cmd_space"}]},
  {"id":"terminal","title":"打开终端","subtitle":"搜索并启动 Terminal","color":"green","steps":[{"op":"key","preset":"cmd_space"},{"op":"sleep","ms":550},{"op":"type","text":"terminal","delay_ms":65},{"op":"sleep","ms":350},{"op":"key","preset":"enter"}]},
  {"id":"screenshot","title":"区域截图","subtitle":"⇧⌘4","color":"violet","steps":[{"op":"key","code":"Digit4","modifiers":["meta","shift"]}]},
  {"id":"lock","title":"一键锁屏","subtitle":"⌃⌘Q","color":"rose","steps":[{"op":"key","preset":"cmd_lock"}]},
  {"id":"switch_app","title":"切换应用","subtitle":"⌘Tab","color":"amber","steps":[{"op":"key","preset":"cmd_tab"}]},
  {"id":"copy","title":"复制","subtitle":"⌘C","color":"slate","steps":[{"op":"key","preset":"cmd_c"}]},
  {"id":"paste","title":"粘贴","subtitle":"⌘V","color":"slate","steps":[{"op":"key","preset":"cmd_v"}]},
  {"id":"release","title":"防卡键复位","subtitle":"释放全部键鼠","color":"slate","steps":[{"op":"release"}]}
]"#;

/// Windows 高频默认 8 键
pub const DEFAULT_WIN_DECK_JSON: &str = r#"[
  {"id":"desktop","title":"显示桌面","subtitle":"Win+D","color":"blue","steps":[{"op":"key","preset":"win_d"}]},
  {"id":"terminal","title":"打开终端","subtitle":"Win+R 启动 CMD","color":"green","steps":[{"op":"key","preset":"win_r"},{"op":"sleep","ms":450},{"op":"type","text":"cmd","delay_ms":55},{"op":"sleep","ms":200},{"op":"key","preset":"enter"}]},
  {"id":"taskmgr","title":"任务管理器","subtitle":"Ctrl+Shift+Esc","color":"amber","steps":[{"op":"key","preset":"ctrl_shift_esc"}]},
  {"id":"screenshot","title":"区域截图","subtitle":"Win+Shift+S","color":"violet","steps":[{"op":"key","preset":"win_shift_s"}]},
  {"id":"lock","title":"一键锁屏","subtitle":"Win+L","color":"rose","steps":[{"op":"key","preset":"win_l"}]},
  {"id":"cad","title":"安全选项","subtitle":"Ctrl+Alt+Del","color":"rose","steps":[{"op":"key","preset":"ctrl_alt_del"}]},
  {"id":"copy","title":"复制","subtitle":"Ctrl+C","color":"slate","steps":[{"op":"key","preset":"ctrl_c"}]},
  {"id":"paste","title":"粘贴","subtitle":"Ctrl+V","color":"slate","steps":[{"op":"key","preset":"ctrl_v"}]}
]"#;

/// Linux 桌面高频默认 8 键
pub const DEFAULT_LINUX_DECK_JSON: &str = r#"[
  {"id":"terminal","title":"打开终端","subtitle":"Ctrl+Alt+T","color":"green","steps":[{"op":"key","preset":"ctrl_alt_t"}]},
  {"id":"launcher","title":"应用概览","subtitle":"Super 键","color":"blue","steps":[{"op":"key","preset":"super"}]},
  {"id":"switch_app","title":"切换窗口","subtitle":"Alt+Tab","color":"amber","steps":[{"op":"key","preset":"alt_tab"}]},
  {"id":"close_win","title":"关闭窗口","subtitle":"Alt+F4","color":"rose","steps":[{"op":"key","preset":"alt_f4"}]},
  {"id":"term_copy","title":"终端复制","subtitle":"Ctrl+Shift+C","color":"violet","steps":[{"op":"key","preset":"ctrl_shift_c"}]},
  {"id":"term_paste","title":"终端粘贴","subtitle":"Ctrl+Shift+V","color":"slate","steps":[{"op":"key","preset":"ctrl_shift_v"}]},
  {"id":"lock","title":"一键锁屏","subtitle":"Super+L","color":"rose","steps":[{"op":"key","preset":"win_l"}]},
  {"id":"release","title":"防卡键复位","subtitle":"释放全部键鼠","color":"slate","steps":[{"op":"release"}]}
]"#;

struct DeckInner {
    mac_json: String,
    win_json: String,
    linux_json: String,
    os_mode: OsMode,
    active_os: TargetOs,
    detect_source: String,
    detect_detail: String,
}

impl DeckInner {
    fn profile_json(&self, os: TargetOs) -> &str {
        match os {
            TargetOs::Mac => &self.mac_json,
            TargetOs::Win => &self.win_json,
            TargetOs::Linux => &self.linux_json,
        }
    }

    fn set_profile_json(&mut self, os: TargetOs, json: String) {
        match os {
            TargetOs::Mac => self.mac_json = json,
            TargetOs::Win => self.win_json = json,
            TargetOs::Linux => self.linux_json = json,
        }
    }

    fn serialize_bundle(&self) -> String {
        format!(
            r#"{{"version":2,"os_mode":"{}","active_os":"{}","profiles":{{"mac":{},"win":{},"linux":{}}}}}"#,
            self.os_mode.as_str(),
            self.active_os.as_str(),
            self.mac_json,
            self.win_json,
            self.linux_json
        )
    }

    fn os_snapshot(&self) -> OsSnapshot {
        OsSnapshot {
            os: self.active_os,
            mode: self.os_mode,
            source: self.detect_source.clone(),
            detail: self.detect_detail.clone(),
        }
    }
}

pub struct DeckStore {
    file_path: PathBuf,
    inner: Mutex<DeckInner>,
}

impl DeckStore {
    pub fn new(file_path: PathBuf) -> Self {
        let mut inner = DeckInner {
            mac_json: DEFAULT_MAC_DECK_JSON.to_string(),
            win_json: DEFAULT_WIN_DECK_JSON.to_string(),
            linux_json: DEFAULT_LINUX_DECK_JSON.to_string(),
            os_mode: OsMode::Auto,
            active_os: TargetOs::Mac,
            detect_source: "default".to_string(),
            detect_detail: "自动模式待识别（连接本机 ADB / USB RNDIS 或画面 OCR 后自动切换）".to_string(),
        };

        if let Ok(raw) = fs::read_to_string(&file_path) {
            let _ = load_deck_into_inner(&raw, &mut inner);
        }

        Self {
            file_path,
            inner: Mutex::new(inner),
        }
    }

    pub fn path(&self) -> &Path {
        &self.file_path
    }

    pub fn os_snapshot(&self) -> OsSnapshot {
        self.inner
            .lock()
            .map(|g| g.os_snapshot())
            .unwrap_or_else(|_| OsSnapshot {
                os: TargetOs::Mac,
                mode: OsMode::Auto,
                source: "default".to_string(),
                detail: String::new(),
            })
    }

    pub fn os_status_json(&self) -> String {
        let s = self.os_snapshot();
        format!(
            r#"{{"os":"{}","label":"{}","mode":"{}","source":"{}","detail":"{}"}}"#,
            s.os.as_str(),
            s.os.label(),
            s.mode.as_str(),
            escape_json_str(&s.source),
            escape_json_str(&s.detail)
        )
    }

    /// 手动切换目标系统并持久化
    pub fn set_manual_os(&self, os: TargetOs) -> Result<OsSnapshot, String> {
        let (bundle, snap) = {
            let mut g = self.inner.lock().map_err(|_| "宏面板锁异常".to_string())?;
            g.os_mode = OsMode::Manual;
            g.active_os = os;
            g.detect_source = "manual".to_string();
            g.detect_detail = format!("已手动锁定目标系统为 {}", os.label());
            (g.serialize_bundle(), g.os_snapshot())
        };
        self.write_disk(&bundle);
        Ok(snap)
    }

    /// 切回自动识别模式，并立即探测一次 USB RNDIS 特征
    pub fn set_auto_mode(&self) -> Result<OsSnapshot, String> {
        let probed = probe_usb_rndis_os();
        let (bundle, snap) = {
            let mut g = self.inner.lock().map_err(|_| "宏面板锁异常".to_string())?;
            g.os_mode = OsMode::Auto;
            if let Some((os, src, detail)) = probed {
                g.active_os = os;
                g.detect_source = src;
                g.detect_detail = detail;
            } else if g.detect_source == "manual" {
                g.detect_source = "auto".to_string();
                g.detect_detail = format!("自动识别模式（当前沿用 {}）", g.active_os.label());
            }
            (g.serialize_bundle(), g.os_snapshot())
        };
        self.write_disk(&bundle);
        Ok(snap)
    }

    /// 仅在 Auto 模式下接收识别信号（例如本机 ADB 环回浏览器提示、画面 OCR、USB RNDIS TTL）
    pub fn apply_auto_signal(&self, os: TargetOs, source: &str, detail: &str) -> OsSnapshot {
        let Ok(mut g) = self.inner.lock() else {
            return self.os_snapshot();
        };
        if g.os_mode == OsMode::Auto {
            g.active_os = os;
            g.detect_source = source.to_string();
            g.detect_detail = detail.to_string();
        }
        g.os_snapshot()
    }

    /// 后台定时或手动探测 USB RNDIS 对端系统（Windows TTL=128 vs Linux TTL=64）
    pub fn refresh_usb_os_probe(&self) -> Option<OsSnapshot> {
        let is_auto = self
            .inner
            .lock()
            .map(|g| g.os_mode == OsMode::Auto)
            .unwrap_or(false);
        if !is_auto {
            return None;
        }
        let (os, src, detail) = probe_usb_rndis_os()?;
        Some(self.apply_auto_signal(os, &src, &detail))
    }

    /// 当画面 OCR 提取出文字时自动判别目标系统（仅 Auto 模式生效）
    pub fn ingest_ocr_text(&self, ocr_text: &str) -> Option<TargetOs> {
        let detected = detect_os_from_ocr_text(ocr_text)?;
        self.apply_auto_signal(
            detected,
            "ocr",
            &format!("通过屏幕 OCR 特征识别为 {}", detected.label()),
        );
        Some(detected)
    }

    /// 返回当前生效目标系统的宏数组 JSON（向后兼容旧版 `/api/deck`）
    pub fn get_json(&self) -> String {
        self.get_json_for_os(None)
    }

    pub fn get_json_for_os(&self, os: Option<TargetOs>) -> String {
        self.inner
            .lock()
            .map(|g| {
                let target = os.unwrap_or(g.active_os);
                g.profile_json(target).to_string()
            })
            .unwrap_or_else(|_| DEFAULT_MAC_DECK_JSON.to_string())
    }

    /// 导出完整 v2 多系统配置包（供板端备份恢复使用）
    pub fn export_bundle_json(&self) -> String {
        self.inner
            .lock()
            .map(|g| g.serialize_bundle())
            .unwrap_or_else(|_| DEFAULT_MAC_DECK_JSON.to_string())
    }

    /// 导入备份包（兼容 v1 纯数组和 v2 多系统包）
    pub fn import_bundle_json(&self, raw: &str) -> Result<usize, String> {
        if raw.len() > MAX_DECK_BYTES * 3 {
            return Err("宏面板备份数据超过上限".to_string());
        }
        let (bundle, count) = {
            let mut g = self.inner.lock().map_err(|_| "宏面板锁异常".to_string())?;
            let count = load_deck_into_inner(raw, &mut g)?;
            (g.serialize_bundle(), count)
        };
        self.write_disk(&bundle);
        Ok(count)
    }

    /// 校验并保存指定系统（默认当前生效系统）的宏数组 JSON
    pub fn save_json(&self, new_json: &str) -> Result<usize, String> {
        self.save_json_for_os(None, new_json)
    }

    pub fn save_json_for_os(&self, os: Option<TargetOs>, new_json: &str) -> Result<usize, String> {
        let count = validate_deck_json(new_json)?;
        let bundle = {
            let mut g = self.inner.lock().map_err(|_| "宏面板锁异常".to_string())?;
            let target = os.unwrap_or(g.active_os);
            g.set_profile_json(target, new_json.to_string());
            g.serialize_bundle()
        };
        self.write_disk(&bundle);
        Ok(count)
    }

    pub fn reset_default(&self) -> Result<usize, String> {
        self.reset_default_for_os(None)
    }

    pub fn reset_default_for_os(&self, os: Option<TargetOs>) -> Result<usize, String> {
        let target = os.unwrap_or_else(|| self.os_snapshot().os);
        self.save_json_for_os(Some(target), target.default_deck_json())
    }

    /// 按按钮 id 查找对应的宏步骤列表（优先当前/指定系统，未命中则回退搜索其他系统以兼容 MCP 旧调用）
    pub fn find_pad_steps(&self, pad_id: &str) -> Result<(String, Vec<JsonValue>), String> {
        self.find_pad_steps_for_os(None, pad_id)
    }

    pub fn find_pad_steps_for_os(
        &self,
        os: Option<TargetOs>,
        pad_id: &str,
    ) -> Result<(String, Vec<JsonValue>), String> {
        let ordered_jsons = {
            let g = self.inner.lock().map_err(|_| "宏面板锁异常".to_string())?;
            let primary = os.unwrap_or(g.active_os);
            let mut list = vec![g.profile_json(primary).to_string()];
            for other in [TargetOs::Mac, TargetOs::Win, TargetOs::Linux] {
                if other != primary {
                    list.push(g.profile_json(other).to_string());
                }
            }
            list
        };

        for json_text in ordered_jsons {
            if let Ok(parsed) = parse_json(&json_text) {
                if let Some(arr) = parsed.as_array() {
                    for item in arr {
                        if item.get("id").and_then(|v| v.as_str()) == Some(pad_id) {
                            let title = item
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or(pad_id)
                                .to_string();
                            let steps = item
                                .get("steps")
                                .and_then(|v| v.as_array())
                                .ok_or_else(|| format!("按钮 '{title}' 缺少 steps 数组"))?
                                .to_vec();
                            return Ok((title, steps));
                        }
                    }
                }
            }
        }
        Err(format!("未找到宏按钮 id='{pad_id}'"))
    }

    fn write_disk(&self, content: &str) {
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let tmp_path = self.file_path.with_extension("json.tmp");
        if fs::write(&tmp_path, content).is_ok() {
            let _ = fs::rename(&tmp_path, &self.file_path);
        } else {
            let _ = fs::write(&self.file_path, content);
        }
    }
}

fn load_deck_into_inner(raw: &str, inner: &mut DeckInner) -> Result<usize, String> {
    let parsed = parse_json(raw)?;
    if parsed.as_array().is_some() {
        // v1 旧格式：纯数组，视作 mac 方案并保留 win/linux 默认
        let count = validate_deck_json(raw)?;
        inner.mac_json = raw.to_string();
        return Ok(count);
    }
    if let Some(profiles) = parsed.get("profiles") {
        let mut total = 0usize;
        if let Some(mac_v) = profiles.get("mac") {
            let s = mac_v.to_json_string();
            total += validate_deck_json(&s)?;
            inner.mac_json = s;
        }
        if let Some(win_v) = profiles.get("win") {
            let s = win_v.to_json_string();
            total += validate_deck_json(&s)?;
            inner.win_json = s;
        }
        if let Some(lin_v) = profiles.get("linux") {
            let s = lin_v.to_json_string();
            total += validate_deck_json(&s)?;
            inner.linux_json = s;
        }
        if let Some(mode_s) = parsed.get("os_mode").and_then(|v| v.as_str()) {
            inner.os_mode = if mode_s == "manual" {
                OsMode::Manual
            } else {
                OsMode::Auto
            };
        }
        if let Some(os) = parsed
            .get("active_os")
            .and_then(|v| v.as_str())
            .and_then(TargetOs::parse)
        {
            inner.active_os = os;
            if inner.os_mode == OsMode::Manual {
                inner.detect_source = "manual".to_string();
                inner.detect_detail = format!("已手动锁定目标系统为 {}", os.label());
            }
        }
        return Ok(total);
    }
    Err("宏面板 JSON 格式无效".to_string())
}

/// 根据屏幕 OCR 文本特征识别目标主机系统
pub fn detect_os_from_ocr_text(text: &str) -> Option<TargetOs> {
    let lower = text.to_ascii_lowercase();
    let mut mac_score = 0u32;
    let mut win_score = 0u32;
    let mut linux_score = 0u32;

    for kw in [
        "finder",
        "访达",
        "聚焦搜索",
        "spotlight",
        "safari",
        "macos",
        "系统设置",
        "启动台",
        "访达偏好",
    ] {
        if lower.contains(kw) {
            mac_score += 2;
        }
    }
    for kw in [
        "powershell",
        "此电脑",
        "任务管理器",
        "recycle bin",
        "回收站",
        "windows",
        "c:\\users",
        "cmd.exe",
        "控制面板",
    ] {
        if lower.contains(kw) {
            win_score += 2;
        }
    }
    for kw in [
        "ubuntu",
        "debian",
        "fedora",
        "arch linux",
        "gnome",
        "kde plasma",
        "activities",
        "systemctl",
        "/home/",
    ] {
        if lower.contains(kw) {
            linux_score += 2;
        }
    }

    let max_score = mac_score.max(win_score).max(linux_score);
    if max_score < 2 {
        return None;
    }
    if mac_score == max_score && mac_score > win_score && mac_score > linux_score {
        Some(TargetOs::Mac)
    } else if win_score == max_score && win_score > mac_score && win_score > linux_score {
        Some(TargetOs::Win)
    } else if linux_score == max_score && linux_score > mac_score && linux_score > win_score {
        Some(TargetOs::Linux)
    } else {
        None
    }
}

/// 探测 USB RNDIS (`usb0`) 对端主机系统特征（Windows 默认 TTL=128，Linux 默认 TTL=64）
pub fn probe_usb_rndis_os() -> Option<(TargetOs, String, String)> {
    let arp = fs::read_to_string("/proc/net/arp").ok()?;
    let mut peer_ip: Option<String> = None;
    for line in arp.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6 && cols[5] == "usb0" && cols[2] != "0x0" {
            peer_ip = Some(cols[0].to_string());
            break;
        }
    }
    let ip = peer_ip?;
    let out = Command::new("ping")
        .args(["-c", "1", "-W", "1", &ip])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let ttl = parse_ping_ttl(&stdout)?;
    if ttl > 64 && ttl <= 128 {
        Some((
            TargetOs::Win,
            "usb-rndis".to_string(),
            format!("USB RNDIS 网卡 ({ip}) 探测 TTL={ttl}，自动识别为 Windows"),
        ))
    } else if ttl <= 64 {
        Some((
            TargetOs::Linux,
            "usb-rndis".to_string(),
            format!("USB RNDIS 网卡 ({ip}) 探测 TTL={ttl}，自动识别为 Linux"),
        ))
    } else {
        None
    }
}

pub fn parse_ping_ttl(stdout: &str) -> Option<u32> {
    let lower = stdout.to_ascii_lowercase();
    let pos = lower.find("ttl=")?;
    let digits: String = lower[pos + 4..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

pub fn validate_deck_json(input: &str) -> Result<usize, String> {
    if input.len() > MAX_DECK_BYTES {
        return Err(format!("宏面板数据超过上限 ({MAX_DECK_BYTES} 字节)"));
    }
    let val = parse_json(input)?;
    let arr = val
        .as_array()
        .ok_or_else(|| "宏面板 JSON 根节点必须是数组".to_string())?;
    if arr.len() > MAX_DECK_PADS {
        return Err(format!("宏按钮数量不能超过 {MAX_DECK_PADS} 个"));
    }
    for (idx, item) in arr.iter().enumerate() {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let steps = item.get("steps").and_then(|v| v.as_array());
        if id.is_empty() || title.is_empty() {
            return Err(format!("第 {} 个按钮缺少 id 或 title", idx + 1));
        }
        let Some(steps_arr) = steps else {
            return Err(format!("按钮 '{title}' 缺少 steps 数组"));
        };
        if steps_arr.is_empty() {
            return Err(format!("按钮 '{title}' 至少需要 1 个步骤"));
        }
    }
    Ok(arr.len())
}
