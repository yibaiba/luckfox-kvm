# Luckfox Pico Mini B KVM 载板与外壳 v3.6.3（手焊友好全贴片版）

2026-12-31 · **推荐自制打样版（工程样板，尚未实装首板）。** 本版综合了 v3.6.1 的易用性与 v3.6.2 的高价值电气保护，同时彻底解决 **1.6 mm 板厚 USB-C 短脚隐患** 与 **无引脚 WSON/3A 锁死电源门槛**，专为**加热台（如 946C）+ 刀头烙铁手焊**与**任意普通 5 V 电源即插即用**优化。只配套使用同版 PCB、BOM、CPL 和外壳，勿与旧版混用。

## 相比 v3.6.1 / v3.6.2 的核心升级

1. **三口统一全贴片 USB-C（`GCT USB4110-GF-A` · 立创 `C5143397`）**：
   - `J1`（供电）、`J_HOST`（接 Mini B）、`J_HID`（接目标机）全部统一为 **16P 全贴片顶装型（All-SMT）**，彻底消除旧版 `C2765186`（推荐 0.8 mm 板厚）与 `C283540` 在 1.6 mm 四层板上的插脚缩进问题。
   - 4 个大面积鸥翼贴片外壳焊盘（`2.00 × 2.18 mm`）+ 2 个 `Ø0.65 mm` 非金属化塑料定位孔，**5 A VBUS / 20,000 次插拔寿命**，946C 加热台一次回流即可自对准焊牢；12 颗 `0.50 mm` 后排引脚全露在顶面，刀头加助焊剂拖焊极易返修。
2. **零无引脚 WSON/QFN 芯片，任意 5 V 电源即插即用**：
   - 移除 v3.6.2 的 `U10/U11 (TLV3012)` CC 3 A 锁死门槛及两颗无引脚 `WSON` 芯片（`U12 TPS22975` / `U13 TPS25821`）。
   - `J1` 使用标准 `5.1 kΩ` 双 CC 下拉（`R1/R2`），**普通 5 V/2 A+ 手机充电头、电脑 USB 3.0 / Type-C 口，无论 C-to-C 还是 A-to-C 线都能直接开机工作**（无 PD 升压，严禁直输 9 V/12 V 固定高压）。
3. **保留全部高价值、全露出引脚电气加固**：
   - **Mini B 防倒灌保护（`D1` `B5819W` `C8598` SOD-123 基础库 + `C29` `10 µF`）**：`VBUS_5V → D1(A→K) → MINI_5V (U1.1)`，即使忘记拔掉 `J1` 直接插 Mini B 本体调试口，肖特基二极管也能阻断 ADB 5 V 反灌整块载板。
   - **USB-A 软启动与限流保护（`U14` `TPS2553DBVR` `C55266` SOT-23-6 + `R27` `20 kΩ` + `C14/C16` `2×100 µF` 低 ESR 聚合物电容 `C156457`）**：为内部采集棒 `J_CAP` 与后置双口 `J_EXT1` 提供 **1.295 A 典型限流** 与热插拔防跌落储能，短路不会拉死 Mini B，且 SOT-23-6 全为露脚鸥翼封装，加热台/刀头零难度。
   - **Hub `U4 (SL2.1A)` 严格按原厂图 18 修正**：移除晶振外部 `C10/C11`，第 11 脚增加 `R24 (4.7 Ω)` + `C7 (4.7 µF)` 电源滤波，第 13/14 脚各配 `4.7 µF + 100 nF` 就近退耦。
   - **串口真 `Ioff` 隔离（`U9` `TXU0202DCUR` `C5186957` VSSOP-8）**：彻底杜绝目标机 `VBUS_HID` 经 `CH9329` 倒灌关机态 Mini B `UART4`。
   - **按键与拨动开关精确校准**：`SW2` 串联 `R23 = 100 Ω`（与 Mini B 官方原理图一致）；`SW3` 计入 Mini B 内置 `R8 = 10 kΩ` 上拉后优化为 **`R19 = 2.2 kΩ (C4190 基础库)` / `R20 = 6.8 kΩ (C23212 基础库)`**，4 档理论 ADC 居中落在 **`0 / 403 / 683 / 1023`**（每档距边界余量均 `> 128` 格，完美兼容 `v0.8.2` 固件阈值 `0..200 / 201..539 / 540..849 / 850..1023`）。

