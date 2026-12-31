//! HDMI USB UAC 音频采集与低延迟流式转发模块（纯 Rust 零外部依赖）
//!
//! 当 MS2109 / MS2130 HDMI 采集棒插入载板 `J_CAP` 后，Linux 除生成 `/dev/video0` 外，
//! 还会同步枚举一个标准 USB Audio Class (UAC) 录音设备（如 `/dev/snd/pcmC1D0c`）。
//!
//! 采集级联策略（适配 Luckfox Pico Mini B 精简 Buildroot 零 `libasound` 环境）：
//! 1. 若用户指定 `--audio-cmd` 或系统已装 `arecord`，直接拉起低开销原始 PCM 采集管道；
//! 2. 否则直接通过纯 Rust Linux ALSA PCM 内核 `ioctl`（`SNDRV_PCM_IOCTL_*`）打开 `/dev/snd/pcmC{card}D{dev}c`；
//! 3. 同时支持 `POST /api/audio/ingest` 外部推送与 `POST /api/audio/test-tone` 440Hz/880Hz 内置测试音，
//!    便于在无 HDMI 音源或 macOS 开发环境下端到端验证网页 Web Audio 播放链路。
//!
//! 转发协议：
//! - `GET /api/audio/stream`：HTTP 流式 PCM（`audio/L16; rate=48000; channels=2`，16-bit LE），
//!   兼容任意 HTTP 反向代理与浏览器 `fetch().body.getReader()` 低延迟直播；
//! - `GET /ws/audio`：纯 Rust RFC 6455 WebSocket 二进制帧（Opcode `0x02`）实时推送 S16LE PCM 切片。

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::json::escape_json_str;

pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
pub const DEFAULT_CHANNELS: u16 = 2;
/// 20ms 切片：48000 Hz * 2 ch * 2 bytes * 0.020 s = 3840 bytes（极低延迟且包头开销小）
pub const CHUNK_FRAMES: usize = 960;
pub const CHUNK_BYTES: usize = CHUNK_FRAMES * (DEFAULT_CHANNELS as usize) * 2;
pub const MAX_AUDIO_CLIENTS: usize = 3;
const BROADCAST_RING_CAP: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub card: u32,
    pub device: u32,
    pub name: String,
    pub pcm_path: PathBuf,
    pub is_usb_capture: bool,
}

#[derive(Debug, Clone)]
pub struct AudioStatus {
    pub enabled: bool,
    pub device_present: bool,
    pub capture_active: bool,
    pub backend: String,
    pub device_name: String,
    pub device_path: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub active_listeners: usize,
    pub max_listeners: usize,
    pub chunks_published: u64,
    pub bytes_published: u64,
    pub last_error: String,
}

struct BroadcastState {
    seq: u64,
    ring: VecDeque<(u64, Arc<Vec<u8>>)>,
    backend: String,
    capture_active: bool,
    last_error: String,
}

pub struct AudioListenerGuard {
    manager: Arc<AudioManager>,
}

impl Drop for AudioListenerGuard {
    fn drop(&mut self) {
        // [FW-P1-1 FIXED] 在 broadcast 锁内原子递减监听数并决策停止，彻底消除重连 TOCTOU 竞态
        if let Ok(_g) = self.manager.broadcast.lock() {
            let prev = self.manager.active_listeners.fetch_sub(1, Ordering::AcqRel);
            if prev <= 1 {
                self.manager.stop_signal.store(true, Ordering::Release);
                self.manager.cv.notify_all();
            }
        }
    }
}

pub struct AudioManager {
    configured_dev: Option<PathBuf>,
    audio_cmd: Option<String>,
    sample_rate: u32,
    channels: u16,
    max_listeners: usize,
    enabled: AtomicBool,
    active_listeners: AtomicUsize,
    worker_running: AtomicBool,
    stop_signal: AtomicBool,
    chunks_published: AtomicU64,
    bytes_published: AtomicU64,
    broadcast: Mutex<BroadcastState>,
    cv: Condvar,
}

