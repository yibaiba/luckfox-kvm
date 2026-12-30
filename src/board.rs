//! 板端设备管理模块（v0.6）：
//! 1. **板端配置持久化** (`/userdata/kvm/settings.json`)：在线修改 `vision_worker` 与 Web/MCP 登录密码并热生效。
//! 2. **板端硬件与存储体检**：实时读取主机名、内核、运行时长、IPv4 网卡列表以及 `/`, `/userdata`, `/mnt/sdcard` 磁盘空间。
//! 3. **运行日志查看**：零 OOM 读取 `/tmp/luckfox-kvm.log` 尾部 N 行。
//! 4. **板端运维动作**：USB HID 句柄软重连、USB Gadget 重置、重启服务、安全重启开发板。
//! 5. **网页 OTA 固件升级**：严格校验 ELF 魔数与 ARM32 架构（防误传非板端文件），原子替换并平滑重启。

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::json::{escape_json_str, parse_json};

pub const MAX_OTA_BYTES: usize = 3 * 1024 * 1024; // 3MB 上限，适配 32.8MB RAM 与 4.5MB /userdata
pub const MIN_OTA_BYTES: usize = 32 * 1024; // 32KB 下限，拦截空文件/误传文本

#[derive(Debug, Clone, Default)]
pub struct BoardSettings {
    pub vision_worker: Option<String>,
    pub auth_user: String,
    pub auth_password: Option<String>,
    pub mcp_profile: String,
    pub video_profile: String,
    pub lan_url: Option<String>,
}

pub struct BoardSettingsStore {
    path: PathBuf,
    inner: Mutex<BoardSettings>,
}

impl BoardSettingsStore {
    /// 加载持久化设置；若 CLI 明确指定了密码或 vision_worker，则 CLI 优先生效
    pub fn load_or_init(
        path: PathBuf,
        cli_user: &str,
        cli_password: Option<&str>,
        cli_vision_worker: Option<&str>,
    ) -> Self {
        let mut settings = BoardSettings {
            vision_worker: None,
            auth_user: cli_user.to_string(),
            auth_password: None,
            mcp_profile: "compact".to_string(),
            video_profile: "720p".to_string(),
            lan_url: None,
        };

        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(val) = parse_json(&raw) {
                if let Some(vw) = val
                    .get("vision_worker")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    settings.vision_worker = Some(vw.to_string());
                }
                if let Some(u) = val
                    .get("auth_user")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    settings.auth_user = u.to_string();
                }
                if let Some(p) = val
                    .get("auth_password")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    settings.auth_password = Some(p.to_string());
                }
                if let Some(mp) = val
                    .get("mcp_profile")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    settings.mcp_profile = mp.to_string();
                }
                if let Some(vp) = val
                    .get("video_profile")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    settings.video_profile = vp.to_string();
                }
                if let Some(lu) = val
                    .get("lan_url")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    settings.lan_url = Some(lu.to_string());
                }
            }
        }

        if let Some(vw) = cli_vision_worker.map(str::trim).filter(|s| !s.is_empty()) {
            settings.vision_worker = Some(vw.to_string());
        }
        if let Some(pw) = cli_password.filter(|s| !s.is_empty()) {
            settings.auth_password = Some(pw.to_string());
        }

        Self {
            path,
            inner: Mutex::new(settings),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn snapshot(&self) -> BoardSettings {
        self.inner
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| BoardSettings {
                vision_worker: None,
                auth_user: "admin".to_string(),
                auth_password: None,
                mcp_profile: "compact".to_string(),
                video_profile: "720p".to_string(),
                lan_url: None,
            })
    }

    pub fn update_vision_worker(&self, url: Option<String>) -> Result<BoardSettings, String> {
        let normalized = url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref u) = normalized {
            if !u.starts_with("http://") {
                return Err("Vision Worker 地址必须以 http:// 开头（例如 http://192.168.1.100:9090）".to_string());
            }
        }
        let next = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "板端设置锁异常".to_string())?;
            g.vision_worker = normalized;
            g.clone()
        };
        self.persist(&next)?;
        Ok(next)
    }

    pub fn update_auth(
        &self,
        user: Option<String>,
        password: Option<String>,
    ) -> Result<BoardSettings, String> {
        let next = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "板端设置锁异常".to_string())?;
            if let Some(u) = user.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                g.auth_user = u;
            }
            g.auth_password = password.filter(|s| !s.is_empty());
            g.clone()
        };
        self.persist(&next)?;
        Ok(next)
    }

    pub fn update_mcp_profile(&self, profile: &str) -> Result<BoardSettings, String> {
        let next = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "板端设置锁异常".to_string())?;
            g.mcp_profile = profile.trim().to_string();
            g.clone()
        };
        self.persist(&next)?;
        Ok(next)
    }

    pub fn update_video_profile(&self, profile: &str) -> Result<BoardSettings, String> {
        let next = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "板端设置锁异常".to_string())?;
            g.video_profile = profile.trim().to_string();
            g.clone()
        };
        self.persist(&next)?;
        Ok(next)
    }

    pub fn update_lan_url(&self, url: Option<String>) -> Result<BoardSettings, String> {
        let normalized = url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref u) = normalized {
            if !u.starts_with("http://") && !u.starts_with("https://") {
                return Err("局域网访问地址必须以 http:// 或 https:// 开头".to_string());
            }
        }
        let next = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "板端设置锁异常".to_string())?;
            g.lan_url = normalized;
            g.clone()
        };
        self.persist(&next)?;
        Ok(next)
    }

    fn persist(&self, s: &BoardSettings) -> Result<(), String> {
        let json = format!(
            r#"{{"vision_worker":"{}","auth_user":"{}","auth_password":"{}","mcp_profile":"{}","video_profile":"{}","lan_url":"{}"}}"#,
            escape_json_str(s.vision_worker.as_deref().unwrap_or("")),
            escape_json_str(&s.auth_user),
            escape_json_str(s.auth_password.as_deref().unwrap_or("")),
            escape_json_str(&s.mcp_profile),
            escape_json_str(&s.video_profile),
            escape_json_str(s.lan_url.as_deref().unwrap_or(""))
        );
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入板端设置失败: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &self.path).map_err(|e| format!("原子保存板端设置失败: {e}"))?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct StorageMount {
    pub mount: String,
    pub used_mb: f64,
    pub avail_mb: f64,
    pub total_mb: f64,
    pub pct: u8,
}

