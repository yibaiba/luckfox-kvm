//! 阶段二视频子系统：MS2109 HDMI 采集棒 (`/dev/video0`) & 零积压 MJPEG 分发中心
//!
//! 借鉴 PiKVM (ustreamer)、One-KVM、RustyNanoKVM、LuckfoxTECH/kvm 避坑经验：
//! 1. **避开 ARMv7 32位 musl `time64_t` V4L2 ioctl ABI 陷阱**：
//!    支持通过命名管道 (`--video-pipe`) 或 `POST /api/video/ingest` 接收来自原生 uClibc `ffmpeg` /
//!    `ustreamer` / `v4l2-ctl` / RKMPI 编码子进程的 MJPEG 裸流，彻底避免跨 libc FFI/ioctl 崩坏。
//! 2. **MS2109 坏帧过滤**：
//!    廉价 MS2109 在分辨率切换或静态画面压缩偶发半帧/错帧；发布前严格校验 JPEG 帧头 `FF D8`
//!    与帧尾 `FF D9`，丢弃残缺帧防止浏览器 `<img>` MJPEG 流卡死。
//! 3. **Drop-Oldest 最新帧单槽广播（O(1) 内存）**：
//!    永远只保留最新一帧 JPEG（约 30KB~150KB），慢速浏览器客户端不会堆积队列导致数秒延迟螺旋，
//!    也绝不会撑爆 64MB RAM。
//! 4. **并发推流人数上限 + 信号丢失看门狗**：
//!    超 3 秒无新帧自动标记 `signal-lost`；限制最大并发 MJPEG 客户端数防 OOM。

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const MJPEG_BOUNDARY: &str = "luckfoxframe";
pub const MAX_JPEG_FRAME_BYTES: usize = 512 * 1024; // 单帧上限 512KB，适配 64MB RAM
const SIGNAL_TIMEOUT_SECS: u64 = 4;

/// 视频画质/帧率档位（支持采集端切换 + 推流端帧率节流）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoProfile {
    Hd1080p,
    Smooth720p,
    Eco480p,
}