impl AudioManager {
    pub fn new(
        configured_dev: Option<PathBuf>,
        audio_cmd: Option<String>,
        sample_rate: u32,
        channels: u16,
        max_listeners: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            configured_dev,
            audio_cmd,
            sample_rate: sample_rate.clamp(8_000, 96_000),
            channels: channels.clamp(1, 2),
            max_listeners: max_listeners.max(1),
            enabled: AtomicBool::new(true),
            active_listeners: AtomicUsize::new(0),
            worker_running: AtomicBool::new(false),
            stop_signal: AtomicBool::new(false),
            chunks_published: AtomicU64::new(0),
            bytes_published: AtomicU64::new(0),
            broadcast: Mutex::new(BroadcastState {
                seq: 0,
                ring: VecDeque::with_capacity(BROADCAST_RING_CAP),
                backend: "idle".to_string(),
                capture_active: false,
                last_error: String::new(),
            }),
            cv: Condvar::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
        if !on {
            self.stop_signal.store(true, Ordering::Release);
            self.cv.notify_all();
        }
    }

    /// 探测当前最佳 USB UAC HDMI 采集声卡（优先匹配 MS2109/MS2130/USB Capture）
    pub fn detect_device(&self) -> Option<AudioDeviceInfo> {
        if let Some(ref p) = self.configured_dev {
            let path_str = p.to_string_lossy();
            if p.exists() {
                let (card, dev) = parse_pcm_card_dev(&path_str).unwrap_or((1, 0));
                return Some(AudioDeviceInfo {
                    card,
                    device: dev,
                    name: format!("Custom ALSA ({})", p.display()),
                    pcm_path: p.clone(),
                    is_usb_capture: true,
                });
            }
            return None;
        }
        detect_best_uac_capture_device()
    }

    pub fn status(&self) -> AudioStatus {
        let detected = self.detect_device();
        let (backend, capture_active, last_error) = self
            .broadcast
            .lock()
            .map(|g| (g.backend.clone(), g.capture_active, g.last_error.clone()))
            .unwrap_or_else(|_| ("idle".to_string(), false, String::new()));

        let (device_present, device_name, device_path) = match detected {
            Some(d) => (true, d.name, d.pcm_path.display().to_string()),
            None => (
                false,
                "未检测到 USB UAC 采集声卡".to_string(),
                self.configured_dev
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "/dev/snd/pcmC*D0c".to_string()),
            ),
        };

