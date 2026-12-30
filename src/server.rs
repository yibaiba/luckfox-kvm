use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::auth::{AuditLog, AuthRateLimiter, BasicAuth};
use crate::board::{
    apply_ota_firmware, collect_usb_diagnostics, probe_vision_worker, read_hostname,
    read_ipv4_interfaces, read_kernel_release, read_log_tail, read_os_uptime_secs,
    read_storage_mounts, serialize_ifaces_json, serialize_storage_json,
    trigger_board_system_action, BoardSettingsStore, MAX_OTA_BYTES,
};
use crate::config::{Config, HidMode};
use crate::deck::{DeckStore, TargetOs, MAX_DECK_BYTES};
use crate::hid::keyboard::KeyboardController;
use crate::hid::mouse::MouseController;
use crate::hid::{HidTelemetryEvent, HidTransport, TelemetryLog, UsbGadgetTransport};
use crate::json::parse_json;
use crate::mcp::{execute_macro_steps, handle_mcp_jsonrpc, McpControl, McpProfile};
use crate::ocr::{ImageAnnotator, OcrRunner};
use crate::qr::render_qr_svg;
use crate::share::{
    build_hid_inject_command, percent_encode_filename, write_stream_pipe_response, ClipboardHub,
    ShareVault, StreamPipe, UsbDriveManager, MAX_CLIPBOARD_BYTES, MAX_HID_INJECT_BYTES,
};
use crate::system::{
    read_system_metrics, send_wol, AtxAction, AtxController, IsoEntry, ReadOnlyGuard,
    VirtualMediaManager,
};
use crate::video::{VideoManager, VideoProfile, MAX_JPEG_FRAME_BYTES, MJPEG_BOUNDARY};
use crate::wireless::Wireless24gTransport;

const INDEX_HTML: &str = include_str!("../assets/index.html");
const PWA_MANIFEST_JSON: &str = r##"{"name":"Luckfox KVM Studio","short_name":"Luckfox KVM","description":"Pure-Rust IP KVM & Spatial Glass Console","start_url":"/","scope":"/","display":"standalone","orientation":"any","background_color":"#040712","theme_color":"#040712","icons":[{"src":"/icon.svg","sizes":"any","type":"image/svg+xml","purpose":"any maskable"}]}"##;
const PWA_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><defs><linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#0b1530"/><stop offset="55%" stop-color="#070d1f"/><stop offset="100%" stop-color="#040712"/></linearGradient><linearGradient id="glow" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#38bdf8"/><stop offset="100%" stop-color="#6366f1"/></linearGradient></defs><rect width="512" height="512" rx="116" fill="url(#bg)"/><rect x="18" y="18" width="476" height="476" rx="102" fill="none" stroke="url(#glow)" stroke-opacity="0.45" stroke-width="6"/><rect x="108" y="128" width="296" height="196" rx="34" fill="url(#glow)" fill-opacity="0.16" stroke="url(#glow)" stroke-width="22"/><path d="M188 388h136M256 324v64" stroke="#e0f2fe" stroke-width="24" stroke-linecap="round"/><circle cx="256" cy="226" r="20" fill="#38bdf8"/></svg>"##;
const PWA_SW_JS: &str = "self.addEventListener('install',()=>self.skipWaiting());self.addEventListener('activate',e=>e.waitUntil(self.clients.claim()));self.addEventListener('fetch',e=>{const u=new URL(e.request.url);if(u.pathname.startsWith('/api/')||u.pathname==='/mcp')return;e.respondWith(fetch(e.request).catch(()=>caches.match(e.request)));});";
const MAX_CONTROL_BODY_BYTES: usize = 16 * 1024;
const WORKER_THREADS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthDecision {
    Allowed,
    Unauthorized,
    RateLimited(u64),
}

pub struct AppState {
    pub config: Config,
    pub settings: BoardSettingsStore,
    pub auth: Mutex<Option<BasicAuth>>,
    pub rate_limiter: AuthRateLimiter,
    pub audit: AuditLog,
    pub transport: Arc<dyn HidTransport>,
    pub telemetry: Arc<TelemetryLog>,
    pub keyboard: KeyboardController,
    pub mouse: MouseController,
    pub video: Arc<VideoManager>,
    pub read_only: ReadOnlyGuard,
    pub atx: AtxController,
    pub media: VirtualMediaManager,
    pub deck: DeckStore,
    pub mcp: McpControl,
    pub ocr: OcrRunner,
    pub annotator: ImageAnnotator,
    pub clipboard: ClipboardHub,
    pub share: ShareVault,
    pub pipe: StreamPipe,
    pub usbdrive: UsbDriveManager,
    pub started_at: Instant,
}

impl AppState {
    pub fn from_config(config: Config) -> Arc<Self> {
        let settings = BoardSettingsStore::load_or_init(
            config.settings_file.clone(),
            &config.auth_user,
            config.auth_password.as_deref(),
            config.vision_worker.as_deref(),
        );
        let init_s = settings.snapshot();
        let auth = Mutex::new(
            init_s
                .auth_password
                .as_deref()
                .map(|pw| BasicAuth::new(&init_s.auth_user, pw)),
        );

        let transport: Arc<dyn HidTransport> = match config.hid_mode {
            HidMode::UsbGadget => Arc::new(UsbGadgetTransport::new(
                config.hid_keyboard_dev.clone(),
                config.hid_rel_mouse_dev.clone(),
                config.hid_abs_mouse_dev.clone(),
                false,
            )),
            HidMode::Mock => Arc::new(UsbGadgetTransport::new(
                config.hid_keyboard_dev.clone(),
                config.hid_rel_mouse_dev.clone(),
                config.hid_abs_mouse_dev.clone(),
                true,
            )),
            HidMode::Wireless24g => Arc::new(Wireless24gTransport::new(config.spi_dev.clone())),
        };

        let telemetry = Arc::new(TelemetryLog::new(config.max_telemetry_events));
        let keyboard = KeyboardController::new(
            Arc::clone(&transport),
            Arc::clone(&telemetry),
            config.key_press_ms,
            config.key_gap_ms,
        );
        let mouse = MouseController::new(Arc::clone(&transport), Arc::clone(&telemetry));
        let video = VideoManager::new(config.video_dev.clone(), config.max_stream_clients);
        if let Some(vp) = VideoProfile::parse(&init_s.video_profile) {
            let _ = video.set_profile(vp, false);
        }
        let read_only = ReadOnlyGuard::new(config.ro_gpio_path.clone(), config.ro_active_low);
        let atx = AtxController::new(config.atx_pwr_gpio.clone(), config.atx_rst_gpio.clone());
        let media =
            VirtualMediaManager::new(config.iso_dir.clone(), config.mass_storage_lun.clone());
        let deck = DeckStore::new(config.deck_file.clone());
        let mcp = McpControl::new();
        if let Some(mp) = McpProfile::parse(&init_s.mcp_profile) {
            mcp.set_profile(mp);
        }
        let ocr = OcrRunner::new(config.ocr_cmd.clone(), init_s.vision_worker.clone());
        let annotator = ImageAnnotator::new(config.annotate_cmd.clone(), init_s.vision_worker);
        let clipboard = ClipboardHub::new();
        let share = ShareVault::new(config.share_dir.clone(), None);
        let pipe = StreamPipe::new();
        let usbdrive = UsbDriveManager::new(
            config.mass_storage_lun.clone(),
            config.hid_mode == HidMode::Mock,
        );
        let rate_limiter = AuthRateLimiter::default();
        let audit = AuditLog::new(120);

        Arc::new(Self {
            config,
            settings,
            auth,
            rate_limiter,
            audit,
            transport,
            telemetry,
            keyboard,
            mouse,
            video,
            read_only,
            atx,
            media,
            deck,
            mcp,
            ocr,
            annotator,
            clipboard,
            share,
            pipe,
            usbdrive,
            started_at: Instant::now(),
        })
    }

