use std::env;
use std::path::PathBuf;

/// 传输模式：支持板载 USB Gadget、CH9329 串口键鼠、SI24R1 2.4G 无线、v3.3 硬件 4 档双模、BLE 蓝牙键鼠与本地模拟
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidMode {
    UsbGadget,
    Ch9329,
    Wireless24g,
    Dual,
    Ble,
    Mock,
}

impl HidMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            HidMode::UsbGadget => "usb-gadget",
            HidMode::Ch9329 => "ch9329",
            HidMode::Wireless24g => "wireless-2.4g",
            HidMode::Dual => "dual",
            HidMode::Ble => "ble",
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
    pub audio_dev: Option<PathBuf>,
    pub audio_cmd: Option<String>,
    pub audio_rate: u32,
    pub audio_channels: u16,
    pub ble_name: String,
    pub ble_hci: String,
    pub wifi_iface: String,
    pub wpa_conf: PathBuf,
    pub oled_i2c_dev: PathBuf,
    pub oled_addr: u16,
    pub mdns_host: String,
    pub uart_dev: PathBuf,
    pub uart_baud: u32,
    pub spi_dev: PathBuf,
    pub switch_adc_path: Option<PathBuf>,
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
            audio_dev: None,
            audio_cmd: None,
            audio_rate: 48_000,
            audio_channels: 2,
            ble_name: "Luckfox-KVM".to_string(),
            ble_hci: "hci0".to_string(),
            wifi_iface: "wlan0".to_string(),
            wpa_conf: if PathBuf::from("/etc").is_dir() && PathBuf::from("/userdata").is_dir() {
                PathBuf::from("/etc/wpa_supplicant.conf")
            } else {
                std::env::temp_dir().join("luckfox_kvm_wpa_supplicant.conf")
            },
            oled_i2c_dev: PathBuf::from("/dev/i2c-3"),
            oled_addr: 0x3C,
            mdns_host: "luckfox-kvm".to_string(),
            uart_dev: PathBuf::from("/dev/ttyS4"),
            uart_baud: 9600,
            spi_dev: PathBuf::from("/dev/spidev0.0"),
            switch_adc_path: None,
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
                "--audio" => {
                    cfg.audio_dev = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --audio 缺少 ALSA PCM 录音设备路径 (如 /dev/snd/pcmC1D0c)".to_string())?,
                    ));
                }
                "--audio-cmd" => {
                    cfg.audio_cmd = Some(
                        args.next()
                            .ok_or_else(|| "参数 --audio-cmd 缺少原始 S16LE PCM 采音命令".to_string())?,
                    );
                }
                "--audio-rate" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --audio-rate 缺少采样率 (如 48000)".to_string())?;
                    cfg.audio_rate = val
                        .parse::<u32>()
                        .map_err(|_| format!("无效音频采样率: {val}"))?
                        .clamp(8_000, 96_000);
                }
                "--audio-channels" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --audio-channels 缺少声道数 (1 或 2)".to_string())?;
                    cfg.audio_channels = val
                        .parse::<u16>()
                        .map_err(|_| format!("无效声道数: {val}"))?
                        .clamp(1, 2);
                }
                "--ble-name" => {
                    cfg.ble_name = args
                        .next()
                        .ok_or_else(|| "参数 --ble-name 缺少蓝牙广播名称".to_string())?;
                }
                "--ble-hci" => {
                    cfg.ble_hci = args
                        .next()
                        .ok_or_else(|| "参数 --ble-hci 缺少蓝牙适配器名 (如 hci0)".to_string())?;
                }
                "--wifi-iface" => {
                    cfg.wifi_iface = args
                        .next()
                        .ok_or_else(|| "参数 --wifi-iface 缺少无线网卡名 (如 wlan0)".to_string())?;
                }
                "--wpa-conf" => {
                    cfg.wpa_conf = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --wpa-conf 缺少 wpa_supplicant.conf 路径".to_string())?,
                    );
                }
                "--oled-i2c" => {
                    cfg.oled_i2c_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --oled-i2c 缺少 I2C 设备路径 (如 /dev/i2c-3)".to_string())?,
                    );
                }
                "--oled-addr" => {
                    let raw = args
                        .next()
                        .ok_or_else(|| "参数 --oled-addr 缺少 I2C 地址 (如 0x3C)".to_string())?;
                    let hex = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X"));
                    cfg.oled_addr = match hex {
                        Some(h) => u16::from_str_radix(h, 16)
                            .map_err(|_| format!("无效 I2C 十六进制地址: {raw}"))?,
                        None => raw
                            .trim()
                            .parse::<u16>()
                            .map_err(|_| format!("无效 I2C 地址: {raw}"))?,
                    };
                }
                "--mdns-host" => {
                    cfg.mdns_host = args
                        .next()
                        .ok_or_else(|| "参数 --mdns-host 缺少局域网主机名 (如 luckfox-kvm)".to_string())?;
                }
                "--uart" => {
                    cfg.uart_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --uart 缺少串口设备路径 (例如 /dev/ttyS4)".to_string())?,
                    );
                }
                "--baud" => {
                    let val = args
                        .next()
                        .ok_or_else(|| "参数 --baud 缺少波特率 (如 9600 或 115200)".to_string())?;
                    let baud = val
                        .parse::<u32>()
                        .map_err(|_| format!("无效波特率: {val}"))?;
                    if !(1200..=1_000_000).contains(&baud) {
                        return Err(format!("波特率超出合理范围 (1200..=1000000): {baud}"));
                    }
                    cfg.uart_baud = baud;
                }
                "--spi" => {
                    cfg.spi_dev = PathBuf::from(
                        args.next()
                            .ok_or_else(|| "参数 --spi 缺少设备路径".to_string())?,
                    );
                }
                "--switch-adc" => {
                    cfg.switch_adc_path = Some(PathBuf::from(
                        args.next().ok_or_else(|| {
                            "参数 --switch-adc 缺少 IIO ADC raw 路径 (如 /sys/bus/iio/devices/iio:device0/in_voltage1_raw)".to_string()
                        })?,
                    ));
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
                        .ok_or_else(|| "参数 --mode 缺少模式值 (usb|ch9329|wireless|dual|ble|mock)".to_string())?;
                    cfg.hid_mode = match val.as_str() {
                        "usb" | "usb-gadget" => HidMode::UsbGadget,
                        "ch9329" | "uart" | "serial" => HidMode::Ch9329,
                        "wireless" | "2.4g" | "si24r1" => HidMode::Wireless24g,
                        "dual" | "hw-switch" | "v3" => HidMode::Dual,
                        "ble" | "bluetooth" | "hogp" => HidMode::Ble,
                        "mock" | "sim" => HidMode::Mock,
                        other => {
                            return Err(format!(
                                "未知模式 '{other}'，可选: usb, ch9329, wireless, dual, ble, mock"
                            ))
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
            "      --mode <MODE>         HID 传输模式: usb | ch9329 | wireless | dual | ble | mock (默认: usb)",
            "      --mock                强制启用本地模拟模式 (等价于 --mode mock)",
            "",
            "硬件设备路径:",
            "      --kbd <PATH>          USB HID 键盘设备 (默认: /dev/hidg0)",
            "      --mouse <PATH>        USB HID 相对鼠标 (默认: /dev/hidg1)",
            "      --abs-mouse <PATH>    USB HID 绝对鼠标 (默认: /dev/hidg2)",
            "      --uart <PATH>         CH9329 UART 串口设备 (默认: /dev/ttyS4)",
            "      --baud <RATE>         CH9329 串口波特率 (默认: 9600，支持 115200)",
            "      --video <PATH>        MS2109/MS2130 V4L2 设备 (默认: /dev/video0)",
            "      --video-pipe <PATH>   MJPEG 命名管道路径 (对接 ffmpeg/v4l2-ctl/RKMPI)",
            "      --audio <PATH>        HDMI USB UAC 录音设备 (默认自动探测 MS2109/MS2130)",
            "      --audio-cmd <CMD>     自定义 S16LE PCM 采音命令",
            "      --audio-rate <HZ>     音频采样率 (默认: 48000)",
            "      --audio-channels <N>  音频声道数 1|2 (默认: 2)",
            "      --ble-name <NAME>     BLE 蓝牙广播名称 (默认: Luckfox-KVM)",
            "      --ble-hci <HCI>       BLE 蓝牙适配器名 (默认: hci0)",
            "      --wifi-iface <IF>     Wi-Fi 网卡名 (默认: wlan0)",
            "      --wpa-conf <PATH>     wpa_supplicant.conf 路径",
            "      --oled-i2c <PATH>     J3 SSD1306 OLED I2C 总线 (默认: /dev/i2c-3)",
            "      --oled-addr <HEX>     SSD1306 I2C 地址 (默认: 0x3C)",
            "      --mdns-host <NAME>    局域网 mDNS 发现域名 (默认: luckfox-kvm -> luckfox-kvm.local)",
            "      --spi <PATH>          SI24R1 2.4G SPI 设备 (默认: /dev/spidev0.0)",
            "      --switch-adc <PATH>   v3.3 侧面 4 档主机切换开关 ADC 路径 (如 .../in_voltage1_raw)",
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