        AudioStatus {
            enabled: self.is_enabled(),
            device_present,
            capture_active,
            backend,
            device_name,
            device_path,
            sample_rate: self.sample_rate,
            channels: self.channels,
            active_listeners: self.active_listeners.load(Ordering::Relaxed),
            max_listeners: self.max_listeners,
            chunks_published: self.chunks_published.load(Ordering::Relaxed),
            bytes_published: self.bytes_published.load(Ordering::Relaxed),
            last_error,
        }
    }

    pub fn status_json(&self) -> String {
        let st = self.status();
        format!(
            r#"{{"enabled":{},"device_present":{},"capture_active":{},"backend":"{}","device_name":"{}","device_path":"{}","sample_rate":{},"channels":{},"active_listeners":{},"max_listeners":{},"chunks_published":{},"bytes_published":{},"last_error":"{}"}}"#,
            st.enabled,
            st.device_present,
            st.capture_active,
            escape_json_str(&st.backend),
            escape_json_str(&st.device_name),
            escape_json_str(&st.device_path),
            st.sample_rate,
            st.channels,
            st.active_listeners,
            st.max_listeners,
            st.chunks_published,
            st.bytes_published,
            escape_json_str(&st.last_error),
        )
    }

    /// 获取当前最新音频帧序号（新客户端接入从队尾开始收听，不回放陈旧缓冲）
    pub fn latest_seq(&self) -> u64 {
        self.broadcast.lock().map(|g| g.seq).unwrap_or(0)
    }

    /// 推送一段 16-bit LE PCM 音频帧并唤醒全部在线收听客户端
    pub fn publish_pcm(&self, pcm: Vec<u8>) -> Result<u64, String> {
        if pcm.is_empty() {
            return Err("PCM 音频数据为空".to_string());
        }
        let frame_align = (self.channels as usize).max(1) * 2;
        if pcm.len() % frame_align != 0 {
            return Err(format!(
                "PCM 16-bit LE 数据长度必须按 {frame_align} 字节帧对齐（{}ch）",
                self.channels
            ));
        }
        let len = pcm.len() as u64;
        let arc = Arc::new(pcm);
        let seq = {
            let mut g = self
                .broadcast
                .lock()
                .map_err(|_| "音频广播锁异常".to_string())?;
            g.seq += 1;
            let seq = g.seq;
            if g.ring.len() >= BROADCAST_RING_CAP {
                g.ring.pop_front();
            }
            g.ring.push_back((seq, arc));
            seq
        };
        self.chunks_published.fetch_add(1, Ordering::Relaxed);
        self.bytes_published.fetch_add(len, Ordering::Relaxed);
        self.cv.notify_all();
        Ok(seq)
    }

    /// 合成一段悦耳双音（440Hz -> 660Hz 淡入淡出）用于验证浏览器音频回放；
    /// 限制单次不超过 600ms（<= 30 帧，不溢出 32 帧环形缓冲）并轻微节拍化避免前端突发重叠。
    pub fn emit_test_tone(&self, duration_ms: u32) -> Result<(usize, u32), String> {
        let ms = duration_ms.clamp(100, 600);
        let total_frames = ((self.sample_rate as u64 * ms as u64) / 1000) as usize;
        let mut emitted = 0usize;
        let mut frame_idx = 0usize;
        let half = total_frames / 2;

        while frame_idx < total_frames {
            let n = CHUNK_FRAMES.min(total_frames - frame_idx);
            let mut chunk = Vec::with_capacity(n * (self.channels as usize) * 2);
            for i in 0..n {
                let g = frame_idx + i;
                let freq = if g < half { 440.0_f64 } else { 659.25_f64 };
                let t = g as f64 / self.sample_rate as f64;
                let env_in = (g as f64 / (self.sample_rate as f64 * 0.015)).min(1.0);
                let env_out = ((total_frames - g) as f64 / (self.sample_rate as f64 * 0.025)).min(1.0);
                let sample = ((2.0 * std::f64::consts::PI * freq * t).sin()
                    * 0.28
                    * env_in
                    * env_out
                    * i16::MAX as f64) as i16;
                let bytes = sample.to_le_bytes();
                for _ in 0..self.channels {
                    chunk.extend_from_slice(&bytes);
                }
            }
            self.publish_pcm(chunk)?;
            emitted += 1;
            frame_idx += n;
        }
        Ok((emitted, ms))
    }

    /// 注册一个实时音频收听者；若当前尚无采集线程则自动拉起（broadcast 锁串行化杜绝 TOCTOU）
    pub fn try_acquire_listener(self: &Arc<Self>) -> Option<AudioListenerGuard> {
        if !self.is_enabled() {
            return None;
        }
        let need_spawn = {
            let Ok(_g) = self.broadcast.lock() else {
                return None;
            };
            let cur = self.active_listeners.load(Ordering::Acquire);
            if cur >= self.max_listeners {
                return None;
            }
            self.active_listeners.store(cur + 1, Ordering::Release);
            self.stop_signal.store(false, Ordering::Release);
            self.worker_running
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        };
        if need_spawn {
            self.spawn_capture_worker();
        }
        Some(AudioListenerGuard {
            manager: Arc::clone(self),
        })
    }

    /// 阻塞等待下一包序号大于 `last_seq` 的 PCM 切片
    pub fn wait_next_chunk(&self, last_seq: u64, timeout: Duration) -> Option<(u64, Arc<Vec<u8>>)> {
        let Ok(mut g) = self.broadcast.lock() else {
            return None;
        };
        if let Some(found) = g.ring.iter().find(|(s, _)| *s > last_seq).cloned() {
            return Some(found);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() || !self.is_enabled() {
                return None;
            }
            let Ok((guard, wait_res)) = self.cv.wait_timeout(g, rem) else {
                return None;
            };
            g = guard;
            if let Some(found) = g.ring.iter().find(|(s, _)| *s > last_seq).cloned() {
                return Some(found);
            }
            if wait_res.timed_out() {
                return None;
            }
        }
    }

    fn set_worker_state(&self, backend: &str, active: bool, err: Option<String>) {
        if let Ok(mut g) = self.broadcast.lock() {
            g.backend = backend.to_string();
            g.capture_active = active;
            if let Some(e) = err {
                g.last_error = e;
            } else if active {
                g.last_error.clear();
            }
        }
    }

    fn spawn_capture_worker(self: &Arc<Self>) {
        let mgr = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("kvm-audio-cap".to_string())
            .stack_size(192 * 1024)
            .spawn(move || loop {
                mgr.run_capture_loop();
                let should_exit = if let Ok(mut g) = mgr.broadcast.lock() {
                    if mgr.active_listeners.load(Ordering::Acquire) > 0 && mgr.is_enabled() {
                        mgr.stop_signal.store(false, Ordering::Release);
                        false
                    } else {
                        g.backend = "idle".to_string();
                        g.capture_active = false;
                        mgr.worker_running.store(false, Ordering::Release);
                        true
                    }
                } else {
                    mgr.worker_running.store(false, Ordering::Release);
                    true
                };
                if should_exit {
                    break;
                }
            });
    }

    fn run_capture_loop(&self) {
        while !self.stop_signal.load(Ordering::Acquire) && self.is_enabled() {
            // 1. 自定义采集命令优先
            if let Some(ref cmd) = self.audio_cmd {
                if let Err(e) = self.run_pipe_command("custom-cmd", "sh", &["-c", cmd]) {
                    self.set_worker_state("custom-cmd", false, Some(e));
                    thread::sleep(Duration::from_millis(800));
                }
                continue;
            }

            let Some(dev) = self.detect_device() else {
                // 无物理 UAC 声卡时保持低功耗待机（仍可接受 /api/audio/ingest 与 test-tone 推送）
                self.set_worker_state("standby-no-uac", false, None);
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            // 2. 优先尝试 `arecord`（若系统安装了 alsa-utils，自动做采样率/声道重采样 plug）
            if has_arecord_binary() {
                let hw_spec = format!("plughw:{},{}", dev.card, dev.device);
                let rate_s = self.sample_rate.to_string();
                let ch_s = self.channels.to_string();
                let args = [
                    "-q", "-D", &hw_spec, "-f", "S16_LE", "-r", &rate_s, "-c", &ch_s, "-t", "raw",
                ];
                match self.run_pipe_command("arecord", "arecord", &args) {
                    Ok(()) => continue,
                    Err(e) => {
                        self.set_worker_state("arecord-fallback", false, Some(e));
                    }
                }
            }

            // 3. 纯 Rust Linux ALSA PCM 内核直驱（零 libasound / 零 arecord 依赖，支持 1ch->2ch 自动降级！）
            #[cfg(target_os = "linux")]
            {
                self.set_worker_state("linux-alsa-ioctl", true, None);
                match linux_alsa::capture_pcm_loop(
                    &dev.pcm_path,
                    self.sample_rate,
                    self.channels,
                    &self.stop_signal,
                    || self.is_enabled(),
                    |chunk| {
                        let _ = self.publish_pcm(chunk);
                    },
                ) {
                    Ok(()) => continue,
                    Err(e) => {
                        self.set_worker_state("alsa-error", false, Some(e));
                        thread::sleep(Duration::from_millis(1200));
                        continue;
                    }
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                self.set_worker_state("simulated", false, None);
                thread::sleep(Duration::from_millis(500));
            }
        }
    }

    fn run_pipe_command(&self, label: &str, prog: &str, args: &[&str]) -> Result<(), String> {
        use std::io::Read;
        let mut child = Command::new(prog)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 {prog} 失败: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{prog} 未返回 stdout"))?;

        self.set_worker_state(label, true, None);
        let chunk_sz = CHUNK_FRAMES * (self.channels as usize) * 2;
        let mut buf = vec![0u8; chunk_sz];

        while !self.stop_signal.load(Ordering::Acquire) && self.is_enabled() {
            let mut filled = 0usize;
            while filled < chunk_sz {
                match stdout.read(&mut buf[filled..]) {
                    Ok(0) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("{prog} 采集流意外结束"));
                    }
                    Ok(n) => filled += n,
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("读取 {prog} PCM 失败: {e}"));
                    }
                }
            }
            let _ = self.publish_pcm(buf.clone());
        }

        let _ = child.kill();
        let _ = child.wait();
        Ok(())
    }
}

