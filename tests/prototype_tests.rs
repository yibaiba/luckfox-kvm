use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use luckfox_kvm::auth::{base64_decode, base64_encode, BasicAuth};
use luckfox_kvm::config::{Config, HidMode};
use luckfox_kvm::hid::keyboard::KeyboardController;
use luckfox_kvm::hid::keymap::{
    char_to_hid, code_to_hid_usage, code_to_modifier, preset_key, MOD_LALT, MOD_LCTRL, MOD_LGUI,
    MOD_LSHIFT,
};
use luckfox_kvm::hid::mouse::MouseController;
use luckfox_kvm::hid::{DeliveryMode, HidTransport, KeyboardLeds, TelemetryLog};
use luckfox_kvm::json::parse_json;
use luckfox_kvm::server::{handle_mjpeg_stream, handle_mjpeg_stream_with_timeout, handle_request, AppState};
use luckfox_kvm::system::{build_wol_packet, parse_mac, ReadOnlyGuard, VirtualMediaManager};
use luckfox_kvm::video::{MjpegStreamParser, VideoManager};
use luckfox_kvm::wireless::{
    encode_wireless_frame, verify_wireless_frame, PKT_TYPE_ABS_MOUSE, PKT_TYPE_KEYBOARD,
    PKT_TYPE_REL_MOUSE,
};
use tiny_http::Server;

struct RecordingTransport {
    kbd_reports: std::sync::Mutex<Vec<[u8; 8]>>,
    rel_mouse_reports: std::sync::Mutex<Vec<[u8; 4]>>,
    abs_mouse_reports: std::sync::Mutex<Vec<[u8; 6]>>,
}

impl RecordingTransport {
    fn new() -> Self {
        Self {
            kbd_reports: std::sync::Mutex::new(Vec::new()),
            rel_mouse_reports: std::sync::Mutex::new(Vec::new()),
            abs_mouse_reports: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl HidTransport for RecordingTransport {
    fn backend_name(&self) -> &'static str {
        "test-recorder"
    }
    fn keyboard_ready(&self) -> bool {
        true
    }
    fn rel_mouse_ready(&self) -> bool {
        true
    }
    fn abs_mouse_ready(&self) -> bool {
        true
    }
    fn send_keyboard_report(&self, report: [u8; 8]) -> Result<DeliveryMode, String> {
        self.kbd_reports.lock().unwrap().push(report);
        Ok(DeliveryMode::Hardware)
    }
    fn send_rel_mouse_report(&self, report: [u8; 4]) -> Result<DeliveryMode, String> {
        self.rel_mouse_reports.lock().unwrap().push(report);
        Ok(DeliveryMode::Hardware)
    }
    fn send_abs_mouse_report(&self, report: [u8; 6]) -> Result<DeliveryMode, String> {
        self.abs_mouse_reports.lock().unwrap().push(report);
        Ok(DeliveryMode::Hardware)
    }
}

#[test]
fn test_ascii_and_code_keymap() {
    assert_eq!(char_to_hid('a'), Some((0x00, 0x04)));
    assert_eq!(char_to_hid('Z'), Some((MOD_LSHIFT, 0x1D)));
    assert_eq!(char_to_hid('1'), Some((0x00, 0x1E)));
    assert_eq!(char_to_hid('0'), Some((0x00, 0x27)));
    assert_eq!(char_to_hid('!'), Some((MOD_LSHIFT, 0x1E)));
    assert_eq!(char_to_hid('\n'), Some((0x00, 0x28)));
    assert_eq!(char_to_hid('中'), None);

    assert_eq!(code_to_hid_usage("KeyA"), Some(0x04));
    assert_eq!(code_to_hid_usage("Digit0"), Some(0x27));
    assert_eq!(code_to_hid_usage("F12"), Some(0x45));
    assert_eq!(code_to_hid_usage("ArrowUp"), Some(0x52));
    assert_eq!(code_to_modifier("MetaLeft"), Some(MOD_LGUI));

    let (m, k, _) = preset_key("win_d").unwrap();
    assert_eq!((m, k), (MOD_LGUI, 0x07));

    let (m2, k2, _) = preset_key("ctrl_alt_del").unwrap();
    assert_eq!((m2, k2), (MOD_LCTRL | MOD_LALT, 0x4C));

    let leds = KeyboardLeds::from_byte(0b0000_0011);
    assert!(leds.num_lock);
    assert!(leds.caps_lock);
    assert!(!leds.scroll_lock);
}

#[test]
fn test_keyboard_state_machine_and_stuck_watchdog() {
    let transport = Arc::new(RecordingTransport::new());
    let telemetry = Arc::new(TelemetryLog::new(32));
    let kbd = KeyboardController::new(transport.clone(), telemetry, 0, 0);

    kbd.handle_key_event("ControlLeft", true).unwrap();
    kbd.handle_key_event("KeyC", true).unwrap();
    assert!(kbd.has_held_keys());

    // 模拟浏览器失焦未发送 keyup：防卡键看门狗自动释放
    thread::sleep(Duration::from_millis(15));
    assert!(kbd.check_stuck_keys(Duration::from_millis(10)));
    assert!(!kbd.has_held_keys());

    let reports = transport.kbd_reports.lock().unwrap();
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[0], [MOD_LCTRL, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(reports[1], [MOD_LCTRL, 0, 0x06, 0, 0, 0, 0, 0]);
    assert_eq!(reports[2], [0; 8]);
}

#[test]
fn test_dual_mouse_reports() {
    // 相对鼠标钳位
    assert_eq!(
        MouseController::build_rel_report(0x01, 200, -300, 5),
        [0x01, 127, 0x81, 5]
    );
    assert_eq!(
        MouseController::build_rel_report(0xFF, 0, 0, -1),
        [0x07, 0, 0, 0xFF]
    );

    // 绝对鼠标 6 字节小端编码与边界钳位 (0..=32767)
    // 16384 = 0x4000 -> [0x00, 0x40]; 32767 = 0x7FFF -> [0xFF, 0x7F]
    assert_eq!(
        MouseController::build_abs_report(0x01, 16384, 50000, -1),
        [0x01, 0x00, 0x40, 0xFF, 0x7F, 0xFF]
    );
    assert_eq!(
        MouseController::build_abs_report(0x00, -50, 0, 0),
        [0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
    );
}

#[test]
fn test_mjpeg_parser_and_corrupt_frame_filter() {
    let mut parser = MjpegStreamParser::new();

    // 帧前杂音 + 两个跨 chunk 的完整 JPEG 帧 + 一个未闭合的半帧
    let stream1 = [0x00, 0x11, 0xFF, 0xD8, 0xAA, 0xBB];
    let stream2 = [0xFF, 0xD9, 0x99, 0xFF, 0xD8, 0x12, 0x34, 0xFF, 0xD9, 0xFF, 0xD8, 0x55];

    assert!(parser.push(&stream1).is_empty());
    let frames = parser.push(&stream2);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0], vec![0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9]);
    assert_eq!(frames[1], vec![0xFF, 0xD8, 0x12, 0x34, 0xFF, 0xD9]);

    // 验证坏帧校验拦截
    assert!(VideoManager::is_valid_jpeg(&frames[0]));
    assert!(!VideoManager::is_valid_jpeg(&[0xFF, 0xD8, 0x00, 0x00]));
    assert!(!VideoManager::is_valid_jpeg(&[0x00, 0x01, 0xFF, 0xD9]));
}

#[test]
fn test_wireless_24g_frame_checksum() {
    let frame = encode_wireless_frame(PKT_TYPE_KEYBOARD, 42, [0x08, 0, 0x07, 0, 0, 0, 0, 0]);
    assert!(verify_wireless_frame(&frame));

    let mut corrupted = frame;
    corrupted[6] ^= 0x01;
    assert!(!verify_wireless_frame(&corrupted));

    let rel_frame = encode_wireless_frame(PKT_TYPE_REL_MOUSE, 1, [0x01, 10, 0xF6, 0, 0, 0, 0, 0]);
    assert!(verify_wireless_frame(&rel_frame));

    let abs_frame = encode_wireless_frame(
        PKT_TYPE_ABS_MOUSE,
        2,
        [0x01, 0x00, 0x40, 0xFF, 0x7F, 0x00, 0, 0],
    );
    assert!(verify_wireless_frame(&abs_frame));
}

fn send_raw_http_bytes(addr: &str, req: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(addr).expect("connect test server");
    stream.write_all(req).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).unwrap();
    resp
}

fn send_raw_http(addr: &str, req: &str) -> String {
    String::from_utf8_lossy(&send_raw_http_bytes(addr, req.as_bytes())).into_owned()
}

#[test]
fn test_http_api_and_video_ingest_end_to_end() {
    let server = Server::http("127.0.0.1:0").expect("bind ephemeral port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..10 {
            if let Ok(req) = server.recv() {
                if req.url().starts_with("/api/stream") {
                    handle_mjpeg_stream(&srv_state, req);
                } else {
                    handle_request(&srv_state, req);
                }
            }
        }
    });

    // 1. GET /
    let home = send_raw_http(
        &addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(home.starts_with("HTTP/1.1 200"));
    assert!(home.contains("视口绝对鼠标"));

    // 2. POST /api/type
    let body = "Hi!";
    let type_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/type HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(type_resp.contains("已发送 3 个字符"));

    // 3. POST /api/key
    let key_body = "win_d";
    let key_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/key HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            key_body.len(),
            key_body
        ),
    );
    assert!(key_resp.contains("Win+D"));

    // 4. POST /api/mouse/abs
    let abs_body = "x=16384&y=32767&buttons=1&wheel=0";
    let abs_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/mouse/abs HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            abs_body.len(),
            abs_body
        ),
    );
    assert!(abs_resp.contains("\"ok\":true"));

    // 5. POST /api/mouse/move
    let rel_body = "dx=15&dy=-10&wheel=1";
    let rel_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/mouse/move HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rel_body.len(),
            rel_body
        ),
    );
    assert!(rel_resp.contains("\"ok\":true"));

    // 6. POST /api/video/ingest (拒绝 MS2109 残缺坏帧)
    let bad_jpeg: [u8; 4] = [0xFF, 0xD8, 0x11, 0x22];
    let mut bad_req = format!(
        "POST /api/video/ingest HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bad_jpeg.len()
    )
    .into_bytes();
    bad_req.extend_from_slice(&bad_jpeg);
    let bad_resp = String::from_utf8_lossy(&send_raw_http_bytes(&addr, &bad_req)).into_owned();
    assert!(bad_resp.starts_with("HTTP/1.1 400"));

    // 7. POST /api/video/ingest (发布合法 JPEG 帧)
    let good_jpeg: [u8; 6] = [0xFF, 0xD8, 0xDE, 0xAD, 0xFF, 0xD9];
    let mut good_req = format!(
        "POST /api/video/ingest HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        good_jpeg.len()
    )
    .into_bytes();
    good_req.extend_from_slice(&good_jpeg);
    let good_resp = String::from_utf8_lossy(&send_raw_http_bytes(&addr, &good_req)).into_owned();
    assert!(good_resp.contains("\"frame_seq\":1"));

    // 8. GET /api/snapshot (返回最新 JPEG)
    let snap = send_raw_http_bytes(
        &addr,
        b"GET /api/snapshot HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(snap.windows(6).any(|w| w == good_jpeg));

    // 9. GET /api/status (核对视频帧数、坏帧拦截数与 HID 健康状态)
    let status = send_raw_http(
        &addr,
        "GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(status.contains("\"hid_health\":\"ok\""));
    assert!(status.contains("\"video_streaming\":true"));
    assert!(status.contains("\"video_frames\":1"));
    assert!(status.contains("\"video_corrupt_dropped\":1"));

    // 10. GET /api/events (核对绝对鼠标 6 字节报文与相对鼠标 4 字节报文互不串扰)
    let events = send_raw_http(
        &addr,
        "GET /api/events?limit=15 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(events.contains("01 00 40 FF 7F 00")); // 绝对鼠标 (16384, 32767, left)
    assert!(events.contains("00 0F F6 01")); // 相对鼠标 (dx=15, dy=-10, wheel=1, 独立按键掩码 0x00)

    worker.join().unwrap();
}

