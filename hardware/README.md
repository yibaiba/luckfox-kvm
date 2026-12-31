# Luckfox Pico Mini B IP KVM — Carrier Board & Enclosure (`v3.6` 4 层沉金 `JLC04161H-7628` · 全量审校量产版)

> **v3.6 4 层沉金量产亮点**：在保持整机 **83.0 × 70.0 × 29.0 mm（168.5 cm³）** 体积完全不变、100% 免支撑打印的前提下，全面升级为 **4 层沉金（ENIG）`JLC04161H-7628` 叠层**（完美适配嘉立创免费 **`2-4层沉金 EDA专用券`**），完成全链路硬件 P0/P1 深度审校修复，并通过**官方 KiCad 10.0.9 4 层 DRC（`ERRORS: 0 · UNCONNECTED: 0`）与 `294/294` 焊盘逆时针往返自检（最大误差 `0.00000 mm`）**！
>
> 1. **4 层沉金专业叠层（`JLC04161H-7628`，L1-L2 介质 `0.2104 mm`）**：
>    - **L1 (`F.Cu`)**：信号 + **`0.32 mm` 实算 50 Ω 射频微带 (`RF_ANT`, `2.64 mm` 直线)** + **`0.19 mm / 0.15 mm` 90 Ω USB 2.0 差分对** + `J_ANT` 中心焊盘 L1 铜皮禁布区 + `U8` 顶层散热铺铜；
>    - **L2 (`In1.Cu`)**：**100% 完整无割裂实心 `GND` 参考地平面**（严格避让 `X ≤ 10.20 mm` ATX 隔离区）；
>    - **L3 (`In2.Cu`)**：**3 块独立大电流电源平面**（`VBUS_5V` 主电源、`VBUS_EXT` 5A+ 后置接口、`WIFI_3V3` 散热供电岛）；
>    - **L4 (`B.Cu`)**：次级信号 + 缝合 GND 铺铜 + 镜像背面丝印（`J2/J3/J5` 接口标注）。
> 2. **板载双频 Wi-Fi 5 + 蓝牙 4.2（零外凸 + 钽电容稳压抗突发）**：`SL2.1A` Hub Port 4 直连 **`U7` `BL-M8821CU1`（`C9900083656`，Realtek `RTL8821CU`，2.4G/5G 双频 433 Mbps + BT 4.2，兼容 `BL-M8723DU1` `C9900025010`）**；5 GHz 连手机热点与板载 2.4G `SI24R1` 零互扰。独立 **`U8` `AMS1117-3.3`（`C6186` 基础库）** 搭配 **`C17` `100µF/6.3V` Case-B 钽电容（`C16133` 基础库，3.3V 下 52% 安全降额，提供真实 ESR 稳定环路）+ 6 颗热过孔 + `C20` `10µF` 近端退耦**，轻松吃下 Wi-Fi TX 突发电流；`U7.2` 经 `2.64 mm × 0.32 mm` 50 Ω 直线微带接 **`J_ANT` `U.FL/IPEX-1`（`C88373`）**。
> 3. **全接口机械极性与防反灌加固（零烧板风险）**：
>    - **`J_CAP` (`C2345`) 与 `J_EXT1` (`C2761534`)**：按官方 KiCad 10 库与原厂 PDF 逐脚核验全部电源/D-/D+/GND 极性及 **`Ø2.30 mm` 屏蔽卡扣孔（`J_EXT1` `5.68 mm` 跨距）** 并加入脚本级极性断言；
>    - **`J4` (`SI24R1 / NRF24L01+` 2×4 母座)**：标准化为淘宝最常见的**标准底插模块（元器件朝上、板载 PCB 天线朝后壁外侧）**，外排 `1:GND / 3:CE / 5:SCK / 7:MISO`，内排 `2:3V3 / 4:CSN / 6:MOSI / 8:IRQ`（`det = +6.45 > 0`）；
>    - **防倒灌与精细分压**：`UART4_TX` 与 `CH9329` 之间改用 **`D1` `B5819W` 肖特基防反灌二极管（`C8598` 基础库）+ `R22` 10kΩ**，彻底杜绝目标机 5V 通过串口倒灌关机态 Luckfox 3.3V IO；`CH9329 TXD` 分压改用 **`R11 = 6.8kΩ`（`C23212` 基础库）** 确保 5.25V 上限下 `≤ 3.12V`；`C9 (HUB_1V8)` 升至 `10µF`；`C10/C11` 晶振负载电容校准为 **`33pF` C0G（`C1663` 基础库，严格匹配 `CL = 20pF`）**；`SW2` BOOT 旁近端串入 **`R23` 1kΩ ESD 限流电阻**；`R7` 调整为 `330Ω` 提升蓝灯亮度。
> 4. **ATX 隔离安全 + 机械加固 + 零重复扩展费 BOM**：
>    - `H3` 升级为真正的**非金属化孔（`NPTH` `Ø3.0 mm`，`NPTH.drl` 独立 1 孔）**，全 4 层在 `X ≤ 10.20 mm` 严格隔离 ATX 光耦区；
>    - `SW3` 实体 4 档开关新增 **2 颗 `Ø1.50 mm` 金属外壳固定脚（`±6.40 mm`）**，`R19` 优化为 **`3.3kΩ`（`C22978` 基础库）** 令 4 档 ADC 间隔扩大至 `276` 格；
>    - 全板丝印补齐器件外框、Pin-1 圆点、阴极杠（`D1/D2/LED1/LED2`）及钽电容 `+` 正极标记（`C17`）；`BOM_JLCPCB.csv` 合并去重为 **38 行**（新增器件 100% 选用立创基础库，零多余换料费）。

