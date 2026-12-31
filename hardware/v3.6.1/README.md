# Luckfox Pico Mini B KVM v3.6.1 工程样板与 v0.8.2 固件

> 历史记录。当前版本为 [v3.6.2](../v3.6.2/README.md)，供电路径及跳线要求已变更。

**2026-12-31 · 已完成 CAD 和部分固件验证，暂缓批量下单。** [旧版复查记录](../review/v36-preflight.md)列出了原始问题及器件图纸。旧 v3.6 的 Gerber、CPL、BOM 和壳体仅供追溯，不能混用。尚未取得 v3.6.1 裸板、开关和完整采集组件实物。

**[载板电气复查](hardware-review.md)　当前 BOM 和 CPL 仍包含 U4 的 C10、C11。请先复核晶振、Hub 供电、USB-C 输入浪涌及双电源回灌，再安排打样。**

**[下单前三项复核](preorder-check.md) · [A4 实物比对图](fit-check.svg)**　USB-C 板厚与焊接工艺待确认。SW3 估值已计入 Mini B 板载上拉，裸板开路与 CH3 同码。外接 J1 供电时，避免 Mini B 本体 USB 口同时连接另一供电源。

## 文件和复核结果

| 用途 | 文件 | 核对结果 |
|---|---|---|
| PCB | [Gerber 样板包](pcb/luckfox_kvm_carrier_v361_4L_ENIG_PROTO_Gerber.zip) · [已覆铜 PCB](pcb/luckfox_kvm_carrier.kicad_pcb) · [设计规则](pcb/luckfox_kvm_carrier.kicad_pro) | 78 × 65 mm L 型，4 层，1.6 mm，JLC04161H-7628，ENIG，外 1 oz、内 0.5 oz 为目标工艺。没有核实优惠券、料库费用或当前库存。 |
| 钻孔 | 压缩包内 PTH、NPTH 独立文件 | 321 个金属化孔，含 234 个过孔及 14 个 G85 槽。5 个非金属化孔为 H3 和四个 USB-C 定位孔。 |
| 装配 | [完整 BOM](pcb/BOM_JLCPCB.csv) · [顶面 CPL](pcb/CPL_JLCPCB.csv) · [布局](pcb/carrier_layout.json) | 37 行，SMT 60 个位号，另有 9 个 THT 位号手焊。SMT 需按 Mount Type 筛选，U1 对应两条母座。CPL 的 Y 坐标已按左下原点换算。 |
| KiCad | [10.0.9 DRC 报告](pcb/kicad_drc.json) · [PCB 预览](pcb/pcb_preview.png) | 通过 HexHub 在 Windows 服务器执行三轮。最终 0 错误、0 未连接、0 丝印警告。73 条警告均为服务器缺少自定义 Luckfox_KVM 封装库，无法与库逐项比对。 |
| 外壳 | [底壳](enclosure/case_bottom.stl) · [顶盖](enclosure/case_top.stl) · [剖视图](enclosure/enclosure_section.png) · [干涉报告](enclosure/enclosure_audit.json) | 83 × 70 × 29 mm。两个 STL 均为水密单壳，合计 38.37 cm³。20 组标称包络交叠量均为 0.0000 mm³。 |

Gerber ZIP 的 SHA-256 为 `2393dcba5f6a9d50a5b789e4f7c2ee303f5f83cdc365b8b3ed4e4d917987d549`。14 个文件已检查 CRC。303 个焊盘与孔位通过生成器回读，顶层 X2 文件中的 298 个铜焊盘及已命名网络另行比对。原理图文件仍是[说明框图](pcb/schematic_preview.png)，没有独立器件网表，未执行有效的 ERC 或原理图与 PCB 一致性验证。

## 首板前必须核对