#[test]
fn test_mjpeg_multipart_stream_delivery() {
    let server = Server::http("127.0.0.1:0").expect("bind stream test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    let state = AppState::from_config(cfg);

    // 预先发布一帧合法 JPEG
    let frame: Vec<u8> = vec![0xFF, 0xD8, 0xCA, 0xFE, 0xBA, 0xBE, 0xFF, 0xD9];
    state.video.publish_jpeg(frame.clone()).unwrap();

    let srv_state = Arc::clone(&state);
    let worker = thread::spawn(move || {
        if let Ok(req) = server.recv() {
            handle_mjpeg_stream_with_timeout(&srv_state, req, Duration::from_millis(80));
        }
    });

    let mut stream = TcpStream::connect(&addr).expect("connect mjpeg stream");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .write_all(b"GET /api/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();

    let mut received = Vec::new();
    let mut chunk = [0u8; 512];
    for _ in 0..8 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                received.extend_from_slice(&chunk[..n]);
                if received.windows(frame.len()).any(|w| w == frame.as_slice()) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    drop(stream);

    let header_text = String::from_utf8_lossy(&received);
    assert!(header_text.contains("multipart/x-mixed-replace; boundary=luckfoxframe"));
    assert!(header_text.contains("Content-Type: image/jpeg"));
    assert!(received.windows(frame.len()).any(|w| w == frame.as_slice()));

    worker.join().unwrap();
    // 确认客户端断开后推流席位立即释放，绝不泄漏 64MB 内存连接配额
    assert_eq!(state.video.status().active_viewers, 0);
}

#[test]
fn test_auth_wol_readonly_and_virtual_media() {
    // 1. Basic Auth Base64 解码与鉴权
    assert_eq!(
        base64_decode("YWRtaW46bHVja2ZveA=="),
        Some(b"admin:luckfox".to_vec())
    );
    let auth = BasicAuth::new("admin", "luckfox");
    assert!(auth.verify_header(Some("Basic YWRtaW46bHVja2ZveA==")));
    assert!(!auth.verify_header(Some("Basic YWRtaW46d3Jvbmc=")));
    assert!(!auth.verify_header(None));

    // 2. Wake-on-LAN 魔法包结构校验
    let mac = parse_mac("AA:BB:CC:DD:EE:FF").unwrap();
    assert_eq!(mac, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
    assert!(parse_mac("11-22-33-44-55-66").is_ok());
    assert!(parse_mac("invalid-mac").is_err());
    let pkt = build_wol_packet(mac);
    assert_eq!(&pkt[..6], &[0xFF; 6]);
    assert_eq!(&pkt[6..12], &mac);
    assert_eq!(&pkt[96..102], &mac);

    // 3. 硬件只读 GPIO 文件模拟（低电平 0 触发只读）
    let tmp_dir = std::env::temp_dir().join("luckfox_kvm_test_v03");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let gpio_file = tmp_dir.join("ro_gpio");
    std::fs::write(&gpio_file, "1\n").unwrap();

    let ro = ReadOnlyGuard::new(Some(gpio_file.clone()), true);
    assert!(!ro.is_locked());
    std::fs::write(&gpio_file, "0\n").unwrap();
    assert!(ro.hardware_locked());
    assert!(ro.is_locked());

    std::fs::write(&gpio_file, "unexpected").unwrap();
    assert!(ro.is_locked() && ro.gpio_fault());
    std::fs::remove_file(&gpio_file).unwrap();
    assert!(ro.is_locked() && ro.try_hardware_locked().is_err());
    std::fs::write(&gpio_file, "1").unwrap();
    assert!(!ro.is_locked() && !ro.gpio_fault());
    assert!(!ReadOnlyGuard::new(None, true).is_locked());

    // 4. Virtual Media 目录扫描、路径穿越防御与模拟挂载/弹出
    let iso_file = tmp_dir.join("debian-netinst.iso");
    std::fs::write(&iso_file, b"fake-iso-data").unwrap();
    let media = VirtualMediaManager::new(tmp_dir.clone(), tmp_dir.join("nonexistent_lun"));
    let imgs = media.list_images();
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0].name, "debian-netinst.iso");
    assert!(media.mount("../etc/passwd").is_err());
    assert!(media.mount("notes.txt").is_err());
    assert!(media.mount("debian-netinst.iso").is_ok());
    assert_eq!(media.current_mounted().as_deref(), Some("debian-netinst.iso"));
    assert!(media.eject().is_ok());
    assert_eq!(media.current_mounted(), None);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_http_auth_readonly_atx_and_jiggler() {
    let server = Server::http("127.0.0.1:0").expect("bind auth/ro test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.auth_user = "admin".to_string();
    cfg.auth_password = Some("luckfox".to_string());
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..7 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 1. 未认证请求被 401 拦截
    let unauth = send_raw_http(
        &addr,
        "GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(unauth.starts_with("HTTP/1.1 401"));
    assert!(unauth.contains("WWW-Authenticate: Basic"));

    let auth_hdr = "Authorization: Basic YWRtaW46bHVja2ZveA==\r\n";

    // 2. 开启只读锁
    let ro_body = "locked=true";
    let ro_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/readonly HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            ro_body.len(),
            ro_body
        ),
    );
    assert!(ro_resp.contains("\"read_only\":true"));

    // 3. 只读状态下拦截键盘输入 (403)
    let type_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/type HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: 2\r\nConnection: close\r\n\r\nhi"
        ),
    );
    assert!(type_resp.starts_with("HTTP/1.1 403"));

    // 4. 只读状态下仍允许安全释放按键 (200)
    let rel_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/kbd/release HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(rel_resp.starts_with("HTTP/1.1 200"));

    // 5. 解锁后仍需配置真实 ATX GPIO
    let unlock_body = "locked=false";
    let _ = send_raw_http(
        &addr,
        &format!(
            "POST /api/readonly HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            unlock_body.len(),
            unlock_body
        ),
    );
    let atx_body = "action=power_short";
    let atx_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/atx HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            atx_body.len(),
            atx_body
        ),
    );
    assert!(atx_resp.starts_with("HTTP/1.1 409"));
    assert!(atx_resp.contains("短按电源键"));

    // 6. 开启 Mouse Jiggler
    let jig_body = "enabled=true&interval=15";
    let jig_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/jiggler HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            jig_body.len(),
            jig_body
        ),
    );
    assert!(jig_resp.contains("\"enabled\":true"));
    assert!(jig_resp.contains("\"interval_secs\":15"));

    worker.join().unwrap();
}

