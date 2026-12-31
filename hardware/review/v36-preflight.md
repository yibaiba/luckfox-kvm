# Luckfox KVM v3.6 载板与 v0.8.1 固件复查

**2026-12-31 · 暂停 PCB、SMT 和配套外壳下单。** 量产包中有明确的孔型和孔位错误。上电前还需解决两侧独立供电时的 UART 回灌风险。本次只复查，未替换生产文件、修改固件或改变板端配置。

复查对象为 [v3.6 Gerber](../pcb/luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip)，SHA-256 为 `fe9c1331969275600b3c96d07c1a2dd86fa9cc589d9eb76e33cf6d6b0a466c6c`。下文采用 PCB 左上原点，X 向右、Y 向下，单位 mm。Gerber 的负 Y 已换算。

## 1　下单前先改封装

| 位号 | 钻孔文件与器件图纸的差异 | 建议 |
|---|---|---|
| J_HOST、J_HID | 每座只有 4 个 Ø0.75 圆孔。[首韩 C2765186 第 1 页](https://datasheet.lcsc.com/datasheet/pdf/2d53d8d8199c9dd6666d9bc9ac7c3a1e.pdf) 推荐每座 2 个 Ø0.65 定位孔，间距 5.78，外壳为 0.60 × 1.70 和 0.60 × 1.40 两组槽。两座合计缺 4 个定位孔，8 个槽画成了圆孔。 | 补定位孔和金属化长槽，重查周边走线。图纸标注推荐板厚 0.8，当前板厚 1.6，需核对焊脚穿入量及焊接工艺。 |
| J1 | 4 个 Ø0.75 圆孔。[韩荣 C283540 图纸](https://datasheet.lcsc.com/datasheet/pdf/26d9c5bff410f020782d77a1fd4062b2.pdf) 推荐 4 个 0.50 × 1.20 槽，外壳脚标称宽 0.80。 | 按指定料号重画，核对推荐焊盘及板边位置。 |
| SW1 | 两个 Ø0.80 圆孔。[首韩 C393937 第 4 页](https://datasheet.lcsc.com/datasheet/pdf/5efda4f74811bd25842c9cfb24f2264f.pdf) 显示两个长形安装孔，固定脚宽 1.20。[嘉立创封装](https://easyeda.com/api/products/C393937/components) 为 0.8 × 1.6 槽。 | 改为长槽并用实物核对方向与行程，否则只读开关可能无法落座。 |
| J_CAP | 实际卡脚 X 为 53.43 和 66.57，跨距 13.14，孔径 Ø2.30。[精拓金 C2345 图纸](https://datasheet.lcsc.com/datasheet/pdf/00d7a97ab7a39751fb04303cb4c5609c.pdf) 要求跨距 14.00 ± 0.15，孔径 Ø2.10 ± 0.10。 | 保持中心 X=60 时，名义卡脚 X 应为 53 和 67。先复核采集棒纵向余量再定 Y。本次核对未发现 USB-A 电源反接。 |
| SW3 | [BOM](../pcb/BOM_JLCPCB.csv) 没有固定供应商料号。板上预设 5 个等距电气脚、脚 1 公共、锚距 12.80。[C&K 同名系列第 18 页](https://datasheet.octopart.com/SK43D01G8-C%26K-Components-datasheet-101745520.pdf#page=18) 的 SK-14D01-G 有 6 个电气脚、锚距 14.20，接点关系也不同。 | 尚无法判定拟购实物。先锁定厂商图纸、样件，测出每档导通脚及拨动方向，再决定电阻和孔位。仅在焊前确认 COM 已经太迟。 |

根因见[生成脚本](../scripts/gen_carrier_v36_4layer_kicad.py#L1474)。通孔一律输出单个 `drill` 数值，`oval` 只影响铜焊盘轮廓。ZIP 的 PTH 文件中 T4 是 12 个 Ø0.75 圆孔，T5 是 2 个 Ø0.80 圆孔，未见槽孔加工指令。NPTH 唯一孔为 H3。应同时修改生成器和封装定义，再核查最终钻孔文件。

![J_CAP 屏蔽脚和采集口差分线复查图](usb-v36.svg)

## 2　电气及信号完整性

**UART 两侧独立供电时仍有回灌路径。** [D1、R22、R11、R12](../scripts/gen_carrier_v36_4layer_kicad.py#L471) 的连接方向允许电流从目标机 `VBUS_HID → R22 → CH_RXD → D1 → UART4_TX` 流向掉电的 Mini B。D1 阴极接 Mini B，能阻挡相反方向。另一路 `CH_TXD → R11 → UART4_RX` 也没有断电隔离。5.25 V 经 6.8 kΩ / 10 kΩ 分压，理想空载为 3.125 V，无法据此推断掉电安全。[CH9329 手册第 2 页](https://device.report/m/a72cbf7d837037f4673d7f3e3c76a42317f52f736b895f5fbae5cfda5ecd69a6.pdf#page=2) 还标出 RXD 内部上拉。实际注入电流及是否抬升电源轨未测，不能据此断言会损坏。

建议两路都用明确支持断电高阻和相应电压范围的电平转换器，参照 [TI 对 Ioff 的说明](https://www.ti.com/document-viewer/lit/html/SSZTAP0)。限流台架上分别验证仅目标机供电、仅载板供电、双侧供电和插拔，记录 TX/RX、掉电侧电源轨以及电流，对照两端芯片允许值。

**USB 高速布线需要返工。** 下表按 [KiCad PCB](../pcb/luckfox_kvm_carrier.kicad_pcb#L14389) 的 segment 逐段求和。包含 Type-C 正反插并联支路，不含过孔桶长，不能将两网总长差直接当成传播时延差。

| 网络 | D− 顶层 / 底层 mm | D+ 顶层 / 底层 mm | 过孔 D− / D+ |
|---|---:|---:|---:|
| Hub 上行 | 14.58 / 19.05 | 28.36 / 0 | 2 / 0 |
| P1 采集口 | 1.47 / 43.74 | 1.20 / 37.23 | 1 / 1 |
| P2 后置 | 3.26 / 33.81 | 2.39 / 34.00 | 1 / 1 |
| P3 后置 | 44.19 / 0 | 12.98 / 23.85 | 0 / 2 |
| P4 无线模块 | 16.27 / 0 | 13.42 / 0 | 0 / 0 |

- 上行 D− 在底层 X=37 从 Y=24.2 走到 8.4，D+ 主干在顶层 X=36。P3 两线换层也不一致。上行局部有 0.16 mm 线宽。
- P1 底层紧邻 L3。对 ZIP 中 `.g2` 的实际填充区域取样，沿 D− 从 (33,32.8) 到 (34.1,33.9) 再到 (34.3,34.1)，依次为 5 V 铜、间隙、Wi-Fi 3.3 V 铜，到 (46.3,47.3) 又跨出电源岛。L2 整面地无法消除该 L3 分割。
- 优先在连续地平面上方同层、同间距成对重布，核查过孔回流路径。按板厂实际叠层算阻抗，再做高速枚举、采集与 Wi-Fi 并发、热插拔及信号测试。参阅 [TI USB 布线建议，第 9 页](https://www.ti.com/lit/an/swca091a/swca091a.pdf#page=9)。尚无眼图或阻抗实测，不能断定必然掉线。

**U8 的 6 个热孔均落在 4 号焊盘钢网开口内。** 孔径 Ø0.30，X=27.8/29.0/30.2，Y=50.8/52.2。顶层钢网 D35 在 (29,51.43) 整片开窗，PCB 未声明填孔或盖铜。常规回流有漏锡风险。按[嘉立创工艺说明](https://jlcpcb.com/help/article/pcb-via-covering)确认树脂塞孔盖铜，或将热孔移出开窗。Wi-Fi 峰值负载下的压降、温升尚待实测。

**供电预算需按整机计算。** J_EXT1 两口与 J_CAP 均直接接 F1 后的 `VBUS_5V`，与 Mini B、Hub 和 Wi-Fi 稳压器共用，未见逐口限流。BOM 的输入目标为 5 V / 2 A，F1 标称 2.6 A。铜面载流描述不能作为外设可取电流。应验证满载、插拔和过流时主电源与复位行为。

## 3　外壳与料件

- [现有干涉报告](../enclosure/enclosure_audit.json) 标记为 v3.5.1。[外壳脚本](../scripts/gen_enclosure_v35_wifibt_3d.py#L17) 仍读旧路径，所需的 `lf_x0`、`lf_y0`、`lf_left_x`、`lf_right_x`、`lf_pin1_y` 均未写入 [v3.6 布局](../pcb/carrier_layout.json)。直接更换路径也无法复算。
- [模型](../scripts/gen_enclosure_v35_wifibt_3d.py#L133) 把 J_CAP 画成以卡脚为中心、深 14.2 的盒子，口沿距卡脚 7.1。C2345 图纸该距离是 10.15，伸入采集舱多约 3.05。采集棒本体模型长 44，现有名义间隙约 0.2，换用真实插座轮廓后有明显干涉风险。需按实际 USB 插头露出长度、完全插入深度和 HDMI 开口重新装配。
- [J_EXT1 图纸](https://datasheet.lcsc.com/datasheet/pdf/fbbcdc8f7df3b38df82c4a1fbc7ab745.pdf) 支持 13.14 × 5.68 卡脚布局。前排卡脚到口沿约 10.28，现有板边余量 6.50，外壳外壁距板边 2.50，名义口沿会再突出约 1.28。检查装配余量。脚本还把非 0805 电容统一画成 1.6 × 0.8 × 0.6，未准确建模 C17 的 3528 钽电容及新增 D1。
- J4 和 SW3 均未锁定供应商实物。J4 方焊盘位于 PCB 俯视右上角，不能只靠“天线朝后”判定。上电前核对模块 GND、VCC、CE、CSN 及 SPI 三脚。[无线协议](../../src/wireless.rs#L61) 自定义了地址和 13 字节帧，仓库未见配套 CH552G 接收端固件，采购前需确认接收端实现一致。

## 4　固件与部署

| 优先级 | 证据与影响 | 修复及复验 |
|---|---|---|
| 高 | [只读锁](../../src/system.rs#L142) 在已配置 GPIO 读失败或内容异常时返回未锁。临时程序传入不存在的文件，实得 `is_locked() == false`。BLE 只读值[初始为 false](../../src/ble.rs#L835)，[后台约每 2 秒刷新](../../src/server.rs#L443)，存在状态滞后。 | 未配置与配置后读取故障分别处理。读取失败明确报错并拒绝受保护写入。BLE 写入时复查实际状态。覆盖启动即锁、拔掉节点、非法值及锁切换。 |
| 高 | [ATX](../../src/system.rs#L219) 忽略线程创建和两次写入结果。用临时目录代替 GPIO 文件，写入必然失败，调用仍返回“已触发硬件 ATX”。释放写入失败可能保持按下。 | 分开报告受理、拉高与释放结果。线程创建或写入失败须可观察，确认释放失败会告警。先在隔离负载上测脉宽。 |
| 高 | [CH9329](../../src/hid/ch9329.rs#L354) 在未启用 mock 且 UART 缺失时实得 `Ok(Simulated)`。[SPI](../../src/wireless.rs#L313) 节点缺失也模拟成功。有节点时写入后直接报告 Hardware，未验证芯片状态、TX_DS、MAX_RT 或 FIFO。 | 真实模式缺设备要报错。区分写入、芯片接受、无线 ACK 和主机收到输入。验证接收器离线、重新上线与松键。见 [Nordic 发射状态说明](https://devzone.nordicsemi.com/cfs-file/__key/support-attachments/beef5d1b77644c448dabff31668f3a47-aad1a46f307945a7b0204fd969e86bdf/content.pdf#page=65)。 |
| 高 | [频道公式](../../src/wireless.rs#L61) 使实体 CH3 为 2484 MHz，独立无线模式 CH4 为 2488 MHz。两者中心频率都高于中国 2400–2483.5 MHz 频段上界。 | 面向中国使用时，暂停这两档发射。按占用带宽和频偏留裕量，收发两端同步调整。见[工信部频段通知](https://www.miit.gov.cn/jgsj/wgj/wjfb/art/2021/art_58b24430cb93476fb18a51fe7a350b61.html)。 |
| 高 | [启动示例](../README.md#L105) 仅指定 `--video`。[设备检查](../../src/video.rs#L155) 仅判断路径存在，需另有 [MJPEG 输入](../../src/server.rs#L382)。[采集脚本](../../scripts/start_video_ms2109.sh#L17) 和 [udev 规则](../../scripts/99-ms2109-kvm.rules#L4) 又会解绑 534d:2109 的音频驱动。 | 按 USB 身份选 UVC 节点，配置实际帧源和匹配的 FIFO 或 ingest。需 MS2109 音频时保留其 UAC 绑定，实测同源音视频并发。 |
| 高，待实机复现 | [ALSA 直驱](../../src/audio.rs#L923) 在 PREPARE 后先 poll，超时继续等待，首次 READI 和 EPIPE 恢复都可能无法启动采集。Linux 5.10 [poll 检查可读帧](https://github.com/torvalds/linux/blob/v5.10/sound/core/pcm_native.c#L3463-L3507)，[首次读可触发启动](https://github.com/torvalds/linux/blob/v5.10/sound/core/pcm_lib.c#L2178-L2189)。此外[声卡探测](../../src/audio.rs#L559) 依赖当前系统缺少的 /proc/asound/cards。 | 核实目标内核 UAC、声卡枚举。直驱首次准备及溢出恢复后显式启动并检查错误。用真实 HDMI 输入测首帧和恢复，禁用测试音。 |

## 5　本次验证范围

- ZIP 共 14 项，CRC 检查通过。293 个铜焊盘的位号、焊盘号、位置及已命名网络与布局数据相符，H3 单独对应 Ø3.0 NPTH。PTH 326 孔。BOM 38 行，CPL 61 个顶面位号、坐标、角度与生成数据相符。此检查无法证明贴片机料库零度定义及物料实物尺寸正确。
- 现存 [KiCad 10.0.9 DRC](../pcb/kicad_drc.json) 为 0 错误、0 未连接、131 警告，其中 74 条封装库、34 条丝印压铜、23 条丝印重叠。[原理图](../pcb/luckfox_kvm_carrier.kicad_sch) 有 0 个器件符号，是说明框图，缺少可独立比对的电气网表。本机未找到 kicad-cli，Docker 查询超时，本次未重跑官方 DRC、ERC 或 B-Rep 干涉分析。
- 本机 `cargo test --locked` 在 60 秒限时内通过 28 个单元测试和 24 个集成测试。内联脚本通过 `node --check`。另用临时程序复现了上表 GPIO、ATX、UART 异常返回。未向真实 ATX、键鼠或射频发送指令。
- ADB 只读检查确认 Mini B，Linux 5.10.110。运行进程、板上文件和本地 ARM 发布包 SHA-256 均为 `3f65bc6f76c9fcc60e727f63104ff97fb9d05fec014636fbf726821d34d0ab3b`。当前 USB 为 peripheral，进程打开 /dev/hidg0，未传 --mode dual。/dev/video0 是 stream_cif_mipi_id0，声卡 0 是 rvacodec。可见 btusb、uvcvideo，未见 snd-usb-audio、hci0、ttyS4、spidev0.0、i2c-3 或导出的 GPIO 54/56/57。以上是此次快照，无法追溯此前九项测试的硬件条件。
- [Luckfox 官方引脚图](https://wiki.luckfox.com/Luckfox-Pico-Plus-Mini/GPIO/) 与 U1 的 GPIO 54/56/57、UART4、SPI0、I²C3、ADC1 对应关系一致。ADC1 实读 1023，量程系数 1.7578125 mV/格。按现有阻值计算四档约 0、402、677.5、1023，均落在预期区间。开路与 CH3 同读数，不能据此证明开关已接通。20 ms 轮询加两次消抖通常需约 20–40 ms，未计调度延迟。

**建议复验顺序**　先定料并按实物做 1:1 孔位套合，再改 UART、USB 和热孔，重新导出钻孔、钢网和装配模型。首板断电测通断和极性，再限流分域上电。确认供电和锁有效后，才接目标机验证真实 HID、ATX、无线接收、视频与音频并发。
