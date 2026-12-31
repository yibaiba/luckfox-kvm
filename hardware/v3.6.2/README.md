# Luckfox Pico Mini B KVM 载板 v3.6.2

2026-12-31 · **工程样板，尚未实装。** 当前只有 Mini B 开发板。先确认 USB-C 插座焊接和 SW3 实物，再决定是否打样。旧版 [v3.6.1 电气复查](../v3.6.1/hardware-review.md)记录了这次改板的原因。旧板、跳线说明、装配文件和壳体不可混用。

**接线变化**　J1 接能在 5 V 下通过 CC 通告 3 A 的 Type-C 电源。Mini B 通过 J_HOST 的短数据线取电，排针 U1 第 1 脚在载板上悬空。三个 USB-A 口共用一路限流，首板测试暂按合计不超过 1 A 规划。下单前请先看[装配核对](#装配核对)和[载板启动](#载板启动)。

## 样板文件

| 用途 | 文件 | 规格或检查结果 |
|---|---|---|
| PCB | [Gerber ZIP](pcb/luckfox_kvm_carrier_v362_4L_ENIG_PROTO_Gerber.zip) · [已铺铜 PCB](pcb/luckfox_kvm_carrier.kicad_pcb) · [工程设置](pcb/luckfox_kvm_carrier.kicad_pro) · [预览](pcb/pcb_preview.png) | 78 × 65 mm L 型，4 层，1.6 mm，目标层叠 JLC04161H-7628，沉金，外层 1 oz、内层 0.5 oz |
| 顶面贴片 | [SMT 专用 BOM](pcb/BOM_SMT_JLCPCB.csv) · [CPL](pcb/CPL_JLCPCB.csv) | 38 行物料，75 个顶面位号，CPL 以左下角为原点 |
| 采购与手焊 | [完整 BOM](pcb/BOM_JLCPCB.csv) · [布局和网络](pcb/carrier_layout.json) · [A4 孔位比对图](fit-check.svg) | 总计 47 行，含 9 个通孔位号。U1 需两条 1×11、间距 2.54 mm、高 8.5 mm 的母座 |
| 外壳 | [底壳](enclosure/case_bottom.stl) · [顶盖](enclosure/case_top.stl) · [装配 STEP](enclosure/luckfox_kvm_assembly_lite.step) · [剖视图](enclosure/enclosure_section.png) | 外形 83 × 70 × 29 mm，两个 STL 均为水密单壳，材料标称合计约 38.36 cm³ |
| 报告 | [Windows KiCad 10.0.9 DRC](pcb/kicad_drc.json) · [装配检查](enclosure/enclosure_audit.json) | 0 错误、0 未连接、0 丝印警告。88 条封装库警告。20 组标称包络交叠体积均为 0.0000 mm³ |

Gerber ZIP 的 SHA-256 为 `e11d71fb950387407dc87079a1849652fcb66c85c71959424df8d48e601e27d5`。14 个文件通过 CRC 校验。回读 359 个铜焊盘的坐标及网络属性，包括 U1.1 的 N/C。349 个金属化孔槽含 262 个过孔、14 个 G85 槽，5 个非金属化孔为 H3 及四个插座定位孔。未核实库存、换料费或优惠券资格。

## 供电和 Hub 改动

| 路径 | 设计与限制 |
|---|---|
| J1 → F1 → U12 | R1、R2 分别为 5.1 kΩ。U10、U11 用 [TLV3012](https://www.ti.com/lit/ds/symlink/tlv3012.pdf) 的 1.242 V 参考比较两根 CC，经 BAT54C 汇合。任一路高于阈值才使能主电源。仅按静态电压判断，未做协议协商或专门去抖。默认电流、1.5 A 通告和普通 A 转 C 线不满足启动条件。没有 PD 升压，禁止输入 9 V 或 12 V。 |
| 主电源 | U12 前的 C1、C25、C26 标称合计 4.9 µF。[TPS22975](https://www.ti.com/lit/ds/symlink/tps22975.pdf) 配 C2 4.7 nF，按输入已稳定的公式估算 5 V 上升约 10 ms。须实测同步上电波形。F1 保持电流 2.6 A，整机不能按 3 A 连续负载计算。D2 在 U12 下游，无法保护前级免受误接高压。 |
| 主电源 → U13 → J_HOST | C27、C28 各 100 µF，C29 为 4.7 µF。[TPS25821](https://www.ti.com/lit/ds/symlink/tps25821.pdf) 检测 Mini B 下拉后接通 MINI_5V。R26 为 100 kΩ ±0.1%，CHG 接地，按 USB 2.0 默认电流 500 mA 规划，芯片典型限流值约 1.67 A。需测 Mini B 连同其 3.3 V 外设的峰值。 |
| 主电源 → U14 → J_CAP 和 J_EXT1 两口 | [TPS2553](https://www.ti.com/lit/ds/symlink/tps2553.pdf) 配 R27 20 kΩ，限流门槛典型 1.295 A，手册范围 1.20 至 1.375 A。C14、C16 共 200 µF。三个口共用开关，单口过载会影响全部。首板暂按采集 0.5 A 加后置各 0.25 A 分配，不能承诺三个口同时各 0.5 A。故障输出未接入软件。 |
| U4 SL2.1A | 按[原厂参考图 18](https://datasheet.lcsc.com/datasheet/pdf/df332af74440545569134d5952707942.pdf#page=20)保留 12 MHz 晶体，去掉 C10、C11 及其焊盘。R24 4.7 Ω 仅串在第 11 脚支路，配 C7 4.7 µF。第 13、14 脚各配 4.7 µF 和 100 nF。 |
| 其他 | 原 J_HOST 的两个下拉 R13、R14 已移除。J_HID 的 VBUS_HID 仍独立。SW2 串联 R23 改为 100 Ω，与 [Mini B 板载恢复键](https://files.luckfox.com/wiki/Luckfox-Pico/PDF/SCH/Luckfox%20Pico%20Mini.pdf#page=1)一致。U8 仍为 AMS1117-3.3，若负载 0.5 A，压差损耗约 0.85 W，需合盖测温。 |

## 装配核对

1. **USB-C 固定脚**　[J1 C283540](https://datasheet.lcsc.com/datasheet/pdf/26d9c5bff410f020782d77a1fd4062b2.pdf#page=1) 贴片焊盘已加长至 1.60 mm。[J_HOST、J_HID C2765186](https://datasheet.lcsc.com/datasheet/pdf/2d53d8d8199c9dd6666d9bc9ac7c3a1e.pdf#page=1) 电源、地焊盘已改成 0.60 × 1.06 mm，槽距仍为 4.21 mm，图纸为 4.18 mm。两款固定脚分别约 0.8 和 1.0 mm，后者推荐 0.8 mm 板厚。请贴装厂对照图纸与 Gerber 确认 1.6 mm 板上的金属槽填锡、工艺及抗拔验收。不要直接把板厚改成 0.8 mm。
2. **SW3 和 J4**　按实际大小打印 [A4 图](fit-check.svg)，先量 50 mm 校准框。核对 SK-14D01-G 六脚、固定孔距 14.2 mm、模型假定的 4 mm 柄长和完整订货号。未焊开关逐档检查 1–3、2–4、3–5、4–6。J4 核对底插 2×4 模块的电源和地。开路与 CH3 都可能读到满量程，详见[开关核对表](../v3.6.1/preorder-check.md#2sw3-与-adc)。
3. **贴片方向**　Gerber、CPL 和贴装预览三方确认 U10 至 U14 的第 1 脚、D3 共阴端、U12 与 U13 接地裸焊盘和开窗。C14、C16、C27、C28 为有极性的聚合物电容，顶视第 1 脚在左，接正极。C17 也须核极性。
4. **壳体**　顶盖 H4 螺柱靠 PCB 的 2.1 mm 段改为外径 4.5 mm、孔径 2.8 mm，局部标称壁厚 0.85 mm，给 U14 让位。检查打印公差、螺柱强度、跳线弯折和插座插拔空间。采集棒模型仅按 24 × 44 × 10.6 mm 本体建模，需量实际裸棒。

## 载板启动

1. 断电检查各电源对地阻值、U1.1 与载板主 5 V 无直连、USB-A 电源和地极性。先不插 Mini B 和外设，用带限流和 CC 档位控制的 5 V 测试源验证 J1 两个方向。检查默认档、1.5 A 档是否保持关闭，3 A 档是否稳定启动，示波器记录 MAIN_EN、VBUS_5V 和浪涌。确认 J_HOST 空载未接通。
2. 断电安装 Mini B。用约 5 cm、无 E-Marker、带数据的被动 USB 2.0 C-to-C 短线连接 J_HOST 和 Mini B 自带口。**J_HOST 只接 Mini B，不接电脑。** Mini B 在供电上是受电端，数据上必须在 Linux 强制 Host。此固定接法未验证通用 USB-C 数据角色协商。实测两端正反插、启动及电压跌落。
3. 切 Host 前先验证独立管理通道。J5 只接适配电平的 TX、RX、GND，先确认 UART2 已启用。需要 ADB 时断电拆除内部跳线，再由电脑连接 Mini B 本体。Hub 和同口 ADB 不能同时使用。固件 v0.8.2 的设备树要求和命令见[启动步骤](../v3.6.1/README.md#载板启动)，本次未刷机。
4. 验证 U4 冷热启动和 480 Mbit/s 枚举，逐个接入采集棒、后置负载及 Wi-Fi。记录 USB-A 热插拔、电子负载过流和恢复时的 PORT_5V、MINI_5V、WIFI_3V3、F1 与 U8 温升及 USB 掉线情况。分别检查 SW2 冷启动恢复、SW3 四档 ADC、SW1 锁定、HID 键鼠、无线 ACK、OLED 和 ATX 光耦动作。先用万用表确认 ATX 输出和上电状态，再接主板。

现有 Mini B 镜像此前检查时 USB 为 peripheral，UART4、SPI0、I²C3 均未启用，未确认 RTL8821CU 和 USB 录音驱动可用。须先配置并验证镜像，不能直接照用旧版供电说明。

## 验证边界与复现

通过 HexHub 连接 Windows 服务器，三轮执行 KiCad 10.0.9 铺铜与 DRC，修正接地焊盘连接和丝印重叠。最终报告中的 88 条警告全部为服务器未配置自定义 Luckfox_KVM 封装库，无法对照库文件。工程中的[原理图](pcb/luckfox_kvm_carrier.kicad_sch)是说明框图，缺少独立器件网表，无法据此完成有效 ERC。DRC 不验证阻抗、眼图、电源瞬态或实物尺寸。

在仓库根目录运行 `python3 hardware/scripts/verify_v362.py`，回读制造包、DRC、关键引脚、BOM、CPL 及外壳报告。重建时将 `KVM_CAD_OUTPUT` 指向单独的暂存目录，运行 [PCB 生成器](../scripts/gen_carrier_v36_4layer_kicad.py)。电源器件和布线位于 [power_v362.py](../scripts/power_v362.py)。生成器只生成未铺铜 PCB，需在 Windows 按[同一组 KiCad 命令](../v3.6.1/README.md#固件与复验)重新铺铜、检查、导出及打包。将 `LUCKFOX_STEP` 设为 Mini B STEP 路径后运行[外壳生成器](../scripts/gen_enclosure_v35_wifibt_3d.py)。每次重新生成后应更新比对图和哈希。
