use std::env;
use std::path::PathBuf;

/// 传输模式：阶段一使用板载 USB Gadget，阶段二/三可切换至 SI24R1 2.4G 无线
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidMode {
    UsbGadget,
    Wireless24g,
    Mock,
}

impl HidMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            HidMode::UsbGadget => "usb-gadget",
            HidMode::Wireless24g => "wireless-2.4g",
            HidMode::Mock => "mock",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub auth_user: String,
    pub auth_password: Option<String>,
    pub hid_keyboard_dev: PathBuf,
    pub hid_rel_mouse_dev: PathBuf,
    pub hid_abs_mouse_dev: PathBuf,
    pub video_dev: PathBuf,
    pub video_pipe: Option<PathBuf>,
    pub spi_dev: PathBuf,
    pub ro_gpio_path: Option<PathBuf>,
    pub ro_active_low: bool,
    pub atx_pwr_gpio: Option<PathBuf>,
    pub atx_rst_gpio: Option<PathBuf>,
    pub iso_dir: PathBuf,
    pub mass_storage_lun: PathBuf,
    pub deck_file: PathBuf,
    pub settings_file: PathBuf,
    pub log_file: PathBuf,
    pub share_dir: Option<PathBuf>,
    pub ocr_cmd: Option<String>,
    pub annotate_cmd: Option<String>,
    pub vision_worker: Option<String>,
    pub hid_mode: HidMode,
    pub key_press_ms: u64,
    pub key_gap_ms: u64,
    pub stuck_key_timeout_secs: u64,
    pub max_stream_clients: usize,
    pub max_telemetry_events: usize,
}