    pub fn auth_enabled(&self) -> bool {
        self.auth.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn apply_runtime_auth(&self, user: &str, password: Option<&str>) {
        if let Ok(mut g) = self.auth.lock() {
            *g = password
                .filter(|p| !p.is_empty())
                .map(|pw| BasicAuth::new(user, pw));
        }
    }

    pub fn client_ip(&self, req: &Request) -> String {
        let peer = req
            .remote_addr()
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        // 仅当经过本机反代 (frp/cloudflared/lan_proxy) 时采信首跳 X-Forwarded-For
        if peer == "127.0.0.1" || peer == "::1" {
            if let Some(xff) = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("X-Forwarded-For"))
                .map(|h| h.value.as_str())
            {
                if let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
                    return first.chars().take(64).collect();
                }
            }
        }
        peer
    }

    pub fn check_auth(&self, req: &Request) -> AuthDecision {
        let path = req.url().split('?').next().unwrap_or("");
        // 允许 PWA 图标与 Manifest 免鉴权读取，避免 iOS 添加到主屏幕丢图标
        if matches!(path, "/manifest.webmanifest" | "/icon.svg" | "/sw.js") {
            return AuthDecision::Allowed;
        }
        let Ok(guard) = self.auth.lock() else {
            return AuthDecision::Allowed;
        };
        let Some(ref auth) = *guard else {
            return AuthDecision::Allowed;
        };
        let ip = self.client_ip(req);
        if let Some(retry_secs) = self.rate_limiter.check_blocked(&ip) {
            return AuthDecision::RateLimited(retry_secs);
        }
        let header_val = req
            .headers()
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .map(|h| h.value.as_str());
        if auth.verify_header(header_val) {
            self.rate_limiter.record_success(&ip);
            AuthDecision::Allowed
        } else {
            // 仅对携带错误凭据的请求计入暴破失败次数（首次无头 401 弹窗握手不误封）
            if header_val.is_some() {
                let (fails, locked, secs) = self.rate_limiter.record_failure(&ip);
                if locked {
                    self.audit.record(
                        &ip,
                        "auth",
                        "auth_locked",
                        false,
                        format!("连续 {fails} 次登录失败，已触发防暴破封禁 {secs} 秒"),
                    );
                    return AuthDecision::RateLimited(secs);
                } else {
                    self.audit.record(
                        &ip,
                        "auth",
                        "auth_fail",
                        false,
                        format!("密码校验失败（窗口内第 {fails} 次）"),
                    );
                }
            }
            AuthDecision::Unauthorized
        }
    }

    pub fn is_authorized(&self, req: &Request) -> bool {
        self.check_auth(req) == AuthDecision::Allowed
    }
}

/// 启动轻量 HTTP 服务 + 单一后台管家线程（防卡键看门狗 + 智能 Mouse Jiggler）+ 可选 MJPEG 管道
pub fn run_server(state: Arc<AppState>) -> Result<(), String> {
    if let Some(ref pipe_path) = state.config.video_pipe {
        state.video.spawn_pipe_ingestor(pipe_path.clone());
    }

    // 合并防卡键看门狗、Mouse Jiggler 与 USB RNDIS 目标系统探测到单个后台线程，极致节省 RAM
    let hk_state = Arc::clone(&state);
    let stuck_timeout = Duration::from_secs(state.config.stuck_key_timeout_secs);
    let _ = thread::Builder::new()
        .name("kvm-housekeeper".to_string())
        .spawn(move || {
            let mut ticks = 0u64;
            loop {
                thread::sleep(Duration::from_secs(2));
                ticks += 1;
                if !stuck_timeout.is_zero() && hk_state.keyboard.check_stuck_keys(stuck_timeout) {
                    println!(
                        "[Watchdog] 检测到按键持续按住超 {} 秒无后续事件，已自动释放防止卡键",
                        stuck_timeout.as_secs()
                    );
                }
                if !stuck_timeout.is_zero() && hk_state.mouse.check_stuck_buttons(stuck_timeout) {
                    println!(
                        "[Watchdog] 检测到鼠标按键持续按住超 {} 秒无后续事件，已自动释放防止卡键",
                        stuck_timeout.as_secs()
                    );
                }
                if !hk_state.read_only.is_locked() {
                    let _ = hk_state.mouse.tick_jiggler();
                }
                // 每 10 秒探测一次 USB RNDIS 对端 TTL（自动区分 Windows / Linux 主机）
                if ticks == 1 || ticks % 5 == 0 {
                    let _ = hk_state.deck.refresh_usb_os_probe();
                }
            }
        });

    let server = Arc::new(
        Server::http(&state.config.bind_addr)
            .map_err(|e| format!("无法监听 {}: {}", state.config.bind_addr, e))?,
    );

    let mut handles = Vec::with_capacity(WORKER_THREADS);
    for idx in 0..WORKER_THREADS {
        let srv = Arc::clone(&server);
        let st = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name(format!("kvm-http-{idx}"))
            .spawn(move || {
                while let Ok(req) = srv.recv() {
                    let req_path = req.url().split('?').next().unwrap_or("");
                    if *req.method() == Method::Get && req_path == "/api/stream" {
                        let stream_state = Arc::clone(&st);
                        let _ = thread::Builder::new()
                            .name("kvm-mjpeg-client".to_string())
                            .spawn(move || handle_mjpeg_stream(&stream_state, req));
                    } else if matches!(
                        req_path,
                        "/api/share/pipe" | "/api/share/upload" | "/api/share/download"
                    ) {
                        let io_state = Arc::clone(&st);
                        let _ = thread::Builder::new()
                            .name("kvm-share-io".to_string())
                            .spawn(move || handle_request(&io_state, req));
                    } else {
                        handle_request(&st, req);
                    }
                }
            })
            .map_err(|e| format!("启动工作线程失败: {e}"))?;
        handles.push(handle);
    }

    for handle in handles {
        let _ = handle.join();
    }
    Ok(())
}

/// 实时 MJPEG 推流端点 (`multipart/x-mixed-replace; boundary=luckfoxframe`)
pub fn handle_mjpeg_stream(state: &AppState, req: Request) {
    handle_mjpeg_stream_with_timeout(state, req, Duration::from_millis(1500));
}

