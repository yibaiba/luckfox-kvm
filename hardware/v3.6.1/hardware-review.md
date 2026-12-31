# v3.6.1 载板电气复查

> 本页只描述 v3.6.1。新版已改为 J_HOST 向 Mini B 供电，接线和负载请按 [v3.6.2 说明](../v3.6.2/README.md)。

2026-12-31 · **不建议按现有 BOM 和 CPL 原样下单。** 先处理供电、U4 晶振和去耦，再确认插座装配。当前只有 Mini B，没有载板实测。下列修改建议尚未写入制造文件。

检查对象为 [Gerber](pcb/luckfox_kvm_carrier_v361_4L_ENIG_PROTO_Gerber.zip)、[已覆铜 PCB](pcb/luckfox_kvm_carrier.kicad_pcb)、[布局与网络](pcb/carrier_layout.json)、[BOM](pcb/BOM_JLCPCB.csv) 和 [CPL](pcb/CPL_JLCPCB.csv)。通过 [回读脚本](../scripts/verify_v361.py) 核对了 298 个铜焊盘、321 个金属化孔槽、5 个非金属化孔。沿用 HexHub 连接 Windows 运行的 [KiCad 10.0.9 DRC](pcb/kicad_drc.json)，0 错误、0 未连接，73 条封装库警告。原理图只有框图，无法独立做器件级 ERC。

## 优先处理

### 1　J1 输入与 Mini B 的 USB 供电直接相连

