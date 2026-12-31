use std::process;

use luckfox_kvm::config::{Config, HidMode};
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
    let (kbd_status, rel_mouse_status, abs_mouse_status) =
        if state.config.hid_mode == HidMode::Dual {
            let tag = format!(
                "双模自动切换 (UART {} @ {}bps + SPI {} + SW3={})",
                state.config.uart_dev.display(),
                state.config.uart_baud,
                state.config.spi_dev.display(),
                state
                    .config
                    .switch_adc_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "未开启".to_string())
            );
            (tag.clone(), tag.clone(), tag)
        } else if state.config.hid_mode == HidMode::Mock {
            let tag = "本地模拟".to_string();
            (tag.clone(), tag.clone(), tag)
        } else if state.config.hid_mode == HidMode::Wireless24g {
            let tag = format!("2.4G SPI 设备 {}", state.config.spi_dev.display());
            (tag.clone(), tag.clone(), tag)
        } else if state.config.hid_mode == HidMode::Ble {
            let tag = format!(
                "BLE 蓝牙 HOGP 键鼠 ({} / {})",
                state.config.ble_name, state.config.ble_hci
            );
            (tag.clone(), tag.clone(), tag)
        } else if state.config.hid_mode == HidMode::Ch9329 {
            let tag = if state.transport.keyboard_ready() {
                format!(
                    "CH9329 串口就绪 ({} @ {} bps)",
                    state.config.uart_dev.display(),
                    state.config.uart_baud
                )
            } else {
                format!(
                    "设备未就绪 ({})",
                    state.config.uart_dev.display()
                )
            };
            (tag.clone(), tag.clone(), tag)
        } else {
            let kbd = if state.transport.keyboard_ready() {
                format!("硬件就绪 ({})", state.config.hid_keyboard_dev.display())
            } else {
                format!(
                    "设备未就绪 ({})",
                    state.config.hid_keyboard_dev.display()
                )
            };
            let rel = if state.transport.rel_mouse_ready() {
                format!("硬件就绪 ({})", state.config.hid_rel_mouse_dev.display())
            } else {
                format!(
                    "设备未就绪 ({})",
                    state.config.hid_rel_mouse_dev.display()
                )
            };
            let abs = if state.transport.abs_mouse_ready() {
                format!("硬件就绪 ({})", state.config.hid_abs_mouse_dev.display())
            } else {
                format!(
                    "设备未就绪 ({})",
                    state.config.hid_abs_mouse_dev.display()
                )
            };
            (kbd, rel, abs)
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
    println!("  mDNS 发现  : {} (UDP 224.0.0.251:5353)", state.mdns.url());
    println!("  MCP 端点   : http://{}/mcp (Streamable HTTP JSON-RPC 2.0)", state.config.bind_addr);
    println!("  访问鉴权   : {auth_status}");
    println!("  OCR 引擎   : {}", state.ocr.engine_name());
    println!("  HID 后端   : {} (O_NONBLOCK 防阻塞)", state.transport.backend_name());
    println!("  虚拟键盘   : {kbd_status}");
    println!("  相对鼠标   : {rel_mouse_status}");
    println!("  绝对鼠标   : {abs_mouse_status}");
    println!("  视频采集   : {video_status}");
    println!(
        "  HDMI 音频  : {} ({}Hz {}ch | /api/audio/stream & /ws/audio)",
        state.audio.status().device_name,
        state.audio.sample_rate(),
        state.audio.channels()
    );
    println!(
        "  BLE 蓝牙   : {} ({} | 配网 0xFFF0 + HOGP 键鼠 0x1812)",
        state.config.ble_name, state.config.ble_hci
    );
    println!(
        "  OLED 状态屏: {} @ 0x{:02X} ({})",
        state.config.oled_i2c_dev.display(),
        state.config.oled_addr,
        if state.oled.device_present() {
            "I2C 总线已就绪"
        } else {
            "等待 I2C3 开启 / 网页 SVG 预览可用"
        }
    );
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