pub fn handle_mjpeg_stream_with_timeout(
    state: &AppState,
    req: Request,
    idle_probe_interval: Duration,
) {
    match state.check_auth(&req) {
        AuthDecision::Allowed => {}
        AuthDecision::Unauthorized => {
            let _ = req.respond(unauthorized_response());
            return;
        }
        AuthDecision::RateLimited(secs) => {
            let _ = req.respond(rate_limited_response(secs));
            return;
        }
    }

    let Some(_guard) = state.video.try_acquire_viewer() else {
        let _ = req.respond(text_response(
            503,
            format!(
                "已达到最大并发视频流人数上限 ({})",
                state.config.max_stream_clients
            ),
        ));
        return;
    };

    let mut writer = req.into_writer();
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: multipart/x-mixed-replace; boundary={MJPEG_BOUNDARY}\r\n\
         Cache-Control: no-store, no-cache, must-revalidate, max-age=0\r\n\
         Pragma: no-cache\r\n\
         Connection: close\r\n\r\n"
    );
    if writer.write_all(header.as_bytes()).is_err() {
        return;
    }

    let mut last_seq = 0u64;
    let mut last_sent = Instant::now() - Duration::from_secs(1);
    loop {
        match state.video.wait_next_frame(last_seq, idle_probe_interval) {
            Some((seq, jpeg)) => {
                last_seq = seq;
                let min_gap = Duration::from_millis(
                    (1000 / state.video.current_profile().target_fps().max(1)) as u64,
                );
                if last_sent.elapsed() < min_gap {
                    continue;
                }
                last_sent = Instant::now();
                let part_header = format!(
                    "--{MJPEG_BOUNDARY}\r\n\
                     Content-Type: image/jpeg\r\n\
                     Content-Length: {}\r\n\r\n",
                    jpeg.len()
                );
                if writer.write_all(part_header.as_bytes()).is_err()
                    || writer.write_all(&jpeg).is_err()
                    || writer.write_all(b"\r\n").is_err()
                    || writer.flush().is_err()
                {
                    break;
                }
            }
            None => {
                if writer.write_all(b"\r\n").is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
}

pub fn handle_request(state: &AppState, mut req: Request) {
    match state.check_auth(&req) {
        AuthDecision::Allowed => {}
        AuthDecision::Unauthorized => {
            let _ = req.respond(unauthorized_response());
            return;
        }
        AuthDecision::RateLimited(secs) => {
            let _ = req.respond(rate_limited_response(secs));
            return;
        }
    }

    let client_ip = state.client_ip(&req);
    let raw_url = req.url().to_string();
    let (path, query) = match raw_url.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_url.as_str(), ""),
    };
    let method = req.method().clone();

    match (method, path) {
        (Method::Get, "/") => {
            let resp = Response::from_string(INDEX_HTML)
                .with_header(content_type("text/html; charset=utf-8"))
                .with_header(no_cache_header());
            let _ = req.respond(resp);
        }
        (Method::Get, "/manifest.webmanifest") => {
            let resp = Response::from_string(PWA_MANIFEST_JSON)
                .with_header(content_type("application/manifest+json; charset=utf-8"));
            let _ = req.respond(resp);
        }
        (Method::Get, "/icon.svg") => {
            let resp = Response::from_string(PWA_ICON_SVG)
                .with_header(content_type("image/svg+xml; charset=utf-8"));
            let _ = req.respond(resp);
        }
        (Method::Get, "/sw.js") => {
            let resp = Response::from_string(PWA_SW_JS)
                .with_header(content_type("application/javascript; charset=utf-8"))
                .with_header(no_cache_header());
            let _ = req.respond(resp);
        }
        // 纯 Rust 零依赖二维码 SVG（手机扫码直连）
        (Method::Get, "/api/qr.svg") => {
            let q = parse_kv(query);
            let text = q
                .iter()
                .find(|(k, _)| k == "text")
                .map(|(_, v)| v.as_str())
                .unwrap_or("http://172.32.0.93:8080");
            match render_qr_svg(text) {
                Ok(svg) => {
                    let resp = Response::from_string(svg)
                        .with_header(content_type("image/svg+xml; charset=utf-8"))
                        .with_header(no_cache_header());
                    let _ = req.respond(resp);
                }
                Err(e) => {
                    let _ = req.respond(text_response(400, e));
                }
            }
        }
        // 板端 USB / HID / 网卡一键诊断快照
        (Method::Get, "/api/board/diag") => {
            let simulated = state.config.hid_mode == HidMode::Mock;
            let text = collect_usb_diagnostics(simulated);
            let _ = req.respond(text_response(200, text));
        }
        // 安全操作审计日志：GET /api/audit?limit=40
        (Method::Get, "/api/audit") => {
            let limit = parse_kv(query)
                .iter()
                .find(|(k, _)| k == "limit")
                .and_then(|(_, v)| v.parse::<usize>().ok())
                .unwrap_or(40);
            let _ = req.respond(json_response(200, state.audit.to_json(limit)));
        }
        // 视频画质/帧率档位切换：POST /api/video/profile (profile=1080p|720p|480p)
        (Method::Post, "/api/video/profile") => {
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let raw_prof = pairs
                .iter()
                .find(|(k, _)| k == "profile")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            let Some(prof) = VideoProfile::parse(raw_prof) else {
                let _ = req.respond(json_response(
                    400,
                    r#"{"ok":false,"error":"未知画质档位，可选: 1080p | 720p | 480p"}"#.to_string(),
                ));
                return;
            };
            let apply_hw = state.config.hid_mode != HidMode::Mock;
            match state.video.set_profile(prof, apply_hw) {
                Ok(p) => {
                    let _ = state.settings.update_video_profile(p.id());
                    state.audit.record(&client_ip, "web", "video_profile", true, p.label());
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"profile":"{}","label":"{}","resolution":"{}","target_fps":{}}}"#,
                            p.id(),
                            p.label(),
                            p.resolution(),
                            p.target_fps()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        500,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // 板端设备管理：系统体检（分区空间、IPv4 列表、主机名、内核、运行时长与配置）
        (Method::Get, "/api/board/info") => {
            let s = state.settings.snapshot();
            let hostname = read_hostname();
            let kernel = read_kernel_release();
            let os_uptime = read_os_uptime_secs(state.started_at.elapsed().as_secs());
            let storage = read_storage_mounts();
            let ifaces = read_ipv4_interfaces();
            let exe_path = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let body = format!(
                r#"{{"hostname":"{}","kernel":"{}","os_uptime_secs":{},"service_uptime_secs":{},"ifaces":{},"storage":{},"vision_worker":"{}","lan_url":"{}","mcp_profile":"{}","video_profile":"{}","auth_enabled":{},"auth_user":"{}","exe_path":"{}","settings_file":"{}","deck_file":"{}","log_file":"{}","hid_devices":{{"kbd":{},"rel":{},"abs":{}}}}}"#,
                escape_json(&hostname),
                escape_json(&kernel),
                os_uptime,
                state.started_at.elapsed().as_secs(),
                serialize_ifaces_json(&ifaces),
                serialize_storage_json(&storage),
                escape_json(s.vision_worker.as_deref().unwrap_or("")),
                escape_json(s.lan_url.as_deref().unwrap_or("")),
                escape_json(&s.mcp_profile),
                escape_json(&s.video_profile),
                state.auth_enabled(),
                escape_json(&s.auth_user),
                escape_json(&exe_path),
                escape_json(&state.settings.path().display().to_string()),
                escape_json(&state.config.deck_file.display().to_string()),
                escape_json(&state.config.log_file.display().to_string()),
                state.transport.keyboard_ready(),
                state.transport.rel_mouse_ready(),
                state.transport.abs_mouse_ready(),
            );
            let _ = req.respond(json_response(200, body));
        }
        // 板端设置在线更新（热生效 + 持久化到 settings.json）
        (Method::Post, "/api/board/settings") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 2048) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let parsed = match parse_json(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };

            if let Some(vw_val) = parsed.get("vision_worker") {
                let next_vw = vw_val.as_str().map(str::to_string);
                match state.settings.update_vision_worker(next_vw) {
                    Ok(saved) => {
                        state.ocr.set_worker_url(saved.vision_worker.clone());
                        state.annotator.set_worker_url(saved.vision_worker);
                    }
                    Err(e) => {
                        let _ = req.respond(json_response(
                            400,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                        return;
                    }
                }
            }

            let clear_pw = parsed
                .get("clear_password")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let new_user = parsed
                .get("auth_user")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let new_pw = parsed
                .get("auth_password")
                .and_then(|v| v.as_str())
                .map(str::to_string);

            if clear_pw {
                match state.settings.update_auth(new_user, None) {
                    Ok(saved) => state.apply_runtime_auth(&saved.auth_user, None),
                    Err(e) => {
                        let _ = req.respond(json_response(
                            500,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                        return;
                    }
                }
            } else if new_pw.is_some() || new_user.is_some() {
                let cur = state.settings.snapshot();
                let effective_pw = match new_pw {
                    Some(p) if !p.is_empty() => Some(p),
                    _ => cur.auth_password,
                };
                match state.settings.update_auth(new_user, effective_pw) {
                    Ok(saved) => {
                        state.apply_runtime_auth(&saved.auth_user, saved.auth_password.as_deref());
                    }
                    Err(e) => {
                        let _ = req.respond(json_response(
                            500,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                        return;
                    }
                }
            }

            if let Some(lu_val) = parsed.get("lan_url") {
                let next_lu = lu_val.as_str().map(str::to_string);
                if let Err(e) = state.settings.update_lan_url(next_lu) {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            }

            if let Some(mp_str) = parsed.get("mcp_profile").and_then(|v| v.as_str()) {
                if let Some(mp) = McpProfile::parse(mp_str) {
                    state.mcp.set_profile(mp);
                    let _ = state.settings.update_mcp_profile(mp.as_str());
                }
            }

            if let Some(vp_str) = parsed.get("video_profile").and_then(|v| v.as_str()) {
                if let Some(vp) = VideoProfile::parse(vp_str) {
                    let apply_hw = state.config.hid_mode != HidMode::Mock;
                    if let Ok(applied) = state.video.set_profile(vp, apply_hw) {
                        let _ = state.settings.update_video_profile(applied.id());
                    }
                }
            }

            let cur = state.settings.snapshot();
            let _ = req.respond(json_response(
                200,
                format!(
                    r#"{{"ok":true,"vision_worker":"{}","lan_url":"{}","mcp_profile":"{}","video_profile":"{}","auth_enabled":{},"auth_user":"{}"}}"#,
                    escape_json(cur.vision_worker.as_deref().unwrap_or("")),
                    escape_json(cur.lan_url.as_deref().unwrap_or("")),
                    escape_json(&cur.mcp_profile),
                    escape_json(&cur.video_profile),
                    state.auth_enabled(),
                    escape_json(&cur.auth_user)
                ),
            ));
        }
        // 一键探测 Vision Worker 连通性与引擎信息
        (Method::Post, "/api/board/test-vision") => {
            let body = read_body_limited(&mut req, 512).unwrap_or_default();
            let pairs = parse_kv(&body);
            let url = pairs
                .iter()
                .find(|(k, _)| k == "url")
                .map(|(_, v)| v.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| state.settings.snapshot().vision_worker);
            let Some(target) = url else {
                let _ = req.respond(json_response(
                    400,
                    r#"{"ok":false,"error":"请先填写 Vision Worker 地址（如 http://192.168.1.100:9090）"}"#.to_string(),
                ));
                return;
            };
            match probe_vision_worker(&target) {
                Ok((ms, detail)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"elapsed_ms":{ms},"detail":"{}"}}"#,
                            escape_json(&detail)
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        502,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // 查看板端服务运行日志尾部
        (Method::Get, "/api/board/logs") => {
            let lines = parse_kv(query)
                .into_iter()
                .find(|(k, _)| k == "lines")
                .and_then(|(_, v)| v.parse::<usize>().ok())
                .unwrap_or(80);
            let text = read_log_tail(&state.config.log_file, lines);
            let _ = req.respond(text_response(200, text));
        }
        // 板端运维自救动作：重连 HID / 重置 USB Gadget / 重启服务 / 安全重启板子
        (Method::Post, "/api/board/action") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let action = pairs
                .iter()
                .find(|(k, _)| k == "action")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            let simulated = state.config.hid_mode == HidMode::Mock;
            let res = if action == "reconnect_hid" {
                let _ = state.keyboard.release_all();
                let _ = state.mouse.release_all();
                state.transport.force_reconnect()
            } else {
                trigger_board_system_action(action, simulated)
            };
            match res {
                Ok(msg) => {
                    state.audit.record(&client_ip, "web", "board_action", true, format!("{action}: {msg}"));
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    state.audit.record(&client_ip, "web", "board_action", false, format!("{action}: {e}"));
                    let _ = req.respond(text_response(400, e));
                }
            }
        }
        // 一键导出板端配置 + Stream Deck 多系统宏面板备份（默认不含明文密码）
        (Method::Get, "/api/board/backup") => {
            let s = state.settings.snapshot();
            let deck_json = state.deck.export_bundle_json();
            let bundle = format!(
                r#"{{"format":"luckfox-kvm-backup","version":"{}","settings":{{"vision_worker":"{}","auth_user":"{}","mcp_profile":"{}","video_profile":"{}","lan_url":"{}"}},"deck":{deck_json}}}"#,
                env!("CARGO_PKG_VERSION"),
                escape_json(s.vision_worker.as_deref().unwrap_or("")),
                escape_json(&s.auth_user),
                escape_json(&s.mcp_profile),
                escape_json(&s.video_profile),
                escape_json(s.lan_url.as_deref().unwrap_or(""))
            );
            let disp = Header::from_bytes(
                "Content-Disposition",
                "attachment; filename=\"luckfox-kvm-backup.json\"",
            )
            .expect("valid content-disposition");
            let resp = Response::from_string(bundle)
                .with_header(content_type("application/json; charset=utf-8"))
                .with_header(disp)
                .with_header(no_cache_header());
            let _ = req.respond(resp);
        }
        // 从备份 JSON 恢复宏面板与板端设置
        (Method::Post, "/api/board/restore") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, MAX_DECK_BYTES + 4096) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let parsed = match parse_json(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"备份 JSON 格式错误: {}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };
            let mut restored_deck = 0usize;
            if let Some(deck_val) = parsed.get("deck") {
                let deck_str = deck_val.to_json_string();
                match state.deck.import_bundle_json(&deck_str) {
                    Ok(n) => restored_deck = n,
                    Err(e) => {
                        let _ = req.respond(json_response(
                            400,
                            format!(r#"{{"ok":false,"error":"恢复宏面板失败: {}"}}"#, escape_json(&e)),
                        ));
                        return;
                    }
                }
            }
            if let Some(st) = parsed.get("settings") {
                if let Some(vw) = st.get("vision_worker").and_then(|v| v.as_str()) {
                    if let Ok(saved) = state.settings.update_vision_worker(Some(vw.to_string())) {
                        state.ocr.set_worker_url(saved.vision_worker.clone());
                        state.annotator.set_worker_url(saved.vision_worker);
                    }
                }
                if let Some(u) = st.get("auth_user").and_then(|v| v.as_str()) {
                    let cur = state.settings.snapshot();
                    if let Ok(saved) = state
                        .settings
                        .update_auth(Some(u.to_string()), cur.auth_password)
                    {
                        state.apply_runtime_auth(&saved.auth_user, saved.auth_password.as_deref());
                    }
                }
                if let Some(mp_str) = st.get("mcp_profile").and_then(|v| v.as_str()) {
                    if let Some(mp) = McpProfile::parse(mp_str) {
                        state.mcp.set_profile(mp);
                        let _ = state.settings.update_mcp_profile(mp.as_str());
                    }
                }
                if let Some(vp_str) = st.get("video_profile").and_then(|v| v.as_str()) {
                    if let Some(vp) = VideoProfile::parse(vp_str) {
                        let apply_hw = state.config.hid_mode != HidMode::Mock;
                        if let Ok(applied) = state.video.set_profile(vp, apply_hw) {
                            let _ = state.settings.update_video_profile(applied.id());
                        }
                    }
                }
                if let Some(lu) = st.get("lan_url").and_then(|v| v.as_str()) {
                    let _ = state.settings.update_lan_url(Some(lu.to_string()));
                }
            }
            let _ = req.respond(json_response(
                200,
                format!(r#"{{"ok":true,"deck_count":{restored_deck}}}"#),
            ));
        }
        // 网页 OTA 固件原子升级（严格校验 ELF 头与 ARM32 架构）
        (Method::Post, "/api/board/ota") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let bytes = match read_bytes_limited(&mut req, MAX_OTA_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        413,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let simulated = state.config.hid_mode == HidMode::Mock;
            match apply_ota_firmware(&bytes, simulated) {
                Ok(msg) => {
                    state.audit.record(&client_ip, "web", "ota", true, format!("{} bytes", bytes.len()));
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"message":"{}"}}"#, escape_json(&msg)),
                    ));
                }
                Err(e) => {
                    state.audit.record(&client_ip, "web", "ota", false, &e);
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // MCP 接管开关：POST /api/mcp/toggle (enabled=true|false)
        (Method::Post, "/api/mcp/toggle") => {
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let enabled = pairs
                .iter()
                .find(|(k, _)| k == "enabled")
                .map(|(_, v)| v == "true" || v == "1")
                .unwrap_or(!state.mcp.is_enabled());
            state.mcp.set_enabled(enabled);
            state.audit.record(
                &client_ip,
                "web",
                "mcp_toggle",
                true,
                if enabled { "开启 AI / MCP 接管" } else { "暂停 AI / MCP 接管" },
            );
            let _ = req.respond(json_response(
                200,
                format!(r#"{{"ok":true,"mcp_enabled":{enabled}}}"#),
            ));
        }
        // MCP 工具暴露档位切换：POST /api/mcp/profile (profile=compact|minimal)
        (Method::Post, "/api/mcp/profile") => {
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let raw = pairs
                .iter()
                .find(|(k, _)| k == "profile")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            let Some(prof) = McpProfile::parse(raw) else {
                let _ = req.respond(json_response(
                    400,
                    r#"{"ok":false,"error":"未知 MCP 档位，可选: compact (5工具) | minimal (3工具)"}"#
                        .to_string(),
                ));
                return;
            };
            state.mcp.set_profile(prof);
            let _ = state.settings.update_mcp_profile(prof.as_str());
            state.audit.record(
                &client_ip,
                "web",
                "mcp_profile",
                true,
                format!("{} ({} tools)", prof.as_str(), prof.tool_count()),
            );
            let _ = req.respond(json_response(
                200,
                format!(
                    r#"{{"ok":true,"mcp_profile":"{}","mcp_tool_count":{}}}"#,
                    prof.as_str(),
                    prof.tool_count()
                ),
            ));
        }
        // 原生 MCP (Streamable HTTP JSON-RPC 2.0) 端点：供 Antigravity / Claude / Cursor 直接接入
        (Method::Post, "/mcp") => {
            let body = match read_body_limited(&mut req, MAX_CONTROL_BODY_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let query_profile = parse_kv(query)
                .into_iter()
                .find(|(k, _)| k == "profile")
                .and_then(|(_, v)| McpProfile::parse(&v));
            let reply = handle_mcp_jsonrpc(state, &body, query_profile);
            if body.contains("\"tools/call\"") {
                state.audit.record(
                    &client_ip,
                    "mcp",
                    "mcp_call",
                    !reply.body.contains("\"isError\":true"),
                    format!("tool={}", state.mcp.last_tool()),
                );
            }
            if reply.status == 202 {
                let _ = req.respond(
                    Response::from_string("")
                        .with_status_code(StatusCode(202))
                        .with_header(no_cache_header()),
                );
            } else {
                let _ = req.respond(json_response(reply.status, reply.body));
            }
        }
        // 目标主机系统识别与多系统切换：GET/POST /api/os
        (Method::Get, "/api/os") => {
            let _ = req.respond(json_response(200, state.deck.os_status_json()));
        }
        (Method::Post, "/api/os") => {
            let body = match read_body_limited(&mut req, 512) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let parsed = match parse_json(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"JSON 格式错误: {}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };
            if let Some(hint_str) = parsed.get("hint_os").and_then(|v| v.as_str()) {
                if let Some(os) = TargetOs::parse(hint_str) {
                    let src = parsed
                        .get("source")
                        .and_then(|v| v.as_str())
                        .unwrap_or("adb-local");
                    let detail = format!("通过本机桌面环境自动识别为 {}", os.label());
                    state.deck.apply_auto_signal(os, src, &detail);
                }
                let _ = req.respond(json_response(
                    200,
                    format!(r#"{{"ok":true,"target":{}}}"#, state.deck.os_status_json()),
                ));
                return;
            }
            let mode = parsed.get("mode").and_then(|v| v.as_str()).unwrap_or("");
            if mode == "auto" {
                match state.deck.set_auto_mode() {
                    Ok(_) => {
                        let _ = req.respond(json_response(
                            200,
                            format!(r#"{{"ok":true,"target":{}}}"#, state.deck.os_status_json()),
                        ));
                    }
                    Err(e) => {
                        let _ = req.respond(json_response(
                            500,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                    }
                }
                return;
            }
            if let Some(os_str) = parsed.get("os").and_then(|v| v.as_str()) {
                let Some(os) = TargetOs::parse(os_str) else {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"不支持的系统类型: {}"}}"#, escape_json(os_str)),
                    ));
                    return;
                };
                match state.deck.set_manual_os(os) {
                    Ok(_) => {
                        let _ = req.respond(json_response(
                            200,
                            format!(r#"{{"ok":true,"target":{}}}"#, state.deck.os_status_json()),
                        ));
                    }
                    Err(e) => {
                        let _ = req.respond(json_response(
                            500,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                    }
                }
                return;
            }
            let _ = req.respond(json_response(
                400,
                r#"{"ok":false,"error":"请提供 mode='auto'、os='mac|win|linux' 或 hint_os"}"#.to_string(),
            ));
        }
        // 自定义宏面板（Stream Deck）：按目标系统自动匹配读取 / 保存 / 恢复默认 / 一键触发
        (Method::Get, "/api/deck") => {
            let q = parse_kv(query);
            let req_os = q
                .iter()
                .find(|(k, _)| k == "os")
                .and_then(|(_, v)| TargetOs::parse(v));
            let body = state.deck.get_json_for_os(req_os);
            let _ = req.respond(json_response(200, body));
        }
        (Method::Post, "/api/deck") => {
            let q = parse_kv(query);
            let req_os = q
                .iter()
                .find(|(k, _)| k == "os")
                .and_then(|(_, v)| TargetOs::parse(v));
            let body = match read_body_limited(&mut req, MAX_DECK_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            match state.deck.save_json_for_os(req_os, &body) {
                Ok(count) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"count":{count}}}"#),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/deck/reset") => {
            let q = parse_kv(query);
            let req_os = q
                .iter()
                .find(|(k, _)| k == "os")
                .and_then(|(_, v)| TargetOs::parse(v));
            match state.deck.reset_default_for_os(req_os) {
                Ok(count) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"count":{count}}}"#),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        500,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/deck/run") => {
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let pad_id = pairs
                .iter()
                .find(|(k, _)| k == "id")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            let req_os = pairs
                .iter()
                .find(|(k, _)| k == "os")
                .and_then(|(_, v)| TargetOs::parse(v));
            match state.deck.find_pad_steps_for_os(req_os, pad_id) {
                Ok((title, steps)) => match execute_macro_steps(state, &steps) {
                    Ok(_) => {
                        let _ = req.respond(text_response(200, format!("已执行宏按钮: {title}")));
                    }
                    Err(e) => {
                        let status = if state.read_only.is_locked() { 403 } else { 400 };
                        let _ = req.respond(text_response(status, e));
                    }
                },
                Err(e) => {
                    let _ = req.respond(text_response(404, e));
                }
            }
        }
        // 原子多步宏执行接口：POST /api/macro (JSON: {"steps":[{"op":"key","key":"win_r"},...]})
        (Method::Post, "/api/macro") => {
            let body = match read_body_limited(&mut req, MAX_CONTROL_BODY_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let parsed = match parse_json(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };
            let steps = match parsed.get("steps").and_then(|v| v.as_array()) {
                Some(s) => s,
                None => {
                    let _ = req.respond(json_response(
                        400,
                        r#"{"ok":false,"error":"JSON 缺少 steps 数组"}"#.to_string(),
                    ));
                    return;
                }
            };
            match execute_macro_steps(state, steps) {
                Ok(msg) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"message":"{}"}}"#, escape_json(&msg)),
                    ));
                }
                Err(e) => {
                    let status = if state.read_only.is_locked() { 403 } else { 400 };
                    let _ = req.respond(json_response(
                        status,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // 极速 OCR 文本提取端点：GET /api/ocr
        (Method::Get, "/api/ocr") => {
            let Some((_, jpeg)) = state.video.latest_frame() else {
                let _ = req.respond(json_response(
                    404,
                    r#"{"ok":false,"error":"当前无实时 JPEG 视频帧可供 OCR 识别"}"#.to_string(),
                ));
                return;
            };
            match state.ocr.recognize_jpeg(&jpeg) {
                Ok(res) => {
                    state.deck.ingest_ocr_text(&res.text);
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"engine":"{}","elapsed_ms":{},"text":"{}","boxes":{}}}"#,
                            escape_json(&res.engine),
                            res.elapsed_ms,
                            escape_json(&res.text),
                            res.boxes_to_json()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        501,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Get, "/api/status") => {
            let body = build_status_json(state);
            let _ = req.respond(json_response(200, body));
        }
        (Method::Get, "/api/events") => {
            let limit = parse_kv(query)
                .into_iter()
                .find(|(k, _)| k == "limit")
                .and_then(|(_, v)| v.parse::<usize>().ok())
                .unwrap_or(30)
                .clamp(1, 100);
            let events = state.telemetry.snapshot(limit);
            let body = build_events_json(&events);
            let _ = req.respond(json_response(200, body));
        }
        (Method::Get, "/api/video/preview.svg") => {
            let svg = state.video.render_placeholder_svg(
                state.transport.backend_name(),
                state.transport.keyboard_ready(),
            );
            let resp = Response::from_string(svg)
                .with_header(content_type("image/svg+xml; charset=utf-8"))
                .with_header(no_cache_header());
            let _ = req.respond(resp);
        }
        (Method::Get, "/api/snapshot") => {
            if let Some((_, jpeg)) = state.video.latest_frame() {
                let resp = Response::from_data((*jpeg).clone())
                    .with_header(content_type("image/jpeg"))
                    .with_header(no_cache_header());
                let _ = req.respond(resp);
            } else {
                let svg = state.video.render_placeholder_svg(
                    state.transport.backend_name(),
                    state.transport.keyboard_ready(),
                );
                let resp = Response::from_string(svg)
                    .with_header(content_type("image/svg+xml; charset=utf-8"))
                    .with_header(no_cache_header());
                let _ = req.respond(resp);
            }
        }
        (Method::Post, "/api/video/ingest") => {
            let frame = match read_bytes_limited(&mut req, MAX_JPEG_FRAME_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(413, msg));
                    return;
                }
            };
            match state.video.publish_jpeg(frame) {
                Ok(seq) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"frame_seq":{seq}}}"#),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // 切换软件只读锁（硬件只读 GPIO 优先级更高）
        (Method::Post, "/api/readonly") => {
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let locked = pairs
                .iter()
                .find(|(k, _)| k == "locked")
                .map(|(_, v)| v == "true" || v == "1")
                .unwrap_or(!state.read_only.software_locked());
            state.read_only.set_software_lock(locked);
            state.audit.record(
                &client_ip,
                "web",
                "readonly",
                true,
                if locked { "开启软件只读锁" } else { "解除软件只读锁" },
            );
            let hw = state.read_only.hardware_locked();
            let eff = state.read_only.is_locked();
            let _ = req.respond(json_response(
                200,
                format!(r#"{{"ok":true,"read_only":{eff},"sw_read_only":{locked},"hw_read_only":{hw}}}"#),
            ));
        }
        // 智能 Mouse Jiggler 开关与间隔配置
        (Method::Post, "/api/jiggler") => {
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let enabled = pairs
                .iter()
                .find(|(k, _)| k == "enabled")
                .map(|(_, v)| v == "true" || v == "1")
                .unwrap_or(!state.mouse.jiggler_status().enabled);
            let interval = pairs
                .iter()
                .find(|(k, _)| k == "interval")
                .and_then(|(_, v)| v.parse::<u64>().ok());
            let st = state.mouse.configure_jiggler(enabled, interval);
            let _ = req.respond(json_response(
                200,
                format!(
                    r#"{{"ok":true,"enabled":{},"interval_secs":{},"count":{}}}"#,
                    st.enabled, st.interval_secs, st.count
                ),
            ));
        }
        // Wake-on-LAN 远程开机魔法包
        (Method::Post, "/api/wol") => {
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let mac = pairs
                .iter()
                .find(|(k, _)| k == "mac")
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            let broadcast = pairs
                .iter()
                .find(|(k, _)| k == "broadcast")
                .map(|(_, v)| v.as_str())
                .unwrap_or("255.255.255.255:9");
            match send_wol(mac, broadcast) {
                Ok(msg) => {
                    state.audit.record(&client_ip, "web", "wol", true, format!("mac={mac}"));
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    state.audit.record(&client_ip, "web", "wol", false, &e);
                    let _ = req.respond(text_response(400, e));
                }
            }
        }
        // ATX 电源/重启 GPIO 脉冲（受只读锁保护）
        (Method::Post, "/api/atx") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 128) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let action_str = pairs
                .iter()
                .find(|(k, _)| k == "action")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            let Some(action) = AtxAction::parse(action_str) else {
                let _ = req.respond(text_response(
                    400,
                    "未知 ATX 动作，可选: power_short | power_long | reset_short".to_string(),
                ));
                return;
            };
            match state.atx.trigger(action) {
                Ok(msg) => {
                    state.audit.record(&client_ip, "web", "atx", true, action.label());
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    state.audit.record(&client_ip, "web", "atx", false, &e);
                    let _ = req.respond(text_response(409, e));
                }
            }
        }
        // Virtual Media (TF 卡 ISO 镜像列表与挂载/弹出)
        (Method::Get, "/api/media") => {
            let images = state.media.list_images();
            let mounted = state.media.current_mounted();
            let body = build_media_json(
                state.media.hardware_ready(),
                &state.media.iso_dir().display().to_string(),
                mounted.as_deref(),
                &images,
            );
            let _ = req.respond(json_response(200, body));
        }
        (Method::Post, "/api/media/mount") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 512) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let file = pairs
                .iter()
                .find(|(k, _)| k == "file")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            match state.media.mount(file) {
                Ok(msg) => {
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    let _ = req.respond(text_response(400, e));
                }
            }
        }
        (Method::Post, "/api/media/eject") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            match state.media.eject() {
                Ok(msg) => {
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    let _ = req.respond(text_response(500, e));
                }
            }
        }
        // 兼容文档 v0.1：POST /api/type (可选 ?delay=60 适配慢速 BIOS)
        (Method::Post, "/api/type") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, MAX_CONTROL_BODY_BYTES) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            if body.is_empty() {
                let _ = req.respond(text_response(400, "输入内容为空".to_string()));
                return;
            }
            let delay_override = parse_kv(query)
                .into_iter()
                .find(|(k, _)| k == "delay")
                .and_then(|(_, v)| v.parse::<u64>().ok())
                .map(|ms| ms.min(200));

            match state.keyboard.type_text_with_delay(&body, delay_override) {
                Ok((sent, skipped, delivery)) => {
                    let mode_tag = if delivery == crate::hid::DeliveryMode::Hardware {
                        "硬件"
                    } else {
                        "模拟"
                    };
                    let msg = if sent == 0 && skipped > 0 {
                        format!(
                            "未发送任何按键：USB 实体键盘仅支持英文/数字/ASCII 符号（已跳过 {skipped} 个中文或非 ASCII 字符）"
                        )
                    } else if skipped == 0 {
                        format!("已发送 {sent} 个字符 [{mode_tag}]")
                    } else {
                        format!(
                            "已发送 {sent} 个字符，跳过 {skipped} 个中文/非 ASCII 字符 [{mode_tag}]"
                        )
                    };
                    let _ = req.respond(text_response(200, msg));
                }
                Err(e) => {
                    let _ = req.respond(text_response(503, e));
                }
            }
        }
        // 兼容文档 v0.1：POST /api/key
        (Method::Post, "/api/key") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let cmd = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            match state.keyboard.send_preset(&cmd) {
                Ok((label, delivery)) => {
                    let mode_tag = if delivery == crate::hid::DeliveryMode::Hardware {
                        "硬件"
                    } else {
                        "模拟"
                    };
                    let _ = req.respond(text_response(200, format!("已执行: {label} [{mode_tag}]")));
                }
                Err(e) => {
                    let _ = req.respond(text_response(400, e));
                }
            }
        }
        // 实时键盘事件捕获 & 软键盘单键触发
        (Method::Post, "/api/kbd/event") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let code = pairs
                .iter()
                .find(|(k, _)| k == "code")
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            let down = pairs
                .iter()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v == "down")
                .unwrap_or(false);

            if code.is_empty() {
                let _ = req.respond(text_response(400, "缺少 code 参数".to_string()));
                return;
            }
            match state.keyboard.handle_key_event(code, down) {
                Ok(delivery) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"code":"{}","down":{},"delivery":"{}"}}"#,
                            escape_json(code),
                            down,
                            delivery.as_str()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        // =====================================================================
        // 共享剪贴板 / 纯键盘 Base64 注入 / 快传箱 / 零落盘流式直传 / USB 虚拟 U 盘
        // =====================================================================
        (Method::Get, "/api/clipboard") => {
            let _ = req.respond(json_response(200, state.clipboard.to_json()));
        }
        (Method::Post, "/api/clipboard") => {
            let body = match read_body_limited(&mut req, MAX_CLIPBOARD_BYTES + 2048) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let (text, source) = if let Ok(v) = parse_json(&body) {
                if let Some(t) = v.get("text").and_then(|x| x.as_str()) {
                    let src = v
                        .get("source")
                        .and_then(|x| x.as_str())
                        .unwrap_or("web")
                        .to_string();
                    (t.to_string(), src)
                } else {
                    (body, "raw".to_string())
                }
            } else {
                (body, "raw".to_string())
            };
            match state.clipboard.set(text, &source) {
                Ok(_) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"clipboard":{}}}"#, state.clipboard.to_json()),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/clipboard/inject") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, MAX_HID_INJECT_BYTES * 2 + 2048) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let parsed = match parse_json(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"JSON 格式错误: {}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };
            let mode = parsed
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("clipboard");
            let target_os = parsed.get("os").and_then(|v| v.as_str()).unwrap_or("mac");
            let delay_ms = parsed
                .get("delay_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(32)
                .clamp(0, 120);
            let dry_run = parsed
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let (payload, filename): (Vec<u8>, Option<String>) = if mode == "file" {
                let fname = parsed
                    .get("filename")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match state
                    .share
                    .read_file_bytes_limited(fname, MAX_HID_INJECT_BYTES)
                {
                    Ok((name, bytes)) => (bytes, Some(name)),
                    Err(e) => {
                        let _ = req.respond(json_response(
                            400,
                            format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                        ));
                        return;
                    }
                }
            } else {
                let text = parsed
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| state.clipboard.get().text);
                (text.into_bytes(), None)
            };

            let cmd = match build_hid_inject_command(
                mode,
                target_os,
                &payload,
                filename.as_deref(),
            ) {
                Ok(c) => c,
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                    return;
                }
            };

            if dry_run {
                let _ = req.respond(json_response(
                    200,
                    format!(
                        r#"{{"ok":true,"dry_run":true,"bytes":{},"command":"{}"}}"#,
                        payload.len(),
                        escape_json(&cmd)
                    ),
                ));
                return;
            }

            match state.keyboard.type_text_with_delay(&cmd, Some(delay_ms)) {
                Ok((sent, _, delivery)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"bytes":{},"keys_sent":{},"delivery":"{}","message":"已通过纯 USB 键盘注入 {} 字节（{} 字符命令）"}}"#,
                            payload.len(),
                            sent,
                            delivery.as_str(),
                            payload.len(),
                            sent
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        503,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Get, "/api/share/files") => {
            let (storage, files) = state.share.list_files();
            let mut items = String::from("[");
            for (idx, f) in files.iter().enumerate() {
                if idx > 0 {
                    items.push(',');
                }
                items.push_str(&format!(
                    r#"{{"name":"{}","size_bytes":{},"modified_secs":{}}}"#,
                    escape_json(&f.name),
                    f.size_bytes,
                    f.modified_secs
                ));
            }
            items.push(']');
            let body = format!(
                r#"{{"storage":{{"dir":"{}","is_sdcard":{},"used_bytes":{},"max_bytes":{}}},"files":{items},"usbdrive":{},"pipe":{}}}"#,
                escape_json(&storage.dir.display().to_string()),
                storage.is_sdcard,
                storage.used_bytes,
                storage.max_bytes,
                state.usbdrive.status_json(),
                state.pipe.status_json()
            );
            let _ = req.respond(json_response(200, body));
        }
        (Method::Post, "/api/share/upload") => {
            let q = parse_kv(query);
            let raw_name = q
                .iter()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.as_str())
                .unwrap_or("upload.bin");
            match state.share.save_stream(raw_name, req.as_reader()) {
                Ok((name, size)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"name":"{}","size_bytes":{}}}"#,
                            escape_json(&name),
                            size
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Get, "/api/share/download") => {
            let q = parse_kv(query);
            let raw_name = q
                .iter()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            match state.share.open_file(raw_name) {
                Ok((name, file, size)) => {
                    let ascii_fallback: String = name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    let encoded = percent_encode_filename(&name);
                    let disp = Header::from_bytes(
                        "Content-Disposition",
                        format!(
                            "attachment; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded}"
                        ),
                    )
                    .expect("valid content-disposition");
                    let resp = Response::from_file(file)
                        .with_header(content_type("application/octet-stream"))
                        .with_header(disp)
                        .with_header(no_cache_header());
                    let _ = size;
                    let _ = req.respond(resp);
                }
                Err(e) => {
                    let _ = req.respond(text_response(404, e));
                }
            }
        }
        (Method::Post, "/api/share/delete") => {
            let body = match read_body_limited(&mut req, 512) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let name = pairs
                .iter()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.as_str())
                .unwrap_or(body.trim());
            match state.share.delete_file(name) {
                Ok(msg) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(r#"{{"ok":true,"message":"{}"}}"#, escape_json(&msg)),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Get, "/api/share/pipe/status") => {
            let _ = req.respond(json_response(200, state.pipe.status_json()));
        }
        (Method::Post, "/api/share/pipe/cancel") => {
            let cancelled = state.pipe.cancel();
            let _ = req.respond(json_response(
                200,
                format!(r#"{{"ok":true,"cancelled":{cancelled}}}"#),
            ));
        }
        (Method::Post, "/api/share/pipe") => {
            let q = parse_kv(query);
            let raw_name = q
                .iter()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.as_str())
                .unwrap_or("stream.bin");
            let total_bytes = q
                .iter()
                .find(|(k, _)| k == "size")
                .and_then(|(_, v)| v.parse::<u64>().ok())
                .or_else(|| req.body_length().map(|n| n as u64));
            let wait_secs = q
                .iter()
                .find(|(k, _)| k == "wait")
                .and_then(|(_, v)| v.parse::<u64>().ok())
                .unwrap_or(120)
                .clamp(2, 300);

            match state.pipe.send_stream(
                raw_name,
                total_bytes,
                req.as_reader(),
                Duration::from_secs(wait_secs),
            ) {
                Ok((filename, transferred, elapsed_ms)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"filename":"{}","transferred_bytes":{transferred},"elapsed_ms":{elapsed_ms}}}"#,
                            escape_json(&filename)
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Get, "/api/share/pipe") => match state.pipe.attach_receiver() {
            Ok((pipe_id, filename, total_bytes)) => {
                let mut writer = req.into_writer();
                if write_stream_pipe_response(&mut writer, &filename, total_bytes).is_ok() {
                    let _ = state.pipe.pump_to_writer(pipe_id, &mut writer);
                } else {
                    state.pipe.cancel();
                }
            }
            Err(e) => {
                let _ = req.respond(text_response(404, e));
            }
        },
        (Method::Get, "/api/usbdrive/status") => {
            let _ = req.respond(json_response(200, state.usbdrive.status_json()));
        }
        (Method::Post, "/api/usbdrive/mount") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let writable = pairs
                .iter()
                .find(|(k, _)| k == "writable")
                .map(|(_, v)| v == "true" || v == "1")
                .unwrap_or(true);
            match state.usbdrive.pack_and_mount(&state.share, writable) {
                Ok((msg, _)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"message":"{}","usbdrive":{}}}"#,
                            escape_json(&msg),
                            state.usbdrive.status_json()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/usbdrive/eject") => {
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&msg)),
                    ));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let sync_back = pairs
                .iter()
                .find(|(k, _)| k == "sync")
                .map(|(_, v)| v != "false" && v != "0")
                .unwrap_or(true);
            match state.usbdrive.eject_and_sync(&state.share, sync_back) {
                Ok((msg, synced, _)) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"synced":{synced},"message":"{}","usbdrive":{}}}"#,
                            escape_json(&msg),
                            state.usbdrive.status_json()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        400,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/usbdrive/enable") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            if state.config.hid_mode == HidMode::Mock {
                let _ = req.respond(json_response(
                    200,
                    r#"{"ok":true,"message":"已启用 USB 虚拟 U 盘通道 [模拟]"}"#.to_string(),
                ));
                return;
            }
            let _ = thread::Builder::new()
                .name("kvm-enable-ums".to_string())
                .spawn(|| {
                    thread::sleep(Duration::from_millis(600));
                    let _ = std::process::Command::new("sh")
                        .arg("-c")
                        .arg("ENABLE_MASS_STORAGE=1 MASS_STORAGE_CDROM=0 /userdata/kvm/enable_hid.sh >/tmp/enable_ums.log 2>&1")
                        .status();
                });
            let _ = req.respond(json_response(
                200,
                r#"{"ok":true,"message":"正在启用 USB 虚拟 U 盘通道（USB 将短暂重枚举约 3 秒，随后即可打包挂载）"}"#.to_string(),
            ));
        }
        // 强制释放全部按键（安全兜底，即使只读模式也允许释放防卡死）
        (Method::Post, "/api/kbd/release") | (Method::Post, "/api/release") => {
            let k = state.keyboard.release_all();
            let m = state.mouse.release_all();
            match (k, m) {
                (Ok(_), Ok(_)) => {
                    let _ = req.respond(text_response(200, "已释放所有键盘与鼠标按键".to_string()));
                }
                (Err(e), _) | (_, Err(e)) => {
                    let _ = req.respond(text_response(503, e));
                }
            }
        }
        (Method::Post, "/api/mouse/move") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let dx = find_i32(&pairs, "dx").unwrap_or(0);
            let dy = find_i32(&pairs, "dy").unwrap_or(0);
            let wheel = find_i32(&pairs, "wheel").unwrap_or(0);

            match state.mouse.move_rel(dx, dy, wheel) {
                Ok(delivery) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"dx":{dx},"dy":{dy},"wheel":{wheel},"delivery":"{}"}}"#,
                            delivery.as_str()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        503,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/mouse/abs") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let x = find_i32(&pairs, "x").unwrap_or(0);
            let y = find_i32(&pairs, "y").unwrap_or(0);
            let buttons = find_i32(&pairs, "buttons").map(|b| (b as u8) & 0x07);
            let wheel = find_i32(&pairs, "wheel").unwrap_or(0);

            match state.mouse.move_abs(x, y, buttons, wheel) {
                Ok(delivery) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"x":{x},"y":{y},"wheel":{wheel},"delivery":"{}"}}"#,
                            delivery.as_str()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        503,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        (Method::Post, "/api/mouse/button") => {
            if state.read_only.is_locked() {
                let _ = req.respond(read_only_rejected());
                return;
            }
            let body = match read_body_limited(&mut req, 256) {
                Ok(b) => b,
                Err(msg) => {
                    let _ = req.respond(text_response(400, msg));
                    return;
                }
            };
            let pairs = parse_kv(&body);
            let button = pairs
                .iter()
                .find(|(k, _)| k == "button")
                .map(|(_, v)| v.as_str())
                .unwrap_or("left");
            let action = pairs
                .iter()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.as_str())
                .unwrap_or("click");
            let use_abs = pairs
                .iter()
                .find(|(k, _)| k == "mode")
                .map(|(_, v)| v == "abs")
                .unwrap_or(false);

            let mask = match button {
                "left" | "0" => 0x01,
                "right" | "2" => 0x02,
                "middle" | "1" => 0x04,
                _ => {
                    let _ = req.respond(text_response(400, format!("未知鼠标按键: {button}")));
                    return;
                }
            };

            let res = match action {
                "down" => state.mouse.set_button(mask, true, use_abs),
                "up" => state.mouse.set_button(mask, false, use_abs),
                "click" => state.mouse.click(mask, use_abs),
                _ => Err(format!("未知按键动作: {action}")),
            };

            match res {
                Ok(delivery) => {
                    let _ = req.respond(json_response(
                        200,
                        format!(
                            r#"{{"ok":true,"button":"{}","state":"{}","delivery":"{}"}}"#,
                            escape_json(button),
                            escape_json(action),
                            delivery.as_str()
                        ),
                    ));
                }
                Err(e) => {
                    let _ = req.respond(json_response(
                        503,
                        format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e)),
                    ));
                }
            }
        }
        _ => {
            let _ = req.respond(text_response(404, "Not Found".to_string()));
        }
    }
}

