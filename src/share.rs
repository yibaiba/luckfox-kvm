//! 共享剪贴板、文件快传箱、零落盘流式直传管道与纯 Rust FAT16 虚拟 U 盘模块
//!
//! 设计原则（严格适配 Luckfox Pico Mini B 32.8MB RAM / 零 C 依赖 / 单外部 crate）：
//! 1. 共享剪贴板：内存态 UTF-8（上限 128KB），同时支持纯 USB 键盘 Base64 终端注入（无网无 U 盘也能传中文/小文件）。
//! 2. 流式文件快传箱：64KB 块流式读写，自动优先 `/mnt/sdcard/kvm-share`（TF 卡），无 TF 卡时使用 `/tmp/kvm-share`（上限 6MB 防 OOM）。
//! 3. 零落盘流式直传管道（StreamPipe）：发送端 -> 256KB 内存环形缓冲 -> 接收端，0 字节写盘，彻底绕过 TF 卡写入瓶颈，支持 GB 级大文件。
//! 4. 纯 Rust 零依赖 FAT16 + VFAT LFN（中文长文件名）虚拟 U 盘：动态打包挂载到 USB `mass_storage.0`，弹出后可双向回收目标机写入的文件。

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::auth::base64_encode;
use crate::json::escape_json_str;

pub const MAX_CLIPBOARD_BYTES: usize = 128 * 1024;
pub const MAX_HID_INJECT_BYTES: usize = 16 * 1024;
pub const RAM_SHARE_MAX_BYTES: u64 = 6 * 1024 * 1024;
pub const SDCARD_SHARE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const PIPE_MAX_BUFFERED_CHUNKS: usize = 4; // 4 * 64KB = 256KB 峰值内存

// ============================================================================
// 1. 共享剪贴板 + 纯 USB HID Base64 终端注入
// ============================================================================

#[derive(Debug, Clone)]
pub struct ClipboardSnapshot {
    pub seq: u64,
    pub updated_ms: u128,
    pub source: String,
    pub text: String,
}

pub struct ClipboardHub {
    inner: Mutex<ClipboardSnapshot>,
}

impl Default for ClipboardHub {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardHub {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ClipboardSnapshot {
                seq: 0,
                updated_ms: 0,
                source: String::new(),
                text: String::new(),
            }),
        }
    }

    pub fn get(&self) -> ClipboardSnapshot {
        self.inner
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| ClipboardSnapshot {
                seq: 0,
                updated_ms: 0,
                source: String::new(),
                text: String::new(),
            })
    }

    pub fn set(&self, text: String, source: &str) -> Result<ClipboardSnapshot, String> {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return Err(format!(
                "剪贴板内容超过上限 ({} KB)",
                MAX_CLIPBOARD_BYTES / 1024
            ));
        }
        let mut g = self.inner.lock().map_err(|_| "剪贴板锁异常".to_string())?;
        g.seq += 1;
        g.updated_ms = now_ms();
        g.source = source.chars().take(32).collect();
        g.text = text;
        Ok(g.clone())
    }

    pub fn to_json(&self) -> String {
        let s = self.get();
        format!(
            r#"{{"seq":{},"updated_ms":{},"source":"{}","bytes":{},"text":"{}"}}"#,
            s.seq,
            s.updated_ms,
            escape_json_str(&s.source),
            s.text.len(),
            escape_json_str(&s.text)
        )
    }
}

/// 生成纯 ASCII Base64 终端注入命令（在无网无 U 盘环境下通过纯 USB 键盘把中文或小文件送入目标机）
pub fn build_hid_inject_command(
    mode: &str,
    target_os: &str,
    payload: &[u8],
    filename: Option<&str>,
) -> Result<String, String> {
    if payload.is_empty() {
        return Err("注入内容为空".to_string());
    }
    if payload.len() > MAX_HID_INJECT_BYTES {
        return Err(format!(
            "纯键盘注入内容超过 {} KB 上限，大文件请改用快传箱、零落盘直传或 USB 虚拟 U 盘",
            MAX_HID_INJECT_BYTES / 1024
        ));
    }
    let b64 = base64_encode(payload);
    let os = target_os.trim().to_ascii_lowercase();

    match mode {
        "clipboard" => match os.as_str() {
            "mac" | "macos" => Ok(format!("printf '%s' '{b64}' | base64 -D | pbcopy\n")),
            "linux" => Ok(format!(
                "printf '%s' '{b64}' | base64 -d | (wl-copy 2>/dev/null || xclip -selection clipboard 2>/dev/null || xsel -b)\n"
            )),
            "win" | "windows" => Ok(format!(
                "[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{b64}'))|scb\n"
            )),
            other => Err(format!("不支持的目标系统 '{other}'（可选 mac|linux|win）")),
        },
        "file" => {
            let raw_name = filename.unwrap_or("kvm_drop.bin");
            let safe = sanitize_shell_filename(raw_name)?;
            match os.as_str() {
                "mac" | "macos" => Ok(format!("printf '%s' '{b64}' | base64 -D > '{safe}'\n")),
                "linux" => Ok(format!("printf '%s' '{b64}' | base64 -d > '{safe}'\n")),
                "win" | "windows" => Ok(format!(
                    "[IO.File]::WriteAllBytes('{safe}',[Convert]::FromBase64String('{b64}'))\n"
                )),
                other => Err(format!("不支持的目标系统 '{other}'（可选 mac|linux|win）")),
            }
        }
        other => Err(format!("不支持的注入模式 '{other}'（可选 clipboard|file）")),
    }
}

fn sanitize_shell_filename(name: &str) -> Result<String, String> {
    let clean = sanitize_filename(name)?;
    // 纯 ASCII 键盘注入只能敲可见 ASCII 且避免引号/Shell 元字符
    let ascii: String = clean
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = ascii.trim_matches('.');
    if trimmed.is_empty() {
        Ok("kvm_drop.bin".to_string())
    } else {
        Ok(trimmed.chars().take(64).collect())
    }
}

// ============================================================================
// 2. 流式文件快传箱（ShareVault）
// ============================================================================

#[derive(Debug, Clone)]
pub struct SharedFileEntry {
    pub name: String,
    pub size_bytes: u64,
    pub modified_secs: u64,
}