1. **孔位和板厚**　按 1:1 比对插座和开关实物。J1 C283540 为四个 0.50 × 1.20 mm 槽。J_HOST、J_HID C2765186 每座各有两个 0.60 × 1.70、两个 0.60 × 1.40 mm 槽，另有两个 Ø0.65 mm 定位孔。GND、VBUS 焊盘长度从 1.10 调为 1.06 mm 以留出孔铜间距。[连接器图纸](https://datasheet.lcsc.com/datasheet/pdf/2d53d8d8199c9dd6666d9bc9ac7c3a1e.pdf)标注推荐板厚 0.8 mm，需确认 1.6 mm 板的插入深度和焊接工艺。SW1 C393937 为两个 0.80 × 1.60 mm 槽，确认锁定方向。
2. **开关与模块**　SW3 采用 [C&K SK-14D01-G 图纸 I-86](https://datasheet.octopart.com/SK43D01G8-C%26K-Components-datasheet-101745520.pdf#page=18) 的六触点版本，按 4 mm 推柄建模，固定孔 Ø1.25 mm、跨距 14.20 mm。采购前核实完整订货号并用万用表测下表。J4 俯视右上角方焊盘为 GND，右侧第二排为 3V3，逐脚核对 GND、VCC、CE、CSN、SCK、MOSI、MISO、IRQ 后再插模块。接收器需要配套固件，仓库没有 CH552G 接收端。
3. **外壳**　右后 H4 移至 (71.00, 62.20) mm，配套螺柱和 CH1 收纳槽已调整。J_CAP C2345 卡脚中心为 (53, 53.75) 和 (67, 53.75) mm，孔径 Ø2.10 mm。J_EXT1 C2761534 仍为 13.14 × 5.68 mm、Ø2.30 mm，名义口沿突出后壁 1.28 mm。采集棒主体按 24 × 44 × 10.6 mm、插口至主体间隙 0.10 mm 建模，主体到板边余量约 0.50 mm。需实测插头露出长度、HDMI 口和打印公差。Mini B STEP 用于定位，干涉使用简化包络，未含全部焊脚、线材和插拔路径。
4. **独立供电**　U9 改用 [TI TXU0202DCUR](https://www.ti.com/lit/ds/symlink/txu0202.pdf)（C5186957），移除 D1、R22、R11、R12。VCCA 和 OE 接 3V3，VCCB 接 VBUS_HID，C23/C24 各 100 nF。按顶视图核对 U9 的 1 脚、C17 正极、LED 和 USB 方向，贴片机库零度仍须确认。断电测通断，再限流分别测试单侧与双侧上电和插拔，记录两侧电流、掉电轨及 TX/RX 电平。
5. **负载与信号**　U8 的六颗 Ø0.30 mm 热孔已移到钢网开口外，C20 靠近 U7。输入目标为 5 V / 2 A，后置两口和采集口仍共用 F1，没有增加逐口限流。需实测 Wi-Fi 突发负载、同时采集和插拔时的压降、温升与复位。ATX 在接主板前用隔离负载测 GPIO56/57 输出和 300 ms、5 s 脉宽。

| SW3 档位 | 导通脚 | ADC 典型值 | 固件区间 |
|---|---|---|---|
| W | 1–3 | 0 | 0–200 |
| CH1 | 2–4 | 约 505 | 201–539 |
| CH2 | 3–5 | 约 764 | 540–849 |
| CH3 | 4–6 | 1023 | 850–1023 |

3、4 脚接 ADC。开路和 CH3 读数相同。固件每 20 ms 采样，连续两次一致才切换。射频通道按主机 1–4 依次为 76、80、72、68，接收端必须同步更新。控制台的 host=4 仍专用于 BLE。TX_DS 表示无线链路应答，无法据此证明主机已处理按键。串口发送成功也只代表写入串口。

## USB 布线检查

Hub 上行在 Type-C 附近做局部换层，主干走顶层。P1 至 P3 在 Hub 侧成对换层，P4 走顶层。按实际覆铜后 PCB 汇总，单位 mm。长度包括正反插支路，不含过孔桶长。

| 网络 | D− / D+ | 过孔 D− / D+ |
|---|---|---|
| 上行 | 28.82 / 25.55 | 2 / 2 |
| P1 采集 | 44.50 / 42.44 | 1 / 1 |
| P2 后置 6、7 脚 | 34.42 / 33.17 | 1 / 1 |
| P3 后置 2、3 脚 | 42.47 / 42.27 | 1 / 1 |
| P4 Wi-Fi | 17.90 / 13.92 | 0 / 0 |

按约 0.02 mm 间隔对底层中心线取样，P1 至 P3 除过孔与端点反焊盘附近外均落在 L3 的 VBUS_5V 铜面内。底层参考电源面，换层回流和端点偏斜仍需检查。独立 CH9329 的全速 HID 线仍为自动走线，过孔 3 / 0。以上均未做阻抗、眼图或并发枚举实测。

## 载板启动

先准备独立管理通道。USB Host 会中断同口 Gadget 和 ADB。核实 UART4、SPI0、I²C3、ADC1、GPIO54 输入、GPIO56/57 初始低电平输出、UVC 和 CONFIG_SND_USB_AUDIO。旧系统若安装了会解绑音频的 udev 规则，需换用[新版](../../scripts/99-ms2109-kvm.rules)并重新加载、插拔。以下命令假定已部署新版二进制及采集脚本，且已设置访问鉴权。启动前确认没有重复服务。

```sh
cd /userdata/kvm
VIDEO_DEV=$(./start_video_ms2109.sh --detect) || exit 1
export VIDEO_DEV
./start_video_ms2109.sh &
./luckfox-kvm --mode dual --uart /dev/ttyS4 --spi /dev/spidev0.0 \
  --switch-adc /sys/bus/iio/devices/iio:device0/in_voltage1_raw \
  --video "$VIDEO_DEV" --video-pipe /tmp/luckfox_mjpeg.pipe \
  --ro-gpio /sys/class/gpio/gpio54/value \
  --atx-pwr-gpio /sys/class/gpio/gpio56/value --atx-rst-gpio /sys/class/gpio/gpio57/value
```

自动探测匹配 534d:2109。其他型号需将 VIDEO_DEV 显式指定为已核验的 UVC 图像节点。需 ffmpeg 或 v4l2-ctl。声卡可用 `--audio /dev/snd/pcmC1D0c` 指定，替换为实际录音节点。使用 [Linux 5.10 ALSA](https://github.com/torvalds/linux/blob/v5.10/include/uapi/sound/asound.h#L634-L645) 直驱时，初次准备和 EPIPE 恢复均显式启动采集。

## 固件与复验

- 本机 `cargo test --locked` 在 60 秒限时内通过 30 个单元和 25 个集成测试。控制台内联脚本和采集脚本通过语法检查。
- ARMv7 musl 静态包 `target/armv7-unknown-linux-musleabihf/release/luckfox-kvm-v0.8.2` 为 1,302,832 字节，SHA-256 为 `7ea38ed4f2a3526de637a209f804b7719c65abf1e1d1560d92906d2090708c15`。
- 在真实 Mini B 的临时目录用 dual 模式和回环地址启动，一次启动采样 VmRSS 为 1,248 kB。GPIO54 未导出时 `read_only` 和 `ro_gpio_fault` 均为 true，切换主机被拒绝（403）。UART、SPI、UVC 和 UAC 均显示未就绪。未替换原有 v0.8.1 服务，未切换 USB 模式。尚未实测 UART、无线 ACK、实体开关、ATX、真实音视频流和 BLE/OLED。
- 运行 `python3 hardware/scripts/verify_v361.py` 可回读已交付的制造包、DRC、BOM 和 CPL。当前工作区生成器输出 v3.6.2。以下为当时 Windows 端使用的 KiCad 命令。

```powershell
kicad-cli pcb drc --refill-zones --save-board --format json -o kicad_drc.json luckfox_kvm_carrier.kicad_pcb
kicad-cli pcb export gerbers --layers "F.Cu,In1.Cu,In2.Cu,B.Cu,F.Mask,B.Mask,F.Paste,B.Paste,F.Silkscreen,B.Silkscreen,Edge.Cuts" -o gerber/ luckfox_kvm_carrier.kicad_pcb
kicad-cli pcb export drill --format excellon --excellon-separate-th --excellon-units mm -o gerber/ luckfox_kvm_carrier.kicad_pcb
```