fn read_only_rejected() -> Response<std::io::Cursor<Vec<u8>>> {
    text_response(
        403,
        "当前处于只读保护模式（硬件只读开关或软件锁已开启），已拦截写入操作".to_string(),
    )
}

fn unauthorized_response() -> Response<std::io::Cursor<Vec<u8>>> {
    let www_auth = Header::from_bytes("WWW-Authenticate", r#"Basic realm="Luckfox KVM""#)
        .expect("valid auth header");
    Response::from_string("401 Unauthorized — 请使用管理员账号密码登录 Luckfox KVM")
        .with_status_code(StatusCode(401))
        .with_header(content_type("text/plain; charset=utf-8"))
        .with_header(www_auth)
}

fn rate_limited_response(retry_secs: u64) -> Response<std::io::Cursor<Vec<u8>>> {
    let retry = Header::from_bytes("Retry-After", retry_secs.to_string())
        .expect("valid retry-after header");
    Response::from_string(format!(
        "429 Too Many Requests — 连续登录失败过多，已触发防暴破保护，请 {retry_secs} 秒后重试"
    ))
    .with_status_code(StatusCode(429))
    .with_header(content_type("text/plain; charset=utf-8"))
    .with_header(retry)
    .with_header(no_cache_header())
}

fn read_bytes_limited(req: &mut Request, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    req.as_reader()
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取请求体失败: {e}"))?;
    if buf.len() > max_bytes {
        return Err(format!("请求体超过上限 ({max_bytes} 字节)"));
    }
    Ok(buf)
}

fn read_body_limited(req: &mut Request, max_bytes: usize) -> Result<String, String> {
    let buf = read_bytes_limited(req, max_bytes)?;
    String::from_utf8(buf).map_err(|_| "请求体不是有效 UTF-8".to_string())
}

fn parse_kv(input: &str) -> Vec<(String, String)> {
    input
        .split('&')
        .filter(|part| !part.is_empty())
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            Some((percent_decode(k.trim()), percent_decode(v.trim())))
        })
        .collect()
}