#[derive(Debug, Clone)]
pub struct ShareStorageInfo {
    pub dir: PathBuf,
    pub is_sdcard: bool,
    pub used_bytes: u64,
    pub max_bytes: u64,
}

pub struct ShareVault {
    override_dir: Option<PathBuf>,
    override_max_bytes: Option<u64>,
}

impl ShareVault {
    pub fn new(override_dir: Option<PathBuf>, override_max_bytes: Option<u64>) -> Self {
        Self {
            override_dir,
            override_max_bytes,
        }
    }

    /// 自动探测可用存储目录：优先已挂载 TF 卡，否则降级至 `/tmp/kvm-share`（严控 6MB 防爆内存）
    pub fn active_storage(&self) -> ShareStorageInfo {
        let (dir, is_sdcard, max_bytes) = if let Some(ref custom) = self.override_dir {
            (
                custom.clone(),
                false,
                self.override_max_bytes.unwrap_or(RAM_SHARE_MAX_BYTES),
            )
        } else if is_sdcard_mounted() {
            (
                PathBuf::from("/mnt/sdcard/kvm-share"),
                true,
                self.override_max_bytes.unwrap_or(SDCARD_SHARE_MAX_BYTES),
            )
        } else {
            (
                PathBuf::from("/tmp/kvm-share"),
                false,
                self.override_max_bytes.unwrap_or(RAM_SHARE_MAX_BYTES),
            )
        };
        let _ = fs::create_dir_all(&dir);
        let used_bytes = dir_total_bytes(&dir);
        ShareStorageInfo {
            dir,
            is_sdcard,
            used_bytes,
            max_bytes,
        }
    }

    pub fn list_files(&self) -> (ShareStorageInfo, Vec<SharedFileEntry>) {
        let info = self.active_storage();
        let mut items = Vec::new();
        if let Ok(rd) = fs::read_dir(&info.dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_file() {
                    continue;
                }
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.') || name.ends_with(".part") {
                    continue;
                }
                if let Ok(meta) = ent.metadata() {
                    let modified_secs = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    items.push(SharedFileEntry {
                        name: name.to_string(),
                        size_bytes: meta.len(),
                        modified_secs,
                    });
                }
            }
        }
        items.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs).then(a.name.cmp(&b.name)));
        (info, items)
    }

    /// 64KB 流式写入上传文件（永不将大文件一次性读入 RAM），完成后原子 rename
    pub fn save_stream<R: Read>(
        &self,
        raw_name: &str,
        mut reader: R,
    ) -> Result<(String, u64), String> {
        let name = sanitize_filename(raw_name)?;
        let info = self.active_storage();
        let final_path = info.dir.join(&name);
        let existing_size = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
        let available_budget = info
            .max_bytes
            .saturating_sub(info.used_bytes.saturating_sub(existing_size));

        let tmp_name = format!(".{name}.{}.part", now_ms());
        let tmp_path = info.dir.join(tmp_name);
        let mut out = File::create(&tmp_path).map_err(|e| format!("创建临时文件失败: {e}"))?;

        let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
        let mut written = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                format!("读取上传流失败: {e}")
            })?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > available_budget {
                drop(out);
                let _ = fs::remove_file(&tmp_path);
                return Err(format!(
                    "超出当前存储配额（剩余可用 {:.1} MB{}）——大文件请改用「零落盘直传通道」或插入 TF 卡",
                    available_budget as f64 / (1024.0 * 1024.0),
                    if info.is_sdcard { " · TF 卡" } else { " · 内存盘" }
                ));
            }
            out.write_all(&buf[..n]).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                format!("写入文件失败: {e}")
            })?;
        }
        out.flush().map_err(|e| format!("落盘刷新失败: {e}"))?;
        drop(out);

        fs::rename(&tmp_path, &final_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("保存文件失败: {e}")
        })?;
        Ok((name, written))
    }

    pub fn open_file(&self, raw_name: &str) -> Result<(String, File, u64), String> {
        let name = sanitize_filename(raw_name)?;
        let info = self.active_storage();
        let path = info.dir.join(&name);
        let meta = fs::metadata(&path).map_err(|_| format!("文件 '{name}' 不存在"))?;
        if !meta.is_file() {
            return Err(format!("'{name}' 不是普通文件"));
        }
        let file = File::open(&path).map_err(|e| format!("打开文件失败: {e}"))?;
        Ok((name, file, meta.len()))
    }

    pub fn read_file_bytes_limited(&self, raw_name: &str, max_bytes: usize) -> Result<(String, Vec<u8>), String> {
        let (name, mut file, size) = self.open_file(raw_name)?;
        if size > max_bytes as u64 {
            return Err(format!(
                "文件 '{name}' ({:.1} KB) 超过纯键盘注入上限 ({} KB)",
                size as f64 / 1024.0,
                max_bytes / 1024
            ));
        }
        let mut data = Vec::with_capacity(size as usize);
        file.read_to_end(&mut data)
            .map_err(|e| format!("读取文件失败: {e}"))?;
        Ok((name, data))
    }

    pub fn delete_file(&self, raw_name: &str) -> Result<String, String> {
        let name = sanitize_filename(raw_name)?;
        let info = self.active_storage();
        let path = info.dir.join(&name);
        if !path.exists() {
            return Err(format!("文件 '{name}' 不存在"));
        }
        fs::remove_file(&path).map_err(|e| format!("删除文件失败: {e}"))?;
        Ok(format!("已删除文件: {name}"))
    }
}

pub fn sanitize_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("文件名不能为空".to_string());
    }
    if trimmed.len() > 160 {
        return Err("文件名过长（上限 160 字节）".to_string());
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err("文件名包含非法路径字符".to_string());
    }
    Ok(trimmed.to_string())
}

fn is_sdcard_mounted() -> bool {
    if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut cols = line.split_whitespace();
            let _dev = cols.next();
            if let Some(mp) = cols.next() {
                if mp == "/mnt/sdcard" {
                    return true;
                }
            }
        }
    }
    false
}