---

## 1. 侧面 4 档硬件主机开关 `SW3`（1.8V ADC 梯形分压实算，`v3.6` 均匀化升级）

使用已实板 `adb` 核验开启的 `/sys/bus/iio/devices/iio:device0/in_voltage1_raw`（`10-bit 0..1023`，`scale = 1.7578 mV/step`），由 `R18 (5.1kΩ, C23186)` 上拉至 `1V8_OUT (Pin 22)` 并加 `C15 (100nF, C14663)` 抗抖滤波及 `C21 (100nF)` 近端旁路：

| 物理拨钮档位（外侧刻字） | 硬件接法 | 理论电压 / ADC 读数 | `v0.8.1` 固件判定区间 | 切换后目标后端 |
| :---: | --- | :---: | :---: | --- |
| **档位 0 (`W`)** | `T1 -> GND (0 Ω)` | `0.00 V` / **`0`** | `0 .. 200` | 有线 `CH9329` USB-C (`J_HID`) |
| **档位 1 (`1`)** | `T2 -> R19 3.3kΩ (C22978)` | `0.71 V` / **`402`** | `201 .. 539`（亦兼容旧版 4.7kΩ=`491`） | 无线 2.4G `CH1` 橙色接收器 (`76 MHz`) |
| **档位 2 (`2`)** | `T3 -> R20 10kΩ (C25804)` | `1.19 V` / **`678`** | `540 .. 849` | 无线 2.4G `CH2` 青色接收器 (`80 MHz`) |
| **档位 3 (`3`)** | `T4 -> 悬空 (R18 上拉 1.8V)` | `1.80 V` / **`1023`** | `850 .. 1023` | 无线 2.4G `CH3` 绿色接收器 (`84 MHz`) |

> **贴焊提示**：不同厂商 `SK-14D01-G040` 公共脚位置偶有差异，手工焊接 `SW3` 前请用万用表通断档复核 `Pin1 = COM`。

---

## 2. 生产与装配核验实测结果（`v3.6` 4 层沉金版）