impl Default for Config {
    fn default() -> Self {
        let env_password = env::var("LUCKFOX_KVM_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty());
        let env_vision_worker = env::var("LUCKFOX_VISION_WORKER")
            .ok()
            .filter(|s| !s.is_empty());
        Self {
            bind_addr: "0.0.0.0:8080".to_string(),
            auth_user: "admin".to_string(),
            auth_password: env_password,
            hid_keyboard_dev: PathBuf::from("/dev/hidg0"),
            hid_rel_mouse_dev: PathBuf::from("/dev/hidg1"),
            hid_abs_mouse_dev: PathBuf::from("/dev/hidg2"),
            video_dev: PathBuf::from("/dev/video0"),
            video_pipe: None,
            spi_dev: PathBuf::from("/dev/spidev0.0"),
            ro_gpio_path: None,
            ro_active_low: true,
            atx_pwr_gpio: None,
            atx_rst_gpio: None,
            iso_dir: PathBuf::from("/userdata/isos"),
            mass_storage_lun: PathBuf::from(
                "/sys/kernel/config/usb_gadget/rockchip/functions/mass_storage.0/lun.0/file",
            ),
            deck_file: if PathBuf::from("/userdata/kvm").is_dir() {
                PathBuf::from("/userdata/kvm/deck.json")
            } else {
                PathBuf::from("deck.json")
            },
            settings_file: if PathBuf::from("/userdata/kvm").is_dir() {
                PathBuf::from("/userdata/kvm/settings.json")
            } else {
                PathBuf::from("settings.json")
            },
            log_file: PathBuf::from("/tmp/luckfox-kvm.log"),
            share_dir: None,
            ocr_cmd: None,
            annotate_cmd: None,
            vision_worker: env_vision_worker,
            hid_mode: HidMode::UsbGadget,
            key_press_ms: 28,
            key_gap_ms: 28,
            stuck_key_timeout_secs: 10,
            max_stream_clients: 3,
            max_telemetry_events: 80,
        }
    }
}

impl Config {
    pub fn from_args() -> Result<Self, String> {
        let mut cfg = Self::default();
        let mut args = env::args().skip(1);

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => {
                    return Err(Self::usage());
                }
                "-V" | "--version" => {
                    return Err(format!("luckfox-kvm v{} (Rust)", env!("CARGO_PKG_VERSION")));
                }
                "-b" | "--bind" => {
                    cfg.bind_addr = args
                        .next()
                        .ok_or_else(|| "参数 --bind 缺少监听地址 (例如 0.0.0.0:8080)".to_string())?;
                }
                "--user" => {
                    cfg.auth_user = args
                        .next()
                        .ok_or_else(|| "参数 --user 缺少用户名".to_string())?;
                }
                "--password" => {
                    let pass = args
                        .next()
                        .ok_or_else(|| "参数 --password 缺少密码".to_string())?;
                    cfg.auth_password = if pass.is_empty() { None } else { Some(pass) };
                }
                "--kbd" => {
                    cfg.hid_keyboard_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --kbd 缺少设备路径".to_string())?,
                    );
                }
                "--mouse" | "--rel-mouse" => {
                    cfg.hid_rel_mouse_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --mouse 缺少设备路径".to_string())?,
                    );
                }
                "--abs-mouse" => {
                    cfg.hid_abs_mouse_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --abs-mouse 缺少设备路径".to_string())?,
                    );
                }
                "--video" => {
                    cfg.video_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --video 缺少设备路径".to_string())?,
                    );
                }
                "--video-pipe" => {
                    cfg.video_pipe = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --video-pipe 缺少 FIFO/管道路径".to_string())?,
                    ));
                }
                "--spi" => {
                    cfg.spi_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --spi 缺少设备路径".to_string())?,
                    );
                }
                "--ro-gpio" => {
                    cfg.ro_gpio_path = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --ro-gpio 缺少 GPIO value 路径".to_string())?,
                    ));
                }
                "--ro-active-high" => {
                    cfg.ro_active_low = false;
                }
                "--atx-pwr-gpio" => {
                    cfg.atx_pwr_gpio = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --atx-pwr-gpio 缺少 GPIO value 路径".to_string())?,
                    ));
                }
                "--atx-rst-gpio" => {
                    cfg.atx_rst_gpio = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --atx-rst-gpio 缺少 GPIO value 路径".to_string())?,
                    ));
                }
                "--iso-dir" => {
                    cfg.iso_dir = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --iso-dir 缺少 ISO 目录路径".to_string())?,
                    );
                }
                "--mass-lun" => {
                    cfg.mass_storage_lun = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --mass-lun 缺少 ConfigFS lun file 路径".to_string())?,
                    );
                }
                "--deck-file" => {
                    cfg.deck_file = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --deck-file 缺少宏面板 JSON 文件路径".to_string())?,
                    );
                }
                "--settings-file" => {
                    cfg.settings_file = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --settings-file 缺少板端配置文件路径".to_string())?,
                    );
                }
                "--log-file" => {
                    cfg.log_file = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --log-file 缺少日志文件路径".to_string())?,
                    );
                }
                "--ocr-cmd" => {
                    cfg.ocr_cmd = Some(
                        args.next()
                            .ok_or_else(|| "参数 --ocr-cmd 缺少 OCR 可执行命令路径".to_string())?,
                    );
                }
                "--annotate-cmd" => {
                    cfg.annotate_cmd = Some(
                        args.next()
                            .ok_or_else(|| "参数 --annotate-cmd 缺少截图网格/裁剪脚本路径".to_string())?,
                    );
                }
                "--vision-worker" => {
                    let url = args
                        .next()
                        .ok_or_else(|| "参数 --vision-worker 缺少服务地址 (如 http://192.168.1.100:9090)".to_string())?;
                    cfg.vision_worker = if url.is_empty() { None } else { Some(url) };
                }
                "--mode" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --mode 缺少模式值 (usb|wireless|mock)".to_string())?;
                    cfg.hid_mode = match val.as_str() {
                        "usb" | "usb-gadget" => HidMode::UsbGadget,
                        "wireless" | "2.4g" | "si24r1" => HidMode::Wireless24g,
                        "mock" | "sim" => HidMode::Mock,
                        other => {
                            return Err(format!("未知模式 '{other}'，可选: usb, wireless, mock"))
                        }
                    };
                }
                "--mock" => {
                    cfg.hid_mode = HidMode::Mock;
                }
                "--key-ms" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --key-ms 缺少毫秒数".to_string())?;
                    cfg.key_press_ms = val
                        .parse::<u64>()
                        .map_err(|_| format!("无效毫秒数: {val}"))?;
                }
                "--stuck-timeout" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --stuck-timeout 缺少秒数".to_string())?;
                    cfg.stuck_key_timeout_secs = val
                        .parse::<u64>()
                        .map_err(|_| format!("无效秒数: {val}"))?;
                }
                other => {
                    return Err(format!("未知参数: {other}\n\n{}", Self::usage()));
                }
            }
        }

        Ok(cfg)
    }

    pub fn usage() -> String {
        let header = format!(
            "Luckfox Pico Mini B IP KVM v{} (Pure Rust)",
            env!("CARGO_PKG_VERSION")
        );
        [
            header.as_str(),
            "",
            "用法: luckfox-kvm [选项]",
            "",
            "基础选项:",
            "  -b, --bind <ADDR>         HTTP 监听地址 (默认: 0.0.0.0:8080)",
            "      --user <NAME>         Basic Auth 用户名 (默认: admin)",
            "      --password <PASS>     开启 Web 登录密码 (亦可用环境变量 LUCKFOX_KVM_PASSWORD)",
            "      --mode <MODE>         HID 传输模式: usb | wireless | mock (默认: usb)",
            "      --mock                强制启用本地模拟模式 (等价于 --mode mock)",
            "",
            "硬件设备路径:",
            "      --kbd <PATH>          USB HID 键盘设备 (默认: /dev/hidg0)",
            "      --mouse <PATH>        USB HID 相对鼠标 (默认: /dev/hidg1)",
            "      --abs-mouse <PATH>    USB HID 绝对鼠标 (默认: /dev/hidg2)",
            "      --video <PATH>        MS2109 V4L2 设备 (默认: /dev/video0)",
            "      --video-pipe <PATH>   MJPEG 命名管道路径 (对接 ffmpeg/v4l2-ctl/RKMPI)",
            "      --spi <PATH>          SI24R1 2.4G SPI 设备 (默认: /dev/spidev0.0)",
            "      --ro-gpio <PATH>      硬件只读开关 GPIO value 文件 (默认低电平有效)",
            "      --ro-active-high      设置硬件只读开关为高电平有效",
            "      --atx-pwr-gpio <PATH> ATX 电源光耦 GPIO value 文件",
            "      --atx-rst-gpio <PATH> ATX 重启光耦 GPIO value 文件",
            "      --iso-dir <DIR>       TF 卡 ISO 镜像目录 (默认: /mnt/sdcard/isos)",
            "      --mass-lun <PATH>     ConfigFS mass_storage lun.0/file 路径",
            "      --ocr-cmd <CMD>       本地极速 OCR 脚本/命令 (如 ./scripts/ocr_macos_vision.sh)",
            "      --annotate-cmd <CMD>  截图坐标网格与局部裁剪脚本 (如 ./scripts/annotate_macos.sh)",
            "      --vision-worker <URL> 远端视觉卸载服务 (Win/Linux/Mac 运行 scripts/vision_worker.py)",
            "",
            "输入调优:",
            "      --key-ms <MS>         默认按键按下时长毫秒 (默认: 28)",
            "      --stuck-timeout <S>   防卡键看门狗自动释放秒数 (默认: 10，0 关闭)",
            "  -V, --version             显示固件版本号",
            "  -h, --help                显示帮助信息",
        ]
        .join("\n")
    }
}