fn dir_total_bytes(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for ent in rd.flatten() {
        if let Ok(meta) = ent.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

// ============================================================================
// 3. 零落盘实时流式直传管道（StreamPipe）— 绕过 TF 卡写盘，0 闪存占用，支持 GB 级大文件
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipePhase {
    Idle,
    WaitingReceiver,
    Streaming,
}

impl PipePhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            PipePhase::Idle => "idle",
            PipePhase::WaitingReceiver => "waiting_receiver",
            PipePhase::Streaming => "streaming",
        }
    }
}

struct ActivePipe {
    id: u64,
    filename: String,
    total_bytes: Option<u64>,
    transferred_bytes: u64,
    stream_started_at: Option<Instant>,
    receiver_connected: bool,
    sender_eof: bool,
    cancelled: bool,
    queue: VecDeque<Vec<u8>>,
}

pub struct PipeStatusSnapshot {
    pub active: bool,
    pub phase: PipePhase,
    pub id: u64,
    pub filename: String,
    pub total_bytes: Option<u64>,
    pub transferred_bytes: u64,
    pub speed_kbps: u64,
}

pub struct StreamPipe {
    state: Mutex<(u64, Option<ActivePipe>)>,
    cvar: Condvar,
}

impl Default for StreamPipe {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamPipe {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((0, None)),
            cvar: Condvar::new(),
        }
    }

    pub fn status(&self) -> PipeStatusSnapshot {
        let Ok(guard) = self.state.lock() else {
            return PipeStatusSnapshot {
                active: false,
                phase: PipePhase::Idle,
                id: 0,
                filename: String::new(),
                total_bytes: None,
                transferred_bytes: 0,
                speed_kbps: 0,
            };
        };
        let Some(ref p) = guard.1 else {
            return PipeStatusSnapshot {
                active: false,
                phase: PipePhase::Idle,
                id: guard.0,
                filename: String::new(),
                total_bytes: None,
                transferred_bytes: 0,
                speed_kbps: 0,
            };
        };
        let phase = if p.receiver_connected {
            PipePhase::Streaming
        } else {
            PipePhase::WaitingReceiver
        };
        let speed_kbps = p
            .stream_started_at
            .map(|t| {
                let secs = t.elapsed().as_secs_f64().max(0.05);
                ((p.transferred_bytes as f64 / 1024.0) / secs) as u64
            })
            .unwrap_or(0);
        PipeStatusSnapshot {
            active: !p.cancelled,
            phase,
            id: p.id,
            filename: p.filename.clone(),
            total_bytes: p.total_bytes,
            transferred_bytes: p.transferred_bytes,
            speed_kbps,
        }
    }

    pub fn status_json(&self) -> String {
        let s = self.status();
        let total_json = s
            .total_bytes
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string());
        format!(
            r#"{{"active":{},"state":"{}","id":{},"filename":"{}","total_bytes":{total_json},"transferred_bytes":{},"speed_kbps":{}}}"#,
            s.active,
            s.phase.as_str(),
            s.id,
            escape_json_str(&s.filename),
            s.transferred_bytes,
            s.speed_kbps
        )
    }

    pub fn cancel(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if let Some(ref mut p) = guard.1 {
            p.cancelled = true;
            self.cvar.notify_all();
            true
        } else {
            false
        }
    }

    /// 发送端入口：建立直传管道，等待接收端接入后按 64KB 块流式透传（背压控制，内存恒定 <= 256KB）
    pub fn send_stream<R: Read>(
        &self,
        raw_name: &str,
        total_bytes: Option<u64>,
        mut reader: R,
        wait_timeout: Duration,
    ) -> Result<(String, u64, u64), String> {
        let filename = sanitize_filename(raw_name)?;
        let pipe_id = {
            let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
            if let Some(ref cur) = guard.1 {
                if !cur.cancelled {
                    return Err(format!(
                        "已有正在进行的直传任务「{}」，请等待完成或先取消",
                        cur.filename
                    ));
                }
            }
            guard.0 += 1;
            let id = guard.0;
            guard.1 = Some(ActivePipe {
                id,
                filename: filename.clone(),
                total_bytes,
                transferred_bytes: 0,
                stream_started_at: None,
                receiver_connected: false,
                sender_eof: false,
                cancelled: false,
                queue: VecDeque::with_capacity(PIPE_MAX_BUFFERED_CHUNKS),
            });
            self.cvar.notify_all();
            id
        };

        // 1. 等待接收端连入
        let deadline = Instant::now() + wait_timeout;
        {
            let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
            loop {
                let Some(ref p) = guard.1 else {
                    return Err("直传任务已中断".to_string());
                };
                if p.id != pipe_id || p.cancelled {
                    if guard.1.as_ref().is_some_and(|x| x.id == pipe_id) {
                        guard.1 = None;
                    }
                    return Err("直传任务已取消".to_string());
                }
                if p.receiver_connected {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    guard.1 = None;
                    self.cvar.notify_all();
                    return Err("等待目标端点击接收超时，请重试".to_string());
                }
                let (ng, _) = self
                    .cvar
                    .wait_timeout(guard, deadline.saturating_duration_since(now))
                    .map_err(|_| "等待接收端异常".to_string())?;
                guard = ng;
            }
        }

        // 2. 背压流式泵入 64KB 数据块
        let t_stream = Instant::now();
        let mut sent_total = 0u64;
        let mut buf = vec![0u8; STREAM_CHUNK_SIZE];

        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    self.abort_pipe(pipe_id);
                    return Err(format!("发送端读取中断: {e}"));
                }
            };
            let chunk = buf[..n].to_vec();
            let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
            loop {
                let Some(ref mut p) = guard.1 else {
                    return Err("接收端已断开，直传终止".to_string());
                };
                if p.id != pipe_id || p.cancelled {
                    return Err("接收端已断开或任务被取消".to_string());
                }
                if p.queue.len() < PIPE_MAX_BUFFERED_CHUNKS {
                    p.queue.push_back(chunk);
                    sent_total += n as u64;
                    self.cvar.notify_all();
                    break;
                }
                let (ng, _) = self
                    .cvar
                    .wait_timeout(guard, Duration::from_secs(30))
                    .map_err(|_| "发送背压等待异常".to_string())?;
                guard = ng;
            }
        }

        // 3. 标记 EOF 并等待接收端排空最后几块缓冲
        {
            let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
            if let Some(ref mut p) = guard.1 {
                if p.id == pipe_id {
                    p.sender_eof = true;
                    self.cvar.notify_all();
                }
            }
            let drain_deadline = Instant::now() + Duration::from_secs(30);
            while guard.1.as_ref().is_some_and(|p| p.id == pipe_id && !p.cancelled) {
                let now = Instant::now();
                if now >= drain_deadline {
                    break;
                }
                let (ng, _) = self
                    .cvar
                    .wait_timeout(guard, drain_deadline.saturating_duration_since(now))
                    .map_err(|_| "等待接收端排空异常".to_string())?;
                guard = ng;
            }
        }

        let elapsed_ms = t_stream.elapsed().as_millis().max(1) as u64;
        Ok((filename, sent_total, elapsed_ms))
    }

    /// 接收端连接直传管道：认领当前等待中的任务，返回 `(pipe_id, filename, total_bytes)`
    pub fn attach_receiver(&self) -> Result<(u64, String, Option<u64>), String> {
        let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
        let Some(ref mut p) = guard.1 else {
            return Err("当前没有等待接收的直传文件".to_string());
        };
        if p.cancelled {
            return Err("直传任务已取消".to_string());
        }
        if p.receiver_connected {
            return Err("已有另一台设备正在接收该文件".to_string());
        }
        p.receiver_connected = true;
        p.stream_started_at = Some(Instant::now());
        let out = (p.id, p.filename.clone(), p.total_bytes);
        self.cvar.notify_all();
        Ok(out)
    }

    /// 接收端循环消费数据块直到发送端 EOF，结束后自动清理管道槽位
    pub fn pump_to_writer<W: Write>(&self, pipe_id: u64, writer: &mut W) -> Result<u64, String> {
        let mut received = 0u64;
        loop {
            let next_chunk = {
                let mut guard = self.state.lock().map_err(|_| "直传管道锁异常".to_string())?;
                loop {
                    let Some(ref mut p) = guard.1 else {
                        return Ok(received);
                    };
                    if p.id != pipe_id {
                        return Ok(received);
                    }
                    if let Some(chunk) = p.queue.pop_front() {
                        p.transferred_bytes += chunk.len() as u64;
                        self.cvar.notify_all();
                        break Some(chunk);
                    }
                    if p.cancelled {
                        guard.1 = None;
                        self.cvar.notify_all();
                        return Err("发送端取消了直传".to_string());
                    }
                    if p.sender_eof {
                        guard.1 = None;
                        self.cvar.notify_all();
                        break None;
                    }
                    let (ng, _) = self
                        .cvar
                        .wait_timeout(guard, Duration::from_secs(30))
                        .map_err(|_| "接收等待异常".to_string())?;
                    guard = ng;
                }
            };

            let Some(chunk) = next_chunk else {
                let _ = writer.flush();
                return Ok(received);
            };
            if let Err(e) = writer.write_all(&chunk) {
                self.abort_pipe(pipe_id);
                return Err(format!("写入接收端网络流失败: {e}"));
            }
            received += chunk.len() as u64;
        }
    }

    fn abort_pipe(&self, pipe_id: u64) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(ref mut p) = guard.1 {
                if p.id == pipe_id {
                    p.cancelled = true;
                    guard.1 = None;
                    self.cvar.notify_all();
                }
            }
        }
    }
}