fn has_arecord_binary() -> bool {
    static CHECKED: AtomicBool = AtomicBool::new(false);
    static PRESENT: AtomicBool = AtomicBool::new(false);
    if !CHECKED.load(Ordering::Acquire) {
        let ok = Path::new("/usr/bin/arecord").exists() || Path::new("/bin/arecord").exists();
        PRESENT.store(ok, Ordering::Release);
        CHECKED.store(true, Ordering::Release);
    }
    PRESENT.load(Ordering::Acquire)
}

/// 解析 `/proc/asound/cards` 文本，返回 `(card_id, card_name)` 列表
pub fn parse_proc_asound_cards(text: &str) -> Vec<(u32, String)> {
    let mut cards = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 标准格式: " 1 [MS2109         ]: USB-Audio - MS2109"
        let Some(first_space) = trimmed.find(|c: char| c.is_whitespace()) else {
            continue;
        };
        let Ok(card_id) = trimmed[..first_space].parse::<u32>() else {
            continue;
        };
        let desc = trimmed[first_space..].trim().to_string();
        cards.push((card_id, desc));
    }
    cards
}

/// 从设备路径（如 `/dev/snd/pcmC1D0c`）提取 `(card, dev)`
pub fn parse_pcm_card_dev(path: &str) -> Option<(u32, u32)> {
    let fname = Path::new(path).file_name()?.to_str()?;
    let rest = fname.strip_prefix("pcmC")?;
    let (card_s, tail) = rest.split_once('D')?;
    let dev_s = tail.strip_suffix('c')?;
    Some((card_s.parse().ok()?, dev_s.parse().ok()?))
}

