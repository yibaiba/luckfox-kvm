//! 板端系统与外设控制模块：
//! 1. Wake-on-LAN (WoL) 102 字节 UDP 魔法包
//! 2. 板端健康监控（/proc/meminfo 剩余内存 & thermal_zone0 CPU 温度）
//! 3. 硬件/软件只读开关（对接文档 3.5 节预留的 3.3V 只读 GPIO）
//! 4. ATX 远程电源/重启控制（对接 3.3V GPIO + PC817 光耦，带防并发锁）
//! 5. Virtual Media 虚拟光驱（挂载背面 TF 卡槽中的 ISO 到 ConfigFS mass_storage）

use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// 解析 MAC 地址（支持 `AA:BB:CC:DD:EE:FF` 或 `AA-BB-CC-DD-EE-FF`）
pub fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let cleaned = mac.trim();
    let sep = if cleaned.contains(':') {
        ':'
    } else if cleaned.contains('-') {
        '-'
    } else {
        return Err("MAC 地址格式错误，示例: AA:BB:CC:DD:EE:FF".to_string());
    };

    let parts: Vec<&str> = cleaned.split(sep).collect();
    if parts.len() != 6 {
        return Err("MAC 地址必须包含 6 组十六进制字节".to_string());
    }

    let mut bytes = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        if part.len() != 2 {
            return Err(format!("无效的 MAC 字节段: '{part}'"));
        }
        bytes[i] =
            u8::from_str_radix(part, 16).map_err(|_| format!("无效的十六进制字节: '{part}'"))?;
    }
    Ok(bytes)
}

/// 构造标准 102 字节 Wake-on-LAN 魔法包：`6×0xFF + 16×MAC`
pub fn build_wol_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut pkt = [0u8; 102];
    pkt[..6].fill(0xFF);
    for i in 0..16 {
        let offset = 6 + i * 6;
        pkt[offset..offset + 6].copy_from_slice(&mac);
    }
    pkt
}

/// 发送 Wake-on-LAN 魔法包（默认广播地址 `255.255.255.255:9`）
pub fn send_wol(mac_str: &str, broadcast_addr: &str) -> Result<String, String> {
    let mac = parse_mac(mac_str)?;
    let pkt = build_wol_packet(mac);
    let target = if broadcast_addr.trim().is_empty() {
        "255.255.255.255:9"
    } else {
        broadcast_addr.trim()
    };

    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("创建 UDP 套接字失败: {e}"))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("开启 UDP 广播失败: {e}"))?;
    sock.send_to(&pkt, target)
        .map_err(|e| format!("发送 WoL 魔法包至 {target} 失败: {e}"))?;

    Ok(format!(
        "已向 {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} 发送 WoL 唤醒包 ({})",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], target
    ))
}

/// 板端内存与温度监控（Luckfox Pico Mini B 仅 64MB RAM，实时盯防 OOM）
#[derive(Debug, Clone, Default)]
pub struct SystemMetrics {
    pub mem_total_kb: Option<u64>,
    pub mem_avail_kb: Option<u64>,
    pub cpu_temp_c: Option<f32>,
}

pub fn read_system_metrics() -> SystemMetrics {
    let mut metrics = SystemMetrics::default();

    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        let mut total = None;
        let mut avail = None;
        let mut free = None;
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total = parse_first_u64(rest);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail = parse_first_u64(rest);
            } else if let Some(rest) = line.strip_prefix("MemFree:") {
                free = parse_first_u64(rest);
            }
        }
        metrics.mem_total_kb = total;
        metrics.mem_avail_kb = avail.or(free);
    }

    if let Ok(temp_raw) = fs::read_to_string("/sys/class/thermal/thermal_zone0/temp") {
        if let Ok(milli) = temp_raw.trim().parse::<i32>() {
            metrics.cpu_temp_c = Some(milli as f32 / 1000.0);
        }
    }

    metrics
}

fn parse_first_u64(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.parse::<u64>().ok()
}