fn find_i32(pairs: &[(String, String)], key: &str) -> Option<i32> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.parse::<i32>().ok())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn build_status_json(state: &AppState) -> String {
    let video = state.video.status();
    let kbd_ready = state.transport.keyboard_ready();
    let rel_mouse_ready = state.transport.rel_mouse_ready();
    let abs_mouse_ready = state.transport.abs_mouse_ready();
    let leds = state.transport.read_keyboard_leds();
    let health = state.transport.health();
    let jiggler = state.mouse.jiggler_status();
    let metrics = read_system_metrics();
    let spi_ready = state.config.spi_dev.exists();
    let uptime_sec = state.started_at.elapsed().as_secs();
    let total_events = state.telemetry.total_events();
    let os_snap = state.deck.os_snapshot();

    let mem_total_mb = metrics
        .mem_total_kb
        .map(|k| format!("{:.1}", k as f64 / 1024.0))
        .unwrap_or_else(|| "null".to_string());
    let mem_avail_mb = metrics
        .mem_avail_kb
        .map(|k| format!("{:.1}", k as f64 / 1024.0))
        .unwrap_or_else(|| "null".to_string());
    let cpu_temp_c = metrics
        .cpu_temp_c
        .map(|t| format!("{t:.1}"))
        .unwrap_or_else(|| "null".to_string());
    let media_mounted = state
        .media
        .current_mounted()
        .map(|m| format!("\"{}\"", escape_json(&m)))
        .unwrap_or_else(|| "null".to_string());

    format!(
        r#"{{"name":"luckfox-kvm","version":"{}","stage":"v0.7","target_os":"{}","target_os_label":"{}","target_os_mode":"{}","target_os_source":"{}","target_os_detail":"{}","lan_url":"{}","mcp_endpoint":"/mcp","mcp_enabled":{},"mcp_profile":"{}","mcp_tool_count":{},"mcp_calls":{},"mcp_last_tool":"{}","ocr_ready":{},"vision_worker":"{}","auth_enabled":{},"auth_lockouts":{},"hid_mode":"{}","backend":"{}","keyboard_ready":{},"mouse_ready":{},"abs_mouse_ready":{},"hid_health":"{}","hid_eagain":{},"hid_disconnects":{},"hid_last_error":"{}","leds":{{"num":{},"caps":{},"scroll":{}}},"held_keys":{},"read_only":{},"sw_read_only":{},"hw_read_only":{},"jiggler":{{"enabled":{},"interval_secs":{},"count":{}}},"atx_ready":{},"atx_busy":{},"media_ready":{},"media_mounted":{},"mem_total_mb":{},"mem_avail_mb":{},"cpu_temp_c":{},"video_ready":{},"video_streaming":{},"video_state":"{}","video_profile":"{}","video_profile_label":"{}","video_target_fps":{},"video_device":"{}","video_frames":{},"video_corrupt_dropped":{},"video_viewers":{},"video_max_viewers":{},"spi_ready":{},"uptime_sec":{},"total_events":{}}}"#,
        env!("CARGO_PKG_VERSION"),
        os_snap.os.as_str(),
        os_snap.os.label(),
        os_snap.mode.as_str(),
        escape_json(&os_snap.source),
        escape_json(&os_snap.detail),
        escape_json(state.settings.snapshot().lan_url.as_deref().unwrap_or("")),
        state.mcp.is_enabled(),
        state.mcp.profile().as_str(),
        state.mcp.profile().tool_count(),
        state.mcp.call_count(),
        escape_json(&state.mcp.last_tool()),
        state.ocr.is_configured(),
        escape_json(&state.ocr.worker_url().unwrap_or_default()),
        state.auth_enabled(),
        state.rate_limiter.active_lockouts(),
        state.config.hid_mode.as_str(),
        state.transport.backend_name(),
        kbd_ready,
        rel_mouse_ready,
        abs_mouse_ready,
        health.state,
        health.eagain_count,
        health.disconnect_count,
        escape_json(&health.last_error),
        leds.num_lock,
        leds.caps_lock,
        leds.scroll_lock,
        state.keyboard.has_held_keys(),
        state.read_only.is_locked(),
        state.read_only.software_locked(),
        state.read_only.hardware_locked(),
        jiggler.enabled,
        jiggler.interval_secs,
        jiggler.count,
        state.atx.hardware_configured(),
        state.atx.is_busy(),
        state.media.hardware_ready(),
        media_mounted,
        mem_total_mb,
        mem_avail_mb,
        cpu_temp_c,
        video.device_present,
        video.stream_active,
        video.state_label,
        video.profile,
        video.profile_label,
        video.target_fps,
        escape_json(&video.device_path),
        video.frames_published,
        video.frames_dropped_corrupt,
        video.active_viewers,
        video.max_viewers,
        spi_ready,
        uptime_sec,
        total_events,
    )
}