// ============================================================================
// 4. 纯 Rust 零依赖 FAT16 + VFAT 中文长文件名 USB 虚拟 U 盘（打包挂载 + 弹出双向回收）
// ============================================================================

const SECTOR_SIZE: u64 = 512;
const PART_START_LBA: u32 = 64;
const RESERVED_SECTORS: u16 = 4;
const ROOT_ENTRY_COUNT: u16 = 512;
const ROOT_DIR_SECTORS: u32 = (ROOT_ENTRY_COUNT as u32 * 32) / 512; // 32

#[derive(Debug, Clone)]
pub struct UsbDriveStatus {
    pub gadget_linked: bool,
    pub lun_exists: bool,
    pub mounted: bool,
    pub writable: bool,
    pub image_path: String,
    pub image_size_bytes: u64,
    pub file_count: usize,
}

pub struct UsbDriveManager {
    lun_file: PathBuf,
    gadget_config_link: PathBuf,
    simulated: bool,
    state: Mutex<(bool, bool, PathBuf, u64, usize)>, // (mounted, writable, img_path, img_size, file_count)
}

impl UsbDriveManager {
    pub fn new(lun_file: PathBuf, simulated: bool) -> Self {
        let gadget_config_link = PathBuf::from(
            "/sys/kernel/config/usb_gadget/rockchip/configs/b.1/mass_storage.0",
        );
        Self {
            lun_file,
            gadget_config_link,
            simulated,
            state: Mutex::new((false, false, PathBuf::new(), 0, 0)),
        }
    }

    pub fn is_gadget_linked(&self) -> bool {
        if self.simulated {
            return true;
        }
        if self.gadget_config_link.exists() {
            return true;
        }
        // 兼容不同配置目录名（如 c.1）
        if let Ok(rd) = fs::read_dir("/sys/kernel/config/usb_gadget/rockchip/configs") {
            for ent in rd.flatten() {
                if ent.path().join("mass_storage.0").exists() {
                    return true;
                }
            }
        }
        false
    }