/// 软硬件联动只读保护锁（参考项目文档 3.5 节「硬件只读开关 GPIO」）
pub struct ReadOnlyGuard {
    sw_locked: AtomicBool,
    hw_gpio_path: Option<PathBuf>,
    hw_active_low: bool,
    gpio_fault: AtomicBool,
}

impl ReadOnlyGuard {
    pub fn new(hw_gpio_path: Option<PathBuf>, hw_active_low: bool) -> Self {
        Self {
            sw_locked: AtomicBool::new(false),
            hw_gpio_path,
            hw_active_low,
            gpio_fault: AtomicBool::new(false),
        }
    }

    pub fn set_software_lock(&self, locked: bool) {
        self.sw_locked.store(locked, Ordering::Relaxed);
    }

    pub fn software_locked(&self) -> bool {
        self.sw_locked.load(Ordering::Relaxed)
    }

    pub fn try_hardware_locked(&self) -> Result<bool, String> {
        let Some(path) = &self.hw_gpio_path else {
            return Ok(false);
        };
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("只读 GPIO {} 读取失败 {e}", path.display()))?;
        match raw.trim() {
            "0" => Ok(self.hw_active_low),
            "1" => Ok(!self.hw_active_low),
            _ => Err(format!("只读 GPIO {} 电平异常，预期 0 或 1", path.display())),
        }
    }

    pub fn hardware_locked(&self) -> bool {
        let level = self.try_hardware_locked();
        let was_fault = self.gpio_fault.swap(level.is_err(), Ordering::AcqRel);
        match level {
            Ok(locked) => {
                if was_fault {
                    eprintln!("只读 GPIO 已恢复");
                }
                locked
            }
            Err(err) => {
                if !was_fault {
                    eprintln!("{err}，写操作已锁定");
                }
                true
            }
        }
    }

    pub fn gpio_fault(&self) -> bool {
        self.gpio_fault.load(Ordering::Acquire)
    }

    pub fn is_locked(&self) -> bool {
        self.software_locked() || self.hardware_locked()
    }
}

/// ATX 电源/重启 GPIO 远控（通过 PC817 光耦短接主板 PWR_SW / RST_SW）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtxAction {
    PowerShort,
    PowerLong,
    ResetShort,
}

impl AtxAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "power" | "power_short" => Some(Self::PowerShort),
            "power_long" | "force_off" => Some(Self::PowerLong),
            "reset" | "reset_short" => Some(Self::ResetShort),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::PowerShort => "短按电源键 (300ms)",
            Self::PowerLong => "长按电源键强制关机 (5000ms)",
            Self::ResetShort => "短按重启键 (300ms)",
        }
    }

    pub fn pulse_ms(&self) -> u64 {
        match self {
            Self::PowerShort | Self::ResetShort => 300,
            Self::PowerLong => 5000,
        }
    }
}

pub struct AtxController {
    pwr_gpio: Option<PathBuf>,
    rst_gpio: Option<PathBuf>,
    busy: AtomicBool,
}

impl AtxController {
    pub fn new(pwr_gpio: Option<PathBuf>, rst_gpio: Option<PathBuf>) -> Self {
        Self {
            pwr_gpio,
            rst_gpio,
            busy: AtomicBool::new(false),
        }
    }

    pub fn hardware_configured(&self) -> bool {
        self.pwr_gpio.as_ref().is_some_and(|p| p.exists())
            || self.rst_gpio.as_ref().is_some_and(|p| p.exists())
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// 仅在脉冲完整释放后向调用者返回成功。
    pub fn trigger(&self, action: AtxAction) -> Result<String, String> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("ATX 电源动作正在执行中，请等待完成".to_string());
        }