fn build_media_json(
    hw_ready: bool,
    iso_dir: &str,
    mounted: Option<&str>,
    images: &[IsoEntry],
) -> String {
    let mounted_json = mounted
        .map(|m| format!("\"{}\"", escape_json(m)))
        .unwrap_or_else(|| "null".to_string());
    let mut items = String::from("[");
    for (idx, img) in images.iter().enumerate() {
        if idx > 0 {
            items.push(',');
        }
        items.push_str(&format!(
            r#"{{"name":"{}","size_bytes":{}}}"#,
            escape_json(&img.name),
            img.size_bytes
        ));
    }
    items.push(']');
    format!(
        r#"{{"hardware_ready":{hw_ready},"iso_dir":"{}","mounted":{mounted_json},"images":{items}}}"#,
        escape_json(iso_dir)
    )
}

fn build_events_json(events: &[HidTelemetryEvent]) -> String {
    let mut out = String::from("[");
    for (idx, ev) in events.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            r#"{{"seq":{},"timestamp_ms":{},"channel":"{}","delivery":"{}","report_hex":"{}","summary":"{}"}}"#,
            ev.seq,
            ev.timestamp_ms,
            ev.channel,
            ev.delivery.as_str(),
            escape_json(&ev.report_hex),
            escape_json(&ev.summary),
        ));
    }
    out.push(']');
    out
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn content_type(val: &str) -> Header {
    Header::from_bytes("Content-Type", val).expect("valid content-type header")
}

fn no_cache_header() -> Header {
    Header::from_bytes("Cache-Control", "no-store").expect("valid cache-control header")
}

fn text_response(status: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(content_type("text/plain; charset=utf-8"))
        .with_header(no_cache_header())
}

fn json_response(status: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(content_type("application/json; charset=utf-8"))
        .with_header(no_cache_header())
}