    pub fn status(&self) -> UsbDriveStatus {
        let (mounted, writable, img_path, img_size, file_count) = self
            .state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| (false, false, PathBuf::new(), 0, 0));
        UsbDriveStatus {
            gadget_linked: self.is_gadget_linked(),
            lun_exists: self.simulated || self.lun_file.exists(),
            mounted,
            writable,
            image_path: img_path.display().to_string(),
            image_size_bytes: img_size,
            file_count,
        }
    }

    pub fn status_json(&self) -> String {
        let s = self.status();
        format!(
            r#"{{"gadget_linked":{},"lun_exists":{},"mounted":{},"writable":{},"image_path":"{}","image_size_bytes":{},"file_count":{}}}"#,
            s.gadget_linked,
            s.lun_exists,
            s.mounted,
            s.writable,
            escape_json_str(&s.image_path),
            s.image_size_bytes,
            s.file_count
        )
    }

    /// 将当前快传箱文件打包为标准 MBR+FAT16(VFAT 中文长文件名) 镜像并挂载为 USB U 盘
    pub fn pack_and_mount(
        &self,
        vault: &ShareVault,
        writable: bool,
    ) -> Result<(String, UsbDriveStatus), String> {
        let (storage, files) = vault.list_files();
        let img_dir = if storage.is_sdcard {
            PathBuf::from("/mnt/sdcard/kvm-usbdrive")
        } else if self.simulated {
            storage.dir.join(".usbdrive")
        } else {
            PathBuf::from("/tmp/kvm-usbdrive")
        };
        let _ = fs::create_dir_all(&img_dir);
        let img_path = img_dir.join("luckfox_usbdrive.img");

        // 防止写入前已有旧镜像占用 lun
        if !self.simulated && self.lun_file.exists() {
            let _ = fs::write(&self.lun_file, b"");
        }

        // 未插 TF 卡时内存盘空间紧凑，读写余量留 512KB；TF 卡留 4MB 余量给目标机回传文件
        let extra_free = if writable {
            if storage.is_sdcard {
                4 * 1024 * 1024
            } else {
                512 * 1024
            }
        } else {
            128 * 1024
        };

        let file_paths: Vec<(String, PathBuf, u64)> = files
            .iter()
            .map(|f| (f.name.clone(), storage.dir.join(&f.name), f.size_bytes))
            .collect();

        let (img_size, packed_count) = pack_fat16_image(&img_path, &file_paths, extra_free)?;

        if !self.simulated {
            if !self.is_gadget_linked() {
                return Err(
                    "USB 虚拟 U 盘通道尚未挂载到 USB Gadget：请先点击「启用 USB U 盘通道」（约 3 秒重枚举 USB）后再挂载".to_string(),
                );
            }
            if !self.lun_file.exists() {
                return Err(format!(
                    "未检测到 mass_storage 节点 ({})",
                    self.lun_file.display()
                ));
            }
            if let Some(lun_dir) = self.lun_file.parent() {
                let _ = fs::write(lun_dir.join("cdrom"), b"0\n");
                let _ = fs::write(lun_dir.join("removable"), b"1\n");
                let _ = fs::write(lun_dir.join("ro"), if writable { b"0\n" } else { b"1\n" });
            }
            fs::write(&self.lun_file, format!("{}\n", img_path.display()))
                .map_err(|e| format!("挂载 USB 虚拟 U 盘失败: {e}"))?;
        }

        if let Ok(mut g) = self.state.lock() {
            *g = (true, writable, img_path.clone(), img_size, packed_count);
        }

        let mode_label = if writable { "可读写双向" } else { "只读防篡改" };
        let sim_suffix = if self.simulated { " [模拟]" } else { "" };
        let msg = format!(
            "已打包 {packed_count} 个文件并挂载为「LUCKFOX_KVM」USB 虚拟 U 盘（{mode_label} · {:.1} MB）{sim_suffix}",
            img_size as f64 / (1024.0 * 1024.0)
        );
        Ok((msg, self.status()))
    }

    /// 弹出 USB 虚拟 U 盘，并在开启回收时自动把目标机拷贝进去的新/修改文件提取回快传箱
    pub fn eject_and_sync(
        &self,
        vault: &ShareVault,
        sync_back: bool,
    ) -> Result<(String, usize, UsbDriveStatus), String> {
        let (was_mounted, was_writable, img_path) = self
            .state
            .lock()
            .map(|g| (g.0, g.1, g.2.clone()))
            .unwrap_or((false, false, PathBuf::new()));

        if !self.simulated && self.lun_file.exists() {
            let _ = fs::write(&self.lun_file, b"\n");
            std::thread::sleep(Duration::from_millis(120));
        }

        let mut synced = 0usize;
        if sync_back && img_path.exists() && (was_writable || was_mounted) {
            let storage = vault.active_storage();
            synced = extract_fat16_image(&img_path, &storage.dir, storage.max_bytes)?;
        }

        if let Ok(mut g) = self.state.lock() {
            g.0 = false;
        }

        let msg = if sync_back && synced > 0 {
            format!("已安全弹出虚拟 U 盘，并自动回收同步 {synced} 个文件到快传箱")
        } else {
            "已安全弹出 USB 虚拟 U 盘".to_string()
        };
        Ok((msg, synced, self.status()))
    }
}