impl VideoProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "1080p" | "hd" | "hd_1080p" => Some(Self::Hd1080p),
            "720p" | "smooth" | "smooth_720p" => Some(Self::Smooth720p),
            "480p" | "eco" | "eco_480p" => Some(Self::Eco480p),
            _ => None,
        }
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::Hd1080p => "1080p",
            Self::Smooth720p => "720p",
            Self::Eco480p => "480p",
        }
    }

    pub fn resolution(&self) -> &'static str {
        match self {
            Self::Hd1080p => "1920x1080",
            Self::Smooth720p => "1280x720",
            Self::Eco480p => "640x480",
        }
    }

    pub fn target_fps(&self) -> u32 {
        match self {
            Self::Hd1080p => 15,
            Self::Smooth720p => 30,
            Self::Eco480p => 15,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Hd1080p => "1080p 清晰 (15fps)",
            Self::Smooth720p => "720p 流畅 (30fps)",
            Self::Eco480p => "480p 省流 (15fps)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoStatus {
    pub device_path: String,
    pub device_present: bool,
    pub stream_active: bool,
    pub state_label: &'static str,
    pub profile: &'static str,
    pub profile_label: &'static str,
    pub target_fps: u32,
    pub frames_published: u64,
    pub frames_dropped_corrupt: u64,
    pub last_frame_bytes: usize,
    pub active_viewers: usize,
    pub max_viewers: usize,
}

struct FrameSlot {
    seq: u64,
    jpeg: Arc<Vec<u8>>,
    updated_at: Option<Instant>,
    dropped_corrupt: u64,
}

pub struct VideoManager {
    device_path: PathBuf,
    slot: Mutex<FrameSlot>,
    profile: Mutex<VideoProfile>,
    notify: Condvar,
    active_viewers: AtomicUsize,
    max_viewers: usize,
}

fn write_profile(temp: &str, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = File::create_new(temp)?;
    let result = file.write_all(content.as_bytes())
        .and_then(|_| std::fs::rename(temp, "/tmp/luckfox_video.env"));
    if result.is_err() {
        if let Err(err) = std::fs::remove_file(temp) {
            eprintln!("无法清理视频配置临时文件 {err}");
        }
    }
    result
}

impl VideoManager {
    pub fn new(device_path: PathBuf, max_viewers: usize) -> Arc<Self> {
        Arc::new(Self {
            device_path,
            slot: Mutex::new(FrameSlot {
                seq: 0,
                jpeg: Arc::new(Vec::new()),
                updated_at: None,
                dropped_corrupt: 0,
            }),
            profile: Mutex::new(VideoProfile::Smooth720p),
            notify: Condvar::new(),
            active_viewers: AtomicUsize::new(0),
            max_viewers: max_viewers.max(1),
        })
    }

    pub fn current_profile(&self) -> VideoProfile {
        self.profile
            .lock()
            .map(|p| *p)
            .unwrap_or(VideoProfile::Smooth720p)
    }

    /// 切换画质/帧率档位，并将配置写入 `/tmp/luckfox_video.env` 供 MS2109 采集脚本热重载
    pub fn set_profile(&self, next: VideoProfile, apply_hardware: bool) -> Result<VideoProfile, String> {
        let mut current = self.profile.lock().map_err(|_| "视频配置锁异常")?;
        if apply_hardware {
            // Replace atomically so the capture process never sees a partial profile.
            let temp = format!("/tmp/luckfox_video.{}.tmp", std::process::id());
            let env_text = format!("RES={}\nFPS={}\n", next.resolution(), next.target_fps());
            write_profile(&temp, &env_text).map_err(|e| format!("视频配置写入失败 {e}"))?;
        }
        *current = next;
        Ok(next)
    }

    pub fn device_path(&self) -> &Path {
        &self.device_path
    }

    pub fn is_present(&self) -> bool {
        let Ok(path) = self.device_path.canonicalize() else {
            return false;
        };
        #[cfg(target_os = "linux")]
        if let Ok(index) = path.strip_prefix("/dev") {
            if index.to_string_lossy().strip_prefix("video").is_some_and(|n| n.parse::<u32>().is_ok()) {
                let node = Path::new("/sys/class/video4linux").join(index);
                return node.join("device/driver").canonicalize().is_ok_and(|p| p.ends_with("uvcvideo"))
                    && std::fs::read_to_string(node.join("index")).is_ok_and(|s| s.trim() == "0");
            }
        }
        path.exists()
    }

    /// 校验是否为完整 JPEG 帧（以 `FF D8` 开头、`FF D9` 结尾且不超过内存上限）
    pub fn is_valid_jpeg(data: &[u8]) -> bool {
        data.len() >= 4
            && data.len() <= MAX_JPEG_FRAME_BYTES
            && data[0] == 0xFF
            && data[1] == 0xD8
            && data[data.len() - 2] == 0xFF
            && data[data.len() - 1] == 0xD9
    }

    /// 零依赖解析 JPEG 帧头中的真实像素宽高（扫描 SOF0/SOF1/SOF2 标记），便于 AI 视觉定位参考
    pub fn jpeg_dimensions(data: &[u8]) -> Option<(u16, u16)> {
        if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
            return None;
        }
        let mut i = 2usize;
        while i + 3 < data.len() {
            if data[i] != 0xFF {
                i += 1;
                continue;
            }
            while i < data.len() && data[i] == 0xFF {
                i += 1;
            }
            if i >= data.len() {
                break;
            }
            let marker = data[i];
            i += 1;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
                continue;
            }
            if i + 1 >= data.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
            if seg_len < 2 || i + seg_len > data.len() {
                break;
            }
            // SOF0 / SOF1 / SOF2 / SOF3: [len_hi, len_lo, precision, height_hi, height_lo, width_hi, width_lo]
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
                && seg_len >= 7
            {
                let h = u16::from_be_bytes([data[i + 3], data[i + 4]]);
                let w = u16::from_be_bytes([data[i + 5], data[i + 6]]);
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            i += seg_len;
        }
        None
    }

    /// 发布最新一帧 MJPEG（Drop-Oldest 策略：直接覆盖旧帧并唤醒等待中的浏览器推流线程）
    pub fn publish_jpeg(&self, frame: Vec<u8>) -> Result<u64, String> {
        if !Self::is_valid_jpeg(&frame) {
            if let Ok(mut s) = self.slot.lock() {
                s.dropped_corrupt += 1;
            }
            return Err("无效或残缺的 JPEG 帧（缺少 FF D8 / FF D9 标记或超过 512KB）".to_string());
        }

        let seq = {
            let mut s = self.slot.lock().map_err(|_| "视频帧锁异常".to_string())?;
            s.seq += 1;
            s.jpeg = Arc::new(frame);
            s.updated_at = Some(Instant::now());
            s.seq
        };
        self.notify.notify_all();
        Ok(seq)
    }

    /// 获取最新快照帧（零拷贝 Arc 共享）
    pub fn latest_frame(&self) -> Option<(u64, Arc<Vec<u8>>)> {
        let s = self.slot.lock().ok()?;
        if s.seq == 0 || s.jpeg.is_empty() {
            return None;
        }
        Some((s.seq, Arc::clone(&s.jpeg)))
    }

    /// 等待比 `last_seq` 更新的一帧（超时返回 None，便于推流端检测客户端断连）
    pub fn wait_next_frame(
        &self,
        last_seq: u64,
        timeout: Duration,
    ) -> Option<(u64, Arc<Vec<u8>>)> {
        let guard = self.slot.lock().ok()?;
        if guard.seq > last_seq && !guard.jpeg.is_empty() {
            return Some((guard.seq, Arc::clone(&guard.jpeg)));
        }
        let (guard, _) = self.notify.wait_timeout(guard, timeout).ok()?;
        if guard.seq > last_seq && !guard.jpeg.is_empty() {
            Some((guard.seq, Arc::clone(&guard.jpeg)))
        } else {
            None
        }
    }

    /// 申请推流席位（防 64MB RAM 下过多浏览器标签页并发推流引发 OOM）
    pub fn try_acquire_viewer(self: &Arc<Self>) -> Option<ViewerGuard> {
        let mut current = self.active_viewers.load(Ordering::Relaxed);
        loop {
            if current >= self.max_viewers {
                return None;
            }
            match self.active_viewers.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(ViewerGuard {
                        video: Arc::clone(self),
                    })
                }
                Err(actual) => current = actual,
            }
        }
    }

    /// 启动后台管道/FIFO MJPEG 帧采集线程（支持 MS2109 分辨率切换断流后的自动重连）
    pub fn spawn_pipe_ingestor(self: &Arc<Self>, pipe_path: PathBuf) {
        let video = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("kvm-video-pipe".to_string())
            .spawn(move || {
                println!(
                    "[Video] 已启动 MJPEG 管道监听: {}（支持断流自动重连）",
                    pipe_path.display()
                );
                let mut parser = MjpegStreamParser::new();
                let mut buf = [0u8; 8192];

                loop {
                    match File::open(&pipe_path) {
                        Ok(mut file) => {
                            parser.reset();
                            loop {
                                match file.read(&mut buf) {
                                    Ok(0) => {
                                        // 写入端退出（例如 MS2109 HDMI 模式切换重启），等待重连
                                        thread::sleep(Duration::from_millis(300));
                                        break;
                                    }
                                    Ok(n) => {
                                        for frame in parser.push(&buf[..n]) {
                                            let _ = video.publish_jpeg(frame);
                                        }
                                    }
                                    Err(_) => {
                                        thread::sleep(Duration::from_millis(300));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
            });
    }

    pub fn status(&self) -> VideoStatus {
        let present = self.is_present();
        let viewers = self.active_viewers.load(Ordering::Relaxed);
        let (seq, dropped, bytes, stream_active) = match self.slot.lock() {
            Ok(s) => {
                let active = s
                    .updated_at
                    .map(|t| t.elapsed() < Duration::from_secs(SIGNAL_TIMEOUT_SECS))
                    .unwrap_or(false);
                (s.seq, s.dropped_corrupt, s.jpeg.len(), active)
            }
            Err(_) => (0, 0, 0, false),
        };

        let state_label = if stream_active {
            "streaming"
        } else if seq > 0 {
            "signal-lost"
        } else if present {
            "ms2109-detected"
        } else {
            "stage1-no-capture"
        };

        let prof = self.current_profile();
        VideoStatus {
            device_path: self.device_path.display().to_string(),
            device_present: present,
            stream_active,
            state_label,
            profile: prof.id(),
            profile_label: prof.label(),
            target_fps: prof.target_fps(),
            frames_published: seq,
            frames_dropped_corrupt: dropped,
            last_frame_bytes: bytes,
            active_viewers: viewers,
            max_viewers: self.max_viewers,
        }
    }

    /// 生成阶段一/无信号时的控制台视口 SVG 占位画面（零外部依赖、极低内存开销）
    pub fn render_placeholder_svg(&self, hid_backend: &str, kbd_ready: bool) -> String {
        let st = self.status();
        let status_text = match st.state_label {
            "streaming" => "MJPEG 实时视频流运行中（请切至 /api/stream）",
            "signal-lost" => "HDMI 信号暂时中断 — 等待 MS2109 重新握手恢复",
            "ms2109-detected" => "已检测到 MS2109 设备 — 请启动 scripts/start_video_ms2109.sh",
            _ => "阶段一 · 单板 HID 原型模式（未接入 MS2109 采集棒）",
        };
        let hid_text = if kbd_ready {
            format!("HID 硬件就绪 ({hid_backend})")
        } else {
            format!("HID 本地模拟模式 ({hid_backend})")
        };
        let dev_path = escape_xml(&st.device_path);

        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 540" role="img" aria-label="Luckfox KVM 视频通道状态">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0d1320"/>
      <stop offset="100%" stop-color="#141c2f"/>
    </linearGradient>
    <pattern id="grid" width="32" height="32" patternUnits="userSpaceOnUse">
      <path d="M 32 0 L 0 0 0 32" fill="none" stroke="#1e293b" stroke-width="1"/>
    </pattern>
  </defs>
  <rect width="960" height="540" fill="url(#bg)"/>
  <rect width="960" height="540" fill="url(#grid)" opacity="0.65"/>
  <rect x="44" y="40" width="872" height="460" rx="14" fill="none" stroke="#334155" stroke-width="1.5" stroke-dasharray="8 6"/>
  <circle cx="80" cy="76" r="6" fill="#38bdf8"/>
  <text x="98" y="81" fill="#94a3b8" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="15">LUCKFOX PICO MINI B · RV1103 · IP KVM v0.7</text>
  <text x="480" y="228" text-anchor="middle" fill="#e2e8f0" font-family="-apple-system, BlinkMacSystemFont, sans-serif" font-size="25" font-weight="600">{status_text}</text>
  <text x="480" y="272" text-anchor="middle" fill="#94a3b8" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="16">VIDEO: {dev_path}  |  {hid_text}</text>
  <rect x="210" y="316" width="540" height="46" rx="8" fill="#1e293b" stroke="#38bdf8" stroke-opacity="0.4"/>
  <text x="480" y="344" text-anchor="middle" fill="#7dd3fc" font-family="-apple-system, BlinkMacSystemFont, sans-serif" font-size="14">绝对坐标模式下可直接在本区域点击/移动光标；接入 MS2109 后自动切换实时画面</text>
</svg>"##
        )
    }
}

pub struct ViewerGuard {
    video: Arc<VideoManager>,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.video.active_viewers.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 纯 Rust MJPEG 流帧切分器：从连续字节流中提取完整 `FF D8 ... FF D9` JPEG 帧，
/// 自动丢弃帧前杂音与超过 `MAX_JPEG_FRAME_BYTES` 的损坏巨帧（防 OOM）。
pub struct MjpegStreamParser {
    buf: Vec<u8>,
    in_frame: bool,
    prev: u8,
}

impl Default for MjpegStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

impl MjpegStreamParser {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(64 * 1024),
            in_frame: false,
            prev: 0,
        }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.in_frame = false;
        self.prev = 0;
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        for &b in chunk {
            if !self.in_frame {
                if self.prev == 0xFF && b == 0xD8 {
                    self.buf.clear();
                    self.buf.push(0xFF);
                    self.buf.push(0xD8);
                    self.in_frame = true;
                }
                self.prev = b;
            } else {
                self.buf.push(b);
                if self.buf.len() > MAX_JPEG_FRAME_BYTES {
                    // 损坏帧没有遇到 EOI，立即丢弃防内存暴涨
                    self.buf.clear();
                    self.in_frame = false;
                    self.prev = 0;
                    continue;
                }
                if self.prev == 0xFF && b == 0xD9 {
                    frames.push(std::mem::take(&mut self.buf));
                    self.in_frame = false;
                    self.prev = 0;
                    continue;
                }
                self.prev = b;
            }
        }
        frames
    }
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
