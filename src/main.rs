use std::process;

use luckfox_kvm::config::Config;
use luckfox_kvm::server::{run_server, AppState};

fn main() {
    let config = match Config::from_args() {
        Ok(cfg) => cfg,
        Err(msg) => {
            println!("{msg}");
            if msg.starts_with("Luckfox Pico Mini B") || msg.starts_with("luckfox-kvm v") {
                process::exit(0);
            } else {
                process::exit(2);
            }
        }
    };

    let state = AppState::from_config(config);
    let kbd_status = if state.transport.keyboard_ready() {
        format!("硬件就绪 ({})", state.config.hid_keyboard_dev.display())
    } else {
        format!(
            "本地模拟 ({} 不存在)",
            state.config.hid_keyboard_dev.display()
        )
    };
    let rel_mouse_status = if state.transport.rel_mouse_ready() {
        format!("硬件就绪 ({})", state.config.hid_rel_mouse_dev.display())
    } else {
        format!(
            "本地模拟 ({} 不存在)",
            state.config.hid_rel_mouse_dev.display()
        )
    };
    let abs_mouse_status = if state.transport.abs_mouse_ready() {
        format!("硬件就绪 ({})", state.config.hid_abs_mouse_dev.display())
    } else {
        format!(
            "本地模拟 ({} 不存在)",
            state.config.hid_abs_mouse_dev.display()
        )
    };
    let video_status = if let Some(ref pipe) = state.config.video_pipe {
        format!("MJPEG 管道模式 ({})", pipe.display())
    } else if state.video.is_present() {
        format!("检测到采集设备 ({})", state.config.video_dev.display())
    } else {
        format!(
            "阶段一占位 ({} 未接入)",
            state.config.video_dev.display()
        )
    };
    let auth_status = if state.auth_enabled() {
        format!(
            "已启用 Basic Auth (用户: {})",
            state.settings.snapshot().auth_user
        )
    } else {
        "未开启（接入局域网 WiFi 时建议在板端管理开启密码）".to_string()
    };

    println!("================================================");
    println!("  Luckfox Pico Mini B IP KVM v{} (Rust)", env!("CARGO_PKG_VERSION"));
    println!("================================================");
    println!("  Web 控制台 : http://{}", state.config.bind_addr);
    println!("  MCP 端点   : http://{}/mcp (Streamable HTTP JSON-RPC 2.0)", state.config.bind_addr);
    println!("  访问鉴权   : {auth_status}");
    println!("  OCR 引擎   : {}", state.ocr.engine_name());
    println!("  HID 后端   : {} (O_NONBLOCK 防阻塞)", state.transport.backend_name());
    println!("  虚拟键盘   : {kbd_status}");
    println!("  相对鼠标   : {rel_mouse_status}");
    println!("  绝对鼠标   : {abs_mouse_status}");
    println!("  视频采集   : {video_status}");
    println!("  ISO 目录   : {}", state.config.iso_dir.display());
    println!(
        "  防卡键保护 : {} 秒自动释放",
        state.config.stuck_key_timeout_secs
    );
    println!("================================================");

    if let Err(err) = run_server(state) {
        eprintln!("服务启动失败: {err}");
        process::exit(1);
    }
}