---

## 制造与外壳文件

| 用途 | 文件 | 实测规格与验证结果 |
|---|---|---|
| **PCB 下单** | [Gerber ZIP](pcb/luckfox_kvm_carrier_v363_4L_ENIG_JLCPCB_Gerber.zip) · [KiCad PCB](pcb/luckfox_kvm_carrier.kicad_pcb) · [工程配置](pcb/luckfox_kvm_carrier.kicad_pro) · [原理框图](pcb/luckfox_kvm_carrier.kicad_sch) | 78.0 × 65.0 mm L 型，**4 层 1.6 mm，沉金（ENIG），`JLC04161H-7628`**，外层 1 oz / 内层 0.5 oz，14 个标准 Protel + G85 文件 |
| **顶面贴片 / 备料** | [SMT 专用 BOM](pcb/BOM_SMT_JLCPCB.csv) · [CPL 坐标](pcb/CPL_JLCPCB.csv) | **32 行 SMT 物料，66 颗全单面顶装**（0 颗 WSON/QFN），CPL 以左下角为原点 |
| **完整采购与手焊** | [完整 BOM](pcb/BOM_JLCPCB.csv) · [布局与网络 JSON](pcb/carrier_layout.json) | 共 **41 行**（32 行 SMT + 9 个 THT 接插件）；`U1` 需两条 `1×11P 2.54 mm 高 8.5 mm` 母座 |
| **3D 打印外壳** | [底壳 STL](enclosure/case_bottom.stl) · [顶盖 STL](enclosure/case_top.stl) · [装配 STEP](enclosure/luckfox_kvm_assembly_lite.step) · [装配 GLB](enclosure/luckfox_kvm_assembly.glb) | 外形 **83.0 × 70.0 × 29.0 mm**，双件均为水密单壳，材料合计 **`38.36 cm³`**（`< 70 cm³` 适配嘉立创 3D 免费券），免支撑打印 |
| **渲染与审查报告** | [KiCad 顶面渲染](pcb/kicad_render_top.png) · [KiCad 背面渲染](pcb/kicad_render_bottom.png) · [外壳四视图](enclosure/enclosure_views.png) · [三向剖视图](enclosure/enclosure_section.png) · [KiCad DRC](pcb/kicad_drc.json) · [3D 干涉报告](enclosure/enclosure_audit.json) | **KiCad 10.0.9 DRC：`0 错误 · 0 未连接 · 0 丝印警告`**（79 条常规内置封装库提醒）；**20 组 B-Rep 装配干涉全部 `0.0000 mm³`** |

- **Gerber ZIP SHA-256**：`06ebfa0d8dedf13b316ef31f1ddd0c6877fdd91ce6cd8a4c75226c165a8b03a9`
- **自动化回读校验（`python3 hardware/scripts/verify_v363.py`）**：
  - 14 个文件 CRC 校验全部通过；
  - 回读 **320/320 铜焊盘**精确坐标与 Gerber X2 网络属性 100% 匹配；
  - **315 个金属化孔槽**（含 `240` 过孔、`2` 个 `SW1` G85 椭圆槽，**0 个 USB-C 槽孔**）+ **7 个非金属化孔**（`H3` `Ø3.0 mm` + 6 个 `USB4110` `Ø0.65 mm` 定位孔）；
  - `U8` 6 颗热过孔 100% 位于钢网开窗外部，无漏锡风险；
  - 最小电气间距：线-线 **`0.185 mm`** / 线-焊盘 **`0.158 mm`** / 过孔 **`0.161 mm`**。

---

## 嘉立创下单参数与手焊建议

### 1. PCB 与 3D 打印下单（适配免费券）
- **PCB**：上传 [luckfox_kvm_carrier_v363_4L_ENIG_JLCPCB_Gerber.zip](pcb/luckfox_kvm_carrier_v363_4L_ENIG_JLCPCB_Gerber.zip) → **4 层** · `78 × 65 mm` · 板厚 `1.6 mm` · 层压 **`JLC04161H-7628`** · 工艺 **沉金（ENIG）** · 阻焊默认绿色或哑光黑（4 层沉金券可免板费；如自焊请顺手加一张无框钢网，约 ¥15，刷锡膏效率极高）。
- **外壳**：上传 [case_bottom.stl](enclosure/case_bottom.stl)（`17.05 cm³`）与 [case_top.stl](enclosure/case_top.stl)（`21.31 cm³`），合计 `38.36 cm³`，选 `LEDO 6060` 树脂或 `MJF PA12` 尼龙均可直接免支撑打印。