/// 判断 ALSA 声卡描述是否为 USB HDMI 采集棒（MS2109 / MS2130 / USB-Audio / Capture）
pub fn is_usb_capture_card(desc: &str) -> bool {
    let lower = desc.to_ascii_lowercase();
    lower.contains("usb-audio")
        || lower.contains("ms2109")
        || lower.contains("ms2130")
        || lower.contains("macrosilicon")
        || lower.contains("capture")
        || lower.contains("hdmi")
        || lower.contains("uac")
}

fn capture_identity(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["ms2109", "ms2130", "hdmi", "capture"].iter().any(|tag| name.contains(tag))
}

fn usb_card_name(card: u32) -> Option<String> {
    let device = PathBuf::from(format!("/sys/class/sound/card{card}/device")).canonicalize().ok()?;
    let usb = device.ancestors().find(|p| p.join("idVendor").exists())?;
    let vid = fs::read_to_string(usb.join("idVendor")).ok()?;
    let pid = fs::read_to_string(usb.join("idProduct")).ok()?;
    if (vid.trim(), pid.trim()) == ("534d", "2109") {
        return Some("MS2109 USB Audio".into());
    }
    let name = fs::read_to_string(usb.join("product")).ok()?;
    capture_identity(&name).then(|| name.trim().to_owned())
}

/// 精简内核可能不提供 /proc/asound/cards。只自动选择有采集棒标识的录音端点。
pub fn detect_best_uac_capture_device() -> Option<AudioDeviceInfo> {
    let cards = fs::read_to_string("/proc/asound/cards")
        .map(|s| parse_proc_asound_cards(&s)).unwrap_or_default();
    fs::read_dir("/dev/snd").ok()?.filter_map(|entry| {
        let pcm_path = entry.ok()?.path();
        let (card, device) = parse_pcm_card_dev(pcm_path.to_str()?)?;
        let name = usb_card_name(card).or_else(|| {
            cards.iter().find(|(n, desc)| *n == card && capture_identity(desc))
                .map(|(_, desc)| desc.to_owned())
        })?;
        Some(AudioDeviceInfo { card, device, name, pcm_path, is_usb_capture: true })
    }).min_by_key(|info| (info.card, info.device))
}

// =============================================================================
// 纯 Rust RFC 6455 WebSocket 握手与二进制帧打包（零外部依赖，支持 /ws/audio）
// =============================================================================

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// RFC 6455 `Sec-WebSocket-Accept` 计算（内置标准 FIPS 180-4 SHA-1 + Base64）
pub fn compute_ws_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1_digest(&input);
    base64_encode(&digest)
}