#[test]
fn test_json_base64_and_mcp_server_end_to_end() {
    // 1. 验证零依赖 JSON 解析与 Base64 往返
    let b64 = base64_encode(b"luckfox-kvm");
    assert_eq!(base64_decode(&b64), Some(b"luckfox-kvm".to_vec()));
    let parsed = parse_json(r#"{"id":1,"arr":[true,null,3.5,"hi\n\"ok\""]}"#).unwrap();
    assert_eq!(parsed.get("id").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(
        parsed.get("arr").and_then(|v| v.as_array()).map(|a| a.len()),
        Some(4)
    );

    // 2. 启动带模拟 OCR 脚本的服务器，完整演练 MCP JSON-RPC 2.0 握手与工具调用
    let tmp_dir = std::env::temp_dir().join("luckfox_kvm_mcp_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let mock_ocr = tmp_dir.join("mock_ocr.sh");
    std::fs::write(&mock_ocr, "#!/bin/sh\necho 'BIOS SETUP UTILITY'\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_ocr, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let server = Server::http("127.0.0.1:0").expect("bind mcp test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.ocr_cmd = Some(mock_ocr.display().to_string());
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);

    // 推入一帧测试 JPEG，供 kvm_screenshot 与 kvm_ocr 验证
    let sample_jpeg = vec![0xFF, 0xD8, 0x11, 0x22, 0x33, 0xFF, 0xD9];
    state.video.publish_jpeg(sample_jpeg.clone()).unwrap();

    let srv_state = Arc::clone(&state);
    let worker = thread::spawn(move || {
        for _ in 0..20 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    let post_mcp_path = |path: &str, payload: &str| {
        send_raw_http(
            &addr,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            ),
        )
    };
    let post_mcp = |payload: &str| post_mcp_path("/mcp", payload);

    // (1) initialize
    let init = post_mcp(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#);
    assert!(init.contains("\"protocolVersion\":\"2025-03-26\""));
    assert!(init.contains("\"name\":\"luckfox-kvm\""));

    // (2) notifications/initialized -> 202
    let notif = post_mcp(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert!(notif.starts_with("HTTP/1.1 202"));

    // (3) tools/list -> 默认仅暴露 5 个高内聚聚合工具（不再暴露旧版 14 工具）
    let list = post_mcp(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assert!(list.contains("\"kvm_screen\""));
    assert!(list.contains("\"kvm_input\""));
    assert!(list.contains("\"kvm_deck\""));
    assert!(list.contains("\"kvm_share\""));
    assert!(list.contains("\"kvm_system\""));
    assert!(!list.contains("\"kvm_mouse_click\""));

    // (3b) ?profile=minimal -> 仅暴露 3 个极简工具
    let list_min = post_mcp_path("/mcp?profile=minimal", r#"{"jsonrpc":"2.0","id":20,"method":"tools/list"}"#);
    assert!(list_min.contains("\"kvm_screen\""));
    assert!(list_min.contains("\"kvm_input\""));
    assert!(list_min.contains("\"kvm_system\""));
    assert!(!list_min.contains("\"kvm_deck\""));
    assert!(!list_min.contains("\"kvm_share\""));

    // (4) tools/call kvm_screen(screenshot) -> 返回标准 MCP base64 image block
    let shot = post_mcp(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"screenshot"}}}"#);
    assert!(shot.contains("\"type\":\"image\""));
    assert!(shot.contains("\"mimeType\":\"image/jpeg\""));
    assert!(shot.contains(&base64_encode(&sample_jpeg)));

    // (5) tools/call kvm_screen(ocr) -> 返回识别结果与耗时
    let ocr = post_mcp(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"ocr"}}}"#);
    assert!(ocr.contains("BIOS SETUP UTILITY"));
    assert!(ocr.contains("\"isError\":false"));

    // (6) tools/call kvm_input(mouse) (归一化坐标 0.5, 0.5 -> 16384, 16384)
    let click = post_mcp(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kvm_input","arguments":{"action":"mouse","x_pct":0.5,"y_pct":0.5,"mouse_action":"left"}}}"#);
    assert!(click.contains("16384"));
    assert!(click.contains("\"isError\":false"));

    // (7) tools/call kvm_input(macro) (多步组合宏)
    let mac = post_mcp(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"kvm_input","arguments":{"action":"macro","steps":[{"op":"key","key":"win_r"},{"op":"sleep","ms":5},{"op":"type","text":"ok","delay_ms":0}]}}}"#);
    assert!(mac.contains("共执行 3 步"));
    assert!(mac.contains("\"isError\":false"));

    // (8) REST POST /api/macro 同步验证
    let rest_macro_body = r#"{"steps":[{"op":"key","preset":"enter"},{"op":"release"}]}"#;
    let rest_macro = send_raw_http(
        &addr,
        &format!(
            "POST /api/macro HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rest_macro_body.len(),
            rest_macro_body
        ),
    );
    assert!(rest_macro.contains("\"ok\":true"));

    // (9) tools/call kvm_deck (列出、切换系统与触发 Stream Deck 按钮)
    let deck_list = post_mcp(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"kvm_deck","arguments":{"action":"list"}}}"#);
    assert!(deck_list.contains("spotlight"));
    assert!(deck_list.contains("\"isError\":false"));

    let deck_run = post_mcp(r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"kvm_deck","arguments":{"action":"run","id":"spotlight"}}}"#);
    assert!(deck_run.contains("聚焦搜索"));
    assert!(deck_run.contains("\"isError\":false"));

    let deck_os = post_mcp(r#"{"jsonrpc":"2.0","id":81,"method":"tools/call","params":{"name":"kvm_deck","arguments":{"action":"set_os","os":"linux"}}}"#);
    assert!(deck_os.contains("linux"));
    assert!(deck_os.contains("\"isError\":false"));

    // (9b) tools/call kvm_screen(profile) & kvm_system(diag / audit) & 旧工具名拒绝校验
    let vprof = post_mcp(r#"{"jsonrpc":"2.0","id":82,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"profile","video_profile":"480p"}}}"#);
    assert!(vprof.contains("480p"));
    assert!(vprof.contains("\"isError\":false"));

    let sys_diag = post_mcp(r#"{"jsonrpc":"2.0","id":83,"method":"tools/call","params":{"name":"kvm_system","arguments":{"action":"diag"}}}"#);
    assert!(sys_diag.contains("USB 诊断"));
    assert!(sys_diag.contains("\"isError\":false"));

    let old_rejected = post_mcp(r#"{"jsonrpc":"2.0","id":84,"method":"tools/call","params":{"name":"kvm_status","arguments":{}}}"#);
    assert!(old_rejected.contains("\"isError\":true"));

    // (10) POST /api/mcp/profile 切为 minimal，再 POST /api/mcp/toggle 暂停 MCP 接管
    let prof_body = "profile=minimal";
    let prof_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/mcp/profile HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            prof_body.len(),
            prof_body
        ),
    );
    assert!(prof_resp.contains("\"mcp_profile\":\"minimal\""));
    assert!(prof_resp.contains("\"mcp_tool_count\":3"));

    let disable_body = "enabled=false";
    let disabled = send_raw_http(
        &addr,
        &format!(
            "POST /api/mcp/toggle HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            disable_body.len(),
            disable_body
        ),
    );
    assert!(disabled.contains("\"mcp_enabled\":false"));

    let blocked = post_mcp(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"kvm_system","arguments":{"action":"status"}}}"#);
    assert!(blocked.contains("\"isError\":true"));
    assert!(blocked.contains("手动关闭"));

    // (11) 重新开启 MCP 并校验 GET /api/status 中的 MCP 遥测与档位字段
    let enable_body = "enabled=true";
    let enabled = send_raw_http(
        &addr,
        &format!(
            "POST /api/mcp/toggle HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            enable_body.len(),
            enable_body
        ),
    );
    assert!(enabled.contains("\"mcp_enabled\":true"));

    let status_resp = send_raw_http(
        &addr,
        "GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(status_resp.contains("\"mcp_enabled\":true"));
    assert!(status_resp.contains("\"mcp_profile\":\"minimal\""));
    assert!(status_resp.contains("\"mcp_tool_count\":3"));
    assert!(status_resp.contains("\"mcp_last_tool\":\"kvm_status\""));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_stream_deck_persistence_and_run_api() {
    let tmp_dir = std::env::temp_dir().join("luckfox_kvm_deck_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let deck_path = tmp_dir.join("deck.json");

    let server = Server::http("127.0.0.1:0").expect("bind deck test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.deck_file = deck_path.clone();
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..5 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 1. GET /api/deck 返回默认 8 个按钮
    let initial = send_raw_http(
        &addr,
        "GET /api/deck HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(initial.starts_with("HTTP/1.1 200"));
    assert!(initial.contains("聚焦搜索"));

    // 2. POST /api/deck 保存自定义按钮并落盘
    let custom = r#"[{"id":"hello_btn","title":"问好","subtitle":"输入 hi","color":"green","steps":[{"op":"type","text":"hi","delay_ms":0},{"op":"key","preset":"enter"}]}]"#;
    let saved = send_raw_http(
        &addr,
        &format!(
            "POST /api/deck HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            custom.len(),
            custom
        ),
    );
    assert!(saved.contains("\"ok\":true"));
    assert!(saved.contains("\"count\":1"));
    assert!(deck_path.exists());

    // 3. POST /api/deck/run 执行自定义按钮
    let run_body = "id=hello_btn";
    let ran = send_raw_http(
        &addr,
        &format!(
            "POST /api/deck/run HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            run_body.len(),
            run_body
        ),
    );
    assert!(ran.starts_with("HTTP/1.1 200"));
    assert!(ran.contains("问好"));

    // 4. POST /api/deck 拦截非法空 steps
    let bad = r#"[{"id":"bad","title":"坏按钮","steps":[]}]"#;
    let bad_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/deck HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bad.len(),
            bad
        ),
    );
    assert!(bad_resp.starts_with("HTTP/1.1 400"));

    // 5. POST /api/deck/reset 恢复默认 8 个按钮
    let reset_resp = send_raw_http(
        &addr,
        "POST /api/deck/reset HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(reset_resp.contains("\"count\":8"));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_ai_visual_targeting_ocr_boxes_click_text_and_mouse_move() {
    use luckfox_kvm::ocr::parse_ocr_output;

    // 1. 验证纯 Rust JPEG SOF0 尺寸解析器 (1280x720)
    let fake_1280x720_jpeg = vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, 8-bit
        0x02, 0xD0, // height = 720
        0x05, 0x00, // width = 1280
        0x01, 0x01, 0x11, 0x00, // 1 component
        0xFF, 0xD9, // EOI
    ];
    assert_eq!(
        VideoManager::jpeg_dimensions(&fake_1280x720_jpeg),
        Some((1280, 720))
    );

    // 2. 验证 OCR JSON 坐标框解析与纯文本向后兼容
    let (plain_txt, plain_boxes) = parse_ocr_output("hello\nworld");
    assert_eq!(plain_txt, "hello\nworld");
    assert!(plain_boxes.is_empty());

    let sample_ocr_json = r#"{"text":"系统设置\n确定","boxes":[{"text":"系统设置","x_pct":0.2,"y_pct":0.1,"w_pct":0.12,"h_pct":0.04,"confidence":0.99},{"text":"确定","x_pct":0.8,"y_pct":0.9,"w_pct":0.06,"h_pct":0.03,"confidence":0.98}]}"#;
    let (parsed_txt, parsed_boxes) = parse_ocr_output(sample_ocr_json);
    assert_eq!(parsed_txt, "系统设置\n确定");
    assert_eq!(parsed_boxes.len(), 2);
    assert!((parsed_boxes[1].x_pct - 0.8).abs() < 1e-6);

    // 3. 端到端 MCP 测试：带坐标框的 kvm_ocr、kvm_click_text、kvm_screenshot(include_ocr) 与 kvm_mouse_move(return_screenshot)
    let tmp_dir = std::env::temp_dir().join("luckfox_kvm_targeting_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let mock_ocr = tmp_dir.join("mock_ocr_boxes.sh");
    std::fs::write(
        &mock_ocr,
        format!("#!/bin/sh\nprintf '%s\\n' '{sample_ocr_json}'\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_ocr, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let server = Server::http("127.0.0.1:0").expect("bind targeting test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.ocr_cmd = Some(mock_ocr.display().to_string());
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);
    state
        .video
        .publish_jpeg(fake_1280x720_jpeg.clone())
        .unwrap();

    let srv_state = Arc::clone(&state);
    let worker = thread::spawn(move || {
        for _ in 0..6 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    let post_mcp = |payload: &str| {
        send_raw_http(
            &addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            ),
        )
    };

    // (1) tools/list 包含聚合工具 kvm_screen 与 kvm_input
    let list = post_mcp(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    assert!(list.contains("\"kvm_screen\""));
    assert!(list.contains("\"kvm_input\""));

    // (2) kvm_screen(ocr) 返回 boxes 坐标框数组（位于 MCP text JSON 字符串内部，双引号已转义）
    let ocr_resp = post_mcp(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"ocr"}}}"#);
    assert!(ocr_resp.contains("\\\"boxes\\\""));
    assert!(ocr_resp.contains("0.8000"));
    assert!(ocr_resp.contains("0.9000"));

    // (3) kvm_screen(click_text) 按文字“确定”精确点击 (0.8, 0.9) -> (26214, 29490)
    let click_ok = post_mcp(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"click_text","text":"确定","click_action":"left"}}}"#);
    assert!(click_ok.contains("\"isError\":false"));
    assert!(click_ok.contains("26214"));
    assert!(click_ok.contains("29490"));

    // (4) kvm_screen(click_text) 未命中时，提示屏幕上可见的文字坐标供 AI 纠偏
    let click_miss = post_mcp(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"click_text","text":"不存在按钮"}}}"#);
    assert!(click_miss.contains("\"isError\":true"));
    assert!(click_miss.contains("系统设置"));

    // (5) kvm_screen(screenshot, include_ocr=true) 同帧返回图像 + 1280x720 尺寸 + OCR 坐标列表
    let shot = post_mcp(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"screenshot","include_ocr":true}}}"#);
    assert!(shot.contains("\"type\":\"image\""));
    assert!(shot.contains("1280x720"));
    assert!(shot.contains("[0.800, 0.900] 确定"));

    // (6) kvm_input(mouse, move, return_screenshot=true) 仅移动光标并回传确认截图
    let moved = post_mcp(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"kvm_input","arguments":{"action":"mouse","mouse_action":"move","x_pct":0.25,"y_pct":0.5,"return_screenshot":true}}}"#);
    assert!(moved.contains("\"isError\":false"));
    assert!(moved.contains("\"type\":\"image\""));
    assert!(moved.contains("8192"));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_remote_vision_worker_offload() {
    // 1. 启动一个模拟远端 PaddleOCR/RapidOCR + Pillow 视觉卸载服务
    let vision_srv = Server::http("127.0.0.1:0").expect("bind mock vision worker");
    let vision_addr = vision_srv.server_addr().to_ip().unwrap().to_string();
    let annotated_marker = vec![0xFF, 0xD8, 0xAA, 0xBB, 0xCC, 0xDD, 0xFF, 0xD9];
    let annotated_clone = annotated_marker.clone();

    let vision_thread = thread::spawn(move || {
        for _ in 0..2 {
            if let Ok(mut req) = vision_srv.recv() {
                let url = req.url().to_string();
                let mut req_body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut req_body);
                assert!(req_body.starts_with(&[0xFF, 0xD8]));

                if url.starts_with("/ocr") {
                    let resp_json = r#"{"engine":"paddleocr","text":"确认安装","boxes":[{"text":"确认安装","x_pct":0.6,"y_pct":0.75,"w_pct":0.1,"h_pct":0.04,"confidence":0.99}]}"#;
                    let _ = req.respond(tiny_http::Response::from_string(resp_json));
                } else if url.starts_with("/annotate") {
                    assert!(url.contains("grid=1"));
                    assert!(url.contains("x1=0.2000"));
                    let _ = req.respond(tiny_http::Response::from_data(annotated_clone.clone()));
                }
            }
        }
    });

    // 2. 启动仅配置 --vision-worker（无本地 OCR/标注器）的 KVM 实例，模拟 32MB 小板子卸载视觉计算
    let kvm_srv = Server::http("127.0.0.1:0").expect("bind kvm port");
    let kvm_addr = kvm_srv.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.vision_worker = Some(format!("http://{vision_addr}"));
    let state = AppState::from_config(cfg);
    assert!(state.ocr.is_configured());
    assert!(state.annotator.is_configured());

    let raw_jpeg = vec![0xFF, 0xD8, 0x11, 0x22, 0x33, 0xFF, 0xD9];
    state.video.publish_jpeg(raw_jpeg).unwrap();

    let srv_state = Arc::clone(&state);
    let kvm_thread = thread::spawn(move || {
        for _ in 0..2 {
            if let Ok(req) = kvm_srv.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    let post_mcp = |payload: &str| {
        send_raw_http(
            &kvm_addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            ),
        )
    };

    // (1) kvm_screen(click_text) 自动通过远端 vision_worker/ocr 定位并点击 (0.6, 0.75) -> (19660, 24575)
    let click_resp = post_mcp(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"click_text","text":"确认安装"}}}"#);
    assert!(click_resp.contains("\"isError\":false"));
    assert!(click_resp.contains("19660"));
    assert!(click_resp.contains("24575"));

    // (2) kvm_screen(screenshot, grid=true, crop=[0.2,0.2,0.8,0.8]) 自动转发至远端 vision_worker/annotate 并回传标注后的 JPEG
    let shot_resp = post_mcp(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kvm_screen","arguments":{"action":"screenshot","grid":true,"crop":[0.2,0.2,0.8,0.8]}}}"#);
    assert!(shot_resp.contains("\"isError\":false"));
    assert!(shot_resp.contains(&base64_encode(&annotated_marker)));
    assert!(shot_resp.contains("remote vision worker"));

    kvm_thread.join().unwrap();
    vision_thread.join().unwrap();
}