        let result = self.pulse(action);
        self.busy.store(false, Ordering::Release);
        result
    }

    fn pulse(&self, action: AtxAction) -> Result<String, String> {
        use std::io::Write;
        let path = match action {
            AtxAction::PowerShort | AtxAction::PowerLong => self.pwr_gpio.as_ref(),
            AtxAction::ResetShort => self.rst_gpio.as_ref(),
        }
        .ok_or_else(|| format!("未配置 ATX GPIO，无法执行{}", action.label()))?;
        // sysfs 电平文件必须已存在。每次写入都从偏移 0 开始。
        let write_level = |level: u8| {
            fs::OpenOptions::new().write(true).open(path)?.write_all(&[level])
        };
        write_level(b'1').map_err(|e| format!("ATX {} 拉高失败 {e}", path.display()))?;
        thread::sleep(Duration::from_millis(action.pulse_ms()));
        write_level(b'0').map_err(|e| {
            let message = format!("ATX {} 释放失败，可能持续按下，请立即检查 GPIO ({e})", path.display());
            eprintln!("{message}");
            message
        })?;
        Ok(format!("ATX 已释放 {}", action.label()))
    }
}

/// Virtual Media 虚拟光驱管理（配合背面 TF 卡槽挂载 ISO 到 USB ConfigFS mass_storage）
#[derive(Debug, Clone)]
pub struct IsoEntry {
    pub name: String,
    pub size_bytes: u64,
}

pub struct VirtualMediaManager {
    iso_dir: PathBuf,
    lun_file: PathBuf,
    mounted: Mutex<Option<String>>,
}

impl VirtualMediaManager {
    pub fn new(iso_dir: PathBuf, lun_file: PathBuf) -> Self {
        let initial = fs::read_to_string(&lun_file)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            iso_dir,
            lun_file,
            mounted: Mutex::new(initial),
        }
    }

    pub fn hardware_ready(&self) -> bool {
        self.lun_file.exists()
    }

    pub fn iso_dir(&self) -> &Path {
        &self.iso_dir
    }

    pub fn current_mounted(&self) -> Option<String> {
        self.mounted.lock().ok().and_then(|g| g.clone())
    }

    pub fn list_images(&self) -> Vec<IsoEntry> {
        let Ok(entries) = fs::read_dir(&self.iso_dir) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".iso") || lower.ends_with(".img") {
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                items.push(IsoEntry {
                    name: name.to_string(),
                    size_bytes,
                });
            }
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        items
    }

    /// 校验文件名合法性（严防 `../` 路径穿越）并挂载到 `mass_storage.usb0/lun.0/file`
    pub fn mount(&self, filename: &str) -> Result<String, String> {
        let name = filename.trim();
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || name.starts_with('.')
        {
            return Err("非法镜像文件名（禁止路径穿越或隐藏文件）".to_string());
        }
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".iso") && !lower.ends_with(".img") {
            return Err("仅支持挂载 .iso 或 .img 镜像文件".to_string());
        }

        let full_path = self.iso_dir.join(name);
        if !full_path.is_file() {
            return Err(format!("镜像文件不存在: {}", full_path.display()));
        }

        if self.lun_file.exists() {
            // 先清空再写入，符合 Linux ConfigFS mass_storage 切换光盘规范
            let _ = fs::write(&self.lun_file, b"\n");
            fs::write(&self.lun_file, format!("{}\n", full_path.display()))
                .map_err(|e| format!("挂载虚拟光驱失败 ({}): {e}", self.lun_file.display()))?;
            if let Ok(mut g) = self.mounted.lock() {
                *g = Some(name.to_string());
            }
            Ok(format!("已将 {name} 挂载为只读 USB 虚拟光驱 [硬件]"))
        } else {
            if let Ok(mut g) = self.mounted.lock() {
                *g = Some(name.to_string());
            }
            println!(
                "[VirtualMedia 模拟] 挂载 {} -> {}",
                full_path.display(),
                self.lun_file.display()
            );
            Ok(format!("已模拟挂载虚拟光驱: {name} [模拟]"))
        }
    }

    pub fn eject(&self) -> Result<String, String> {
        if self.lun_file.exists() {
            fs::write(&self.lun_file, b"\n")
                .map_err(|e| format!("弹出虚拟光驱失败 ({}): {e}", self.lun_file.display()))?;
        }
        if let Ok(mut g) = self.mounted.lock() {
            *g = None;
        }
        Ok("已弹出虚拟光驱镜像".to_string())
    }
}