### 2.1 官方 KiCad 10.0.9 4 层 DRC、Gerber 导出与往返核验（实测）
- **板框与叠层**：L 型 **78.0 × 65.0 mm**，**4 层 FR-4 1.6 mm，沉金（ENIG），`JLC04161H-7628`（外层 1 oz / 内层 0.5 oz）**
- **封装 / 走线 / 过孔**：**74 个封装（61 SMT + 9 THT + 4 安装孔），253 段走线 + 240 颗过孔**，合并去重后 **`BOM_JLCPCB.csv` 仅 38 行**、**`CPL_JLCPCB.csv` 61 颗贴片器件**
- **官方 KiCad 10.0.9 C++ DRC（`kicad-cli pcb drc --refill-zones`）**：**`ERRORS: 0`（零错误）· `UNCONNECTED: 0`（零未连接，全 4 层铺铜与全网 100% 连通）**，详见 [`kicad_drc.json`](./pcb/kicad_drc.json)
- **嘉立创 4 层量产 Gerber + 钻孔打包**：[`luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip`](./pcb/luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip)（**14 个标准 Protel 文件**：含 `F_Cu.gtl`、`In1_Cu.g1`、`In2_Cu.g2`、`B_Cu.gbl`、`PTH.drl` 326 孔、`NPTH.drl` 1 孔、阻焊/钢网/丝印/板框/gbrjob）
- **KiCad 10 CCW 坐标往返自检**：**PASSED（`294/294` 焊盘全部验证，最大误差 `0.00000 mm`）**
- **实测最小电气间距**：线到线 **`0.180 mm`** / 线到焊盘 **`0.160 mm`** / 过孔间距 **`0.167 mm`**（全面优于嘉立创 4 层 `0.09–0.127 mm` 工艺下限）
- **射频与 6 组 90 Ω USB 2.0 差分对实测**：
  - `RF_ANT`（`U7.2` → `J_ANT.2` U.FL 50 Ω 微带）：**`2.64 mm` 直线 × `0.32 mm` 线宽**（正下方为完整 L2 `GND` + `J_ANT` 中心焊盘 L1 铜皮禁布）
  - `USB_P4`（板载 `BL-M8821CU1` 双频 Wi-Fi 5 + BT 4.2）：`16.27` / `13.42 mm`（**Δ = 2.85 mm**）
  - `USB_P2`（后置空余 USB-A 下层）：`37.07` / `36.39 mm`（**Δ = 0.68 mm**）
  - `USB_P1`（内部采集棒 `J_CAP`）：`45.21` / `38.43 mm`（**Δ = 6.78 mm**）
  - `USB_P3`（后置空余 USB-A 上层）：`44.19` / `36.84 mm`（**Δ = 7.35 mm**）
  - `USB_H`（上行 Hub `J_HOST`）：`33.63` / `28.36 mm`（**Δ = 5.27 mm**）
  - `USB_HID`（CH9329 12Mbps 全速 + `USBLC6-2SC6` 穿通 ESD）：`31.12` / `18.50 mm`

### 2.2 嘉立创 4 层沉金 + 3D 打印免费券下单参数（实测匹配）
- **PCB 打样（使用每月免费 `2-4层沉金 EDA专用券`）**：
  - 上传文件：[`luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip`](./pcb/luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip)
  - 参数选择：**4 层板** · 尺寸 `78.0 × 65.0 mm` · 板厚 `1.6 mm` · 层压结构 **`JLC04161H-7628`** · 表面工艺 **沉金（ENIG）** · 外层 1 oz / 内层 0.5 oz · 阻焊绿色（或哑光黑）
  - 如需嘉立创 SMT 贴片：直接上传 [`BOM_JLCPCB.csv`](./pcb/BOM_JLCPCB.csv) + [`CPL_JLCPCB.csv`](./pcb/CPL_JLCPCB.csv)（61 颗全单面 Top 贴装；9 颗通孔接插件留手焊，零双面贴片费）
- **3D 打印外壳（使用 `3D打印高值材料免费券`）**：
  - 上传文件：[`case_bottom.stl`](./enclosure/case_bottom.stl)（`17.06 cm³`, `shells=1`, watertight）+ [`case_top.stl`](./enclosure/case_top.stl)（`21.33 cm³`, `shells=1`, watertight）
  - 两件合计 **`38.39 cm³`（`< 70 cm³`）**，单件外廓 `≤ 83 × 70 × 15.6 mm`（`< 10 cm`），壁厚 `≥ 0.90 mm`、散热槽 `≥ 1.60 mm`；20 组 OpenCASCADE B-Rep 真实装配干涉审计 **全部 `0.0000 mm³`**！