/// 纯 Rust 零依赖构造标准 MBR + FAT16 (含 VFAT UTF-16LE 中文长文件名) 磁盘镜像
pub fn pack_fat16_image(
    img_path: &Path,
    files: &[(String, PathBuf, u64)],
    extra_free_bytes: u64,
) -> Result<(u64, usize), String> {
    let total_payload: u64 = files.iter().map(|(_, _, sz)| *sz).sum();
    let target_data_bytes = total_payload
        .saturating_add(extra_free_bytes)
        .max(2 * 1024 * 1024 + 256 * 1024);

    // 动态选择每簇扇区数，保证簇数严格落在 FAT16 规范范围 [4100, 65000]
    let mut sec_per_clus: u8 = 1;
    for candidate in [1u8, 2, 4, 8, 16, 32, 64] {
        sec_per_clus = candidate;
        let cluster_bytes = candidate as u64 * SECTOR_SIZE;
        let needed_clusters: u64 = files
            .iter()
            .map(|(_, _, sz)| {
                if *sz == 0 {
                    0
                } else {
                    sz.div_ceil(cluster_bytes)
                }
            })
            .sum();
        let target_clusters = target_data_bytes.div_ceil(cluster_bytes).max(needed_clusters + 64);
        if target_clusters <= 64_000 {
            break;
        }
    }

    let cluster_bytes = sec_per_clus as u64 * SECTOR_SIZE;
    let file_clusters: Vec<u32> = files
        .iter()
        .map(|(_, _, sz)| {
            if *sz == 0 {
                0
            } else {
                sz.div_ceil(cluster_bytes) as u32
            }
        })
        .collect();
    let used_clusters: u32 = file_clusters.iter().sum();
    let total_clusters: u32 = (target_data_bytes.div_ceil(cluster_bytes) as u32)
        .max(used_clusters + 128)
        .max(4120)
        .min(65_000);

    let fat_sectors: u16 = (((total_clusters as u64 + 2) * 2).div_ceil(SECTOR_SIZE)) as u16;
    let part_sectors: u32 = RESERVED_SECTORS as u32
        + 2 * fat_sectors as u32
        + ROOT_DIR_SECTORS
        + total_clusters * sec_per_clus as u32;
    let total_sectors: u64 = PART_START_LBA as u64 + part_sectors as u64;
    let total_bytes: u64 = total_sectors * SECTOR_SIZE;

    let mut img = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .read(true)
        .open(img_path)
        .map_err(|e| format!("创建 FAT16 镜像失败: {e}"))?;
    img.set_len(total_bytes)
        .map_err(|e| format!("预分配镜像大小失败: {e}"))?;

    // 1. MBR (LBA 0)
    let mut mbr = [0u8; 512];
    let pe = &mut mbr[446..462];
    pe[0] = 0x00;
    pe[1..4].copy_from_slice(&[0x00, 0x02, 0x00]);
    pe[4] = if part_sectors < 65_536 { 0x04 } else { 0x06 };
    pe[5..8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
    pe[8..12].copy_from_slice(&PART_START_LBA.to_le_bytes());
    pe[12..16].copy_from_slice(&part_sectors.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    img.seek(SeekFrom::Start(0))
        .and_then(|_| img.write_all(&mbr))
        .map_err(|e| format!("写入 MBR 失败: {e}"))?;

    // 2. FAT16 VBR (LBA = PART_START_LBA)
    let mut vbr = [0u8; 512];
    vbr[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    vbr[3..11].copy_from_slice(b"MSDOS5.0");
    vbr[11..13].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    vbr[13] = sec_per_clus;
    vbr[14..16].copy_from_slice(&RESERVED_SECTORS.to_le_bytes());
    vbr[16] = 2; // NumFATs
    vbr[17..19].copy_from_slice(&ROOT_ENTRY_COUNT.to_le_bytes());
    if part_sectors < 65_536 {
        vbr[19..21].copy_from_slice(&(part_sectors as u16).to_le_bytes());
    } else {
        vbr[32..36].copy_from_slice(&part_sectors.to_le_bytes());
    }
    vbr[21] = 0xF8; // Media
    vbr[22..24].copy_from_slice(&fat_sectors.to_le_bytes());
    vbr[24..26].copy_from_slice(&63u16.to_le_bytes());
    vbr[26..28].copy_from_slice(&255u16.to_le_bytes());
    vbr[28..32].copy_from_slice(&PART_START_LBA.to_le_bytes());
    vbr[36] = 0x80;
    vbr[38] = 0x29;
    vbr[39..43].copy_from_slice(&0x4C46_4B56u32.to_le_bytes());
    vbr[43..54].copy_from_slice(b"LUCKFOX_KVM");
    vbr[54..62].copy_from_slice(b"FAT16   ");
    vbr[510] = 0x55;
    vbr[511] = 0xAA;

    let part_byte_offset = PART_START_LBA as u64 * SECTOR_SIZE;
    img.seek(SeekFrom::Start(part_byte_offset))
        .and_then(|_| img.write_all(&vbr))
        .map_err(|e| format!("写入 VBR 失败: {e}"))?;

    // 3. 构造 FAT16 表与根目录（支持 VFAT 中文长文件名）
    let mut fat = vec![0u8; fat_sectors as usize * SECTOR_SIZE as usize];
    fat[0..2].copy_from_slice(&0xFFF8u16.to_le_bytes());
    fat[2..4].copy_from_slice(&0xFFFFu16.to_le_bytes());

    let mut root_dir = vec![0u8; ROOT_DIR_SECTORS as usize * SECTOR_SIZE as usize];
    // 根目录第 0 项：卷标 LUCKFOX_KVM
    root_dir[0..11].copy_from_slice(b"LUCKFOX_KVM");
    root_dir[11] = 0x08;
    let mut dir_slot = 1usize;
    let mut next_cluster: u16 = 2;

    let data_lba = PART_START_LBA as u64
        + RESERVED_SECTORS as u64
        + 2 * fat_sectors as u64
        + ROOT_DIR_SECTORS as u64;
    let data_byte_offset = data_lba * SECTOR_SIZE;

    let mut packed_count = 0usize;
    let mut copy_buf = vec![0u8; STREAM_CHUNK_SIZE];

    for (idx, (name, path, size)) in files.iter().enumerate() {
        let clusters_needed = file_clusters[idx];
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let lfn_entries = utf16.len().div_ceil(13).max(1);
        if dir_slot + lfn_entries + 1 > ROOT_ENTRY_COUNT as usize {
            break;
        }
        if next_cluster as u32 + clusters_needed > total_clusters + 2 {
            break;
        }

        let short_name = make_short_name_83(name, idx + 1);
        let checksum = vfat_checksum(&short_name);

        // 写入 VFAT LFN 倒序目录项
        for seq in (1..=lfn_entries).rev() {
            let mut lfn = [0u8; 32];
            lfn[0] = (seq as u8) | if seq == lfn_entries { 0x40 } else { 0x00 };
            lfn[11] = 0x0F;
            lfn[13] = checksum;

            let start = (seq - 1) * 13;
            let mut units = [0xFFFFu16; 13];
            for j in 0..13 {
                let pos = start + j;
                if pos < utf16.len() {
                    units[j] = utf16[pos];
                } else if pos == utf16.len() {
                    units[j] = 0x0000;
                }
            }
            for j in 0..5 {
                lfn[1 + j * 2..3 + j * 2].copy_from_slice(&units[j].to_le_bytes());
            }
            for j in 0..6 {
                lfn[14 + j * 2..16 + j * 2].copy_from_slice(&units[5 + j].to_le_bytes());
            }
            for j in 0..2 {
                lfn[28 + j * 2..30 + j * 2].copy_from_slice(&units[11 + j].to_le_bytes());
            }
            root_dir[dir_slot * 32..(dir_slot + 1) * 32].copy_from_slice(&lfn);
            dir_slot += 1;
        }

        let first_cluster = if clusters_needed == 0 {
            0u16
        } else {
            let start_c = next_cluster;
            for offset in 0..clusters_needed {
                let cur = start_c + offset as u16;
                let val = if offset + 1 == clusters_needed {
                    0xFFFFu16
                } else {
                    cur + 1
                };
                let off = cur as usize * 2;
                fat[off..off + 2].copy_from_slice(&val.to_le_bytes());
            }
            next_cluster += clusters_needed as u16;
            start_c
        };

        // 写入 8.3 标准目录项
        let mut ent = [0u8; 32];
        ent[0..11].copy_from_slice(&short_name);
        ent[11] = 0x20; // Archive
        // 固定合法 DOS 日期时间 (2026-01-01 12:00:00)
        let dos_time: u16 = 12 << 11;
        let dos_date: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;
        ent[14..16].copy_from_slice(&dos_time.to_le_bytes());
        ent[16..18].copy_from_slice(&dos_date.to_le_bytes());
        ent[18..20].copy_from_slice(&dos_date.to_le_bytes());
        ent[22..24].copy_from_slice(&dos_time.to_le_bytes());
        ent[24..26].copy_from_slice(&dos_date.to_le_bytes());
        ent[26..28].copy_from_slice(&first_cluster.to_le_bytes());
        ent[28..32].copy_from_slice(&(*size as u32).to_le_bytes());
        root_dir[dir_slot * 32..(dir_slot + 1) * 32].copy_from_slice(&ent);
        dir_slot += 1;

        // 64KB 流式拷贝文件正文到数据簇
        if first_cluster >= 2 && *size > 0 {
            let file_offset = data_byte_offset + (first_cluster as u64 - 2) * cluster_bytes;
            img.seek(SeekFrom::Start(file_offset))
                .map_err(|e| format!("定位数据簇失败: {e}"))?;
            let mut src = File::open(path).map_err(|e| format!("读取源文件 '{name}' 失败: {e}"))?;
            let mut remaining = *size;
            while remaining > 0 {
                let to_read = (remaining as usize).min(copy_buf.len());
                let n = src
                    .read(&mut copy_buf[..to_read])
                    .map_err(|e| format!("读取源文件 '{name}' 失败: {e}"))?;
                if n == 0 {
                    break;
                }
                img.write_all(&copy_buf[..n])
                    .map_err(|e| format!("写入镜像数据失败: {e}"))?;
                remaining -= n as u64;
            }
        }
        packed_count += 1;
    }

    // 4. 写两份 FAT 表与根目录
    let fat1_offset = part_byte_offset + RESERVED_SECTORS as u64 * SECTOR_SIZE;
    let fat2_offset = fat1_offset + fat_sectors as u64 * SECTOR_SIZE;
    let root_offset = fat2_offset + fat_sectors as u64 * SECTOR_SIZE;

    img.seek(SeekFrom::Start(fat1_offset))
        .and_then(|_| img.write_all(&fat))
        .map_err(|e| format!("写入 FAT1 失败: {e}"))?;
    img.seek(SeekFrom::Start(fat2_offset))
        .and_then(|_| img.write_all(&fat))
        .map_err(|e| format!("写入 FAT2 失败: {e}"))?;
    img.seek(SeekFrom::Start(root_offset))
        .and_then(|_| img.write_all(&root_dir))
        .map_err(|e| format!("写入根目录失败: {e}"))?;
    img.sync_all().map_err(|e| format!("同步镜像到存储失败: {e}"))?;

    Ok((total_bytes, packed_count))
}

/// 纯 Rust 解析 MBR + FAT16 镜像，将根目录文件（含 VFAT 中文长文件名）提取回目标目录
pub fn extract_fat16_image(
    img_path: &Path,
    dest_dir: &Path,
    max_total_bytes: u64,
) -> Result<usize, String> {
    let mut img = File::open(img_path).map_err(|e| format!("打开镜像失败: {e}"))?;
    let mut sec0 = [0u8; 512];
    img.read_exact(&mut sec0)
        .map_err(|e| format!("读取镜像扇区 0 失败: {e}"))?;

    let part_lba = if sec0[510] == 0x55 && sec0[511] == 0xAA && &sec0[54..62] != b"FAT16   " {
        u32::from_le_bytes([sec0[454], sec0[455], sec0[456], sec0[457]])
    } else {
        0
    };
    let part_offset = part_lba as u64 * SECTOR_SIZE;

    let mut vbr = [0u8; 512];
    img.seek(SeekFrom::Start(part_offset))
        .and_then(|_| img.read_exact(&mut vbr))
        .map_err(|e| format!("读取 FAT16 引导扇区失败: {e}"))?;

    let bytes_per_sec = u16::from_le_bytes([vbr[11], vbr[12]]) as u64;
    let sec_per_clus = vbr[13] as u64;
    let rsvd_sec = u16::from_le_bytes([vbr[14], vbr[15]]) as u64;
    let num_fats = vbr[16] as u64;
    let root_ent_cnt = u16::from_le_bytes([vbr[17], vbr[18]]) as usize;
    let fat_sz16 = u16::from_le_bytes([vbr[22], vbr[23]]) as u64;

    if bytes_per_sec != 512 || sec_per_clus == 0 || fat_sz16 == 0 || root_ent_cnt == 0 {
        return Err("镜像不是有效的 FAT16 文件系统".to_string());
    }

    let cluster_bytes = sec_per_clus * bytes_per_sec;
    let fat_offset = part_offset + rsvd_sec * bytes_per_sec;
    let root_offset = fat_offset + num_fats * fat_sz16 * bytes_per_sec;
    let root_bytes = root_ent_cnt * 32;
    let data_offset = root_offset + root_bytes as u64;

    let mut fat = vec![0u8; (fat_sz16 * bytes_per_sec) as usize];
    img.seek(SeekFrom::Start(fat_offset))
        .and_then(|_| img.read_exact(&mut fat))
        .map_err(|e| format!("读取 FAT16 表失败: {e}"))?;

    let mut root_dir = vec![0u8; root_bytes];
    img.seek(SeekFrom::Start(root_offset))
        .and_then(|_| img.read_exact(&mut root_dir))
        .map_err(|e| format!("读取 FAT16 根目录失败: {e}"))?;

    let _ = fs::create_dir_all(dest_dir);
    let mut lfn_parts: Vec<(u8, Vec<u16>)> = Vec::new();
    let mut lfn_csum: Option<u8> = None;
    let mut extracted = 0usize;
    let mut total_written = 0u64;
    let mut cluster_buf = vec![0u8; cluster_bytes as usize];

    for chunk in root_dir.chunks_exact(32) {
        let first = chunk[0];
        if first == 0x00 {
            break;
        }
        if first == 0xE5 {
            lfn_parts.clear();
            lfn_csum = None;
            continue;
        }
        let attr = chunk[11];
        if attr == 0x0F {
            let ord = first & 0x1F;
            let csum = chunk[13];
            if (first & 0x40) != 0 {
                lfn_parts.clear();
                lfn_csum = Some(csum);
            }
            let mut u16s = Vec::with_capacity(13);
            for j in 0..5 {
                u16s.push(u16::from_le_bytes([chunk[1 + j * 2], chunk[2 + j * 2]]));
            }
            for j in 0..6 {
                u16s.push(u16::from_le_bytes([chunk[14 + j * 2], chunk[15 + j * 2]]));
            }
            for j in 0..2 {
                u16s.push(u16::from_le_bytes([chunk[28 + j * 2], chunk[29 + j * 2]]));
            }
            lfn_parts.push((ord, u16s));
            continue;
        }

        // 跳过卷标与子目录
        if (attr & 0x08) != 0 || (attr & 0x10) != 0 {
            lfn_parts.clear();
            lfn_csum = None;
            continue;
        }

        let short_raw: [u8; 11] = chunk[0..11].try_into().unwrap();
        let name = if lfn_csum == Some(vfat_checksum(&short_raw)) && !lfn_parts.is_empty() {
            lfn_parts.sort_by_key(|(ord, _)| *ord);
            let mut combined = Vec::new();
            for (_, units) in &lfn_parts {
                for &u in units {
                    if u == 0x0000 || u == 0xFFFF {
                        break;
                    }
                    combined.push(u);
                }
            }
            String::from_utf16_lossy(&combined)
        } else {
            decode_short_name_83(&short_raw)
        };
        lfn_parts.clear();
        lfn_csum = None;

        // 过滤 macOS / Windows 隐藏系统元数据文件
        if name.is_empty()
            || name.starts_with('.')
            || name.starts_with("._")
            || name.eq_ignore_ascii_case("System Volume Information")
            || name.eq_ignore_ascii_case("IndexerVolumeGuid")
        {
            continue;
        }
        let Ok(safe_name) = sanitize_filename(&name) else {
            continue;
        };

        let first_cluster = u16::from_le_bytes([chunk[26], chunk[27]]);
        let file_size = u32::from_le_bytes([chunk[28], chunk[29], chunk[30], chunk[31]]) as u64;
        if total_written.saturating_add(file_size) > max_total_bytes {
            continue;
        }

        let out_path = dest_dir.join(&safe_name);
        let mut out = File::create(&out_path).map_err(|e| format!("回写文件 '{safe_name}' 失败: {e}"))?;
        let mut remaining = file_size;
        let mut cur_cluster = first_cluster;
        let mut hops = 0usize;

        while remaining > 0 && cur_cluster >= 2 && cur_cluster < 0xFFF8 && hops < 65_536 {
            let clus_off = data_offset + (cur_cluster as u64 - 2) * cluster_bytes;
            img.seek(SeekFrom::Start(clus_off))
                .and_then(|_| img.read_exact(&mut cluster_buf))
                .map_err(|e| format!("读取簇数据失败: {e}"))?;
            let to_write = (remaining as usize).min(cluster_buf.len());
            out.write_all(&cluster_buf[..to_write])
                .map_err(|e| format!("写入回收文件失败: {e}"))?;
            remaining -= to_write as u64;

            let fat_idx = cur_cluster as usize * 2;
            if fat_idx + 2 > fat.len() {
                break;
            }
            cur_cluster = u16::from_le_bytes([fat[fat_idx], fat[fat_idx + 1]]);
            hops += 1;
        }
        out.flush().map_err(|e| format!("刷新回收文件失败: {e}"))?;
        total_written += file_size;
        extracted += 1;
    }

    Ok(extracted)
}

fn make_short_name_83(name: &str, unique_idx: usize) -> [u8; 11] {
    let mut out = [b' '; 11];
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (name, ""),
    };
    let clean_stem: Vec<u8> = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase() as u8)
        .collect();
    let clean_ext: Vec<u8> = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase() as u8)
        .take(3)
        .collect();

    let suffix = format!("~{}", unique_idx % 10_000);
    let prefix_len = 8usize.saturating_sub(suffix.len());
    let mut pos = 0usize;
    if clean_stem.is_empty() {
        for &b in b"FILE".iter().take(prefix_len) {
            out[pos] = b;
            pos += 1;
        }
    } else {
        for &b in clean_stem.iter().take(prefix_len) {
            out[pos] = b;
            pos += 1;
        }
    }
    for b in suffix.bytes() {
        if pos < 8 {
            out[pos] = b;
            pos += 1;
        }
    }
    for (i, &b) in clean_ext.iter().enumerate() {
        out[8 + i] = b;
    }
    out
}

fn decode_short_name_83(raw: &[u8; 11]) -> String {
    let stem = String::from_utf8_lossy(&raw[0..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&raw[8..11]).trim_end().to_string();
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

fn vfat_checksum(short_name: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short_name {
        sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(b);
    }
    sum
}

pub fn percent_encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len() * 2);
    for b in name.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn write_stream_pipe_response<W: Write>(
    writer: &mut W,
    filename: &str,
    total_bytes: Option<u64>,
) -> io::Result<()> {
    let ascii_fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded = percent_encode_filename(filename);
    let mut header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Disposition: attachment; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n"
    );
    if let Some(len) = total_bytes {
        header.push_str(&format!("Content-Length: {len}\r\n"));
    }
    header.push_str("\r\n");
    writer.write_all(header.as_bytes())?;
    writer.flush()
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