/// 构造 RFC 6455 二进制数据帧（Server -> Client 无需 Masking，opcode = 0x82）
pub fn build_ws_binary_frame(payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut out = Vec::with_capacity(len + 10);
    out.push(0x82); // FIN=1, Opcode=2 (Binary)
    if len < 126 {
        out.push(len as u8);
    } else if len <= 0xFFFF {
        out.push(126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// 构造 RFC 6455 文本帧（用于发送 JSON 音频参数元数据，opcode = 0x81）
pub fn build_ws_text_frame(text: &str) -> Vec<u8> {
    let mut frame = build_ws_binary_frame(text.as_bytes());
    frame[0] = 0x81; // FIN=1, Opcode=1 (Text)
    frame
}

/// 向原始 TCP/HTTP Writer 写入 RFC 6455 `101 Switching Protocols` 响应头
pub fn write_ws_handshake<W: Write>(writer: &mut W, client_key: &str) -> std::io::Result<()> {
    let accept = compute_ws_accept_key(client_key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer.write_all(resp.as_bytes())?;
    writer.flush()
}

/// 标准 SHA-1（仅用于 RFC 6455 WebSocket 握手协议规范）
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// =============================================================================
// 纯 Rust Linux ALSA PCM 内核直驱（无需 libasound.so / arecord，直连 /dev/snd/pcmC*D*c）
// =============================================================================
#[cfg(target_os = "linux")]
mod linux_alsa {
    use std::fs::OpenOptions;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::CHUNK_FRAMES;

    #[cfg(any(target_env = "musl", target_env = "uclibc"))]
    type IoctlReq = i32;
    #[cfg(not(any(target_env = "musl", target_env = "uclibc")))]
    type IoctlReq = usize;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SndMask {
        bits: [u32; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SndInterval {
        min: u32,
        max: u32,
        flags: u32, // openmin:1, openmax:1, integer:1, empty:1
    }

    /// 精确对应 Linux `include/uapi/sound/asound.h` `struct snd_pcm_hw_params` (608 字节，ARM32 与 64 位同尺寸)
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SndPcmHwParams {
        flags: u32,
        masks: [SndMask; 3],
        mres: [SndMask; 5],
        intervals: [SndInterval; 12],
        ires: [SndInterval; 9],
        rmask: u32,
        cmask: u32,
        info: u32,
        msbits: u32,
        rate_num: u32,
        rate_den: u32,
        fifo_size: usize,
        reserved: [u8; 64],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SndXferi {
        result: isize,
        buf: *mut u8,
        frames: usize,
    }

    // ALSA PCM 常量
    const SNDRV_PCM_ACCESS_RW_INTERLEAVED: usize = 3;
    const SNDRV_PCM_FORMAT_S16_LE: usize = 2;

    const PARAM_ACCESS: usize = 0;
    const PARAM_FORMAT: usize = 1;
    const PARAM_SUBFORMAT: usize = 2;
    const PARAM_CHANNELS: usize = 2; // intervals[2] (8..19 -> idx = p - 8)
    const PARAM_RATE: usize = 3;
    const PARAM_PERIOD_SIZE: usize = 5;
    const PARAM_PERIODS: usize = 7;

    const fn ioctl_dir_type_nr_size(dir: u32, ty: u8, nr: u8, size: usize) -> IoctlReq {
        ((dir << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | (nr as u32)) as IoctlReq
    }

    const SNDRV_PCM_IOCTL_HW_PARAMS: IoctlReq =
        ioctl_dir_type_nr_size(3, b'A', 0x11, std::mem::size_of::<SndPcmHwParams>());
    const SNDRV_PCM_IOCTL_PREPARE: IoctlReq = ioctl_dir_type_nr_size(0, b'A', 0x40, 0);
    const SNDRV_PCM_IOCTL_START: IoctlReq = ioctl_dir_type_nr_size(0, b'A', 0x42, 0);
    const SNDRV_PCM_IOCTL_READI_FRAMES: IoctlReq =
        ioctl_dir_type_nr_size(2, b'A', 0x51, std::mem::size_of::<SndXferi>());

    extern "C" {
        fn ioctl(fd: i32, request: IoctlReq, ...) -> i32;
    }

    fn init_hw_params_any() -> SndPcmHwParams {
        let full_mask = SndMask {
            bits: [0xFFFF_FFFF; 8],
        };
        let zero_mask = SndMask { bits: [0; 8] };
        let full_int = SndInterval {
            min: 0,
            max: u32::MAX,
            flags: 0,
        };
        let zero_int = SndInterval {
            min: 0,
            max: 0,
            flags: 0,
        };
        SndPcmHwParams {
            flags: 0,
            masks: [full_mask; 3],
            mres: [zero_mask; 5],
            intervals: [full_int; 12],
            ires: [zero_int; 9],
            rmask: 0xFFFF_FFFF,
            cmask: 0,
            info: 0,
            msbits: 0,
            rate_num: 0,
            rate_den: 0,
            fifo_size: 0,
            reserved: [0u8; 64],
        }
    }

    fn set_mask(p: &mut SndPcmHwParams, idx: usize, bit: usize) {
        p.masks[idx].bits = [0; 8];
        p.masks[idx].bits[bit / 32] = 1u32 << (bit % 32);
    }

    fn set_interval_val(p: &mut SndPcmHwParams, idx: usize, val: u32) {
        p.intervals[idx] = SndInterval {
            min: val,
            max: val,
            flags: 4, // integer = 1
        };
    }

    fn set_interval_range(p: &mut SndPcmHwParams, idx: usize, min: u32, max: u32) {
        p.intervals[idx] = SndInterval {
            min,
            max,
            flags: 4,
        };
    }

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x0001;
    const POLLHUP: i16 = 0x0010;
    const POLLNVAL: i16 = 0x0020;

    fn start_capture(fd: i32) -> Result<(), String> {
        for (request, op) in [(SNDRV_PCM_IOCTL_PREPARE, "PREPARE"), (SNDRV_PCM_IOCTL_START, "START")] {
            // SAFETY: both requests operate on the open capture descriptor without a payload.
            if unsafe { ioctl(fd, request) } < 0 {
                return Err(format!("ALSA {op} 失败 {}", std::io::Error::last_os_error()));
            }
        }
        Ok(())
    }
    const O_NONBLOCK: i32 = 0x800;

    extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }

    pub fn capture_pcm_loop<F, G>(
        path: &Path,
        sample_rate: u32,
        channels: u16,
        stop_signal: &AtomicBool,
        is_enabled: F,
        mut on_chunk: G,
    ) -> Result<(), String>
    where
        F: Fn() -> bool,
        G: FnMut(Vec<u8>),
    {
        use std::os::unix::fs::OpenOptionsExt;

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .map_err(|e| format!("打开 ALSA 设备 {} 失败: {e}", path.display()))?;
        let fd = file.as_raw_fd();

        // [FW-P1-6 FIXED] 优先配置目标声道数；若廉价 MS2109 仅支持单声道，则自动降级 1ch 并实时复制为双声道
        let mut actual_ch = channels;
        let try_hw = |ch: u16| -> Result<(), std::io::Error> {
            let mut hw = init_hw_params_any();
            set_mask(&mut hw, PARAM_ACCESS, SNDRV_PCM_ACCESS_RW_INTERLEAVED);
            set_mask(&mut hw, PARAM_FORMAT, SNDRV_PCM_FORMAT_S16_LE);
            set_mask(&mut hw, PARAM_SUBFORMAT, 0); // STD
            set_interval_val(&mut hw, PARAM_CHANNELS, ch as u32);
            set_interval_val(&mut hw, PARAM_RATE, sample_rate);
            set_interval_range(&mut hw, PARAM_PERIOD_SIZE, 256, CHUNK_FRAMES as u32 * 2);
            set_interval_range(&mut hw, PARAM_PERIODS, 2, 8);
            // SAFETY: hw 与内核 struct snd_pcm_hw_params ABI 精确对齐
            if unsafe { ioctl(fd, SNDRV_PCM_IOCTL_HW_PARAMS, &mut hw) } < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        };

        if let Err(err2) = try_hw(channels) {
            if channels == 2 && try_hw(1).is_ok() {
                actual_ch = 1;
            } else {
                return Err(format!(
                    "ALSA HW_PARAMS 配置失败 ({sample_rate}Hz/{channels}ch): {err2}"
                ));
            }
        }
        start_capture(fd)?;

        let hw_frame_bytes = (actual_ch as usize) * 2;
        let mut buf = vec![0u8; CHUNK_FRAMES * hw_frame_bytes];
        while !stop_signal.load(Ordering::Acquire) && is_enabled() {
            let mut pfd = PollFd {
                fd,
                events: POLLIN,
                revents: 0,
            };
            let prc = unsafe { poll(&mut pfd, 1, 100) };
            if prc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("ALSA poll 失败 {err}"));
            }
            if pfd.revents & (POLLHUP | POLLNVAL) != 0 {
                return Err(format!("ALSA 设备断开，poll 事件 {:#x}", pfd.revents));
            }
            if prc == 0 {
                continue;
            }
            let mut xfer = SndXferi {
                result: 0,
                buf: buf.as_mut_ptr(),
                frames: CHUNK_FRAMES,
            };
            // SAFETY: buf 有效且大小等于 CHUNK_FRAMES * hw_frame_bytes
            let rc = unsafe { ioctl(fd, SNDRV_PCM_IOCTL_READI_FRAMES, &mut xfer) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::WouldBlock {
                    continue;
                }
                // EPIPE (32) = overrun，poll 前须重新启动采集
                if err.raw_os_error() == Some(32) {
                    start_capture(fd)?;
                    continue;
                }
                return Err(format!("ALSA READI_FRAMES 失败: {err}"));
            }
            let got = xfer.result.max(0) as usize;
            if got > 0 {
                if actual_ch == 1 && channels == 2 {
                    let mut stereo = Vec::with_capacity(got * 4);
                    for s in buf[..got * 2].chunks_exact(2) {
                        stereo.extend_from_slice(s);
                        stereo.extend_from_slice(s);
                    }
                    on_chunk(stereo);
                } else {
                    on_chunk(buf[..got * hw_frame_bytes].to_vec());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ws_accept_key_rfc6455_official_vector() {
        // RFC 6455 Section 1.3 官方测试向量
        let accept = compute_ws_accept_key("dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn test_ws_binary_and_text_framing() {
        let small = build_ws_binary_frame(&[1, 2, 3, 4]);
        assert_eq!(small, vec![0x82, 4, 1, 2, 3, 4]);

        let medium_payload = vec![0x5Au8; CHUNK_BYTES]; // 3840 bytes -> 16-bit ext len
        let medium = build_ws_binary_frame(&medium_payload);
        assert_eq!(medium[0], 0x82);
        assert_eq!(medium[1], 126);
        assert_eq!(u16::from_be_bytes([medium[2], medium[3]]) as usize, CHUNK_BYTES);
        assert_eq!(medium.len(), 4 + CHUNK_BYTES);

        let txt = build_ws_text_frame(r#"{"rate":48000}"#);
        assert_eq!(txt[0], 0x81);
    }

    #[test]
    fn test_asound_card_parser_and_usb_detection() {
        let sample = "\
 0 [rv1106acodec   ]: rv1106-acodec - rv1106-acodec\n\
                      rv1106-acodec\n\
 1 [MS2109         ]: USB-Audio - MS2109\n\
                      MACROSILICON MS2109 at usb-ffb00000.usb-1.1, high speed\n";
        let cards = parse_proc_asound_cards(sample);
        assert!(!capture_identity("USB-Audio - USB Microphone"));
        assert!(capture_identity("MS2130"));
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].0, 0);
        assert!(!is_usb_capture_card(&cards[0].1));
        assert_eq!(cards[1].0, 1);
        assert!(is_usb_capture_card(&cards[1].1));
        assert_eq!(parse_pcm_card_dev("/dev/snd/pcmC1D0c"), Some((1, 0)));
    }

    #[test]
    fn test_audio_manager_publish_and_test_tone() {
        let mgr = AudioManager::new(None, None, DEFAULT_SAMPLE_RATE, DEFAULT_CHANNELS, 2);
        let (chunks, actual_ms) = mgr.emit_test_tone(120).expect("emit test tone");
        assert!(chunks >= 5);
        assert_eq!(actual_ms, 120);
        let st = mgr.status();
        assert_eq!(st.sample_rate, 48_000);
        assert_eq!(st.channels, 2);
        assert_eq!(st.chunks_published, chunks as u64);
        assert!(st.bytes_published > 10_000);

        let (seq, data) = mgr
            .wait_next_chunk(0, Duration::from_millis(50))
            .expect("chunk available");
        assert_eq!(seq, 1);
        assert_eq!(data.len(), CHUNK_BYTES);
    }

    #[test]
    fn test_audio_publish_pcm_frame_alignment_and_cap() {
        let mgr = AudioManager::new(None, None, DEFAULT_SAMPLE_RATE, DEFAULT_CHANNELS, 2);
        // Non-4-byte-aligned buffers must be rejected cleanly (stereo 16-bit = 4 bytes/frame)
        assert!(mgr.publish_pcm(vec![1u8, 2, 3]).is_err());
        assert!(mgr.publish_pcm(vec![1u8, 2, 3, 4, 5, 6]).is_err());
        let seq = mgr
            .publish_pcm(vec![1u8, 2, 3, 4, 5, 6, 7, 8])
            .expect("aligned publish");
        assert_eq!(seq, 1);
        let (_, data) = mgr.wait_next_chunk(0, Duration::from_millis(50)).unwrap();
        assert_eq!(data.len(), 8);
        // Cap test tone to 600ms max
        let (_chunks, actual_ms) = mgr.emit_test_tone(5000).expect("capped tone");
        assert_eq!(actual_ms, 600);
        assert_eq!(mgr.latest_seq(), mgr.status().chunks_published);
    }
}