---

## 3. 散件采购清单与防踩坑指南（照着买绝不踩坑）

1. **2.4G 无线模块（插在 `J4` 2×4 母座，约 ¥3–5）**：
   - 买淘宝销量最多的 **「迷你 `SI24R1` / `NRF24L01+` 2.4G 无线模块（黑色小板，底面 2×4 直排针，尺寸约 15×29 mm）」**。
   - **安装方向（防插反）**：**元器件芯片面朝上，板载金色蛇形 PCB 天线朝后壁外侧**，针脚向下直接垂直插进 `J4` 2×4 母座（针序：`Pin1 GND` 位于靠近左上/芯片角方焊盘）。**不要买反插/带 SMA 底座或 1.27 mm 贴片版**。
2. **内置双频 FPC 天线（接 `J_ANT`，约 ¥3）**：
   - 买 **1 代 IPEX（U.FL）接口、2.4G / 5G 双频背胶 FPC 柔性天线**（尺寸 `≤ 32 × 7 mm`，馈线长 `8–10 cm`），扣到 `J_ANT` 后平整贴在**顶盖左侧塑料内壁**。
3. **2.4G 目标机迷你接收器（插目标电脑，1~3 个，约 ¥8/个）**：
   - `CH552G` + `SI24R1` 迷你 USB 2.4G 接收器（可选配橙/青/绿区分 `CH1/CH2/CH3`，闲置时可收纳进外壳侧边 3 槽弹匣）。
4. **内置 HDMI 采集棒（插在板内 `J_CAP`，约 ¥20–35）**：
   - 标准紧凑直插型 **`MS2109`**（¥20，1080p30）或 **`MS2130`**（¥35，USB 3.0 1080p60 + 48kHz USB 音频），裸棒最大轮廓兼容 `≤ 56 × 23 × 10 mm`。
5. **正面 5 cm USB-C OTG 短跳线（Luckfox USB-C ↔ 载板 `J_HOST`，约 ¥5）**：
   - 选 **普通无 E-Marker 芯片的 5 cm 扁平 USB 2.0 C-to-C 数据短线**（勿买纯充电线，尽量避开带 E-Marker 的 100W/240W PD 线）。
6. **五金紧固件与手焊接插件（约 ¥8）**：
   - **4× `M2.5 × 25 mm`（或 `24 mm`）杯头内六角螺丝**（固定主板 `H1..H4`）+ **1× `M2.5 × 16 mm`**（固定前右独立立柱 `H_FR`）+ **5× `M2.5 × 4 mm`（OD `3.5 mm`）黄铜热熔滚花螺母**。
   - **手焊通孔接插件**：`2× 1×11P 2.54mm 高 8.5mm 母座`（插 Luckfox）、`1× 2×4P 2.54mm 高 8.5mm 母座`（`J4`）、`1× 1×4P 弯针`（`J2` ATX）、`1× 1×4P 弯母座`（`J3` OLED）、`1× 1×3P 弯针`（`J5` UART2）、`1× SK-14D01-G040`（`SW3`）、`1× SK12D07VG4`（`SW1` `C393937`）、`1× C2345`（`J_CAP`）、`1× C2761534`（`J_EXT1` 双层 USB-A）。

---

## 4. 内置 Wi-Fi 5 + 蓝牙 4.2 驱动与手机热点共享说明