#[test]
fn test_board_management_settings_backup_logs_and_ota() {
    use luckfox_kvm::board::validate_ota_firmware;

    // 1. 验证 OTA 严格 ELF + ARMv7 架构校验（防误传非板端二进制导致变砖）
    assert!(validate_ota_firmware(b"too short", true).is_err());
    let mut bad_magic = vec![0u8; 40 * 1024];
    bad_magic[0..4].copy_from_slice(b"NOPE");
    assert!(validate_ota_firmware(&bad_magic, true).is_err());

    let mut x86_elf = vec![0u8; 40 * 1024];
    x86_elf[0..4].copy_from_slice(b"\x7FELF");
    x86_elf[4] = 2; // 64-bit
    x86_elf[5] = 1;
    x86_elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    assert!(validate_ota_firmware(&x86_elf, true).is_err());

    let mut arm32_elf = vec![0u8; 40 * 1024];
    arm32_elf[0..4].copy_from_slice(b"\x7FELF");
    arm32_elf[4] = 1; // ELFCLASS32
    arm32_elf[5] = 1; // ELFDATA2LSB
    arm32_elf[18..20].copy_from_slice(&40u16.to_le_bytes()); // EM_ARM
    assert!(validate_ota_firmware(&arm32_elf, true).is_ok());

    // 2. 启动带独立临时 settings/deck/log 的 KVM 实例，端到端验证所有板端管理 API
    let tmp_dir = std::env::temp_dir().join("luckfox_kvm_board_mgmt_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let settings_path = tmp_dir.join("settings.json");
    let deck_path = tmp_dir.join("deck.json");
    let log_path = tmp_dir.join("kvm.log");
    std::fs::write(&log_path, "line1\nline2\n[Board] boot ok\n").unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind board mgmt test port");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.settings_file = settings_path.clone();
    cfg.deck_file = deck_path.clone();
    cfg.log_file = log_path.clone();
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..9 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // (1) GET /api/board/info 返回主机名、内核、存储挂载与配置字段
    let info = send_raw_http(
        &addr,
        "GET /api/board/info HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(info.starts_with("HTTP/1.1 200"));
    assert!(info.contains("\"hostname\""));
    assert!(info.contains("\"storage\""));

    // (2) POST /api/board/settings 在线保存 vision_worker 与开启密码热生效
    let set_body = r#"{"vision_worker":"http://192.168.1.100:9090","auth_user":"admin","auth_password":"secret"}"#;
    let set_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/board/settings HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            set_body.len(),
            set_body
        ),
    );
    assert!(set_resp.contains("\"ok\":true"));
    assert!(set_resp.contains("\"auth_enabled\":true"));
    assert!(settings_path.exists());
    assert_eq!(
        state.ocr.worker_url().as_deref(),
        Some("http://192.168.1.100:9090")
    );

    // (3) 密码热生效后，未携带 Basic Auth 的请求被 401 拦截
    let blocked = send_raw_http(
        &addr,
        "GET /api/board/logs HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(blocked.starts_with("HTTP/1.1 401"));

    // admin:secret -> YWRtaW46c2VjcmV0
    let auth_hdr = "Authorization: Basic YWRtaW46c2VjcmV0\r\n";

    // (4) 带认证读取板端运行日志尾部
    let logs = send_raw_http(
        &addr,
        &format!("GET /api/board/logs?lines=10 HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Connection: close\r\n\r\n"),
    );
    assert!(logs.starts_with("HTTP/1.1 200"));
    assert!(logs.contains("[Board] boot ok"));

    // (5) 导出备份（不含明文密码）
    let backup = send_raw_http(
        &addr,
        &format!("GET /api/board/backup HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Connection: close\r\n\r\n"),
    );
    assert!(backup.starts_with("HTTP/1.1 200"));
    assert!(backup.contains("\"luckfox-kvm-backup\""));
    assert!(!backup.contains("secret"));

    // (6) 导入恢复备份
    let restore_body = r#"{"settings":{"vision_worker":"http://10.0.0.8:9090","auth_user":"admin"},"deck":[{"id":"r1","title":"恢复宏","steps":[{"op":"key","preset":"enter"}]}]}"#;
    let restore = send_raw_http(
        &addr,
        &format!(
            "POST /api/board/restore HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            restore_body.len(),
            restore_body
        ),
    );
    assert!(restore.contains("\"ok\":true"));
    assert!(restore.contains("\"deck_count\":1"));
    assert_eq!(
        state.ocr.worker_url().as_deref(),
        Some("http://10.0.0.8:9090")
    );

    // (7) 软重连 HID 句柄
    let act_body = "action=reconnect_hid";
    let act = send_raw_http(
        &addr,
        &format!(
            "POST /api/board/action HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            act_body.len(),
            act_body
        ),
    );
    assert!(act.starts_with("HTTP/1.1 200"));

    // (8) 模拟模式 OTA 上传合法 ARMv7 ELF 通过校验
    let mut ota_req = format!(
        "POST /api/board/ota HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        arm32_elf.len()
    )
    .into_bytes();
    ota_req.extend_from_slice(&arm32_elf);
    let mut stream = TcpStream::connect(&addr).unwrap();
    stream.write_all(&ota_req).unwrap();
    let mut ota_resp = String::new();
    stream.read_to_string(&mut ota_resp).unwrap();
    assert!(ota_resp.starts_with("HTTP/1.1 200"));
    assert!(ota_resp.contains("\"ok\":true"));

    // (9) 清除密码热恢复免密
    let clear_body = r#"{"clear_password":true}"#;
    let cleared = send_raw_http(
        &addr,
        &format!(
            "POST /api/board/settings HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            clear_body.len(),
            clear_body
        ),
    );
    assert!(cleared.contains("\"auth_enabled\":false"));
    assert!(!state.auth_enabled());

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_modifier_tap_four_step_sequence() {
    let transport = Arc::new(RecordingTransport::new());
    let telemetry = Arc::new(TelemetryLog::new(32));
    let kbd = KeyboardController::new(transport.clone(), telemetry, 5, 5);

    // 修饰键 + 主键应拆分为四段真实键盘时序，防止 macOS/BIOS 丢字或吞修饰键
    kbd.tap(MOD_LGUI, 0x2C, "Cmd+Space").unwrap();
    let reports = transport.kbd_reports.lock().unwrap();
    assert_eq!(reports.len(), 4);
    assert_eq!(reports[0], [MOD_LGUI, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(reports[1], [MOD_LGUI, 0, 0x2C, 0, 0, 0, 0, 0]);
    assert_eq!(reports[2], [MOD_LGUI, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(reports[3], [0; 8]);
}

#[test]
fn test_fat16_pack_and_extract_with_chinese_long_filenames() {
    use luckfox_kvm::share::{extract_fat16_image, pack_fat16_image};

    let tmp_dir = std::env::temp_dir().join(format!("luckfox_fat16_test_{}", std::process::id()));
    let src_dir = tmp_dir.join("src");
    let dst_dir = tmp_dir.join("dst");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&src_dir).unwrap();

    let cn_name = "中文说明文档_2026年测试.txt".to_string();
    let cn_body = "你好 Luckfox KVM！这是通过纯 Rust FAT16 + VFAT 长文件名打包的测试文本。\n".as_bytes();
    let bin_name = "firmware_chunk_data.bin".to_string();
    let bin_body: Vec<u8> = (0..18_000u32).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
    let empty_name = "empty.txt".to_string();

    let p1 = src_dir.join(&cn_name);
    let p2 = src_dir.join(&bin_name);
    let p3 = src_dir.join(&empty_name);
    std::fs::write(&p1, cn_body).unwrap();
    std::fs::write(&p2, &bin_body).unwrap();
    std::fs::write(&p3, b"").unwrap();

    let img_path = tmp_dir.join("luckfox_usbdrive.img");
    let files = vec![
        (cn_name.clone(), p1, cn_body.len() as u64),
        (bin_name.clone(), p2, bin_body.len() as u64),
        (empty_name.clone(), p3, 0u64),
    ];
    let (img_size, packed) = pack_fat16_image(&img_path, &files, 256 * 1024).unwrap();
    assert_eq!(packed, 3);
    assert!(img_size >= 2 * 1024 * 1024);

    // 验证 MBR 与 FAT16 VBR 魔数
    let raw = std::fs::read(&img_path).unwrap();
    assert_eq!(&raw[510..512], &[0x55, 0xAA]);
    let vbr_off = 64 * 512;
    assert_eq!(&raw[vbr_off + 43..vbr_off + 54], b"LUCKFOX_KVM");
    assert_eq!(&raw[vbr_off + 54..vbr_off + 62], b"FAT16   ");
    assert_eq!(&raw[vbr_off + 510..vbr_off + 512], &[0x55, 0xAA]);

    // 反向提取并校验中英文长文件名与每个字节完全一致
    let extracted = extract_fat16_image(&img_path, &dst_dir, 32 * 1024 * 1024).unwrap();
    assert_eq!(extracted, 3);
    assert_eq!(std::fs::read(dst_dir.join(&cn_name)).unwrap(), cn_body);
    assert_eq!(std::fs::read(dst_dir.join(&bin_name)).unwrap(), bin_body);
    assert_eq!(std::fs::read(dst_dir.join(&empty_name)).unwrap(), b"");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_clipboard_share_vault_usbdrive_and_hid_base64_inject() {
    let tmp_dir = std::env::temp_dir().join(format!("luckfox_share_http_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind share test server");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.key_press_ms = 0;
    cfg.key_gap_ms = 0;
    cfg.share_dir = Some(tmp_dir.join("vault"));
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..12 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 1. 存入中文共享剪贴板并读取
    let clip_body = r#"{"text":"你好 KVM 剪贴板 🚀","source":"iphone"}"#;
    let clip_set = send_raw_http(
        &addr,
        &format!(
            "POST /api/clipboard HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            clip_body.len(),
            clip_body
        ),
    );
    assert!(clip_set.starts_with("HTTP/1.1 200"));
    assert!(clip_set.contains("你好 KVM 剪贴板"));

    let clip_get = send_raw_http(
        &addr,
        "GET /api/clipboard HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(clip_get.contains("iphone"));
    assert!(clip_get.contains("你好 KVM 剪贴板"));

    // 2. 纯 USB 键盘 Base64 终端注入（dry_run 验证命令 + 真实 Mock 执行）
    let inj_dry = r#"{"mode":"clipboard","os":"mac","dry_run":true}"#;
    let dry_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/clipboard/inject HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            inj_dry.len(),
            inj_dry
        ),
    );
    assert!(dry_resp.contains("base64 -D | pbcopy"));

    let inj_win = r#"{"mode":"clipboard","os":"win","delay_ms":0}"#;
    let win_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/clipboard/inject HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            inj_win.len(),
            inj_win
        ),
    );
    assert!(win_resp.contains("\"ok\":true"));

    // 3. 上传中文文件名文件 -> 列表 -> 下载核对字节
    let file_payload = b"luckfox kvm file content 123456\n";
    let up_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/share/upload?name=%E6%B5%8B%E8%AF%95.txt HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            file_payload.len(),
            std::str::from_utf8(file_payload).unwrap()
        ),
    );
    assert!(up_resp.contains("\"ok\":true"));
    assert!(up_resp.contains("测试.txt"));

    let list_resp = send_raw_http(
        &addr,
        "GET /api/share/files HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(list_resp.contains("测试.txt"));

    let dl_resp = send_raw_http(
        &addr,
        "GET /api/share/download?name=%E6%B5%8B%E8%AF%95.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(dl_resp.ends_with("luckfox kvm file content 123456\n"));

    // 4. 打包挂载 USB 虚拟 U 盘 -> 弹出并双向回收
    let mount_body = "writable=true";
    let m_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/usbdrive/mount HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mount_body.len(),
            mount_body
        ),
    );
    assert!(m_resp.contains("\"ok\":true"));
    assert!(m_resp.contains("LUCKFOX_KVM"));

    let eject_body = "sync=true";
    let e_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/usbdrive/eject HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            eject_body.len(),
            eject_body
        ),
    );
    assert!(e_resp.contains("\"ok\":true"));
    assert!(e_resp.contains("\"synced\":1"));

    // 5. MCP kvm_share 工具（剪贴板读取 + 中转箱文件列表 + 虚拟 U 盘状态）
    let mcp_body = r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"kvm_share","arguments":{"action":"clip_get"}}}"#;
    let mcp_resp = send_raw_http(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mcp_body.len(),
            mcp_body
        ),
    );
    assert!(mcp_resp.contains("你好 KVM 剪贴板"));

    let mcp_files = r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"kvm_share","arguments":{"action":"files"}}}"#;
    let mcp_files_resp = send_raw_http(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mcp_files.len(),
            mcp_files
        ),
    );
    assert!(mcp_files_resp.contains("测试.txt"));
    assert!(mcp_files_resp.contains("\"isError\":false"));

    let mcp_usb = r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"kvm_share","arguments":{"action":"usb_status"}}}"#;
    let mcp_usb_resp = send_raw_http(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mcp_usb.len(),
            mcp_usb
        ),
    );
    assert!(mcp_usb_resp.contains("gadget_linked"));
    assert!(mcp_usb_resp.contains("\"isError\":false"));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_zero_disk_stream_pipe_relay() {
    let server = Arc::new(Server::http("127.0.0.1:0").expect("bind pipe test server"));
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    let state = AppState::from_config(cfg);

    // 模拟 run_server 并发派生线程处理 POST / GET /api/share/pipe
    let srv_accept = Arc::clone(&server);
    let st_accept = Arc::clone(&state);
    let accept_handle = thread::spawn(move || {
        let mut children = Vec::new();
        for _ in 0..2 {
            if let Ok(req) = srv_accept.recv() {
                let s = Arc::clone(&st_accept);
                children.push(thread::spawn(move || handle_request(&s, req)));
            }
        }
        for c in children {
            c.join().unwrap();
        }
    });

    // 512KB 数据（8 倍于 64KB 块，跨过 256KB 环形缓冲背压测试，0 字节落盘）
    let payload: Vec<u8> = (0..512 * 1024usize)
        .map(|i| ((i.wrapping_mul(17) ^ (i >> 5)) & 0xFF) as u8)
        .collect();
    let expected = payload.clone();
    let sender_addr = addr.clone();

    let sender = thread::spawn(move || {
        let mut s = TcpStream::connect(&sender_addr).unwrap();
        let hdr = format!(
            "POST /api/share/pipe?name=huge_demo.bin&size={}&wait=10 HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len(),
            payload.len()
        );
        s.write_all(hdr.as_bytes()).unwrap();
        s.write_all(&payload).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    });

    // 等待发送端挂起就绪
    thread::sleep(Duration::from_millis(80));
    let raw_dl = send_raw_http_bytes(
        &addr,
        b"GET /api/share/pipe HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    let sep = raw_dl
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let hdr_str = String::from_utf8_lossy(&raw_dl[..sep]);
    assert!(hdr_str.starts_with("HTTP/1.1 200 OK"));
    assert!(hdr_str.contains("huge_demo.bin"));
    assert_eq!(&raw_dl[sep + 4..], expected.as_slice());

    let sender_resp = sender.join().unwrap();
    assert!(sender_resp.contains("\"ok\":true"));
    assert!(sender_resp.contains("\"transferred_bytes\":524288"));

    accept_handle.join().unwrap();
}

#[test]
fn test_multi_os_auto_detect_and_per_os_deck_profiles() {
    use luckfox_kvm::deck::{detect_os_from_ocr_text, parse_ping_ttl, TargetOs};

    // 1. OCR 系统指纹与 ping TTL 解析单元测试
    assert_eq!(detect_os_from_ocr_text("访达  文件  编辑  系统设置"), Some(TargetOs::Mac));
    assert_eq!(detect_os_from_ocr_text("Windows PowerShell  此电脑  回收站"), Some(TargetOs::Win));
    assert_eq!(detect_os_from_ocr_text("Ubuntu 24.04 GNOME Activities"), Some(TargetOs::Linux));
    assert_eq!(parse_ping_ttl("64 bytes from 172.32.0.100: seq=0 ttl=128 time=0.3 ms"), Some(128));
    assert_eq!(parse_ping_ttl("64 bytes from 172.32.0.100: seq=0 ttl=64 time=0.2 ms"), Some(64));

    // 2. HTTP /api/os 与三系统独立 /api/deck 联动测试
    let tmp_dir = std::env::temp_dir().join(format!("luckfox_os_deck_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind os deck test server");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..8 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 切到 Windows -> /api/deck 自动返回 Windows 宏
    let set_win = r#"{"mode":"manual","os":"win"}"#;
    let r_win = send_raw_http(
        &addr,
        &format!(
            "POST /api/os HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            set_win.len(),
            set_win
        ),
    );
    assert!(r_win.contains("\"os\":\"win\""));

    let win_deck = send_raw_http(
        &addr,
        "GET /api/deck HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(win_deck.contains("任务管理器"));
    assert!(win_deck.contains("win_shift_s"));

    // 修改 Windows 方案，不应影响 Linux/macOS 方案
    let custom_win = r#"[{"id":"my_win","title":"自定义Win宏","subtitle":"Win+R","color":"blue","steps":[{"op":"key","preset":"win_r"}]}]"#;
    let saved_win = send_raw_http(
        &addr,
        &format!(
            "POST /api/deck HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            custom_win.len(),
            custom_win
        ),
    );
    assert!(saved_win.contains("\"ok\":true"));

    // 切到 Linux -> /api/deck 自动返回 Linux 宏
    let set_lin = r#"{"mode":"manual","os":"linux"}"#;
    let _ = send_raw_http(
        &addr,
        &format!(
            "POST /api/os HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            set_lin.len(),
            set_lin
        ),
    );
    let lin_deck = send_raw_http(
        &addr,
        "GET /api/deck HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(lin_deck.contains("ctrl_alt_t"));
    assert!(lin_deck.contains("终端复制"));

    // 切回自动模式并投喂本机 macOS 信号 -> 自动切回 macOS 方案
    let set_auto = r#"{"mode":"auto"}"#;
    let _ = send_raw_http(
        &addr,
        &format!(
            "POST /api/os HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            set_auto.len(),
            set_auto
        ),
    );
    let hint_mac = r#"{"hint_os":"mac","source":"adb-local"}"#;
    let _ = send_raw_http(
        &addr,
        &format!(
            "POST /api/os HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            hint_mac.len(),
            hint_mac
        ),
    );
    let mac_deck = send_raw_http(
        &addr,
        "GET /api/deck HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(mac_deck.contains("聚焦搜索"));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_qr_code_svg_versions_and_invariants() {
    use luckfox_kvm::qr::{encode_qr, render_qr_svg};

    // v1 (21x21), v2 (25x25), v6 (41x41 双块 RS 交织)
    let q1 = encode_qr("http://1.1.1.1").unwrap();
    assert_eq!(q1.version, 1);
    assert_eq!(q1.size, 21);
    assert!(q1.get(0, 0) && q1.get(3, 3) && !q1.get(1, 1)); // Finder 校验
    assert!(q1.get(8, q1.size - 8)); // 固定暗模块

    let q2 = encode_qr("http://192.168.1.100:8088").unwrap();
    assert_eq!(q2.version, 2);
    assert_eq!(q2.size, 25);
    assert!(q2.get(18, 18)); // 对齐图形中心

    let long_url = format!("https://kvm.example.com/{}", "a".repeat(95));
    let q6 = encode_qr(&long_url).unwrap();
    assert_eq!(q6.version, 6);
    assert_eq!(q6.size, 41);

    let svg = render_qr_svg("http://192.168.1.100:8088").unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("viewBox=\"0 0 33 33\"")); // 25 + 4*2 quiet zone
    assert!(svg.ends_with("</svg>"));

    assert!(encode_qr("").is_err());
    assert!(encode_qr(&"x".repeat(200)).is_err());
}

#[test]
fn test_auth_rate_limiter_brute_force_429_and_audit_log() {
    let tmp_dir = std::env::temp_dir().join(format!("luckfox_sec_audit_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind security test server");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.auth_user = "admin".to_string();
    cfg.auth_password = Some("secret123".to_string());
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..12 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 1. PWA 图标与 Manifest 即使开启密码也免鉴权可读取
    let manifest = send_raw_http(
        &addr,
        "GET /manifest.webmanifest HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(manifest.starts_with("HTTP/1.1 200"));
    assert!(manifest.contains("\"display\":\"standalone\""));

    // 2. 首次无头请求返回 401（不计入暴破）
    let no_hdr = send_raw_http(
        &addr,
        "GET /api/status HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.5\r\nConnection: close\r\n\r\n",
    );
    assert!(no_hdr.starts_with("HTTP/1.1 401"));

    // 3. 连续 4 次错误密码返回 401，第 5 次触发 429 防暴破封禁
    let bad_auth = format!("Basic {}", base64_encode(b"admin:wrong"));
    for _ in 0..4 {
        let r = send_raw_http(
            &addr,
            &format!(
                "GET /api/status HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.5\r\nAuthorization: {bad_auth}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(r.starts_with("HTTP/1.1 401"));
    }
    let fifth = send_raw_http(
        &addr,
        &format!(
            "GET /api/status HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.5\r\nAuthorization: {bad_auth}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(fifth.starts_with("HTTP/1.1 429"));
    assert!(fifth.contains("Retry-After:"));

    // 4. 被封禁 IP 即使随后换正确密码也仍受 429 保护
    let good_auth = format!("Basic {}", base64_encode(b"admin:secret123"));
    let still_locked = send_raw_http(
        &addr,
        &format!(
            "GET /api/status HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.5\r\nAuthorization: {good_auth}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(still_locked.starts_with("HTTP/1.1 429"));

    // 5. 另一正常管理员 IP 用正确密码通过，并读取 /api/audit 验证防暴破记录在案
    let audit = send_raw_http(
        &addr,
        &format!(
            "GET /api/audit?limit=20 HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 192.168.10.2\r\nAuthorization: {good_auth}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(audit.starts_with("HTTP/1.1 200"));
    assert!(audit.contains("auth_locked"));
    assert!(audit.contains("203.0.113.5"));

    // 6. 顺便验证 QR SVG、USB 诊断、视频画质档位切换
    let qr_resp = send_raw_http(
        &addr,
        &format!(
            "GET /api/qr.svg?text=http%3A%2F%2F192.168.1.100%3A8088 HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 192.168.10.2\r\nAuthorization: {good_auth}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(qr_resp.starts_with("HTTP/1.1 200"));
    assert!(qr_resp.contains("<svg"));

    let diag_resp = send_raw_http(
        &addr,
        &format!(
            "GET /api/board/diag HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 192.168.10.2\r\nAuthorization: {good_auth}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(diag_resp.starts_with("HTTP/1.1 200"));
    assert!(diag_resp.contains("USB 诊断"));

    let vp_body = "profile=1080p";
    let vp_resp = send_raw_http(
        &addr,
        &format!(
            "POST /api/video/profile HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 192.168.10.2\r\nAuthorization: {good_auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            vp_body.len(),
            vp_body
        ),
    );
    assert!(vp_resp.contains("\"profile\":\"1080p\""));
    assert!(vp_resp.contains("\"target_fps\":15"));

    worker.join().unwrap();

    // 7. 验证 mcp_profile / video_profile / lan_url 持久化落盘并在重启后自动恢复
    state.settings.update_mcp_profile("minimal").unwrap();
    state
        .settings
        .update_lan_url(Some("http://192.168.1.100:8088".to_string()))
        .unwrap();
    let mut cfg2 = Config::default();
    cfg2.hid_mode = HidMode::Mock;
    cfg2.deck_file = tmp_dir.join("deck.json");
    cfg2.settings_file = tmp_dir.join("settings.json");
    let reloaded = AppState::from_config(cfg2);
    assert_eq!(reloaded.mcp.profile().as_str(), "minimal");
    assert_eq!(reloaded.video.current_profile().id(), "1080p");
    assert_eq!(
        reloaded.settings.snapshot().lan_url.as_deref(),
        Some("http://192.168.1.100:8088")
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_mouse_stuck_button_watchdog() {
    let transport = Arc::new(RecordingTransport::new());
    let telemetry = Arc::new(TelemetryLog::new(32));
    let mouse = MouseController::new(transport.clone(), telemetry);

    // 模拟左键按下后失去后续释放事件
    mouse.set_button(0x01, true, false).unwrap();
    assert!(!mouse.check_stuck_buttons(Duration::from_secs(10)));
    thread::sleep(Duration::from_millis(25));
    // 超时后看门狗自动发送全 0 释放报文
    assert!(mouse.check_stuck_buttons(Duration::from_millis(15)));
    assert!(!mouse.check_stuck_buttons(Duration::from_millis(15)));
    let reports = transport.rel_mouse_reports.lock().unwrap();
    assert_eq!(reports.last().copied(), Some([0, 0, 0, 0]));
}

#[test]
fn test_v08_audio_ble_provisioning_hogp_and_oled_endpoints() {
    use luckfox_kvm::server::{handle_audio_http_stream_with_limit, handle_audio_ws_stream};

    let tmp_dir = std::env::temp_dir().join(format!("luckfox_v08_hw_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind v08 test server");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    cfg.wpa_conf = tmp_dir.join("wpa_supplicant.conf");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..11 {
            if let Ok(req) = server.recv() {
                let p = req.url().split('?').next().unwrap_or("");
                if p == "/api/audio/stream" {
                    let st2 = Arc::clone(&srv_state);
                    thread::spawn(move || handle_audio_http_stream_with_limit(&st2, req, Some(1)));
                } else if p == "/ws/audio" {
                    let st2 = Arc::clone(&srv_state);
                    thread::spawn(move || handle_audio_ws_stream(&st2, req));
                } else {
                    handle_request(&srv_state, req);
                }
            }
        }
    });

    // 1. 先建立 /api/audio/stream 实时监听，再推送内置测试音（验证 v0.8.1 跳过陈旧缓存仅推实时 PCM）
    let mut stream_sock = std::net::TcpStream::connect(&addr).unwrap();
    stream_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream_sock
        .write_all(b"GET /api/audio/stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    for _ in 0..40 {
        if state.audio.status().active_listeners >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let tone = send_raw_http(
        &addr,
        "POST /api/audio/test-tone HTTP/1.1\r\nHost: localhost\r\nContent-Length: 6\r\nConnection: close\r\n\r\nms=120",
    );
    assert!(tone.contains("\"ok\":true"));

    let mut audio_raw = Vec::new();
    let _ = stream_sock.read_to_end(&mut audio_raw);
    let hdr_end = audio_raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http audio header");
    let hdr_str = String::from_utf8_lossy(&audio_raw[..hdr_end]);
    assert!(hdr_str.contains("audio/L16; rate=48000; channels=2"));
    assert_eq!(audio_raw.len() - (hdr_end + 4), 3840);

    // 2. 验证 RFC 6455 /ws/audio 握手与初始音频元数据文本帧
    let mut ws_sock = std::net::TcpStream::connect(&addr).unwrap();
    ws_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    ws_sock
        .write_all(
            b"GET /ws/audio HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        )
        .unwrap();
    let mut ws_buf = [0u8; 512];
    let n = ws_sock.read(&mut ws_buf).unwrap();
    let ws_head = String::from_utf8_lossy(&ws_buf[..n]);
    assert!(ws_head.starts_with("HTTP/1.1 101 Switching Protocols"));
    assert!(ws_head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
    drop(ws_sock);

    // 3. BLE 广播开关与无网 Wi-Fi 配网写入 wpa_supplicant.conf
    let adv = send_raw_http(
        &addr,
        "POST /api/ble/advertise HTTP/1.1\r\nHost: localhost\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"enabled\":true}",
    );
    assert!(adv.contains("\"advertising\":true"));

    let wifi_body = r#"{"ssid":"Lab5G_AP","psk":"luckfox2026"}"#;
    let prov = send_raw_http(
        &addr,
        &format!(
            "POST /api/ble/wifi-provision HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            wifi_body.len(),
            wifi_body
        ),
    );
    assert!(prov.contains("\"ok\":true"));
    assert!(prov.contains("\"ssid\":\"Lab5G_AP\""));
    let saved_wpa = std::fs::read_to_string(tmp_dir.join("wpa_supplicant.conf")).unwrap();
    assert!(saved_wpa.contains("ssid=\"Lab5G_AP\""));
    assert!(saved_wpa.contains("psk=\"luckfox2026\""));

    // 4. 切换目标主机至 host=4 (BLE HOGP 蓝牙键鼠) 发送键盘按键，再切回 host=0 (有线)
    let sw_ble = send_raw_http(
        &addr,
        "POST /api/rf/host HTTP/1.1\r\nHost: localhost\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"host\":4}",
    );
    assert!(sw_ble.contains("\"host\":4"));

    let ble_key = send_raw_http(
        &addr,
        "POST /api/key HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nConnection: close\r\n\r\nenter",
    );
    assert!(ble_key.starts_with("HTTP/1.1 200"));
    assert!(state.ble.status().reports_sent >= 2);

    // 5. 验证 J3 OLED 状态与 128x64 SVG 预览实时反映 BLE-HID 主机
    let oled_st = send_raw_http(
        &addr,
        "GET /api/oled/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(oled_st.contains("\"host\":\"BLE-HID\""));

    let oled_svg = send_raw_http(
        &addr,
        "GET /api/oled/preview.svg HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(oled_svg.contains("image/svg+xml"));
    assert!(oled_svg.contains("<svg"));

    // 6. 切回有线 host=0，确认 /api/status 暴露音频/BLE/OLED 全量字段
    let sw_wired = send_raw_http(
        &addr,
        "POST /api/rf/host HTTP/1.1\r\nHost: localhost\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"host\":0}",
    );
    assert!(sw_wired.contains("\"host\":0"));

    let st_resp = send_raw_http(
        &addr,
        "GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(st_resp.contains("\"audio_rate\":48000"));
    assert!(st_resp.contains("\"ble_advertising\":true"));
    assert!(st_resp.contains("\"oled_ready\":"));
    assert!(st_resp.contains("\"mdns_host\":\"luckfox-kvm.local\""));
    assert!(st_resp.contains("\"mdns_url\":\"http://luckfox-kvm.local:8080\""));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_v081_csrf_origin_guard_and_readonly_locks_all_hw_endpoints() {
    let tmp_dir = std::env::temp_dir().join(format!("luckfox_v081_sec_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let server = Server::http("127.0.0.1:0").expect("bind v081 sec test server");
    let addr = server.server_addr().to_ip().unwrap().to_string();

    let mut cfg = Config::default();
    cfg.hid_mode = HidMode::Mock;
    cfg.deck_file = tmp_dir.join("deck.json");
    cfg.settings_file = tmp_dir.join("settings.json");
    cfg.wpa_conf = tmp_dir.join("wpa_supplicant.conf");
    let state = AppState::from_config(cfg);
    let srv_state = Arc::clone(&state);

    let worker = thread::spawn(move || {
        for _ in 0..8 {
            if let Ok(req) = server.recv() {
                handle_request(&srv_state, req);
            }
        }
    });

    // 1. Cross-origin POST must be rejected with 403 CSRF
    let csrf_bad = send_raw_http(
        &addr,
        &format!(
            "POST /api/audio/test-tone HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://evil.attacker\r\nContent-Length: 6\r\nConnection: close\r\n\r\nms=120"
        ),
    );
    assert!(
        csrf_bad.starts_with("HTTP/1.1 403"),
        "expected 403 for cross-origin POST, got: {csrf_bad}"
    );

    // 2. Same-origin POST succeeds
    let csrf_ok = send_raw_http(
        &addr,
        &format!(
            "POST /api/audio/test-tone HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Length: 6\r\nConnection: close\r\n\r\nms=120"
        ),
    );
    assert!(
        csrf_ok.starts_with("HTTP/1.1 200"),
        "expected 200 for same-origin POST, got: {csrf_ok}"
    );

    // 3. Enable software read-only lock and verify hardware control endpoints return 423
    let ro_on = send_raw_http(
        &addr,
        &format!(
            "POST /api/readonly HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 8\r\nConnection: close\r\n\r\nlocked=1"
        ),
    );
    assert!(ro_on.starts_with("HTTP/1.1 200"));
    state.ble.set_read_only_locked(true);

    let ro_rf = send_raw_http(
        &addr,
        &format!(
            "POST /api/rf/host HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{{\"host\":1}}"
        ),
    );
    assert!(
        ro_rf.starts_with("HTTP/1.1 403") && ro_rf.contains("只读保护"),
        "rf/host under RO: {ro_rf}"
    );

    let ro_ble = send_raw_http(
        &addr,
        &format!(
            "POST /api/ble/advertise HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{{\"enabled\":true}}"
        ),
    );
    assert!(
        ro_ble.starts_with("HTTP/1.1 403") && ro_ble.contains("只读保护"),
        "ble/advertise under RO: {ro_ble}"
    );

    let ro_aud = send_raw_http(
        &addr,
        &format!(
            "POST /api/audio/toggle HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{{\"enabled\":false}}"
        ),
    );
    assert!(
        ro_aud.starts_with("HTTP/1.1 403") && ro_aud.contains("只读保护"),
        "audio/toggle under RO: {ro_aud}"
    );

    let ro_tone = send_raw_http(
        &addr,
        &format!(
            "POST /api/audio/test-tone HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 6\r\nConnection: close\r\n\r\nms=120"
        ),
    );
    assert!(
        ro_tone.starts_with("HTTP/1.1 403") && ro_tone.contains("只读保护"),
        "audio/test-tone under RO: {ro_tone}"
    );

    // 4. BLE GATT 0xFFF1 write under read-only lock must return ATT Error Response (0x01)
    let mut wr_wifi = vec![0x12u8]; // ATT_OP_WRITE_REQ
    wr_wifi.extend_from_slice(&0x0042u16.to_le_bytes()); // HANDLE_WIFI_CFG_VAL
    wr_wifi.extend_from_slice(br#"{"ssid":"RogueAP","psk":"12345678"}"#);
    let rsp = state.ble.handle_att_pdu_bytes(&wr_wifi).expect("att error rsp");
    assert_eq!(rsp[0], 0x01, "expected ATT_OP_ERROR_RSP under RO lock");
    assert!(
        !tmp_dir.join("wpa_supplicant.conf").exists(),
        "wpa_supplicant.conf must not be written under RO lock"
    );

    // 5. Unlock RO and confirm /api/rf/host succeeds again
    let ro_off = send_raw_http(
        &addr,
        &format!(
            "POST /api/readonly HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 8\r\nConnection: close\r\n\r\nlocked=0"
        ),
    );
    assert!(ro_off.starts_with("HTTP/1.1 200"));

    worker.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn atx_requires_existing_gpio_and_releases_busy_after_failure() {
    use luckfox_kvm::system::{AtxAction, AtxController};
    let dir = std::env::temp_dir().join(format!("luckfox_atx_{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let pin = dir.join("value");
    let controller = AtxController::new(Some(pin.clone()), Some(dir.clone()));
    assert!(controller.trigger(AtxAction::PowerShort).is_err());
    assert!(!pin.exists());
    assert!(controller.trigger(AtxAction::ResetShort).is_err());
    assert!(!controller.is_busy());
    std::fs::write(&pin, "0").unwrap();
    controller.trigger(AtxAction::PowerShort).unwrap();
    assert_eq!(std::fs::read_to_string(&pin).unwrap(), "0");
    assert!(!controller.is_busy());
    std::fs::remove_file(pin).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