#[derive(Debug, Clone)]
pub struct NetIface {
    pub iface: String,
    pub ip: String,
}

/// 读取板端主机名
pub fn read_hostname() -> String {
    if let Ok(s) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "luckfox".to_string())
}

/// 读取内核版本字符串
pub fn read_kernel_release() -> String {
    if let Ok(s) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// 读取系统运行秒数（Linux `/proc/uptime`，非 Linux 回退服务启动秒数）
pub fn read_os_uptime_secs(fallback: u64) -> u64 {
    if let Ok(raw) = fs::read_to_string("/proc/uptime") {
        if let Some(first) = raw.split_whitespace().next() {
            if let Ok(sec) = first.parse::<f64>() {
                return sec.max(0.0) as u64;
            }
        }
    }
    fallback
}

/// 采集 `/`, `/userdata`, `/mnt/sdcard` 真实分区占用（利用系统 `df -k`，零 libc FFI）
pub fn read_storage_mounts() -> Vec<StorageMount> {
    let candidates = ["/", "/userdata", "/mnt/sdcard"];
    let mut seen_mounts = Vec::new();
    let mut results = Vec::new();

    for path in candidates {
        if !Path::new(path).exists() {
            continue;
        }
        let Ok(out) = Command::new("df").args(["-k", path]).output() else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        // 兼容 BusyBox 换行输出与 GNU/BSD 单行输出：拼接除标题行外的字段
        let tokens: Vec<&str> = text
            .lines()
            .skip(1)
            .flat_map(|l| l.split_whitespace())
            .collect();
        // 标准 POSIX df -k: Filesystem 1K-blocks Used Available Use% Mounted-on (至少 6 列)
        if tokens.len() < 6 {
            continue;
        }
        let mount = tokens.last().copied().unwrap_or(path).to_string();
        if seen_mounts.contains(&mount) {
            continue;
        }
        let total_kb = tokens[1].parse::<u64>().unwrap_or(0);
        let used_kb = tokens[2].parse::<u64>().unwrap_or(0);
        let avail_kb = tokens[3].parse::<u64>().unwrap_or(0);
        if total_kb == 0 {
            continue;
        }
        let pct_raw = tokens[4]
            .trim_end_matches('%')
            .parse::<u8>()
            .unwrap_or_else(|_| ((used_kb * 100) / total_kb).min(100) as u8);
        seen_mounts.push(mount.clone());
        results.push(StorageMount {
            mount,
            used_mb: (used_kb as f64) / 1024.0,
            avail_mb: (avail_kb as f64) / 1024.0,
            total_mb: (total_kb as f64) / 1024.0,
            pct: pct_raw.min(100),
        });
    }

    results
}

/// 采集本机非回环 IPv4 地址列表（兼容 Linux `ip -4 -o addr` 与 BusyBox/macOS `ifconfig`）
pub fn read_ipv4_interfaces() -> Vec<NetIface> {
    if let Ok(out) = Command::new("ip").args(["-4", "-o", "addr", "show"]).output() {
        if out.status.success() {
            let mut list = Vec::new();
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                // 格式: "2: usb0    inet 172.32.0.93/16 brd ..."
                if parts.len() >= 4 {
                    let iface = parts[1].trim_end_matches(':');
                    if iface == "lo" {
                        continue;
                    }
                    if let Some(inet_idx) = parts.iter().position(|&p| p == "inet") {
                        if let Some(cidr) = parts.get(inet_idx + 1) {
                            let ip = cidr.split('/').next().unwrap_or("").to_string();
                            if !ip.is_empty() && ip != "127.0.0.1" {
                                list.push(NetIface {
                                    iface: iface.to_string(),
                                    ip,
                                });
                            }
                        }
                    }
                }
            }
            if !list.is_empty() {
                return list;
            }
        }
    }

    // 回退解析 ifconfig（兼容精简 BusyBox 与 macOS）
    let mut list = Vec::new();
    if let Ok(out) = Command::new("ifconfig").output() {
        if out.status.success() {
            let mut current_iface = String::new();
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if !line.starts_with(' ') && !line.starts_with('\t') && !line.is_empty() {
                    current_iface = line
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(':')
                        .to_string();
                } else if !current_iface.is_empty() && current_iface != "lo" && current_iface != "lo0" {
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("inet addr:") {
                        let ip = rest.split_whitespace().next().unwrap_or("");
                        if !ip.is_empty() && ip != "127.0.0.1" {
                            list.push(NetIface {
                                iface: current_iface.clone(),
                                ip: ip.to_string(),
                            });
                        }
                    } else if let Some(rest) = trimmed.strip_prefix("inet ") {
                        let ip = rest.split_whitespace().next().unwrap_or("");
                        if !ip.is_empty() && ip != "127.0.0.1" {
                            list.push(NetIface {
                                iface: current_iface.clone(),
                                ip: ip.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
    list
}

/// 安全读取日志文件尾部 N 行（最多读取末尾 32KB，避免大日志撑爆 32MB 内存）
pub fn read_log_tail(path: &Path, max_lines: usize) -> String {
    let limit = max_lines.clamp(5, 200);
    let Ok(mut f) = File::open(path) else {
        return format!("（暂无日志文件：{}）", path.display());
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let max_read = 32 * 1024u64;
    if len > max_read {
        let _ = f.seek(SeekFrom::Start(len - max_read));
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return "读取日志文件失败".to_string();
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(limit);
    let tail = lines[start..].join("\n");
    if tail.trim().is_empty() {
        "（日志为空）".to_string()
    } else {
        tail
    }
}

/// 一键收集板端 USB Gadget / HID / 网卡 / dmesg 诊断快照（纯只读，方便手机排障）
pub fn collect_usb_diagnostics(simulated: bool) -> String {
    if simulated {
        return "[USB 诊断 · 模拟模式]\nUDC: configured (mock)\nHID 设备: /dev/hidg0, /dev/hidg1, /dev/hidg2 [模拟]\nUSB 网卡: usb0 172.32.0.93".to_string();
    }
    let script = r#"
echo "=== USB UDC 状态 ==="
for f in /sys/class/udc/*/state; do [ -e "$f" ] && echo "$(basename "$(dirname "$f")"): $(cat "$f")"; done
echo ""
echo "=== ConfigFS 已挂载功能 ==="
ls -l /sys/kernel/config/usb_gadget/rockchip/configs/*/ 2>/dev/null | grep -e '->' || echo "(无)"
echo ""
echo "=== HID / 视频设备节点 ==="
ls -l /dev/hidg* /dev/video* 2>/dev/null || echo "(无)"
echo ""
echo "=== usb0 网卡统计 ==="
ip -s link show usb0 2>/dev/null || ifconfig usb0 2>/dev/null || echo "(无 usb0)"
echo ""
echo "=== 内存与 CMA / NPU 加速节点 ==="
free -m 2>/dev/null || head -n 5 /proc/meminfo
grep -E 'CmaTotal|CmaFree' /proc/meminfo 2>/dev/null || true
ls -l /dev/rknpu /dev/rga /dev/mpi/venc /oem/usr/lib/librknnmrt.so 2>/dev/null || echo "(无 NPU/RGA 节点)"
echo ""
echo "=== 最近 USB / HID 内核日志 (dmesg) ==="
dmesg 2>/dev/null | grep -iE 'dwc|usb|hid|rndis|mass|uvc|gadget' | tail -n 18 || echo "(无权限或无记录)"
"#;
    match Command::new("sh").args(["-c", script]).output() {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() {
                "（未能采集到诊断输出）".to_string()
            } else {
                text
            }
        }
        Err(e) => format!("执行诊断命令失败: {e}"),
    }
}

/// 纯 Rust 探测远端 Vision Worker 的 `GET /health` 接口
pub fn probe_vision_worker(base_url: &str) -> Result<(u128, String), String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| "地址必须以 http:// 开头".to_string())?;
    let (host_port, prefix) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let addr_str = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    let path = format!("{prefix}/health");

    let started = Instant::now();
    let sock_addr = addr_str
        .to_socket_addrs()
        .map_err(|e| format!("无法解析地址 '{addr_str}': {e}"))?
        .next()
        .ok_or_else(|| format!("地址 '{addr_str}' 无有效 IP"))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(4))
        .map_err(|e| format!("连接 {addr_str} 失败: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("发送探测请求失败: {e}"))?;

    let mut raw = Vec::new();
    stream
        .take(16 * 1024)
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取探测响应失败: {e}"))?;
    let elapsed_ms = started.elapsed().as_millis();

    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "对方返回了非标准 HTTP 响应".to_string())?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    let body = String::from_utf8_lossy(&raw[sep + 4..]).trim().to_string();
    if status != 200 {
        return Err(format!("Vision Worker 返回 HTTP {status}: {body}"));
    }
    Ok((elapsed_ms, body))
}

/// 校验 OTA 上传的二进制文件是否为合法 ELF（在 ARM32 Linux 板端额外校验 32-bit ARM 架构）
pub fn validate_ota_firmware(bytes: &[u8], require_arm32: bool) -> Result<(), String> {
    if bytes.len() < MIN_OTA_BYTES {
        return Err(format!(
            "固件体积过小 ({} 字节)，至少需要 {} KB，已拒绝写入",
            bytes.len(),
            MIN_OTA_BYTES / 1024
        ));
    }
    if bytes.len() > MAX_OTA_BYTES {
        return Err(format!(
            "固件体积超过上限 ({} MB)",
            MAX_OTA_BYTES / (1024 * 1024)
        ));
    }
    if bytes.len() < 20 || &bytes[0..4] != b"\x7FELF" {
        return Err("文件格式非法：不是 Linux ELF 可执行文件（请上传交叉编译后的 ARMv7 luckfox-kvm 二进制）".to_string());
    }
    if require_arm32 {
        // e_ident[4] == 1 (ELFCLASS32), e_machine == 40 (EM_ARM, little-endian 0x28 0x00)
        let is_32bit = bytes[4] == 1;
        let is_little_endian = bytes[5] == 1;
        let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
        if !is_32bit || !is_little_endian || e_machine != 40 {
            return Err(format!(
                "架构不匹配：需要 ARMv7 32-bit 小端 ELF (EM_ARM=40)，但上传文件为 class={}, machine={}；已拦截防变砖！",
                bytes[4], e_machine
            ));
        }
    }
    Ok(())
}

/// 执行原子 OTA 替换（在 mock 模式下写入安全临时文件而不覆盖真实二进制）
pub fn apply_ota_firmware(bytes: &[u8], simulated: bool) -> Result<String, String> {
    let require_arm32 = cfg!(all(target_os = "linux", target_arch = "arm")) && !simulated;
    validate_ota_firmware(bytes, require_arm32)?;

    if simulated {
        let staging = std::env::temp_dir().join("luckfox_kvm_ota_sim.bin");
        fs::write(&staging, bytes).map_err(|e| format!("模拟 OTA 写入失败: {e}"))?;
        let _ = fs::remove_file(&staging);
        return Ok(format!(
            "[模拟 OTA] 已校验 ELF 固件 ({} KB)，模拟模式下不替换当前进程",
            bytes.len() / 1024
        ));
    }

    let exe_path = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let staged_path = exe_path.with_extension("ota.new");
    fs::write(&staged_path, bytes).map_err(|e| format!("写入新固件失败（请检查 /userdata 剩余空间）: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置固件可执行权限失败: {e}"))?;
    }
    // Linux 允许原子 rename 覆盖正在运行的 ELF，旧 inode 在进程退出后自动释放
    fs::rename(&staged_path, &exe_path).map_err(|e| {
        let _ = fs::remove_file(&staged_path);
        format!("原子替换固件失败: {e}")
    })?;
    let _ = Command::new("sync").status();

    // 异步延时 1 秒重启服务，让当前 HTTP 200 响应顺利送达浏览器
    spawn_detached_shell("sleep 1; if [ -x /etc/init.d/S99luckfox-kvm ]; then /etc/init.d/S99luckfox-kvm restart; fi");

    Ok(format!(
        "OTA 固件升级成功 ({} KB)，服务将在 1 秒后自动重启生效，请约 3 秒后刷新页面",
        bytes.len() / 1024
    ))
}

/// 异步触发板端维护动作（USB 重置 / 重启服务 / 重启开发板）
pub fn trigger_board_system_action(action: &str, simulated: bool) -> Result<String, String> {
    match action {
        "reset_usb" => {
            if simulated || !cfg!(target_os = "linux") {
                return Ok("[模拟] 已触发 USB Gadget ConfigFS 重置".to_string());
            }
            if !Path::new("/userdata/kvm/enable_hid.sh").exists() {
                return Err("未找到 /userdata/kvm/enable_hid.sh 脚本".to_string());
            }
            spawn_detached_shell("sleep 1; /userdata/kvm/enable_hid.sh --reset >/tmp/luckfox-usb-reset.log 2>&1");
            Ok("已触发 USB Gadget 重建（1 秒后重枚举，连接可能会短暂断开数秒）".to_string())
        }
        "restart_service" => {
            if simulated || !cfg!(target_os = "linux") {
                return Ok("[模拟] 已触发 luckfox-kvm 服务重启".to_string());
            }
            spawn_detached_shell("sleep 1; if [ -x /etc/init.d/S99luckfox-kvm ]; then /etc/init.d/S99luckfox-kvm restart; fi");
            Ok("KVM 服务将在 1 秒后重启，请约 3 秒后刷新页面".to_string())
        }
        "reboot" => {
            if simulated || !cfg!(target_os = "linux") {
                return Ok("[模拟] 已触发 Luckfox 开发板安全重启".to_string());
            }
            spawn_detached_shell("sleep 1; sync; reboot");
            Ok("开发板正在安全重启（预计 15~25 秒后重新上线）".to_string())
        }
        other => Err(format!(
            "未知板端动作: {other}（可选 reconnect_hid | reset_usb | restart_service | reboot）"
        )),
    }
}

fn spawn_detached_shell(cmd: &str) {
    let _ = Command::new("/bin/sh")
        .args(["-c", &format!("({cmd}) </dev/null >/dev/null 2>&1 &")])
        .spawn();
}

pub fn serialize_storage_json(mounts: &[StorageMount]) -> String {
    let mut out = String::from("[");
    for (i, m) in mounts.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            r#"{{"mount":"{}","used_mb":{:.1},"avail_mb":{:.1},"total_mb":{:.1},"pct":{}}}"#,
            escape_json_str(&m.mount),
            m.used_mb,
            m.avail_mb,
            m.total_mb,
            m.pct
        ));
    }
    out.push(']');
    out
}

pub fn serialize_ifaces_json(ifaces: &[NetIface]) -> String {
    let mut out = String::from("[");
    for (i, n) in ifaces.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            r#"{{"iface":"{}","ip":"{}"}}"#,
            escape_json_str(&n.iface),
            escape_json_str(&n.ip)
        ));
    }
    out.push(']');
    out
}