- **蓝牙（`btusb`）**：Luckfox Pico Mini B 出厂内核**已内置 `btusb`**，`BL-M8821CU1` 上电后蓝牙设备可直接识别（放 `rtl8821cu_fw.bin` / `rtl8821cu_config.bin` 至 `/lib/firmware/rtl_bt/`，配合固件 `v0.8.1` 可实现无网 BLE 配网 + 蓝牙键鼠 HOGP）。
- **Wi-Fi 5（`rtl8821cu` / `rtl8723du`）**：Mini B 出厂镜像默认未内置 USB Wi-Fi `.ko`，需在 Luckfox Linux 5.10 SDK 中交叉编译 `8821cu.ko`（或选择 `BL-M8723DU1` 编译 `8723du.ko`）放入板子后 `insmod` 即可连上手机 5 GHz 热点。
- **可选：把手机热点转供目标电脑上网**：在空余的后置 `J_EXT1` 插一只 USB 转 RJ45 网卡接目标电脑，编译内核时一并勾选 `r8152`/`cdc_ether` + `NF_NAT` 即可配合系统自带 `dnsmasq` 转发手机网络给目标主机。

---

## 5. 文件清单

- **PCB 工程与嘉立创下单文件**（[`pcb/`](./pcb/)）：[**`luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip`**](./pcb/luckfox_kvm_carrier_v36_4L_ENIG_JLCPCB_Gerber.zip) · [`BOM_JLCPCB.csv`](./pcb/BOM_JLCPCB.csv) · [`CPL_JLCPCB.csv`](./pcb/CPL_JLCPCB.csv) · [`luckfox_kvm_carrier.kicad_pcb`](./pcb/luckfox_kvm_carrier.kicad_pcb) · [`.kicad_pro`](./pcb/luckfox_kvm_carrier.kicad_pro) · [`.kicad_sch`](./pcb/luckfox_kvm_carrier.kicad_sch) · [`kicad_drc.json`](./pcb/kicad_drc.json)
- **3D 打印与装配模型**（[`enclosure/`](./enclosure/)）：[`case_bottom.stl`](./enclosure/case_bottom.stl) · [`case_top.stl`](./enclosure/case_top.stl) · [`luckfox_kvm_assembly_lite.step`](./enclosure/luckfox_kvm_assembly_lite.step) · [`luckfox_kvm_assembly.glb`](./enclosure/luckfox_kvm_assembly.glb) · [`luckfox_kvm_exploded.glb`](./enclosure/luckfox_kvm_exploded.glb) · [`enclosure_audit.json`](./enclosure/enclosure_audit.json)
- **渲染预览图**（[`renders/`](./renders/)）：[`kicad_render_top.png`](./renders/kicad_render_top.png) · [`kicad_render_bottom.png`](./renders/kicad_render_bottom.png) · [`pcb_preview.png`](./renders/pcb_preview.png) · [`schematic_preview.png`](./renders/schematic_preview.png) · [`enclosure_views.png`](./renders/enclosure_views.png) · [`enclosure_section.png`](./renders/enclosure_section.png)
- **参数化生成脚本**（[`scripts/`](./scripts/)）：[`gen_carrier_v36_4layer_kicad.py`](./scripts/gen_carrier_v36_4layer_kicad.py) · [`gen_enclosure_v35_wifibt_3d.py`](./scripts/gen_enclosure_v35_wifibt_3d.py)

---

## 6. 一键启用硬件 4 档秒切 + 2.4G + 音频/OLED/BLE/mDNS（`v0.8.1`）

```bash
# 1) 在 Luckfox 上开启 UART4（有线 CH9329）、SPI0（无线 SI24R1）、I2C3（OLED）与 USB Host
luckfox-config
echo host > /sys/devices/platform/ff3e0000.usb2-phy/otg_mode

# 2) 启动 v0.8.1 满配驱动（GPIO 编号已与 v3.6 载板硬件逐脚对齐：RO=gpio54, ATX_PWR=gpio56, ATX_RST=gpio57）
luckfox-kvm \
  --mode dual \
  --uart /dev/ttyS4 \
  --baud 9600 \
  --spi /dev/spidev0.0 \
  --switch-adc /sys/bus/iio/devices/iio:device0/in_voltage1_raw \
  --video /dev/video0 \
  --ro-gpio /sys/class/gpio/gpio54/value \
  --atx-pwr-gpio /sys/class/gpio/gpio56/value \
  --atx-rst-gpio /sys/class/gpio/gpio57/value
```