### 2. 946C 加热台 + 刀头烙铁手焊要点
- **极性核对**：`D1 (B5819W)`、`D2 (SMBJ5.0A)`、`LED1/LED2` 丝印均标有左侧阴极杠（Pin 1 在左）；`C14/C16`（聚合物电容）与 `C17`（钽电容）正极 `+` 均在左侧。
- **三颗 `USB4110-GF-A` (`C5143397`)**：先刷薄锡膏（或给 4 颗大壳脚和后排脚轻涂助焊剂），将插座底部 2 根塑料柱轻轻卡进板子 `Ø0.65 mm` 定位孔，上 946C 加热台（推荐 `Sn63/Pb37` 中温锡膏约 `215–225 °C`）回流即可自定心焊牢；冷却后如后排 `0.50 mm` 引脚偶发连锡，用助焊剂 + 刀头轻拖一次即清。
- **两个精细芯片**：`U9 (TXU0202DCUR, 0.5 mm 间距)` 与 `U7 (BL-M8821CU1, 邮票孔模块)` 均无底面隐藏焊盘，上加热台一次回流成型，肉眼即可全检焊点。
- **通孔接插件留最后手焊**：`U1`（两条 `1×11P 8.5 mm` 母座，插上 Mini B 对齐后再点焊两端防歪斜）、`J4`（`2×4P 8.5 mm` 母座，注意模块芯片面朝上、天线朝后壁）、`J_CAP`（`C2345`）、`J_EXT1`（`C2761534`）、`SW1`（`C393937`）、`SW3`（`C&K SK-14D01-G` 6 脚直插，焊前用万用表确认 1–3/2–4/3–5/4–6 导通）、`J2/J3/J5`。

---

## 首板通电检查清单

1. **断电测阻**：先不插 Mini B 和外设，万用表测 `VBUS_5V`、`MINI_5V`、`VCC_3V3`、`WIFI_3V3`、`PORT_5V`、`VBUS_HID` 对地无短路，且 `D1` 正向压降约 `0.2–0.35 V`（反向截止）。
2. **空载上电**：用普通 5 V 充电头或电脑 USB 口插 `J1`，绿灯暂不亮（`3.3 V` 来自 Mini B）；测 `VBUS_5V ≈ 5.0 V`、`MINI_5V ≈ 4.7–4.8 V`、`WIFI_3V3 ≈ 3.30 V`、`PORT_5V ≈ 5.0 V`、`J_HOST` VBUS 悬空无输出。
3. **装入 Mini B**：断电插好 Mini B，再用 5 cm 普通无 E-Marker USB 2.0 C-to-C 短线连接 Mini B USB-C 与 `J_HOST`。上电后绿灯 `LED1` 点亮，确认 `SL2.1A` 枚举采集棒 / `BL-M8821CU1` 蓝牙与后置双口，测试 `SW3` 四档 ADC 读数接近 `0 / 403 / 683 / 1023`、`SW2` 恢复键、`SW1` 只读锁及 `J_HID` 键鼠输出。
4. **切 Host 前提示**：Mini B 的 USB 口在连接 `J_HOST` 作为 USB Host 时无法同时走同口 ADB；建议提前验证 `J5`（`UART2` 串口）或 Wi-Fi/RNDIS 通道，刷机或使用 ADB 时请先断电并拔下内部短跳线。

---

## 重建与复验

```bash
# 本地校验已生成的 v3.6.3 Gerber / DRC / BOM / CPL / 3D 干涉报告
python3 hardware/scripts/verify_v363.py

# 重新生成未铺铜 PCB + BOM/CPL/预览（随后需用 KiCad 10 铺铜、DRC、导出 Gerber）
KVM_CAD_OUTPUT=hardware/v3.6.3 python3 hardware/scripts/gen_carrier_v363_4layer_kicad.py

# 重新生成 3D 外壳与 20 组 B-Rep 干涉报告
KVM_CAD_OUTPUT=hardware/v3.6.3 LUCKFOX_STEP=/path/to/Luckfox_Pico_Mini.step \
  python3 hardware/scripts/gen_enclosure_v35_wifibt_3d.py
```