载板路径为 J1 → VBUS_EXT → F1 → VBUS_5V → U1 第 1 脚。[Mini 原理图的 USB POWER IN 与 H2](https://files.luckfox.com/wiki/Luckfox-Pico/PDF/SCH/Luckfox%20Pico%20Mini.pdf#page=1) 显示该脚与 Mini B 本体 Type-C 的 VBUS 相连。载板没有阻止两路电源相互送电的器件。[F1 的 2.6 A 是保持电流](https://www.lcsc.com/product-detail/C519813.html)，不能阻断反向电流。

- J1 已供电时，避免再由电脑通过普通带电 USB 线连接 Mini B 本体。调试可用 J5 串口，只接 TX、RX、GND。
- 如果必须同时外供和 USB 调试，需在实际供电路径中隔开两个源。只在 J1 串防逆流器件仍挡不住电流从 U1 排针流向 Mini B 自带插座。可选用断开 VBUS 的调试连接并验证设备检测，或调整供电拓扑。
- 载板 J_HOST 的两组 VBUS 均未接，J_HID 使用独立 VBUS_HID。上述风险特指 **Mini B 本体** 接电脑。Mini B 和 J_HOST 均为 CC 下拉，现有内部跳线依赖强制 Host，需用实际线材验证正反插。

### 2　USB 热插拔、电流预算与上电浪涌

| 检查项 | 现有电路 | 影响 |
|---|---|---|
| J1 取电 | CC1、CC2 各有 5.1 kΩ 下拉，无电流档位检测 | 无法确认电源允许 2 A。若依赖 Type-C 电流通告，必须识别并遵守源端档位。[Type-C 规范 §4.6](https://e2e.ti.com/cfs-file/__key/communityserver-discussions-components-files/196/USB-Type_2D00_C-Spec-R2.4-_2D00_-October-2024.pdf#page=227) |
| Hub 下游 | J_CAP、J_EXT1 两口、Mini B、U4 和 U8 共用 F1 后的 5 V，外设支路没有独立限流 | 单口故障或热插拔可能拖低全板电压。F1 无法保证任一端口的电流上限。 |
| 直接挂在载板 5 V 的电容 | C1、C7、C19 各 10 µF，C2 为 0.1 µF，C14、C16 各 22 µF，标称合计 **74.1 µF** | 即使全部计入，也低于 [USB 2.0 §7.2.4.1](https://eater.net/downloads/usb_20.pdf#page=205) 对每个 Hub 下游供电的 120 µF 低 ESR 旁路要求。C17 在 Wi-Fi 3.3 V 侧，不能计入。 |
| J1 上电 | 上述电容仅经 F1 连到 J1，没有受控接通 | [Type-C 表 4-3](https://www.usb.org/sites/default/files/USB%20Type-C%20Spec%20R2.0%20-%20August%202019.pdf#page=142) 对未进入 Attached.SNK 时插座侧 VBUS 电容给出 10 µF 上限。直接增加总线电容会加重输入浪涌。 |

**满载算例。** 三个 USB-A 口若各取 0.5 A，合计 1.5 A。[U7 产品页](https://www.lb-link.com/M8821CU1-1T1R-802-11a-b-g-n-ac-WiFi-BT-Compliant-Module-pd594696668.html) 按 3.3 V、最大 0.5 A 给出供电规格。用 U8 线性稳压时上述负载已占满 2 A 预算，尚未算 Mini B、Hub、OLED 和 J4。该工况下 U8 仅压差损耗约 (5 − 3.3) × 0.5 = 0.85 W。该算例用于检查设计余量，实际电流和温升待测。

**建议改板。** 把输入侧小电容和下游储能分开。先确认可用电流，再通过受控上电、限流开关给负载供电，按有效容量、压降和热插拔测试选下游电容。明确整机及端口用电上限。只换大电源、加大 F1 或单独并大电容均不能解决所有问题。

### 3　U4 集线器起振与去耦

[CoreChips 数据手册第 20 页图 18，SL2.1A 专用参考电路](https://datasheet.lcsc.com/datasheet/pdf/df332af74440545569134d5952707942.pdf#page=20) 指定 12 MHz、20 pF 晶体，并明确无需外接匹配电容。[X1 C9002](https://www.lcsc.com/product-detail/_YXC-_C9002.html) 的频率和标称负载匹配。当前 C10、C11 各 33 pF，分别把 XIN、XOUT 对地旁路，均列入 SMT。可能影响起振和频偏，若 U4 不工作，采集、后置两口和 U7 均受影响。

- 首板建议保留焊盘，**C10、C11 不贴**。当前文件仍含这两个位号。实施时同时调整生成器、BOM、CPL 和回读校验，避免重生成时恢复。
- 参考图的 13、14 脚各有 0.1 µF 和 4.7 µF 并联。现板分别只接 C8、C9 各 10 µF。尤其是 13 脚至 C8 的布线共约 7.39 mm、两次换层。应把高频去耦贴近引脚，缩短电源与地回路。
- 参考图在 11 脚 5 V 支路串 4.7 Ω，并就近接 4.7 µF。现板直连公共电源面，C7 为 10 µF。应按 U4 支路复核滤波与压降，切勿将该电阻串在整机 5 V 主路。
- 以上是与参考设计的差异。没有测到起振失败。首板要验证冷启动、热启动、480 Mbit/s 枚举和多口并发。

### 4　装配与开关

- [插座和 SW3 图纸核对、ADC 计算及首板测试表](preorder-check.md)列出了固定脚长度、焊盘差异和开关导通矩阵。J_HOST、J_HID 图纸推荐 0.8 mm，设计为 1.6 mm。J1 也有固定脚偏短和贴片焊盘偏短的问题。应由贴装厂确认槽内焊接和抗拔强度，或选用明确适配 1.6 mm 的器件。
- SW2 连接 Mini B 第 19 脚。载板 R23 为 1 kΩ，[Mini 板载恢复键](https://files.luckfox.com/wiki/Luckfox-Pico/PDF/SCH/Luckfox%20Pico%20Mini.pdf#page=1) 用 100 Ω，ADC0 上拉 10 kΩ。外接键按下约 0.164 V，原键约 0.018 V。尚未验证启动判定阈值，建议按原键取值或实测冷启动进入恢复模式。
- SW3 标称 ADC 约 0、505、764、1023，现有判定范围覆盖。C15 与 C21 均接 ADC_SW，对地标称合计 200 nF，另有 Mini B 上的 1 nF。断线和 CH3 都可能读到满量程。开关完整订货号和 J4 模块的实物手性仍待确认。

## 本轮没有发现接错的部分

- [J_CAP C2345](https://datasheet.lcsc.com/datasheet/pdf/00d7a97ab7a39751fb04303cb4c5609c.pdf) 朝小 Y 方向，VBUS 在 X=63.5，地在 X=56.5。[J_EXT1 C2761534](https://datasheet.lcsc.com/datasheet/pdf/fbbcdc8f7df3b38df82c4a1fbc7ab745.pdf) 朝大 Y 方向，两排 VBUS 均在 X=38，地在 X=45。各排从电源到地依次为 D−、D+。按图纸和顶层焊盘核对，未见旧版反接。
- 对照 [Mini 排针](https://files.luckfox.com/wiki/Luckfox-Pico/PDF/SCH/Luckfox%20Pico%20Mini.pdf#page=1) 和 [Luckfox 引脚复用表](https://github.com/LuckfoxTECH/luckfox-pico/blob/main/sysdrv/source/kernel/arch/arm/boot/dts/rv1106-pinctrl.dtsi)，SPI0 M0、UART4 M1、I²C3 M1 与载板相符。UART4 只使用 TX/RX，勿把与 SW1、LED2 共脚的硬件流控同时启用。
- [CH9329](https://xonstorage.z8.web.core.windows.net/pdf/qinheng_ch9329_apr22_xonlink.pdf#page=2) 7 脚 TXD 经 [U9 TXU0202](https://www.ti.com/lit/ds/symlink/txu0202.pdf) 的 1 → 4 到 UART4_RX，UART4_TX 经 5 → 8 到 8 脚 RXD。方向和电源域对应。仍需测只有一侧供电时的反灌。
- [U7 模块引脚表](https://fccid.io/m/429a266504fdd59ad349574d025eadbcfc89d508873e787b8d453702b1595296.pdf#page=9) 的 11、12、13、14 脚与板上 3.3 V、D−、D+、地一致。16、17、18 共用 R21 上拉，需实测使能电平。P4 两线均在顶层，无过孔，线段合计相差约 3.98 mm。P1 至 P3 底层主干参考 L3 的 5 V 铜面，换层回流、阻抗、眼图均未实测。
