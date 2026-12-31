"""v3.6.3 Carrier PCB Generator — 4-Layer JLC04161H-7628 ENIG (78 x 65 mm)

Maker-friendly & production-verified sweet spot:
- 3x identical GCT USB4110-GF-A (LCSC C5143397) 16-pin ALL-SMT USB-C receptacles (official Rev B4 PDF verified):
  ZERO through-hole shell depth mismatch on 1.6mm 4-layer PCB, 5A VBUS, 20,000 mating cycles, hotplate reflow ready!
- ZERO pinless WSON/QFN packages (removed TLV3012/TPS22975/TPS25821): works with ANY 5V/2A+ charger OR PC USB 3.0/Type-C
  via C-to-C OR A-to-C cables, 100% hotplate + knife-tip soldering iron friendly!
- D1 (B5819W SOD-123 Basic C8598) prevents Mini B ADB-to-carrier backfeed into VBUS_5V.
- U14 (TPS2553DBVR SOT-23-6 C55266) + 200uF polymer storage protects J_CAP + J_EXT1 against hot-plug droop & shorts.
- U4 (SL2.1A) follows CoreChips Fig 18: NO C10/C11 load caps, R24 4.7R + C7 4.7uF on Pin 11, 4.7uF+100nF on Pins 13/14.
- U9 (TXU0202DCUR C5186957) true Ioff partial-power-down UART4 <-> CH9329 isolation.
- SW2 R23=100R (matches Mini B recovery button); SW3 R19=2.2k (C4190) / R20=6.8k (C23212) -> ADC 0 / 403 / 683 / 1023
  accounting for Mini B's internal 10k pull-up R8 (>128 counts margin on every detent!).
"""

import os, math, uuid, csv, json, heapq, re
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import matplotlib.patches as patches
from shapely.geometry import LineString, Point, Polygon, box

from pathlib import Path
import power_v363 as power
from routing_v363 import route_high_speed

OUT_DIR = Path(os.environ.get("KVM_CAD_OUTPUT", Path(__file__).resolve().parents[1] / "v3.6.3")) / "pcb"
OUT_DIR.mkdir(parents=True, exist_ok=True)


def uid():
    return str(uuid.uuid4())


BOARD_W  = 78.0
BOARD_H  = 65.0
CUT_X    = 47.0
CUT_Y    = 44.0
CORNER_R = 2.0

LF_X0 = 10.50
LF_Y0 = 1.00
LF_LEFT_X  = round(LF_X0 + 1.099, 2)   # 11.60 mm
LF_RIGHT_X = round(LF_X0 + 18.879, 2)  # 29.38 mm (exact 17.78 mm span)
LF_PIN1_Y  = round(LF_Y0 + 1.393, 2)   # 2.39 mm

ATX_ISO_X_MAX = 10.20
ATX_ISO_Y_MIN = 29.0
ATX_ISO_Y_MAX = 41.0
ATX_ISO_NETS = {"ATX_PWR_P", "ATX_PWR_N", "ATX_RST_P", "ATX_RST_N"}

NETS = [
    "", "GND", *power.NETS,
    "VBUS_EXT", "VBUS_5V", "VCC_3V3", "VBUS_HID", "WIFI_3V3", "WIFI_EN", "RF_ANT",
    "CC1_PWR", "CC2_PWR", "CC1_HOST", "CC2_HOST", "CC1_HID", "CC2_HID",
    "HUB_3V3", "HUB_1V8", "CH_V33",
    "XIN_12M", "XOUT_12M",
    "USB_H_DP", "USB_H_DM",
    "USB_P1_DP", "USB_P1_DM",
    "USB_P2_DP", "USB_P2_DM",
    "USB_P3_DP", "USB_P3_DM",
    "USB_P4_DP", "USB_P4_DM",
    "USB_HID_DP", "USB_HID_DM",
    "UART2_TX", "UART2_RX",
    "SPI0_CS0", "SPI0_CLK", "SPI0_MOSI", "SPI0_MISO", "RF_CE",
    "UART4_TX", "UART4_RX", "CH_RXD", "CH_TXD",
    "ATX_PWR", "ATX_RST", "ATX_PWR_LED", "ATX_RST_LED",
    "ATX_PWR_P", "ATX_PWR_N", "ATX_RST_P", "ATX_RST_N",
    "I2C3_SDA", "I2C3_SCL",
    "RO_SW", "STAT_LED", "STAT_LED_A", "PWR_LED_A",
    "RECOVERY_1V8", "SW2_BTN",
    "VCC_1V8", "ADC_SW", "SW3_T2", "SW3_T3",
]
NET_ID = {name: i for i, name in enumerate(NETS)}
USB_HS_NETS = {
    "USB_H_DP", "USB_H_DM",
    "USB_P1_DP", "USB_P1_DM",
    "USB_P2_DP", "USB_P2_DM",
    "USB_P3_DP", "USB_P3_DM",
    "USB_P4_DP", "USB_P4_DM",
    "USB_HID_DP", "USB_HID_DM",
}

LUCKFOX_PINS = {
    1:  ("MINI_5V",    "MINI_5V"),
    2:  ("GND",        "GND"),
    3:  ("3V3_O",      "VCC_3V3"),
    4:  ("GP0/TX2",    "UART2_TX"),
    5:  ("GP1/RX2",    "UART2_RX"),
    6:  ("GP2/CS0",    "SPI0_CS0"),
    7:  ("GP3/CLK",    "SPI0_CLK"),
    8:  ("GP4/MOSI",   "SPI0_MOSI"),
    9:  ("GP5/MISO",   "SPI0_MISO"),
    10: ("GP6/U4_RX",  "UART4_RX"),
    11: ("GP7/U4_TX",  "UART4_TX"),
    12: ("GP8/ATX_P",  "ATX_PWR"),
    13: ("GP9/ATX_R",  "ATX_RST"),
    14: ("GP10/SDA",   "I2C3_SDA"),
    15: ("GP11/SCL",   "I2C3_SCL"),
    16: ("GP12/RO_SW", "RO_SW"),
    17: ("GP13/LED",   "STAT_LED"),
    18: ("GP14/FREE",  ""),
    19: ("GP15/REC18", "RECOVERY_1V8"),
    20: ("GP16/ADC1",  "ADC_SW"),
    21: ("GND",        "GND"),
    22: ("1V8_OUT",    "VCC_1V8"),
}

# =============================================================================
# 2. Component Placement (L-Shaped 78 x 65 mm, 100% Exposed-Lead & All-SMT USB-C)
# =============================================================================
COMPONENTS = []


def add_comp(ref, value, fp, x, y, rot, pads, courtyard, lcsc, mount, desc, cpl_offset=0, silk_kind="box"):
    rad = math.radians(rot)
    ca, sa = math.cos(rad), math.sin(rad)
    abs_pads = []
    rot_90 = (int(round(rot)) % 180) == 90
    for item in pads:
        if len(item) == 8:
            num, lx, ly, pw, ph, drill, shp, net = item
            is_npth = False
        else:
            num, lx, ly, pw, ph, drill, shp, net, is_npth = item
        wx = round(x + lx * ca - ly * sa, 3)
        wy = round(y + lx * sa + ly * ca, 3)
        ww, wh = (ph, pw) if rot_90 else (pw, ph)
        abs_pads.append({
            "num": str(num), "lx": lx, "ly": ly, "wx": wx, "wy": wy,
            "w": pw, "h": ph, "ww": ww, "wh": wh,
            "drill": min(drill) if isinstance(drill, tuple) else drill,
            "slot": drill if isinstance(drill, tuple) else None, "shape": shp, "net": net, "npth": is_npth,
        })
    cy_w, cy_h = (courtyard[1], courtyard[0]) if rot_90 else courtyard
    kicad_rot = int(round((-rot) % 360))
    cpl_rot = int(round((-rot + cpl_offset) % 360))
    COMPONENTS.append({
        "ref": ref, "value": value, "fp": fp, "x": x, "y": y,
        "rot": rot, "kicad_rot": kicad_rot, "cpl_offset": cpl_offset, "cpl_rot": cpl_rot,
        "pads": abs_pads, "cy": courtyard, "cy_w": cy_w, "cy_h": cy_h,
        "lcsc": lcsc, "mount": mount, "desc": desc, "silk_kind": silk_kind,
    })


def smd_2pin(w_span, pw, ph, net1, net2):
    return [
        ("1", -w_span / 2, 0, pw, ph, 0.0, "roundrect", net1),
        ("2", +w_span / 2, 0, pw, ph, 0.0, "roundrect", net2),
    ]


def sop16(nets_1_to_16):
    pads = []
    for i in range(8):
        ly = round((i - 3.5) * 1.27, 3)
        pads.append((str(i + 1), -2.70, ly, 1.50, 0.65, 0.0, "roundrect", nets_1_to_16[i]))
    for i in range(8):
        ly = round((3.5 - i) * 1.27, 3)
        pads.append((str(i + 9), +2.70, ly, 1.50, 0.65, 0.0, "roundrect", nets_1_to_16[i + 8]))
    return pads


def sot23_6(p1, p2, p3, p4, p5, p6):
    return [
        ("1", -1.15, -0.95, 1.00, 0.50, 0.0, "roundrect", p1),
        ("2", -1.15,  0.00, 1.00, 0.50, 0.0, "roundrect", p2),
        ("3", -1.15, +0.95, 1.00, 0.50, 0.0, "roundrect", p3),
        ("4", +1.15, +0.95, 1.00, 0.50, 0.0, "roundrect", p4),
        ("5", +1.15,  0.00, 1.00, 0.50, 0.0, "roundrect", p5),
        ("6", +1.15, -0.95, 1.00, 0.50, 0.0, "roundrect", p6),
    ]


def sot223_ams1117(gnd_net, vout_net, vin_net):
    return [
        ("1", +2.97, +2.30, 2.50, 1.10, 0.0, "roundrect", gnd_net),
        ("2", +2.97,  0.00, 2.50, 1.10, 0.0, "roundrect", vout_net),
        ("3", +2.97, -2.30, 2.50, 1.10, 0.0, "roundrect", vin_net),
        ("4", -2.97,  0.00, 2.34, 3.60, 0.0, "roundrect", vout_net),
    ]


def ufl_r_smt_1(rf_net):
    return [
        ("1", +0.762, -1.475, 2.20, 1.05, 0.0, "roundrect", "GND"),
        ("2", -0.763,  0.000, 1.05, 1.10, 0.0, "roundrect", rf_net),
        ("3", +0.762, +1.475, 2.20, 1.05, 0.0, "roundrect", "GND"),
    ]


def bl_m8821cu1_22p(ant_net, vdd_net, dm_net, dp_net, en_net):
    return [
        ("1",  -6.10, -4.17, 1.51, 0.95, 0.0, "roundrect", "GND"),
        ("2",  -6.10, -2.17, 1.51, 0.95, 0.0, "roundrect", ant_net),
        ("3",  -6.10, +0.81, 1.51, 0.95, 0.0, "roundrect", ""),
        ("4",  -6.10, +2.97, 1.51, 0.95, 0.0, "roundrect", "GND"),
        ("5",  -2.70, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("6",  -1.43, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("7",  -0.16, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("8",  +1.11, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("9",  +2.38, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("10", +3.65, +6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("11", +6.10, +5.13, 1.51, 0.95, 0.0, "roundrect", vdd_net),
        ("12", +6.10, +2.33, 1.51, 0.95, 0.0, "roundrect", dm_net),
        ("13", +6.10, -1.17, 1.51, 0.95, 0.0, "roundrect", dp_net),
        ("14", +6.10, -3.70, 1.51, 0.95, 0.0, "roundrect", "GND"),
        ("15", +3.65, -6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("16", +2.38, -6.50, 0.88, 1.51, 0.0, "roundrect", en_net),
        ("17", +1.11, -6.50, 0.88, 1.51, 0.0, "roundrect", en_net),
        ("18", -0.16, -6.50, 0.88, 1.51, 0.0, "roundrect", en_net),
        ("19", -1.43, -6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("20", -2.70, -6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("21", -3.97, -6.50, 0.88, 1.51, 0.0, "roundrect", ""),
        ("22", -5.24, -6.50, 0.88, 1.51, 0.0, "roundrect", ""),
    ]


def usbc_16pin_usb4110(vbus_net, cc1_net, cc2_net, dp_net, dn_net):
    """Official GCT USB4110-GF-A (LCSC C5143397) Rev B4 All-SMT Top-Mount 16P USB-C.

    rot=0 opens LEFT (-X), mouth front edge at lx = -3.80 (flush with X=0 when placed at x=3.80).
    - Front shell SMT pads (S3/S4): 2.00 (X) x 2.18 (Y) at lx = -3.80 + 2.85 = -0.95, ly = +/-5.11 (10.22 span)
    - Rear  shell SMT pads (S1/S2): 2.00 (X) x 2.18 (Y) at lx = -0.95 + 3.93 = +2.98, ly = +/-5.11 (10.22 span)
    - 2x plastic locating pegs (0.63mm long, never protrude through 1.6mm PCB):
      Ø0.65 NPTH at lx = +2.98 - 0.50 = +2.48 (6.28 from mouth), ly = +/-2.89 (5.78 span)
    - 12 rear signal/power pads: 1.15 (X) x 0.60/0.30 (Y) starting at lx = +2.98 -> center lx = +3.555!
    """
    return [
        ("A1B12", +3.575, -3.20, 1.11, 0.60, 0.0, "roundrect", "GND"),
        ("A4B9",  +3.555, -2.40, 1.15, 0.60, 0.0, "roundrect", vbus_net),
        ("B8",    +3.555, -1.75, 1.15, 0.30, 0.0, "roundrect", ""),
        ("A5",    +3.555, -1.25, 1.15, 0.30, 0.0, "roundrect", cc1_net),
        ("B7",    +3.555, -0.75, 1.15, 0.30, 0.0, "roundrect", dn_net),
        ("A6",    +3.555, -0.25, 1.15, 0.30, 0.0, "roundrect", dp_net),
        ("A7",    +3.555, +0.25, 1.15, 0.30, 0.0, "roundrect", dn_net),
        ("B6",    +3.555, +0.75, 1.15, 0.30, 0.0, "roundrect", dp_net),
        ("A8",    +3.555, +1.25, 1.15, 0.30, 0.0, "roundrect", ""),
        ("B5",    +3.555, +1.75, 1.15, 0.30, 0.0, "roundrect", cc2_net),
        ("B4A9",  +3.555, +2.40, 1.15, 0.60, 0.0, "roundrect", vbus_net),
        ("B1A12", +3.575, +3.20, 1.11, 0.60, 0.0, "roundrect", "GND"),
        ("S1",    +2.98,  -5.11, 2.00, 2.18, 0.0, "roundrect", "GND"),
        ("S2",    +2.98,  +5.11, 2.00, 2.18, 0.0, "roundrect", "GND"),
        ("S3",    -0.95,  -5.11, 2.00, 2.18, 0.0, "roundrect", "GND"),
        ("S4",    -0.95,  +5.11, 2.00, 2.18, 0.0, "roundrect", "GND"),
        ("NP1",   +2.48,  -2.89, 0.65, 0.65, 0.65, "circle", "", True),
        ("NP2",   +2.48,  +2.89, 0.65, 0.65, 0.65, "circle", "", True),
    ]


def usba_female_ra_north(vbus_net, dm_net, dp_net):
    # JTJ C2345, opening towards -Y. Shield pitch 14.00 mm, Ø2.10 mm drills.
    return [
        ("1",  +3.50, +2.71, 1.60, 1.60, 0.95, "rect",   vbus_net),
        ("2",  +1.00, +2.71, 1.60, 1.60, 0.95, "circle", dm_net),
        ("3",  -1.00, +2.71, 1.60, 1.60, 0.95, "circle", dp_net),
        ("4",  -3.50, +2.71, 1.60, 1.60, 0.95, "circle", "GND"),
        ("S1", -7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
        ("S2", +7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
    ]


def usba_dual_stack_ra_south(vbus_net, dm_bot, dp_bot, dm_top, dp_top):
    return [
        ("1",  -3.50, -2.71, 1.50, 1.50, 0.95, "rect",   vbus_net),
        ("2",  -1.00, -2.71, 1.50, 1.50, 0.95, "circle", dm_bot),
        ("3",  +1.00, -2.71, 1.50, 1.50, 0.95, "circle", dp_bot),
        ("4",  +3.50, -2.71, 1.50, 1.50, 0.95, "circle", "GND"),
        ("5",  -3.50, -5.33, 1.50, 1.50, 0.95, "rect",   vbus_net),
        ("6",  -1.00, -5.33, 1.50, 1.50, 0.95, "circle", dm_top),
        ("7",  +1.00, -5.33, 1.50, 1.50, 0.95, "circle", dp_top),
        ("8",  +3.50, -5.33, 1.50, 1.50, 0.95, "circle", "GND"),
        ("S1", -6.57,  0.00, 3.20, 3.20, 2.30, "circle", "GND"),
        ("S2", +6.57,  0.00, 3.20, 3.20, 2.30, "circle", "GND"),
        ("S3", -6.57, -5.68, 3.20, 3.20, 2.30, "circle", "GND"),
        ("S4", +6.57, -5.68, 3.20, 3.20, 2.30, "circle", "GND"),
    ]


# --- 1. U1: Luckfox Pico Mini B Dual 1x11 2.54mm Female Header (H=8.5mm) ---
u1_pads = []
u1_cx = round((LF_LEFT_X + LF_RIGHT_X) / 2.0, 3)  # 20.49
u1_cy = round(LF_PIN1_Y + 5 * 2.54, 3)            # 15.09
for k in range(11):
    p_left = k + 1
    ly = round((k - 5) * 2.54, 3)
    u1_pads.append((p_left, -8.89, ly, 1.7, 1.7, 1.0, "rect" if p_left == 1 else "circle", LUCKFOX_PINS[p_left][1]))
    p_right = 22 - k
    u1_pads.append((p_right, +8.89, ly, 1.7, 1.7, 1.0, "circle", LUCKFOX_PINS[p_right][1]))
add_comp("U1", "Luckfox_Pico_Mini_B", "Socket_Luckfox_Pico_Mini_2x11_17.78mm",
         u1_cx, u1_cy, 0, u1_pads, (21.2, 28.4), "", "THT",
         "Luckfox Pico Mini B Dual 1x11 2.54mm Female Header (H=8.5mm, x2 hand solder)", silk_kind="u1_dual")

# --- 2. FAR-LEFT ZONE: LED1, J1 (GCT USB4110-GF-A 5V), SW2 (BOOT), LED2, J2 (ATX), J_HID ---
add_comp("LED1", "Green", "LED_0805_2012Metric", 7.8, 6.6, 0, smd_2pin(2.0, 1.1, 1.3, "GND", "PWR_LED_A"),
         (3.6, 1.9), "C2297", "SMT", "3.3V Power Indicator LED (KT-0805G Green, Pin1=Cathode Left)", silk_kind="diode_l")

add_comp("J1", "USB4110-GF-A", "USB_C_Receptacle_GCT_USB4110-GF-A",
         3.80, 14.60, 0, usbc_16pin_usb4110("VBUS_EXT", "CC1_PWR", "CC2_PWR", "", ""),
         (8.6, 12.8), "C5143397", "SMT",
         "External 5V 2A-3A Power USB-C (GCT USB4110-GF-A All-SMT 16P, any C-to-C/A-to-C, Left Wall)", cpl_offset=180, silk_kind="usbc")

sw2_pads = [("1", -3.60, 0, 1.80, 1.60, 0.0, "roundrect", "GND"), ("2", +3.60, 0, 1.80, 1.60, 0.0, "roundrect", "SW2_BTN")]
add_comp("SW2", "BOOT_REC_3x6", "SW_Tactile_SMD_3x6x2.5mm",
         5.4, 23.0, 0, sw2_pads, (9.4, 3.6), "C5116372", "SMT",
         "Recovery Boot Button 3x6x2.5mm (1.8V Safe GP15 via R23 100R -> GND)", silk_kind="sw_tact")
add_comp("LED2", "Blue", "LED_0805_2012Metric", 5.5, 26.8, 0, smd_2pin(2.0, 1.1, 1.3, "GND", "STAT_LED_A"),
         (3.6, 1.9), "C2293", "SMT", "KVM Activity / Lock Status LED (KT-0805B Blue, Pin1=Cathode Left)", silk_kind="diode_l")

# Clean Zero-WSON Dual-Source Auto-OR Power (D3/D4 SS54 -> F1 -> VBUS_5V), Anti-Backfeed D1, TVS & I2C under elevated U1!
add_comp("F1", "SMD1812P260TF", "Fuse_1812_4532Metric", 24.0, 3.2, 0, smd_2pin(4.2, 1.5, 3.1, "VBUS_OR", "VBUS_5V"),
         (6.2, 3.6), "C519813", "SMT", "1812 Resettable PTC Fuse 2.6A/12V protecting both J1 & J_HID OR-ed input (15mOhm)", silk_kind="box")
power.add_input(add_comp)
add_comp("C3", "10uF/25V", "C_0805_2012Metric", 24.8, 13.4, 0, smd_2pin(2.0, 1.1, 1.3, "VCC_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "Luckfox 3.3V Bulk Cap 10uF", silk_kind="smd2")
add_comp("C21", "100nF/50V", "C_0603_1608Metric", 24.8, 16.6, 0, smd_2pin(1.6, 0.9, 0.95, "ADC_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "Local SARADC_IN1 HF Filter Cap 100nF beside U1.20", silk_kind="smd2")
add_comp("R23", "100R", "R_0603_1608Metric", 9.4, 26.4, 90, smd_2pin(1.6, 0.9, 0.95, "SW2_BTN", "RECOVERY_1V8"),
         (3.2, 1.5), "C22775", "SMT", "Mini B recovery switch series resistor 100R (matches official schematic)", silk_kind="smd2")
add_comp("R1", "5.1k", "R_0603_1608Metric", 15.5, 15.8, 0, smd_2pin(1.6, 0.9, 0.95, "CC1_PWR", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J1 Power USB-C CC1 5.1k", silk_kind="smd2")
add_comp("R2", "5.1k", "R_0603_1608Metric", 19.5, 15.8, 0, smd_2pin(1.6, 0.9, 0.95, "CC2_PWR", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J1 Power USB-C CC2 5.1k", silk_kind="smd2")
add_comp("D2", "SMBJ5.0A", "D_SMB_DO-214AA", 17.5, 19.4, 180, smd_2pin(4.722, 2.05, 2.19, "VBUS_5V", "GND"),
         (7.0, 3.8), "C320217", "SMT", "5V 600W Unidirectional TVS (Pin1=Cathode Right VBUS_5V, Pin2=Anode GND)", silk_kind="diode_l")
add_comp("R3", "1k", "R_0603_1608Metric", 16.5, 23.6, 0, smd_2pin(1.6, 0.9, 0.95, "PWR_LED_A", "VCC_3V3"),
         (3.2, 1.5), "C21190", "SMT", "LED1 Power Current Limit 1k", silk_kind="smd2")
add_comp("R7", "330R", "R_0603_1608Metric", 16.5, 26.6, 0, smd_2pin(1.6, 0.9, 0.95, "STAT_LED_A", "STAT_LED"),
         (3.2, 1.5), "C23138", "SMT", "LED2 Blue Status Current Limit 330R (~2mA bright @ 3.3V)", silk_kind="smd2")
add_comp("R8", "4.7k", "R_0603_1608Metric", 24.2, 22.5, 0, smd_2pin(1.6, 0.9, 0.95, "VCC_3V3", "I2C3_SCL"),
         (3.2, 1.5), "C23162", "SMT", "I2C3 OLED SCL Pull-up 4.7k", silk_kind="smd2")
add_comp("R9", "4.7k", "R_0603_1608Metric", 24.2, 25.6, 0, smd_2pin(1.6, 0.9, 0.95, "VCC_3V3", "I2C3_SDA"),
         (3.2, 1.5), "C23162", "SMT", "I2C3 OLED SDA Pull-up 4.7k", silk_kind="smd2")


# Dual Isolated ATX Optos (EL357N C29981) + J2 90-deg ATX Header (Left Wall, 4-Layer Galvanic Moat!)
def sop4_opto(a, k, e, c):
    return [
        ("1", -2.9, -1.27, 1.6, 1.1, 0.0, "roundrect", a),
        ("2", -2.9, +1.27, 1.6, 1.1, 0.0, "roundrect", k),
        ("3", +2.9, +1.27, 1.6, 1.1, 0.0, "roundrect", e),
        ("4", +2.9, -1.27, 1.6, 1.1, 0.0, "roundrect", c),
    ]


j2_pads = [
    ("1", 0, -3.81, 1.7, 1.7, 1.0, "rect",   "ATX_PWR_N"),
    ("2", 0, -1.27, 1.7, 1.7, 1.0, "circle", "ATX_PWR_P"),
    ("3", 0, +1.27, 1.7, 1.7, 1.0, "circle", "ATX_RST_N"),
    ("4", 0, +3.81, 1.7, 1.7, 1.0, "circle", "ATX_RST_P"),
]
add_comp("J2", "ATX_4P_RA", "PinHeader_1x04_P2.54mm_Horizontal",
         3.5, 35.0, 0, j2_pads, (2.8, 10.4), "", "THT",
         "ATX Motherboard 90-deg Right-Angle 1x4 Header (1:PWR- 2:PWR+ 3:RST- 4:RST+)", silk_kind="hdr_v")
add_comp("U2", "EL357N_SOP4", "Opto_EL357N_SOP4", 10.2, 32.3, 180,
         sop4_opto("ATX_PWR_LED", "GND", "ATX_PWR_N", "ATX_PWR_P"),
         (7.8, 4.6), "C29981", "SMT", "ATX Power Optocoupler (EL357N SOP-4)", silk_kind="ic_pin1")
add_comp("U3", "EL357N_SOP4", "Opto_EL357N_SOP4", 10.2, 38.3, 180,
         sop4_opto("ATX_RST_LED", "GND", "ATX_RST_N", "ATX_RST_P"),
         (7.8, 4.6), "C29981", "SMT", "ATX Reset Optocoupler (EL357N SOP-4)", silk_kind="ic_pin1")
add_comp("R4", "330R", "R_0603_1608Metric", 16.2, 32.3, 270, smd_2pin(1.6, 0.9, 0.95, "ATX_PWR_LED", "ATX_PWR"),
         (3.2, 1.5), "C23138", "SMT", "ATX Power Opto Resistor 330R", silk_kind="smd2")
add_comp("R5", "330R", "R_0603_1608Metric", 16.2, 38.3, 270, smd_2pin(1.6, 0.9, 0.95, "ATX_RST_LED", "ATX_RST"),
         (3.2, 1.5), "C23138", "SMT", "ATX Reset Opto Resistor 330R", silk_kind="smd2")

# --- 3. J_HOST (Front-Center GCT USB4110-GF-A, 5cm OTG C-to-C data jumper -> SL2.1A Hub; VBUS NC!) ---
add_comp("J_HOST", "USB4110-GF-A", "USB_C_Receptacle_GCT_USB4110-GF-A",
         37.30, 3.80, 90, usbc_16pin_usb4110("", "CC1_HOST", "CC2_HOST", "USB_H_DP", "USB_H_DM"),
         (8.6, 12.8), "C5143397", "SMT",
         "USB-C Hub Upstream Input (GCT USB4110-GF-A All-SMT 16P, Front, 5cm C-to-C jumper; VBUS NC)", cpl_offset=180, silk_kind="usbc")
add_comp("R13", "5.1k", "R_0603_1608Metric", 39.8, 12.2, 90, smd_2pin(1.6, 0.9, 0.95, "CC1_HOST", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HOST CC1 5.1k", silk_kind="smd2")
add_comp("R14", "5.1k", "R_0603_1608Metric", 33.2, 12.2, 90, smd_2pin(1.6, 0.9, 0.95, "CC2_HOST", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HOST CC2 5.1k", silk_kind="smd2")

# --- 4. U4: SL2.1A (C192893) 4-Port High-Speed USB 2.0 Hub + 12MHz Crystal (C9002, NO C10/C11!) ---
sl21a_nets = [
    "USB_P4_DM", "USB_P4_DP", "USB_P3_DM", "USB_P3_DP",
    "USB_P2_DM", "USB_P2_DP", "USB_P1_DM", "USB_P1_DP",
    "USB_H_DM", "USB_H_DP", "HUB_5V", "GND",
    "HUB_3V3", "HUB_1V8", "XOUT_12M", "XIN_12M",
]
add_comp("U4", "SL2.1A", "SOP-16_3.9x9.9mm_P1.27mm",
         36.5, 24.0, 0, sop16(sl21a_nets), (7.6, 11.2), "C192893", "SMT",
         "CoreChips SL2.1A 4-Port High-Speed USB 2.0 Hub", cpl_offset=270, silk_kind="ic_pin1")

x1_pads = [
    ("1", -1.10, +0.85, 1.2, 1.0, 0.0, "roundrect", "XIN_12M"),
    ("2", +1.10, +0.85, 1.2, 1.0, 0.0, "roundrect", "GND"),
    ("3", +1.10, -0.85, 1.2, 1.0, 0.0, "roundrect", "XOUT_12M"),
    ("4", -1.10, -0.85, 1.2, 1.0, 0.0, "roundrect", "GND"),
]
add_comp("X1", "12MHz_3225", "Crystal_SMD_3225-4Pin",
         43.8, 17.2, 0, x1_pads, (4.0, 3.2), "C9002", "SMT",
         "12MHz +/-10ppm 20pF Crystal (YXC X322512MSB4SI, no external load caps per SL2.1A Fig 18)", silk_kind="xtal")
power.add_hub(add_comp)

# --- 4B. U7: BUILT-IN DUAL-BAND 2.4G/5G WI-FI 5 + BT 4.2 (BL-M8821CU1) + U.FL + THERMAL-COOLED 1A LDO + C17 ---
add_comp("U7", "BL-M8821CU1", "WIRELM-SMD_BL-M8821CU1_22P",
         39.0, 38.4, 270, bl_m8821cu1_22p("RF_ANT", "WIFI_3V3", "USB_P4_DM", "USB_P4_DP", "WIFI_EN"),
         (14.0, 14.8), "C9900083656", "SMT",
         "Built-In Dual-Band 2.4G/5G Wi-Fi 5 + BT 4.2 USB 2.0 Module (BL-M8821CU1 / RTL8821CU; compat BL-M8723DU1)", silk_kind="rf_mod")
add_comp("J_ANT", "U.FL-R-SMT-1", "ANT-SMD_UFL-R-SMT-1-10",
         36.83, 47.90, 90, ufl_r_smt_1("RF_ANT"),
         (3.4, 4.2), "C88373", "SMT",
         "Hirose U.FL / IPEX-1 50-Ohm RF Coaxial Socket (F.Cu center keepout enforced)", silk_kind="ufl")
add_comp("U8", "LDL1117S33R", "SOT-223-3_AMS1117",
         29.0, 54.4, 90, sot223_ams1117("GND", "WIFI_3V3", "VBUS_5V"),
         (8.6, 6.2), "C435835", "SMT",
         "Dedicated 3.3V 1.2A Low-Dropout LDO for Wi-Fi/BT (ST LDL1117S33R, 350mV dropout @ 1.2A, pin-compat TLV1117LV33)", silk_kind="sot223")
add_comp("R21", "10k", "R_0603_1608Metric", 30.6, 40.8, 270, smd_2pin(1.6, 0.9, 0.95, "WIFI_3V3", "WIFI_EN"),
         (3.2, 1.5), "C25804", "SMT", "BL-M8821CU1 Enable Pull-up 10k (CHIP_EN + WL_DIS + BT_DIS)", silk_kind="smd2")
add_comp("C17", "100uF/6.3V_Tant", "CP_EIA-3528-21_Kemet-B", 30.4, 47.6, 0,
         [("1", -1.54, 0, 1.34, 2.39, 0.0, "roundrect", "WIFI_3V3"),
          ("2", +1.54, 0, 1.34, 2.39, 0.0, "roundrect", "GND")],
         (4.8, 3.2), "C16133", "SMT",
         "LDL1117S33R Output Bulk & Wi-Fi TX Burst Tantalum Cap 100uF/6.3V Case-B (Pin1=+ Left, JLCPCB Basic)", silk_kind="tant_l")
add_comp("C18", "100nF/50V", "C_0603_1608Metric", 24.0, 53.0, 90, smd_2pin(1.6, 0.9, 0.95, "WIFI_3V3", "GND"),
         (3.2, 1.5), "C14663", "SMT", "Wi-Fi/BT 3.3V HF Bypass Cap 100nF beside U8", silk_kind="smd2")
add_comp("C19", "10uF/25V", "C_0805_2012Metric", 23.5, 57.6, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C15850", "SMT", "LDL1117S33R 5V Input Decoupling Cap 10uF beside U8", silk_kind="smd2")
add_comp("C20", "10uF/25V", "C_0805_2012Metric", 44.2, 30.2, 0, smd_2pin(2.0, 1.1, 1.3, "WIFI_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "U7 BL-M8821CU1 Local 3.3V RF Decoupling Cap 10uF", silk_kind="smd2")

# --- 5. U5: WCH CH9329 (C2838834) + U6 USBLC6-2SC6 ESD + U9 TXU0202 + J_HID (GCT USB4110-GF-A) ---
ch9329_nets = [
    "", "", "", "",
    "", "", "CH_TXD", "CH_RXD",
    "", "", "", "USB_HID_DP",
    "USB_HID_DM", "GND", "VBUS_HID", "CH_V33",
]
add_comp("U5", "CH9329", "SOP-16_3.9x9.9mm_P1.27mm",
         18.4, 48.0, 180, sop16(ch9329_nets), (7.6, 11.2), "C2838834", "SMT",
         "WCH CH9329 UART4-to-USB Driverless Keyboard + Abs/Rel Mouse HID (SOP-16)", cpl_offset=270, silk_kind="ic_pin1")
add_comp("J_HID", "USB4110-GF-A", "USB_C_Receptacle_GCT_USB4110-GF-A",
         3.80, 52.00, 0, usbc_16pin_usb4110("VBUS_HID", "CC1_HID", "CC2_HID", "USB_HID_DP", "USB_HID_DM"),
         (8.6, 12.8), "C5143397", "SMT",
         "Target PC Keyboard/Mouse HID + Single-Cable 5V Input USB-C (GCT USB4110-GF-A All-SMT 16P, OR-ed via D3 SS54)", cpl_offset=180, silk_kind="usbc")
add_comp("U6", "USBLC6-2SC6", "SOT-23-6",
         12.1, 49.4, 0, sot23_6("USB_HID_DP", "GND", "USB_HID_DM", "USB_HID_DM", "VBUS_HID", "USB_HID_DP"),
         (3.6, 3.4), "C7519", "SMT",
         "Target PC J_HID +/-15kV Low-Cap (2.5pF) USB 2.0 ESD Protection Array", cpl_offset=270, silk_kind="ic_pin1")
add_comp("R15", "5.1k", "R_0603_1608Metric", 11.8, 44.5, 0, smd_2pin(1.6, 0.9, 0.95, "CC1_HID", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HID Target PC USB-C CC1 5.1k", silk_kind="smd2")
add_comp("R16", "5.1k", "R_0603_1608Metric", 11.8, 56.4, 0, smd_2pin(1.6, 0.9, 0.95, "CC2_HID", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HID Target PC USB-C CC2 5.1k", silk_kind="smd2")
add_comp("C12", "100nF/50V", "C_0603_1608Metric", 16.0, 55.6, 0, smd_2pin(1.6, 0.9, 0.95, "VBUS_HID", "GND"),
         (3.2, 1.5), "C14663", "SMT", "CH9329 5V VCC HF Bypass Cap 100nF", silk_kind="smd2")
add_comp("C22", "10uF/25V", "C_0805_2012Metric", 16.0, 58.6, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_HID", "GND"),
         (3.6, 1.9), "C15850", "SMT", "CH9329 VBUS_HID Bulk Decoupling Cap 10uF", silk_kind="smd2")
add_comp("C13", "100nF/50V", "C_0603_1608Metric", 19.8, 55.6, 0, smd_2pin(1.6, 0.9, 0.95, "CH_V33", "GND"),
         (3.2, 1.5), "C14663", "SMT", "CH9329 Internal V33 Regulator Cap 100nF", silk_kind="smd2")

# TI TXU0202DCUR, DCU top view. Pin 6 OE is referenced to VCCA.
uart_nets = ["CH_TXD", "GND", "VCC_3V3", "UART4_RX", "UART4_TX", "VCC_3V3", "VBUS_HID", "CH_RXD"]
uart_pads = [
    (str(i), -1.403 if i <= 4 else 1.403, (i - 2.5 if i <= 4 else 6.5 - i) * 0.5,
     0.905, 0.28, 0, "roundrect", net)
    for i, net in enumerate(uart_nets, start=1)
]
add_comp("U9", "TXU0202DCUR", "VSSOP-8_DCU_P0.5", 25.2, 44.2, 0,
         uart_pads, (4.4, 2.8), "C5186957", "SMT",
         "UART Ioff translator A 3V3 B VBUS_HID", cpl_offset=180, silk_kind="ic_pin1")
for ref, x, y, rail in [("C23", 24.6, 46.8, "VCC_3V3"), ("C24", 26.0, 41.6, "VBUS_HID")]:
    add_comp(ref, "100nF/50V", "C_0603_1608Metric", x, y, 0,
             smd_2pin(1.6, 0.9, 0.95, rail, "GND"), (3.2, 1.5), "C14663", "SMT",
             "TXU0202 bypass", silk_kind="smd2")

# J4: SI24R1/NRF24L01+ 2x4 Female Socket (Standard bottom-pin module, components UP, ANT->SOUTH Rear Wall)
j4_pads = [
    ("1", +3.81, -1.27, 1.65, 1.65, 1.0, "rect",   "GND"),
    ("2", +3.81, +1.27, 1.65, 1.65, 1.0, "circle", "VCC_3V3"),
    ("3", +1.27, -1.27, 1.65, 1.65, 1.0, "circle", "RF_CE"),
    ("4", +1.27, +1.27, 1.65, 1.65, 1.0, "circle", "SPI0_CS0"),
    ("5", -1.27, -1.27, 1.65, 1.65, 1.0, "circle", "SPI0_CLK"),
    ("6", -1.27, +1.27, 1.65, 1.65, 1.0, "circle", "SPI0_MOSI"),
    ("7", -3.81, -1.27, 1.65, 1.65, 1.0, "circle", "SPI0_MISO"),
    ("8", -3.81, +1.27, 1.65, 1.65, 1.0, "circle", ""),
]
add_comp("J4", "SI24R1_2x4_FEM", "PinSocket_2x04_P2.54mm_Vertical",
         24.5, 35.8, 0, j4_pads, (10.6, 5.4), "", "THT",
         "SI24R1/NRF24L01+ 2x4 8.5mm Female Socket (Standard bottom-pin module, components UP, ANT->REAR)", silk_kind="j4_rf")
add_comp("C4", "10uF/25V", "C_0805_2012Metric", 28.6, 30.2, 0, smd_2pin(2.0, 1.1, 1.3, "VCC_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "SI24R1 2.4G RF TX Burst Decoupling Cap 10uF", silk_kind="smd2")
add_comp("R17", "10k", "R_0603_1608Metric", 22.6, 30.2, 0, smd_2pin(1.6, 0.9, 0.95, "RF_CE", "VCC_3V3"),
         (3.2, 1.5), "C25804", "SMT", "SI24R1 CE Pull-up 10k to 3.3V", silk_kind="smd2")

# --- 6. REAR IO & INTERNAL CAPTURE BAY USB-A SOCKETS (BOARD_H = 65.0mm) ---
j5_pads = [("1", -2.54, 0, 1.7, 1.7, 1.0, "rect", "UART2_TX"), ("2", 0.0, 0, 1.7, 1.7, 1.0, "circle", "UART2_RX"), ("3", +2.54, 0, 1.7, 1.7, 1.0, "circle", "GND")]
add_comp("J5", "UART2_3P_RA", "PinHeader_1x03_P2.54mm_Horizontal",
         14.5, 62.5, 0, j5_pads, (7.8, 2.8), "", "THT",
         "Debug UART2 90-deg Right-Angle 1x3 Header (1:TX 2:RX 3:GND)", silk_kind="hdr_h")

j3_pads = [("1", -3.81, 0, 1.7, 1.7, 1.0, "rect", "GND"), ("2", -1.27, 0, 1.7, 1.7, 1.0, "circle", "VCC_3V3"),
           ("3", +1.27, 0, 1.7, 1.7, 1.0, "circle", "I2C3_SCL"), ("4", +3.81, 0, 1.7, 1.7, 1.0, "circle", "I2C3_SDA")]
add_comp("J3", "OLED_I2C_4P_RA", "PinSocket_1x04_P2.54mm_Horizontal",
         26.5, 62.5, 0, j3_pads, (10.4, 2.8), "", "THT",
         "0.96-inch SSD1306 OLED 90-deg 1x4 Socket (1:GND 2:3V3 3:SCL 4:SDA)", silk_kind="hdr_h")

add_comp("J_EXT1", "USB_A_DUAL_STACK", "USB_A_DualStack_RA_C2761534",
         41.5, 58.5, 0, usba_dual_stack_ra_south("PORT_5V", "USB_P3_DM", "USB_P3_DP", "USB_P2_DM", "USB_P2_DP"),
         (15.4, 15.2), "C2761534", "THT",
         "Foxconn Dual-Stack 2x USB 2.0 Host Ports (C2761534, polarity & 2.30mm/5.68mm pegs verified!)", silk_kind="usba_s")
power.add_ports(add_comp)

# --- 7. REAR-RIGHT SHELF (X=[47..78], Y=[44..65]): J_CAP + SW1 (RO LOCK) + SW3 (4-POS HOST SWITCH) ---
add_comp("J_CAP", "USB_A_CAPTURE", "USB_A_Female_RA_C2345",
         60.0, 53.75, 0, usba_female_ra_north("PORT_5V", "USB_P1_DM", "USB_P1_DP"),
         (17.2, 8.4), "C2345", "THT",
         "INTERNAL Capture Bay USB-A Female (C2345, 14mm pitch, 2.10mm holes)", silk_kind="usba_n")
sw1_pads = [
    ("1", -2.00, 0.0, 1.52, 1.52, 0.91, "circle", "GND"),
    ("2",  0.00, 0.0, 1.52, 1.52, 0.91, "rect",   "RO_SW"),
    ("3", +2.00, 0.0, 1.52, 1.52, 0.91, "circle", ""),
    ("4", +4.15, 0.0, 1.40, 2.20, (0.80, 1.60), "oval", "GND"),
    ("5", -4.15, 0.0, 1.40, 2.20, (0.80, 1.60), "oval", "GND"),
]
add_comp("SW1", "SK12D07VG4", "SW_Slide_SK12D07VG4_RA_C393937",
         60.0, 63.2, 0, sw1_pads, (9.2, 4.6), "C393937", "THT",
         "Hardware Read-Only Lock 90-deg Side Slide Switch (Active-Low -> GPIO54)", silk_kind="box")
add_comp("R6", "10k", "R_0603_1608Metric", 71.15, 58.3, 0, smd_2pin(1.6, 0.9, 0.95, "RO_SW", "VCC_3V3"),
         (3.2, 1.5), "C25804", "SMT", "RO Switch 10k Pull-up to 3.3V", silk_kind="smd2")
add_comp("C5", "100nF/50V", "C_0603_1608Metric", 58.5, 59.7, 0, smd_2pin(1.6, 0.9, 0.95, "RO_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "RO Switch Debounce Cap 100nF", silk_kind="smd2")

# C&K SK-14D01-G, catalogue I-86. Four bridges 1-3, 2-4, 3-5, 4-6.
# With Mini B internal R8=10k || (R18=5.1k + R12=10R) => R_up_eff = 3.382k:
#   W = 0, CH1 (R19=2.2k) = 403 [201..539], CH2 (R20=6.8k) = 683 [540..849], CH3 (open) = 1023!
switch_nets = ["GND", "SW3_T2", "ADC_SW", "ADC_SW", "SW3_T3", ""]
sw3_pads = [
    (str(i), 0, 2 * i - 7, 1.40, 1.40, 0.80, "rect" if i == 1 else "circle", net)
    for i, net in enumerate(switch_nets, start=1)
] + [
    ("S1", 0, -7.10, 1.80, 1.80, 1.25, "circle", "GND"),
    ("S2", 0, +7.10, 1.80, 1.80, 1.25, "circle", "GND"),
]
add_comp("SW3", "SK-14D01-G", "SW_SK14D01_6P_14.2mm",
         75.6, 52.45, 0, sw3_pads, (4.6, 16.0), "", "THT",
         "C&K I-86 SK-14D01-G 4mm actuator, 6 contacts + 2 anchors", silk_kind="hdr_v")
add_comp("R18", "5.1k", "R_0603_1608Metric", 70.3, 47.0, 0, smd_2pin(1.6, 0.9, 0.95, "VCC_1V8", "ADC_SW"),
         (3.2, 1.5), "C23186", "SMT", "SW3 1.8V SARADC_IN1 Ladder Top Pull-up 5.1k (parallel w/ Mini B R8 10k -> 3.382k eff)", silk_kind="smd2")
add_comp("C15", "100nF/50V", "C_0603_1608Metric", 70.3, 50.0, 0, smd_2pin(1.6, 0.9, 0.95, "ADC_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "SW3 SARADC_IN1 Hardware Debounce Filter Cap 100nF", silk_kind="smd2")
add_comp("R19", "2.2k", "R_0603_1608Metric", 70.3, 53.0, 0, smd_2pin(1.6, 0.9, 0.95, "SW3_T2", "GND"),
         (3.2, 1.5), "C4190", "SMT", "SW3 Pos1 (CH1) Pulldown 2.2k -> Mini B ADC ~403/1023 (>130-cnt margin, JLCPCB Basic)", silk_kind="smd2")
add_comp("R20", "6.8k", "R_0603_1608Metric", 70.3, 56.0, 0, smd_2pin(1.6, 0.9, 0.95, "SW3_T3", "GND"),
         (3.2, 1.5), "C23212", "SMT", "SW3 Pos2 (CH2) Pulldown 6.8k -> Mini B ADC ~683/1023 (>140-cnt margin, JLCPCB Basic)", silk_kind="smd2")

# --- 8. 4x PCB M2.5 MOUNTING HOLES (H1/H2/H4 Grounded PTH_MH; H3 True Unplated NPTH for ATX Isolation!) ---
# H2 moved south from (44.0, 4.0) to (44.2, 11.2) to clear GCT USB4110-GF-A's wide 12.40mm gull-wing shell pads!
for ref, (hx, hy), desc in [
    ("H1", (3.5,  4.0),  "Front-Left Case M2.5 Grounded Mounting Hole"),
    ("H2", (44.2, 11.2), "Front-Center L-Bay Inner Corner M2.5 Grounded Mounting Hole (clears USB4110 J_HOST)"),
    ("H4", (71.0, 62.2), "Rear-Right Case M2.5 Grounded Mounting Hole"),
]:
    add_comp(ref, "M2.5_Hole", "MountingHole_2.7mm_M2.5_Pad",
             hx, hy, 0, [("1", 0, 0, 4.2, 4.2, 2.7, "circle", "GND")],
             (4.5, 4.5), "", "PTH_MH", desc, silk_kind="none")
add_comp("H3", "M2.5_NPTH", "MountingHole_3.0mm_M2.5_NPTH",
         3.5, 43.0, 0, [("1", 0, 0, 3.0, 3.0, 3.0, "circle", "", True)],
         (4.5, 4.5), "", "NPTH", "Mid-Left Case M2.5 Unplated Isolated Mounting Hole (zero copper near ATX)", silk_kind="none")

# =============================================================================
# 2.5 AUTOMATED POLARITY, CHIRALITY & ZERO-WSON SELF-TEST
# =============================================================================
ALL_PADS, NET_PAD_LIST, PAD_BY_KEY = [], {}, {}
for c in COMPONENTS:
    assert "WSON" not in c["fp"] and "QFN" not in c["fp"], f"Pinless package not allowed in v3.6.3: {c['ref']} {c['fp']}"
    for p in c["pads"]:
        entry = {
            "ref": c["ref"], "num": p["num"], "wx": p["wx"], "wy": p["wy"],
            "ww": p["ww"], "wh": p["wh"], "drill": p["drill"], "shape": p["shape"],
            "net": p["net"], "npth": p["npth"],
            "layers": (0, 1) if p["drill"] > 0 else (0,),
        }
        ALL_PADS.append(entry)
        PAD_BY_KEY[(c["ref"], p["num"])] = entry
        if p["net"]:
            NET_PAD_LIST.setdefault(p["net"], []).append(entry)

assert PAD_BY_KEY[("J_CAP", "1")]["wx"] > PAD_BY_KEY[("J_CAP", "4")]["wx"], "J_CAP USB-A POLARITY REVERSED!"
assert PAD_BY_KEY[("J_CAP", "1")]["net"] == "PORT_5V" and PAD_BY_KEY[("J_CAP", "4")]["net"] == "GND"
assert PAD_BY_KEY[("J_EXT1", "1")]["wx"] < PAD_BY_KEY[("J_EXT1", "4")]["wx"], "J_EXT1 LOWER USB-A POLARITY REVERSED!"
assert PAD_BY_KEY[("J_EXT1", "5")]["wx"] < PAD_BY_KEY[("J_EXT1", "8")]["wx"], "J_EXT1 UPPER USB-A POLARITY REVERSED!"
assert abs(PAD_BY_KEY[("J_EXT1", "S1")]["wy"] - PAD_BY_KEY[("J_EXT1", "S3")]["wy"] - 5.68) < 0.01
p1, p2, p3 = PAD_BY_KEY[("J4", "1")], PAD_BY_KEY[("J4", "2")], PAD_BY_KEY[("J4", "3")]
det_j4 = (p2["wx"] - p1["wx"]) * (p3["wy"] - p1["wy"]) - (p2["wy"] - p1["wy"]) * (p3["wx"] - p1["wx"])
assert p1["wy"] < p2["wy"] and det_j4 > 6.0, f"J4 CHIRALITY/ROW INVALID: det={det_j4:.2f}"
assert PAD_BY_KEY[("H3", "1")]["npth"] is True and PAD_BY_KEY[("H3", "1")]["net"] == ""
assert PAD_BY_KEY[("D1", "1")]["net"] == "MINI_5V" and PAD_BY_KEY[("D1", "2")]["net"] == "VBUS_5V"
assert PAD_BY_KEY[("D3", "1")]["net"] == "VBUS_OR" and PAD_BY_KEY[("D3", "2")]["net"] == "VBUS_HID"
assert PAD_BY_KEY[("D4", "1")]["net"] == "VBUS_OR" and PAD_BY_KEY[("D4", "2")]["net"] == "VBUS_EXT"
assert PAD_BY_KEY[("F1", "1")]["net"] == "VBUS_OR" and PAD_BY_KEY[("F1", "2")]["net"] == "VBUS_5V"
for usbc_ref in ("J1", "J_HOST", "J_HID"):
    for s_pin in ("S1", "S2", "S3", "S4"):
        assert PAD_BY_KEY[(usbc_ref, s_pin)]["drill"] == 0.0, f"{usbc_ref}.{s_pin} must be all-SMT!"
print(f"Hardware Self-Test: PASSED (3x USB4110 All-SMT, D3/D4 SS54 Auto-OR, LDL1117S33R, Zero WSON/QFN, J4 det={det_j4:+.2f}, H3=NPTH)!")

# =============================================================================
# 3. 4-Layer A* Octilinear Router (F.Cu + B.Cu Signal, In1.Cu Solid GND, In2.Cu Power!)
# =============================================================================
GRID = 0.20
NX = int(round(BOARD_W / GRID)) + 1
NY = int(round(BOARD_H / GRID)) + 1
XS = np.arange(NX) * GRID
YS = np.arange(NY) * GRID


def to_grid(x, y): return (int(round(x / GRID)), int(round(y / GRID)))
def to_mm(gx, gy): return (round(gx * GRID, 3), round(gy * GRID, 3))


L_POLY = Polygon([
    (0.0, 0.0), (CUT_X, 0.0), (CUT_X, CUT_Y), (BOARD_W, CUT_Y),
    (BOARD_W, BOARD_H), (0.0, BOARD_H),
])

WIFI_3V3_IN2_PTS = [
    (23.5, 45.2), (29.5, 45.2), (29.5, 32.8), (31.35, 32.8),
    (31.35, 45.2), (32.0, 45.2), (32.0, 57.6), (23.5, 57.6),
]
WIFI_3V3_IN2_POLY = Polygon(WIFI_3V3_IN2_PTS)
ATX_MOAT_POLY = box(0.0, ATX_ISO_Y_MIN - 0.3, ATX_ISO_X_MAX + 0.3, ATX_ISO_Y_MAX + 0.3)
VBUS_5V_IN2_POLY = L_POLY.buffer(-0.6).difference(ATX_MOAT_POLY).difference(WIFI_3V3_IN2_POLY.buffer(0.45))

KEEPOUT_U7   = (34.0, 44.0, 33.8, 43.0)
KEEPOUT_JANT = (34.8, 39.0, 45.8, 50.6)
KEEPOUT_X1   = (41.8, 45.8, 15.4, 19.0)

TRACKS, VIAS, COMMITTED_SEGS, COMMITTED_VIAS = [], [], [], []


def commit_poly(net_name, layer_idx, width, pts):
    TRACKS.append((net_name, "F.Cu" if layer_idx == 0 else "B.Cu", width, pts))
    for a, b in zip(pts, pts[1:]):
        COMMITTED_SEGS.append((net_name, layer_idx, width, a, b))


def commit_via(net_name, vx, vy, vsz, vdr):
    VIAS.append((net_name, vx, vy, vsz, vdr))
    COMMITTED_VIAS.append((net_name, vx, vy, vsz, vdr))


# 3.1 Clean Staggered Fanouts + Exact 0.32mm RF Microstrip + Multi-Via Power Drops!
FANOUT_TIP = {}

for pnum, dx in [("A5", 1.25), ("B5", 1.25)]:
    p = PAD_BY_KEY[("J1", pnum)]
    tip = (round(p["wx"] + dx, 3), p["wy"])
    commit_poly(p["net"], 0, 0.16, [(p["wx"], p["wy"]), tip])
    FANOUT_TIP[("J1", pnum)] = tip

for pnum, dy in [("A5", 1.25), ("B5", 1.25)]:
    p = PAD_BY_KEY[("J_HOST", pnum)]
    tip = (p["wx"], round(p["wy"] + dy, 3))
    commit_poly(p["net"], 0, 0.16, [(p["wx"], p["wy"]), tip])
    FANOUT_TIP[("J_HOST", pnum)] = tip

# Tie all 3 USB4110 A1B12 / B1A12 GND pads straight into their adjacent S1 / S2 shell pads!
for usbc_ref in ("J1", "J_HOST", "J_HID"):
    for pin_a, pin_s in (("A1B12", "S1"), ("B1A12", "S2")):
        pa, ps = PAD_BY_KEY[(usbc_ref, pin_a)], PAD_BY_KEY[(usbc_ref, pin_s)]
        commit_poly("GND", 0, 0.35, [(pa["wx"], pa["wy"]), (ps["wx"], ps["wy"])])

# Clean staggered J_HID fanout + B.Cu VBUS_HID bridge (A4B9 <-> B4A9) escaping cleanly under USB_HID_DP/DM!
for pnum, dx in [("A5", 0.95), ("B7", 1.55), ("A6", 1.95), ("A7", 2.35), ("B6", 2.75), ("B5", 0.95)]:
    p = PAD_BY_KEY[("J_HID", pnum)]
    tip = (round(p["wx"] + dx, 3), p["wy"])
    commit_poly(p["net"], 0, 0.16, [(p["wx"], p["wy"]), tip])
    FANOUT_TIP[("J_HID", pnum)] = tip

p_hid_v1, p_hid_v2 = PAD_BY_KEY[("J_HID", "A4B9")], PAD_BY_KEY[("J_HID", "B4A9")]
v1_via = (round(p_hid_v1["wx"] + 1.55, 3), p_hid_v1["wy"])
v2_via = (round(p_hid_v2["wx"] + 1.55, 3), p_hid_v2["wy"])
commit_poly("VBUS_HID", 0, 0.45, [(p_hid_v1["wx"], p_hid_v1["wy"]), v1_via])
commit_poly("VBUS_HID", 0, 0.45, [(p_hid_v2["wx"], p_hid_v2["wy"]), v2_via])
commit_via("VBUS_HID", v1_via[0], v1_via[1], 0.70, 0.35)
commit_via("VBUS_HID", v2_via[0], v2_via[1], 0.70, 0.35)
commit_poly("VBUS_HID", 1, 0.65, [v1_via, v2_via])
FANOUT_TIP[("J_HID", "A4B9")] = v1_via
FANOUT_TIP[("J_HID", "B4A9")] = v2_via
p_hid_v1["layers"] = (0, 1)
p_hid_v2["layers"] = (0, 1)

# Clean staggered fanout tips for 0.5mm-pitch U9 (TXU0202DCUR) UART4_RX / UART4_TX so VCC_3V3 & GND vias never pinch them!
u9_p4, u9_p5 = PAD_BY_KEY[("U9", "4")], PAD_BY_KEY[("U9", "5")]
u9_p4_tip = (round(u9_p4["wx"] - 0.80, 3), round(u9_p4["wy"] + 0.35, 3))
u9_p5_tip = (round(u9_p5["wx"] + 0.80, 3), round(u9_p5["wy"] + 0.35, 3))
commit_poly("UART4_RX", 0, 0.16, [(u9_p4["wx"], u9_p4["wy"]), (round(u9_p4["wx"] - 0.45, 3), u9_p4["wy"]), u9_p4_tip])
commit_poly("UART4_TX", 0, 0.16, [(u9_p5["wx"], u9_p5["wy"]), (round(u9_p5["wx"] + 0.45, 3), u9_p5["wy"]), u9_p5_tip])
FANOUT_TIP[("U9", "4")] = u9_p4_tip
FANOUT_TIP[("U9", "5")] = u9_p5_tip

# Straight 2.64mm RF Microstrip (0.32mm exact for JLC04161H-7628 over unbroken L2 In1.Cu GND!)
u7_ant, jant_sin = PAD_BY_KEY[("U7", "2")], PAD_BY_KEY[("J_ANT", "2")]
commit_poly("RF_ANT", 0, 0.32, [(u7_ant["wx"], u7_ant["wy"]), (jant_sin["wx"], jant_sin["wy"])])

# U7 WIFI_EN local bus (Pins 16, 17, 18)
u7_16, u7_17, u7_18 = PAD_BY_KEY[("U7", "16")], PAD_BY_KEY[("U7", "17")], PAD_BY_KEY[("U7", "18")]
commit_poly("WIFI_EN", 0, 0.22, [(u7_16["wx"], u7_16["wy"]), (u7_17["wx"], u7_17["wy"]), (u7_18["wx"], u7_18["wy"])])

# U6 (USBLC6-2SC6) textbook flow-through straight copper bridges + Pin 5 B.Cu via
u6_p1, u6_p6 = PAD_BY_KEY[("U6", "1")], PAD_BY_KEY[("U6", "6")]
u6_p3, u6_p4 = PAD_BY_KEY[("U6", "3")], PAD_BY_KEY[("U6", "4")]
u6_p5 = PAD_BY_KEY[("U6", "5")]
commit_poly("USB_HID_DP", 0, 0.19, [(u6_p1["wx"], u6_p1["wy"]), (u6_p6["wx"], u6_p6["wy"])])
commit_poly("USB_HID_DM", 0, 0.19, [(u6_p3["wx"], u6_p3["wy"]), (u6_p4["wx"], u6_p4["wy"])])
u6_p5_via = (round(u6_p5["wx"] + 1.05, 3), u6_p5["wy"])
commit_poly("VBUS_HID", 0, 0.24, [(u6_p5["wx"], u6_p5["wy"]), u6_p5_via])
commit_via("VBUS_HID", u6_p5_via[0], u6_p5_via[1], 0.60, 0.30)
FANOUT_TIP[("U6", "5")] = u6_p5_via
PAD_BY_KEY[("U6", "5")]["layers"] = (0, 1)

power.route_input(commit_poly, commit_via)
power.route_ports(commit_poly, commit_via)

# U5.15 (CH9329 VBUS_HID) inward fanout + via inside SOP-16 belly!
u5_vbus = PAD_BY_KEY[("U5", "15")]
u5_vbus_tip = (round(u5_vbus["wx"] + 2.30, 3), u5_vbus["wy"])
commit_poly("VBUS_HID", 0, 0.25, [(u5_vbus["wx"], u5_vbus["wy"]), u5_vbus_tip])
commit_via("VBUS_HID", u5_vbus_tip[0], u5_vbus_tip[1], 0.62, 0.30)
FANOUT_TIP[("U5", "15")] = u5_vbus_tip
PAD_BY_KEY[("U5", "15")]["layers"] = (0, 1)

# U8 Tab 4 (WIFI_3V3) 6 thermal vias outside stencil opening -> In2.Cu WIFI_3V3 plane!
u8_tab = PAD_BY_KEY[("U8", "4")]
u8_p2  = PAD_BY_KEY[("U8", "2")]
for tx in (27.8, 29.0, 30.2):
    for ty in (49.6, 53.3):
        commit_poly("WIFI_3V3", 0, 0.6, [(tx, 51.43), (tx, ty)])
        commit_via("WIFI_3V3", tx, ty, 0.60, 0.30)
commit_poly("WIFI_3V3", 0, 0.80, [(u8_tab["wx"], u8_tab["wy"]), (u8_p2["wx"], u8_p2["wy"])])
c17_p1 = PAD_BY_KEY[("C17", "1")]
commit_poly("WIFI_3V3", 0, 0.80, [(u8_tab["wx"], u8_tab["wy"]), (c17_p1["wx"], c17_p1["wy"])])


def place_plane_vias(net_name, ref, pnum, offsets, tw=0.50, vsz=0.70, vdr=0.35):
    p = PAD_BY_KEY[(ref, pnum)]
    for dx, dy in offsets:
        vx, vy = round(p["wx"] + dx, 3), round(p["wy"] + dy, 3)
        commit_poly(net_name, 0, tw, [(p["wx"], p["wy"]), (vx, vy)])
        commit_via(net_name, vx, vy, vsz, vdr)


# VBUS_EXT (J1.A4B9 & J1.B4A9 -> D4.2) via dedicated In2.Cu Priority-1 copper plane!
place_plane_vias("VBUS_EXT", "J1", "A4B9", [(+1.55, 0.0)], tw=0.50)
place_plane_vias("VBUS_EXT", "J1", "B4A9", [(+1.55, 0.0)], tw=0.50)

# VBUS_5V multi-via drops into In2.Cu Priority-0 plane (all strictly clear of VBUS_EXT & VBUS_OR Priority-1 planes!)
place_plane_vias("VBUS_5V", "C1",  "1", [(-1.1, 0.0)], tw=0.55)
place_plane_vias("VBUS_5V", "C2",  "1", [(-1.1, 0.0)], tw=0.40, vsz=0.60, vdr=0.30)
place_plane_vias("VBUS_5V", "D2",  "1", [(+0.0, -1.8)], tw=0.70, vsz=0.75, vdr=0.40)
place_plane_vias("VBUS_5V", "R24", "1", [(+1.15, 0.0)], tw=0.40)
place_plane_vias("VBUS_5V", "C31", "1", [(+0.77, -1.5)], tw=0.40)
place_plane_vias("VBUS_5V", "U8",  "3", [(+0.0, +1.8), (+1.2, +1.8)], tw=0.60)
place_plane_vias("VBUS_5V", "C19", "1", [(-1.3, 0.0)], tw=0.50)

# Feed U7 WIFI_3V3 on L1 so L4 USB trunks see unbroken L3 VBUS_5V plane
commit_via("WIFI_3V3", 30.6, 33.6, 0.75, 0.40)
commit_poly("WIFI_3V3", 0, 0.60, [(30.6, 33.6), (43.6, 33.6), (44.13, 33.07), (44.13, 32.3),
                                  (44.13, 31.13), (43.2, 30.2)])
route_high_speed(commit_poly, commit_via, PAD_BY_KEY)
place_plane_vias("WIFI_3V3", "C18", "1", [(0.0, -1.3)], tw=0.40)
place_plane_vias("WIFI_3V3", "R21", "1", [(0.0, +1.3)], tw=0.35)


def mark_pad_exact(grid_2d, p, radius_expand):
    hx, hy = p["ww"] / 2.0, p["wh"] / 2.0
    gx0 = max(0, int(math.floor((p["wx"] - hx - radius_expand) / GRID)))
    gx1 = min(NX - 1, int(math.ceil((p["wx"] + hx + radius_expand) / GRID)))
    gy0 = max(0, int(math.floor((p["wy"] - hy - radius_expand) / GRID)))
    gy1 = min(NY - 1, int(math.ceil((p["wy"] + hy + radius_expand) / GRID)))
    xs = XS[gx0:gx1 + 1][:, None]
    ys = YS[gy0:gy1 + 1][None, :]
    if p["shape"] == "circle":
        dist = np.hypot(xs - p["wx"], ys - p["wy"]) - hx
    else:
        dist = np.hypot(np.maximum(0.0, np.abs(xs - p["wx"]) - hx), np.maximum(0.0, np.abs(ys - p["wy"]) - hy))
    grid_2d[gx0:gx1 + 1, gy0:gy1 + 1] |= (dist <= radius_expand)


def mark_box(grid_2d, x0, x1, y0, y1, expand=0.0):
    gx0 = max(0, int(math.floor((x0 - expand) / GRID)))
    gx1 = min(NX - 1, int(math.ceil((x1 + expand) / GRID)))
    gy0 = max(0, int(math.floor((y0 - expand) / GRID)))
    gy1 = min(NY - 1, int(math.ceil((y1 + expand) / GRID)))
    grid_2d[gx0:gx1 + 1, gy0:gy1 + 1] = True


def build_blocked_grids(net_name, track_w, via_size, min_clr=0.20):
    half_t, half_v = track_w / 2.0, via_size / 2.0
    bt = np.zeros((2, NX, NY), dtype=bool)
    bv = np.zeros((NX, NY), dtype=bool)
    em_t, em_v = int(math.ceil((0.55 + half_t) / GRID)), int(math.ceil((0.75 + half_v) / GRID))
    bt[:, :em_t, :] = True; bt[:, NX - em_t:, :] = True; bt[:, :, :em_t] = True; bt[:, :, NY - em_t:] = True
    bv[:em_v, :] = True; bv[NX - em_v:, :] = True; bv[:, :em_v] = True; bv[:, NY - em_v:] = True

    cx_t = int(math.floor((CUT_X - 0.55 - half_t) / GRID))
    cy_t = int(math.ceil((CUT_Y + 0.55 + half_t) / GRID))
    bt[:, cx_t:, :cy_t + 1] = True
    cx_v = int(math.floor((CUT_X - 0.75 - half_v) / GRID))
    cy_v = int(math.ceil((CUT_Y + 0.75 + half_v) / GRID))
    bv[cx_v:, :cy_v + 1] = True

    if net_name not in ATX_ISO_NETS:
        xe = int(math.ceil((ATX_ISO_X_MAX + half_t + 0.30) / GRID))
        ys = int(math.floor((ATX_ISO_Y_MIN - half_t - 0.30) / GRID))
        ye = int(math.ceil((ATX_ISO_Y_MAX + half_t + 0.30) / GRID))
        bt[:, :xe + 1, max(0, ys):min(NY, ye + 1)] = True
        bv[:xe + 2, max(0, ys - 1):min(NY, ye + 2)] = True

    if net_name not in ("RF_ANT", "GND"):
        kx0, kx1, ky0, ky1 = KEEPOUT_U7
        mark_box(bt[0], kx0, kx1, ky0, ky1, half_t + 0.25)
        mark_box(bv,    kx0, kx1, ky0, ky1, half_v + 0.25)
        kx0, kx1, ky0, ky1 = KEEPOUT_JANT
        mark_box(bt[0], kx0, kx1, ky0, ky1, half_t + 0.25)
        mark_box(bt[1], kx0, kx1, ky0, ky1, half_t + 0.25)
        mark_box(bv,    kx0, kx1, ky0, ky1, half_v + 0.25)
    if net_name not in ("XIN_12M", "XOUT_12M", "GND"):
        kx0, kx1, ky0, ky1 = KEEPOUT_X1
        mark_box(bt[0], kx0, kx1, ky0, ky1, half_t + 0.20)
        mark_box(bt[1], kx0, kx1, ky0, ky1, half_t + 0.20)
        mark_box(bv,    kx0, kx1, ky0, ky1, half_v + 0.20)

    if net_name == "GND":
        mark_box(bv, 35.6, 38.0, 47.2, 50.0, half_v + 0.25)
        mark_box(bt[0], 35.6, 38.0, 47.2, 50.0, half_t + 0.20)

    for p in ALL_PADS:
        if p["npth"]:
            # H3 Ø3.0 NPTH gets 0.65mm isolation; USB4110 Ø0.65 locating peg holes get 0.30mm clearance
            clr_npth = 0.65 if p["ref"] == "H3" else 0.30
            mark_pad_exact(bt[0], p, half_t + clr_npth)
            mark_pad_exact(bt[1], p, half_t + clr_npth)
            mark_pad_exact(bv,    p, half_v + clr_npth)
            continue
        if p["net"] == net_name:
            mark_pad_exact(bv, p, half_v + 0.14)
            continue
        for li in p["layers"]:
            mark_pad_exact(bt[li], p, half_t + min_clr)
        mark_pad_exact(bv, p, half_v + min_clr)

    for (snet, li, sw, (x1, y1), (x2, y2)) in COMMITTED_SEGS:
        if snet == net_name:
            continue
        rt, rv = sw / 2.0 + half_t + min_clr, sw / 2.0 + half_v + min_clr
        bx0 = max(0, int(math.floor((min(x1, x2) - rv) / GRID))); bx1 = min(NX - 1, int(math.ceil((max(x1, x2) + rv) / GRID)))
        by0 = max(0, int(math.floor((min(y1, y2) - rv) / GRID))); by1 = min(NY - 1, int(math.ceil((max(y1, y2) + rv) / GRID)))
        xs = XS[bx0:bx1 + 1][:, None]; ys = YS[by0:by1 + 1][None, :]
        vx_s, vy_s = x2 - x1, y2 - y1; l2 = vx_s * vx_s + vy_s * vy_s
        dist = np.hypot(xs - x1, ys - y1) if l2 < 1e-12 else np.hypot(
            xs - (x1 + np.clip(((xs - x1) * vx_s + (ys - y1) * vy_s) / l2, 0, 1) * vx_s),
            ys - (y1 + np.clip(((xs - x1) * vx_s + (ys - y1) * vy_s) / l2, 0, 1) * vy_s))
        bt[li, bx0:bx1 + 1, by0:by1 + 1] |= (dist <= rt + 0.03)
        bv[bx0:bx1 + 1, by0:by1 + 1] |= (dist <= rv + 0.03)

    for (vnet, vx, vy, vsz, vdr) in COMMITTED_VIAS:
        if vnet == net_name:
            continue
        rt, rv = vsz / 2.0 + half_t + min_clr, vsz / 2.0 + half_v + min_clr
        bx0 = max(0, int(math.floor((vx - rv) / GRID))); bx1 = min(NX - 1, int(math.ceil((vx + rv) / GRID)))
        by0 = max(0, int(math.floor((vy - rv) / GRID))); by1 = min(NY - 1, int(math.ceil((vy + rv) / GRID)))
        xs = XS[bx0:bx1 + 1][:, None]; ys = YS[by0:by1 + 1][None, :]
        dist = np.hypot(xs - vx, ys - vy)
        bt[0, bx0:bx1 + 1, by0:by1 + 1] |= (dist <= rt + 0.03)
        bt[1, bx0:bx1 + 1, by0:by1 + 1] |= (dist <= rt + 0.03)
        bv[bx0:bx1 + 1, by0:by1 + 1] |= (dist <= rv + 0.03)
    return bt, bv


def simplify_collinear(pts):
    if len(pts) <= 2:
        return pts
    out = [pts[0]]
    for i in range(1, len(pts) - 1):
        ax, ay = out[-1]; bx, by = pts[i]; cx, cy = pts[i + 1]
        if abs((bx - ax) * (cy - by) - (by - ay) * (cx - bx)) > 1e-6:
            out.append(pts[i])
    out.append(pts[-1])
    return out


# 3.2 Early Low-Inductance SMD GND Vias (drop straight into unbroken L2 In1.Cu GND plane!)
print("Placing low-inductance SMD GND vias into L2 In1.Cu GND plane...")
gnd_bt, gnd_bv = build_blocked_grids("GND", 0.24, 0.62, min_clr=0.19)
for p in ALL_PADS:
    if p["ref"] in ("J1", "J_HOST", "J_HID") and p["num"] in ("A1B12", "B1A12"):
        continue  # Already strapped directly to S1 / S2 shell pads on F.Cu!
    if p["net"] == "GND" and p["drill"] == 0.0:
        px, py = p["wx"], p["wy"]; pgx, pgy = to_grid(px, py)
        tw_gnd = 0.22 if p["ref"] in ("U6", "U7", "U9", "J_ANT", "J1", "J_HOST", "J_HID") else 0.28
        best_via, best_dist = None, 1e18
        for rad in range(3, 28):
            for dx in range(-rad, rad + 1):
                for dy in range(-rad, rad + 1):
                    if max(abs(dx), abs(dy)) != rad:
                        continue
                    vgx, vgy = pgx + dx, pgy + dy
                    if not (3 <= vgx < NX - 3 and 3 <= vgy < NY - 3):
                        continue
                    if gnd_bv[vgx, vgy] or gnd_bt[0, vgx, vgy]:
                        continue
                    vx, vy = to_mm(vgx, vgy)
                    seg = LineString([(px, py), (vx, vy)])
                    if not L_POLY.buffer(-0.45).contains(seg):
                        continue
                    ok = True
                    for op in ALL_PADS:
                        if op["npth"]:
                            req = 0.60 if op["ref"] == "H3" else 0.25
                            if seg.distance(Point(op["wx"], op["wy"])) - op["drill"] / 2.0 - tw_gnd / 2.0 < req:
                                ok = False; break
                        elif op["net"] != "GND" and 0 in op["layers"]:
                            if seg.distance(box(op["wx"] - op["ww"] / 2, op["wy"] - op["wh"] / 2, op["wx"] + op["ww"] / 2, op["wy"] + op["wh"] / 2)) - tw_gnd / 2.0 < 0.19:
                                ok = False; break
                    if not ok:
                        continue
                    for (snet, li, sw, a, b) in COMMITTED_SEGS:
                        if li == 0 and snet != "GND" and seg.distance(LineString([a, b])) - (tw_gnd + sw) / 2.0 < 0.19:
                            ok = False; break
                    if not ok:
                        continue
                    d = math.hypot(vx - px, vy - py)
                    if d < best_dist:
                        best_dist, best_via = d, (vx, vy, vgx, vgy)
            if best_via is not None:
                break
        if best_via is None:
            raise RuntimeError(f"Could not place GND via for {p['ref']}.{p['num']}")
        vx, vy, vgx, vgy = best_via
        commit_poly("GND", 0, tw_gnd, [(px, py), (vx, vy)])
        commit_via("GND", vx, vy, 0.65, 0.30)
        for ddx in range(-4, 5):
            for ddy in range(-4, 5):
                if 0 <= vgx + ddx < NX and 0 <= vgy + ddy < NY:
                    gnd_bv[vgx + ddx, vgy + ddy] = True

MOVES_8 = [(1, 0, 1.0), (-1, 0, 1.0), (0, 1, 1.0), (0, -1, 1.0), (1, 1, 1.414), (1, -1, 1.414), (-1, 1, 1.414), (-1, -1, 1.414)]


def pad_route_anchor(p):
    return FANOUT_TIP.get((p["ref"], p["num"]), (p["wx"], p["wy"]))


def astar_route_pair(net_name, p_start, p_goal, track_w, via_size, via_drill, existing_net_nodes, min_clr=0.18, via_pen=None):
    bt, bv = build_blocked_grids(net_name, track_w, via_size, min_clr=min_clr)
    sx, sy = pad_route_anchor(p_start); gx_mm, gy_mm = pad_route_anchor(p_goal)
    sgx, sgy = to_grid(sx, sy); ggx, ggy = to_grid(gx_mm, gy_mm)
    for li in p_start["layers"]: bt[li, sgx, sgy] = False
    for li in p_goal["layers"]:  bt[li, ggx, ggy] = False
    goal_set = {(li, ggx, ggy) for li in p_goal["layers"]} | (existing_net_nodes or set())

    pq, g_score, parent = [], {}, {}

    def h_func(gx, gy):
        dx, dy = abs(gx - ggx), abs(gy - ggy)
        return max(dx, dy) + 0.414 * min(dx, dy)

    for li in p_start["layers"]:
        st = (li, sgx, sgy); g_score[st] = 0.0
        heapq.heappush(pq, (h_func(sgx, sgy), 0.0, li, sgx, sgy, -1))

    v_cost = via_pen if via_pen is not None else (14.0 if net_name in USB_HS_NETS else 8.5)
    found_state, expansions = None, 0
    while pq and expansions < 750000:
        f, g, li, gx, gy, pdir = heapq.heappop(pq)
        st = (li, gx, gy)
        if g > g_score.get(st, 1e18) + 1e-6:
            continue
        if st in goal_set:
            found_state = st; break
        expansions += 1
        for d_idx, (dx, dy, base_c) in enumerate(MOVES_8):
            nx, ny = gx + dx, gy + dy
            if nx < 0 or nx >= NX or ny < 0 or ny >= NY or bt[li, nx, ny]:
                continue
            if dx != 0 and dy != 0 and (bt[li, gx + dx, gy] or bt[li, gx, gy + dy]):
                continue
            sc = base_c * (1.15 if ((li == 0 and dy != 0 and dx == 0) or (li == 1 and dx != 0 and dy == 0)) else 1.0)
            if pdir != -1 and pdir != d_idx:
                sc += 0.25
            ng = g + sc; nst = (li, nx, ny)
            if ng < g_score.get(nst, 1e18):
                g_score[nst] = ng; parent[nst] = st
                heapq.heappush(pq, (ng + h_func(nx, ny), ng, li, nx, ny, d_idx))
        if not bv[gx, gy]:
            nli = 1 - li
            if not bt[nli, gx, gy]:
                ng = g + v_cost
                nst = (nli, gx, gy)
                if ng < g_score.get(nst, 1e18):
                    g_score[nst] = ng; parent[nst] = st
                    heapq.heappush(pq, (ng + h_func(gx, gy), ng, nli, gx, gy, -1))
    if found_state is None:
        raise RuntimeError(f"A* failed on {net_name}: {p_start['ref']}.{p_start['num']} -> {p_goal['ref']}.{p_goal['num']}")

    path = []
    cur = found_state
    while cur is not None:
        path.append(cur); cur = parent.get(cur)
    path.reverse()
    new_nodes = set(path)
    cur_layer = path[0][0]; cur_pts = [(sx, sy)]
    p0_mm = to_mm(path[0][1], path[0][2])
    if math.hypot(p0_mm[0] - cur_pts[-1][0], p0_mm[1] - cur_pts[-1][1]) > 0.005:
        cur_pts.append(p0_mm)
    new_vias, new_polys = [], []
    for idx in range(1, len(path)):
        li, gx, gy = path[idx]; pt_mm = to_mm(gx, gy)
        if li != cur_layer:
            if len(cur_pts) >= 2:
                new_polys.append((cur_layer, simplify_collinear(cur_pts)))
            new_vias.append(pt_mm); cur_layer = li; cur_pts = [pt_mm]
        else:
            cur_pts.append(pt_mm)
    if (found_state[1], found_state[2]) == (ggx, ggy) and found_state[0] in p_goal["layers"]:
        if math.hypot(gx_mm - cur_pts[-1][0], gy_mm - cur_pts[-1][1]) > 0.005:
            cur_pts.append((gx_mm, gy_mm))
    if len(cur_pts) >= 2:
        new_polys.append((cur_layer, simplify_collinear(cur_pts)))
    for (li, pts) in new_polys:
        commit_poly(net_name, li, track_w, pts)
    for (vx, vy) in new_vias:
        commit_via(net_name, vx, vy, via_size, via_drill)
    return new_nodes


ROUTE_ORDER = [
    ("PORT_ILIM",    0.18, 0.60, 0.30, 0.16),
    ("HUB_5V",       0.30, 0.60, 0.30, 0.16),
    ("XIN_12M",      0.20, 0.60, 0.30, 0.18),
    ("XOUT_12M",     0.20, 0.60, 0.30, 0.18),
    ("HUB_1V8",      0.28, 0.65, 0.30, 0.18),
    ("HUB_3V3",      0.28, 0.65, 0.30, 0.18),
    ("CH_V33",       0.25, 0.65, 0.30, 0.18),
    ("WIFI_EN",      0.20, 0.60, 0.30, 0.17),
    ("USB_HID_DP",   0.19, 0.60, 0.30, 0.16),
    ("USB_HID_DM",   0.19, 0.60, 0.30, 0.16),
    ("CC1_HID",      0.16, 0.60, 0.30, 0.155),
    ("CC2_HID",      0.16, 0.60, 0.30, 0.155),
    ("VBUS_HID",     0.19, 0.62, 0.30, 0.155),
    ("VCC_3V3",      0.24, 0.62, 0.30, 0.155),
    ("ATX_PWR_N",    0.35, 0.65, 0.30, 0.20),
    ("ATX_PWR_P",    0.35, 0.65, 0.30, 0.20),
    ("ATX_RST_N",    0.35, 0.65, 0.30, 0.20),
    ("ATX_RST_P",    0.35, 0.65, 0.30, 0.20),
    ("ATX_PWR_LED",  0.20, 0.60, 0.30, 0.18),
    ("ATX_RST_LED",  0.20, 0.60, 0.30, 0.18),
    ("CC1_PWR",      0.18, 0.60, 0.30, 0.16),
    ("CC2_PWR",      0.18, 0.60, 0.30, 0.16),
    ("CC1_HOST",     0.18, 0.60, 0.30, 0.16),
    ("CC2_HOST",     0.18, 0.60, 0.30, 0.16),
    ("PWR_LED_A",    0.20, 0.60, 0.30, 0.18),
    ("STAT_LED_A",   0.20, 0.60, 0.30, 0.18),
    ("CH_RXD",       0.18, 0.60, 0.30, 0.18),
    ("CH_TXD",       0.18, 0.60, 0.30, 0.18),
    ("RF_CE",        0.20, 0.60, 0.30, 0.18),
    ("ATX_RST",      0.16, 0.60, 0.30, 0.155),
    ("ATX_PWR",      0.16, 0.60, 0.30, 0.155),
    ("RO_SW",        0.16, 0.60, 0.30, 0.155),
    ("ADC_SW",       0.16, 0.60, 0.30, 0.155),
    ("VCC_1V8",      0.16, 0.60, 0.30, 0.155),
    ("I2C3_SCL",     0.16, 0.60, 0.30, 0.155),
    ("I2C3_SDA",     0.16, 0.60, 0.30, 0.155),
    ("UART4_RX",     0.16, 0.60, 0.30, 0.155),
    ("UART4_TX",     0.16, 0.60, 0.30, 0.155),
    ("UART2_TX",     0.16, 0.60, 0.30, 0.155),
    ("UART2_RX",     0.16, 0.60, 0.30, 0.155),
    ("STAT_LED",     0.16, 0.60, 0.30, 0.155),
    ("SW2_BTN",      0.16, 0.60, 0.30, 0.155),
    ("RECOVERY_1V8", 0.16, 0.60, 0.30, 0.155),
    ("SPI0_CLK",     0.16, 0.60, 0.30, 0.155),
    ("SPI0_MISO",    0.16, 0.60, 0.30, 0.155),
    ("SPI0_MOSI",    0.16, 0.60, 0.30, 0.155),
    ("SPI0_CS0",     0.16, 0.60, 0.30, 0.155),
    ("SW3_T2",       0.18, 0.60, 0.30, 0.16),
    ("SW3_T3",       0.18, 0.60, 0.30, 0.16),
]

print(f"Routing {len(ROUTE_ORDER)} v3.6.3 4-Layer signal/local-power nets...")
for net_name, tw, vsz, vdr, mclr in ROUTE_ORDER:
    pads = NET_PAD_LIST.get(net_name, [])
    if len(pads) < 2:
        continue
    connected, remaining = [pads[0]], list(pads[1:])
    ax0, ay0 = pad_route_anchor(pads[0])
    g0x, g0y = to_grid(ax0, ay0)
    net_grid_nodes = {(li, g0x, g0y) for li in pads[0]["layers"]}
    if net_name in ("USB_HID_DP", "USB_HID_DM"):
        u6_pair_nums = ("1", "6") if net_name == "USB_HID_DP" else ("3", "4")
        connected = [PAD_BY_KEY[("U6", u6_pair_nums[0])], PAD_BY_KEY[("U6", u6_pair_nums[1])]]
        remaining = [p for p in pads if p not in connected]
        net_grid_nodes = set()
        for up in connected:
            ugx, ugy = to_grid(up["wx"], up["wy"])
            for li in up["layers"]:
                net_grid_nodes.add((li, ugx, ugy))
    elif net_name == "VBUS_HID":
        connected = [PAD_BY_KEY[("J_HID", "A4B9")], PAD_BY_KEY[("J_HID", "B4A9")], PAD_BY_KEY[("D3", "2")]]
        remaining = [p for p in pads if p not in connected]
        net_grid_nodes = set()
        for up in connected:
            ux, uy = pad_route_anchor(up)
            ugx, ugy = to_grid(ux, uy)
            for li in up["layers"]:
                net_grid_nodes.add((li, ugx, ugy))
    elif net_name == "WIFI_EN":
        connected = [PAD_BY_KEY[("U7", "16")], PAD_BY_KEY[("U7", "17")], PAD_BY_KEY[("U7", "18")]]
        remaining = [p for p in pads if p not in connected]
        net_grid_nodes = set()
        for up in connected:
            ugx, ugy = to_grid(up["wx"], up["wy"])
            for li in up["layers"]:
                net_grid_nodes.add((li, ugx, ugy))
    while remaining:
        best_pair, best_d = None, 1e18
        for rp in remaining:
            rx, ry = pad_route_anchor(rp)
            for cp in connected:
                cx, cy = pad_route_anchor(cp)
                d = math.hypot(rx - cx, ry - cy)
                if d < best_d:
                    best_d, best_pair = d, (rp, cp)
        rp, cp = best_pair
        net_grid_nodes |= astar_route_pair(net_name, rp, cp, tw, vsz, vdr, net_grid_nodes, min_clr=mclr)
        axr, ayr = pad_route_anchor(rp); gx, gy = to_grid(axr, ayr)
        for li in rp["layers"]:
            net_grid_nodes.add((li, gx, gy))
        connected.append(rp); remaining.remove(rp)

# 3.3 4-Layer EMC/RF GND Stitching Vias
print("Placing 4-Layer EMC/RF GND stitching vias...")
_, stitch_bv = build_blocked_grids("GND", 0.20, 0.60, min_clr=0.24)
stitch_placed = []


def try_place_stitch_via(sx_mm, sy_mm, min_via_spacing=2.6, min_clr_mm=0.24):
    sgx, sgy = to_grid(sx_mm, sy_mm)
    if not (4 <= sgx < NX - 4 and 4 <= sgy < NY - 4):
        return False
    if stitch_bv[sgx, sgy]:
        return False
    vx, vy = to_mm(sgx, sgy)
    pt = Point(vx, vy)
    if not L_POLY.buffer(-0.9).contains(pt):
        return False
    if vx <= ATX_ISO_X_MAX + 0.9 and ATX_ISO_Y_MIN - 0.9 <= vy <= ATX_ISO_Y_MAX + 0.9:
        return False
    if 35.4 <= vx <= 38.2 and 47.2 <= vy <= 50.2:
        return False
    if any(math.hypot(vx - ox, vy - oy) < min_via_spacing for (ox, oy) in stitch_placed):
        return False
    for op in ALL_PADS:
        if op["npth"] and math.hypot(vx - op["wx"], vy - op["wy"]) < op["drill"] / 2.0 + (0.90 if op["ref"] == "H3" else 0.55):
            return False
        if op["net"] == "GND" and op["drill"] > 0 and math.hypot(vx - op["wx"], vy - op["wy"]) < 1.8:
            return False
        if op["net"] != "GND" and pt.distance(box(op["wx"] - op["ww"] / 2, op["wy"] - op["wh"] / 2, op["wx"] + op["ww"] / 2, op["wy"] + op["wh"] / 2)) - 0.30 < min_clr_mm:
            return False
    for (snet, li, sw, a, b) in COMMITTED_SEGS:
        if snet != "GND" and pt.distance(LineString([a, b])) - (0.60 + sw) / 2.0 < min_clr_mm:
            return False
    for (vnet, ovx, ovy, vsz, _) in COMMITTED_VIAS:
        if math.hypot(vx - ovx, vy - ovy) - (0.60 + vsz) / 2.0 < 0.28:
            return False
    commit_via("GND", vx, vy, 0.60, 0.30)
    stitch_placed.append((vx, vy))
    return True


for (x0, x1, y0, y1, step, msp) in [
    (34.5, 43.5, 34.5, 42.5, 2.0, 2.0),
    (35.0, 39.0, 45.0, 46.8, 0.8, 1.4),
]:
    for sx_mm in np.arange(x0, x1, step):
        for sy_mm in np.arange(y0, y1, step):
            try_place_stitch_via(sx_mm, sy_mm, min_via_spacing=msp, min_clr_mm=0.22)

for sx_mm in np.arange(2.5, BOARD_W - 1.8, 3.0):
    for sy_mm in np.arange(2.5, BOARD_H - 1.8, 3.0):
        try_place_stitch_via(sx_mm, sy_mm, min_via_spacing=3.2, min_clr_mm=0.25)
print(f"Placed {len(stitch_placed)} 4-Layer EMC/RF GND stitching vias.")

# =============================================================================
# 4. Geometric DRC & Electrical Connectivity Audit (>= 0.15 mm)
# =============================================================================
MIN_DRC_CLR = 0.15
drc_issues = []
safe_poly = L_POLY.buffer(-0.25)
for p in ALL_PADS:
    pb = box(p["wx"] - p["ww"] / 2, p["wy"] - p["wh"] / 2, p["wx"] + p["ww"] / 2, p["wy"] + p["wh"] / 2)
    if not safe_poly.contains(pb):
        drc_issues.append(f"PAD_OUT_OF_BOUNDS: {p['ref']}.{p['num']} ({p['wx']},{p['wy']})")

cy_boxes = []
for c in COMPONENTS:
    if c["ref"] == "U1":
        cy_boxes.append(("U1_L", box(LF_LEFT_X - 1.3, LF_PIN1_Y - 1.3, LF_LEFT_X + 1.3, LF_PIN1_Y + 10 * 2.54 + 1.3)))
        cy_boxes.append(("U1_R", box(LF_RIGHT_X - 1.3, LF_PIN1_Y - 1.3, LF_RIGHT_X + 1.3, LF_PIN1_Y + 10 * 2.54 + 1.3)))
    else:
        w2, h2 = c["cy_w"] / 2.0, c["cy_h"] / 2.0
        cy_boxes.append((c["ref"], box(c["x"] - w2, c["y"] - h2, c["x"] + w2, c["y"] + h2)))
for i in range(len(cy_boxes)):
    for j in range(i + 1, len(cy_boxes)):
        r1, b1 = cy_boxes[i]; r2, b2 = cy_boxes[j]
        if b1.intersects(b2) and b1.intersection(b2).area > 0.05:
            drc_issues.append(f"COURTYARD_OVERLAP: {r1} <-> {r2} ({b1.intersection(b2).area:.2f} mm2)")

min_tt_clr = min_tp_clr = min_via_clr = 99.0
seg_geoms = [(s[0], s[1], s[2], LineString([s[3], s[4]])) for s in COMMITTED_SEGS]
for i in range(len(seg_geoms)):
    n1, l1, w1, g1 = seg_geoms[i]
    for j in range(i + 1, len(seg_geoms)):
        n2, l2, w2, g2 = seg_geoms[j]
        if l1 != l2 or n1 == n2:
            continue
        d = g1.distance(g2) - (w1 + w2) / 2.0
        if d < min_tt_clr: min_tt_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"TRACK_TRACK: {n1} vs {n2} L{l1} ({d:.3f}mm)")

for n1, l1, w1, g1 in seg_geoms:
    for p in ALL_PADS:
        if p["net"] == n1 and not p["npth"]:
            continue
        if not p["npth"] and l1 not in p["layers"]:
            continue
        pb = Point(p["wx"], p["wy"]).buffer(p["ww"] / 2.0) if p["shape"] == "circle" else box(p["wx"] - p["ww"] / 2, p["wy"] - p["wh"] / 2, p["wx"] + p["ww"] / 2, p["wy"] + p["wh"] / 2)
        d = g1.distance(pb) - w1 / 2.0
        if d < min_tp_clr: min_tp_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"TRACK_PAD: {n1} vs {p['ref']}.{p['num']} ({d:.3f}mm)")

for i, (vn, vx, vy, vsz, vdr) in enumerate(COMMITTED_VIAS):
    vp = Point(vx, vy)
    for n1, l1, w1, g1 in seg_geoms:
        if n1 == vn:
            continue
        d = vp.distance(g1) - (vsz + w1) / 2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_TRACK: {vn} vs {n1} ({d:.3f}mm)")
    for p in ALL_PADS:
        if p["net"] == vn and not p["npth"]:
            continue
        pb = Point(p["wx"], p["wy"]).buffer(p["ww"] / 2.0) if p["shape"] == "circle" else box(p["wx"] - p["ww"] / 2, p["wy"] - p["wh"] / 2, p["wx"] + p["ww"] / 2, p["wy"] + p["wh"] / 2)
        d = vp.distance(pb) - vsz / 2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_PAD: {vn} vs {p['ref']}.{p['num']} ({d:.3f}mm)")
    for j in range(i + 1, len(COMMITTED_VIAS)):
        vn2, vx2, vy2, vsz2, _ = COMMITTED_VIAS[j]
        if vn == vn2:
            continue
        d = math.hypot(vx - vx2, vy - vy2) - (vsz + vsz2) / 2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_VIA: {vn} vs {vn2} ({d:.3f}mm)")

unconnected_nets = []
for net_name, pads in NET_PAD_LIST.items():
    if net_name in ("GND", "VBUS_EXT", "VBUS_OR", "VBUS_5V", "WIFI_3V3") or len(pads) < 2:
        continue
    nodes, adj, segs_net = [], {}, []

    def add_node(nd):
        nodes.append(nd); adj[len(nodes) - 1] = set(); return len(nodes) - 1

    for p in pads: add_node(("pad", p["wx"], p["wy"], p["layers"]))
    for (snet, li, sw, a, b) in COMMITTED_SEGS:
        if snet != net_name: continue
        i1 = add_node(("pt", a[0], a[1], (li,))); i2 = add_node(("pt", b[0], b[1], (li,)))
        adj[i1].add(i2); adj[i2].add(i1)
        segs_net.append((i1, i2, li, LineString([a, b])))
    for (vnet, vx, vy, vsz, _) in COMMITTED_VIAS:
        if vnet == net_name: add_node(("via", vx, vy, (0, 1)))
    for i in range(len(nodes)):
        pt_i = Point(nodes[i][1], nodes[i][2])
        for j in range(i + 1, len(nodes)):
            if not (set(nodes[i][3]) & set(nodes[j][3])): continue
            if math.hypot(nodes[i][1] - nodes[j][1], nodes[i][2] - nodes[j][2]) <= 0.16:
                adj[i].add(j); adj[j].add(i)
        for (i1, i2, li, ls) in segs_net:
            if li in nodes[i][3] and pt_i.distance(ls) <= 0.15:
                adj[i].add(i1); adj[i1].add(i); adj[i].add(i2); adj[i2].add(i)
    seen, q = {0}, [0]
    while q:
        u = q.pop()
        for v in adj[u]:
            if v not in seen: seen.add(v); q.append(v)
    if any(idx not in seen for idx in range(len(pads))):
        unconnected_nets.append(net_name)

usb_lengths = {}
for n in sorted(USB_HS_NETS):
    usb_lengths[n] = round(sum(math.hypot(b[0] - a[0], b[1] - a[1]) for (sn, _, _, a, b) in COMMITTED_SEGS if sn == n), 2)
rf_len = round(sum(math.hypot(b[0] - a[0], b[1] - a[1]) for (sn, _, _, a, b) in COMMITTED_SEGS if sn == "RF_ANT"), 2)
min_overall = min(min_tt_clr, min_tp_clr, min_via_clr)

print("=== Carrier PCB v3.6.3 (4-Layer JLC04161H-7628 ENIG 78x65mm) Pre-KiCad Summary ===")
print(f"Components            : {len(COMPONENTS)} footprints ({len(ALL_PADS)} pads)")
print(f"Routed Polylines/Vias : {len(TRACKS)} polylines, {len(VIAS)} vias")
print(f"Min Track-Track Gap   : {min_tt_clr:.3f} mm")
print(f"Min Track-Pad Gap     : {min_tp_clr:.3f} mm")
print(f"Min Via Clearance     : {min_via_clr:.3f} mm")
print(f"RF_ANT Microstrip     : {rf_len:.2f} mm x 0.32 mm (U7.2 -> J_ANT.2)")
print(f"USB 2.0 Pair Lengths  : {usb_lengths}")
print(f"Unconnected Nets      : {len(unconnected_nets)} {unconnected_nets}")
print(f"Pre-DRC Violations    : {len(drc_issues)}")
if drc_issues:
    for d in drc_issues[:25]: print("  !", d)
    raise RuntimeError(f"Pre-DRC failed with {len(drc_issues)} issues!")
if unconnected_nets:
    raise RuntimeError(f"Unconnected nets: {unconnected_nets}")

# =============================================================================
# 5. Export True 4-Layer KiCad 10 .kicad_pcb + .kicad_pro + Full Silkscreen!
# =============================================================================
def fp_silk_lines(c):
    kind = c["silk_kind"]
    out = []

    def ln(x1, y1, x2, y2, w=0.12):
        out.append(f'    (fp_line (start {x1:.3f} {y1:.3f}) (end {x2:.3f} {y2:.3f}) (stroke (width {w:.2f}) (type solid)) (layer "F.SilkS") (uuid "{uid()}"))')

    def circ(cx, cy, r=0.22, w=0.15):
        out.append(f'    (fp_circle (center {cx:.3f} {cy:.3f}) (end {cx + r:.3f} {cy:.3f}) (stroke (width {w:.2f}) (type solid)) (fill solid) (layer "F.SilkS") (uuid "{uid()}"))')

    def rect_s(x1, y1, x2, y2, w=0.12):
        ln(x1, y1, x2, y1, w); ln(x2, y1, x2, y2, w); ln(x2, y2, x1, y2, w); ln(x1, y2, x1, y1, w)

    if kind == "power_ic":
        pin = c["pads"][0]
        circ(pin["lx"], pin["ly"] - pin["h"] / 2 - 0.27, 0.12, 0.10)
        return out
    if kind == "polymer":
        ln(-0.42, -0.5, -0.42, 0.5, 0.15)
        ln(-0.68, 0, -0.16, 0, 0.15)
        return out
    if kind == "none":
        return out
    elif kind == "smd2":
        cw = max(0.35, min(abs(c["pads"][0]["lx"]) - c["pads"][0]["w"] / 2.0 - 0.12, 0.50))
        ch = c["pads"][0]["h"] / 2.0 + 0.18
        if cw > 0.10:
            ln(-cw, -ch, cw, -ch); ln(-cw, ch, cw, ch)
    elif kind == "diode_l":
        px = abs(c["pads"][0]["lx"]) + c["pads"][0]["w"] / 2.0 + 0.25
        py = c["pads"][0]["h"] / 2.0 + 0.25
        ln(-px, -py, -px, py, 0.22)
        ln(-px, -py, -px + 0.60, -py, 0.15)
        ln(-px, +py, -px + 0.60, +py, 0.15)
    elif kind == "tant_l":
        px = abs(c["pads"][0]["lx"]) + c["pads"][0]["w"] / 2.0 + 0.28
        py = c["pads"][0]["h"] / 2.0 + 0.25
        ln(-px, -py, -px, py, 0.24)
        ln(-px - 0.55, 0.0, -px - 0.15, 0.0, 0.15)
        ln(-px - 0.35, -0.20, -px - 0.35, +0.20, 0.15)
    elif kind == "ic_pin1":
        if c["fp"].startswith("SOP-16"):
            rect_s(-1.75, -5.0, 1.75, 5.0, 0.12)
            circ(-1.25, -4.45, 0.25)
        elif c["value"] == "TXU0202DCUR":
            circ(-0.55, -0.75, 0.18)
        elif c["fp"] == "SOT-23-6":
            ln(-0.45, -1.45, 0.45, -1.45, 0.12); ln(-0.45, 1.45, 0.45, 1.45, 0.12)
            circ(-1.15, -1.55, 0.20)
        elif c["fp"] == "Opto_EL357N_SOP4":
            rect_s(-1.85, -2.0, 1.85, 2.0, 0.12)
            circ(-1.35, -1.45, 0.24)
    elif kind == "sot223":
        rect_s(-1.55, -3.25, 1.55, 3.25, 0.15)
        circ(1.10, 2.30, 0.24)
    elif kind == "ufl":
        ln(-1.55, -1.35, -1.55, -0.80, 0.15)
        ln(-1.55, +0.80, -1.55, +1.35, 0.15)
        circ(-1.60, 0.0, 0.20)
    elif kind == "rf_mod":
        ln(-5.15, -5.55, -5.15, 5.55, 0.12); ln(5.15, -5.55, 5.15, 5.55, 0.12)
        circ(-4.55, -4.17, 0.35)
    elif kind == "xtal":
        circ(-1.95, +1.65, 0.18)
    elif kind == "usbc":
        # Clean front mouth alignment line strictly inside board edge & clear of all pads
        ln(-3.35, -3.60, -3.35, +3.60, 0.15)
    elif kind == "usba_n":
        ln(-6.8, -9.0, 6.8, -9.0, 0.15)
        circ(+3.50, +3.85, 0.25)
    elif kind == "usba_s":
        ln(-5.0, -7.5, 5.0, -7.5, 0.15)
        circ(-3.50, -3.95, 0.25)
    elif kind == "j4_rf":
        rect_s(-5.08, -2.54, 5.08, 2.54, 0.15)
        circ(+3.81, -2.85, 0.28)
    elif kind == "u1_dual":
        rect_s(-10.15, -13.95, -7.65, 13.95, 0.12)
        rect_s(+7.65, -13.95, +10.15, 13.95, 0.12)
        circ(-10.55, -12.70, 0.28)
    elif kind == "hdr_h":
        w = max(abs(p["lx"]) for p in c["pads"]) + 1.27
        rect_s(-w, -1.27, w, 1.27, 0.12)
        circ(c["pads"][0]["lx"], -1.65, 0.22)
    elif kind == "hdr_v":
        h = 8.15 if c["ref"] == "SW3" else max(abs(p["ly"]) for p in c["pads"]) + 1.27
        rect_s(-1.27, -h, 1.27, h, 0.12)
        circ(-1.65, c["pads"][0]["ly"], 0.22)
    elif kind == "sw_tact":
        rect_s(-2.45, -1.55, 2.45, 1.55, 0.12)
    elif kind == "box":
        cw, ch = c["cy"][0] / 2.0 - 0.15, c["cy"][1] / 2.0 - 0.15
        ln(-cw, -ch, cw, -ch)
    return out


pcb_lines = [
    '(kicad_pcb (version 20240108) (generator "luckfox_kvm_cad") (generator_version "3.6.3")',
    '  (general (thickness 1.6) (legacy_teardrops no))',
    '  (paper "A4")',
    '  (title_block (title "Luckfox Pico Mini B IP KVM Carrier v3.6.3 (4-Layer JLC04161H-7628 ENIG)") (rev "v3.6.3") (company "Luckfox KVM Open-Source") (comment 1 "All-SMT GCT USB4110-GF-A | Zero WSON | TPS2553 USB-A Limit | B5819W Anti-Backfeed"))',
    '  (layers',
    '    (0 "F.Cu" signal)',
    '    (1 "In1.Cu" power)',
    '    (2 "In2.Cu" power)',
    '    (31 "B.Cu" signal)',
    '    (32 "B.Adhes" user "B.Adhesive") (33 "F.Adhes" user "F.Adhesive")',
    '    (34 "B.Paste" user) (35 "F.Paste" user)',
    '    (36 "B.SilkS" user "B.Silkscreen") (37 "F.SilkS" user "F.Silkscreen")',
    '    (38 "B.Mask" user) (39 "F.Mask" user)',
    '    (44 "Edge.Cuts" user) (46 "B.CrtYd" user "B.Courtyard") (47 "F.CrtYd" user "F.Courtyard")',
    '    (48 "B.Fab" user) (49 "F.Fab" user)',
    '  )',
    '  (setup',
    '    (stackup',
    '      (layer "F.SilkS" (type "Top Silk Screen"))',
    '      (layer "F.Paste" (type "Top Solder Paste"))',
    '      (layer "F.Mask" (type "Top Solder Mask") (thickness 0.01))',
    '      (layer "F.Cu" (type "copper") (thickness 0.035))',
    '      (layer "dielectric 1" (type "prepreg") (thickness 0.2104) (material "FR4") (epsilon_r 4.6) (loss_tangent 0.02))',
    '      (layer "In1.Cu" (type "copper") (thickness 0.0152))',
    '      (layer "dielectric 2" (type "core") (thickness 1.065) (material "FR4") (epsilon_r 4.6) (loss_tangent 0.02))',
    '      (layer "In2.Cu" (type "copper") (thickness 0.0152))',
    '      (layer "dielectric 3" (type "prepreg") (thickness 0.2104) (material "FR4") (epsilon_r 4.6) (loss_tangent 0.02))',
    '      (layer "B.Cu" (type "copper") (thickness 0.035))',
    '      (layer "B.Mask" (type "Bottom Solder Mask") (thickness 0.01))',
    '      (layer "B.Paste" (type "Bottom Solder Paste"))',
    '      (layer "B.SilkS" (type "Bottom Silk Screen"))',
    '      (copper_finish "ENIG")',
    '      (dielectric_constraints no)',
    '    )',
    '    (pad_to_mask_clearance 0.05)',
    '    (pcbplotparams (layerselection 0x00010fc_ffffffff) (plot_on_all_layers_selection 0x0000000_00000000) (disableapertmacros no) (usegerberextensions yes) (usegerberattributes yes) (usegerberadvancedattributes yes) (creategerberjobfile yes) (subtractmaskfromsilk yes) (outputformat 1) (mirror no) (drillshape 1) (scaleselection 1) (outputdirectory ""))',
    '  )',
]
for idx, name in enumerate(NETS):
    pcb_lines.append(f'  (net {idx} "{name}")')

r, w, h, cx, cy = CORNER_R, BOARD_W, BOARD_H, CUT_X, CUT_Y
s2 = r * 0.70710678
for (x1, y1), (x2, y2) in [
    ((r, 0), (cx - r, 0)), ((cx, r), (cx, cy - r)), ((cx + r, cy), (w - r, cy)),
    ((w, cy + r), (w, h - r)), ((w - r, h), (r, h)), ((0, h - r), (0, r)),
]:
    pcb_lines.append(f'  (gr_line (start {x1:.3f} {y1:.3f}) (end {x2:.3f} {y2:.3f}) (stroke (width 0.15) (type solid)) (layer "Edge.Cuts") (uuid "{uid()}"))')
for (sx, sy), (mx, my), (ex, ey) in [
    ((0, r), (r - s2, r - s2), (r, 0)),
    ((cx - r, 0), (cx - r + s2, r - s2), (cx, r)),
    ((cx, cy - r), (cx + r - s2, cy - r + s2), (cx + r, cy)),
    ((w - r, cy), (w - r + s2, cy + r - s2), (w, cy + r)),
    ((w, h - r), (w - r + s2, h - r + s2), (w - r, h)),
    ((r, h), (r - s2, h - r + s2), (0, h - r)),
]:
    pcb_lines.append(f'  (gr_arc (start {sx:.3f} {sy:.3f}) (mid {mx:.3f} {my:.3f}) (end {ex:.3f} {ey:.3f}) (stroke (width 0.15) (type solid)) (layer "Edge.Cuts") (uuid "{uid()}"))')

for txt, tx, ty, sz, lyr in [
    ("KVM v3.6.3 4L", 20.5, 22.0, 0.80, "B.SilkS"),
    ("WIFI + BT + RF", 20.5, 25.0, 0.80, "B.SilkS"),
    ("J2 P- P+ R- R+", 7.5, 29.4, 0.80, "B.SilkS"),
    ("J3:G 3V C D", 26.5, 59.5, 0.80, "B.SilkS"),
    ("J5:T R G", 14.5, 59.5, 0.80, "B.SilkS"),
    ("1:G 2:3V3", 24.0, 39.8, 0.80, "F.SilkS"),
    ("BL-M8821CU1", 39.0, 39.4, 0.80, "F.SilkS"),
    ("CAPTURE BAY", 60.0, 46.0, 0.80, "F.SilkS"),
    ("W 1 2 3", 70.2, 45.2, 0.80, "F.SilkS"),
    ("RO LOCK", 60.0, 58.6, 0.80, "B.SilkS"),
    ("BOOT", 5.4, 23.0, 0.80, "B.SilkS"),
]:
    if lyr == "B.SilkS":
        pcb_lines.append(f'  (gr_text "{txt}" (at {tx:.2f} {ty:.2f} 0) (layer "B.SilkS") (uuid "{uid()}") (effects (font (size {sz:.2f} {sz:.2f}) (thickness 0.16)) (justify mirror)))')
    else:
        pcb_lines.append(f'  (gr_text "{txt}" (at {tx:.2f} {ty:.2f} 0) (layer "F.SilkS") (uuid "{uid()}") (effects (font (size {sz:.2f} {sz:.2f}) (thickness 0.15))))')

REF_WORLD_OVERRIDE = {
    "U1":     (20.5, 24.5),
    "J1":     (2.2, 14.6),
    "SW2":    (5.4, 24.9),
    "LED2":   (5.5, 28.4),
    "J_HOST": (37.3, 1.3),
    "J4":     (24.5, 33.4),
    "U7":     (39.0, 36.8),
    "J_ANT":  (36.8, 50.8),
    "U5":     (18.4, 41.6),
    "U8":     (29.0, 54.4),
    "C17":    (30.4, 46.0),
    "C18":    (22.2, 53.0),
    "C19":    (23.5, 59.6),
    "C20":    (44.2, 31.6),
    "J_CAP":  (60.0, 48.0),
    "SW1":    (60.0, 61.78),
    "SW3":    (70.4, 48.5),
    "H3":     (7.5, 43.0),
    "J_EXT1": (41.5, 62.2),
    "J_HID":  (2.2, 52.0),
}

for c in COMPONENTS:
    krot = c["kicad_rot"]
    pad_rot_s = f" {krot}" if krot != 0 else ""
    if c["ref"] in REF_WORLD_OVERRIDE:
        twx, twy = REF_WORLD_OVERRIDE[c["ref"]]
        dx, dy = twx - c["x"], twy - c["y"]
        rk = math.radians(krot)
        rlx = dx * math.cos(rk) - dy * math.sin(rk)
        rly = dx * math.sin(rk) + dy * math.cos(rk)
    else:
        rlx, rly = 0.0, -c["cy"][1] / 2 - 0.9
    pcb_lines.append(f'  (footprint "Luckfox_KVM:{c["fp"]}" (layer "F.Cu") (uuid "{uid()}") (at {c["x"]:.3f} {c["y"]:.3f} {krot})')
    ref_layer = "F.SilkS" if c["ref"] in {"U1", "J_HOST", "U7", "J1", "J_HID", "J_EXT1", "SW1", "J_CAP", "SW3"} else "F.Fab"
    pcb_lines.append(f'    (property "Reference" "{c["ref"]}" (at {rlx:.2f} {rly:.2f} 0) (layer "{ref_layer}") (uuid "{uid()}") (effects (font (size 0.8 0.8) (thickness 0.15))))')
    pcb_lines.append(f'    (property "Value" "{c["value"]}" (at 0 {c["cy"][1] / 2 + 0.9:.2f} 0) (layer "F.Fab") (uuid "{uid()}") (effects (font (size 0.8 0.8) (thickness 0.14))))')
    pcb_lines.extend(fp_silk_lines(c))
    if c["ref"] == "U1":
        pcb_lines.append(f'    (fp_rect (start -10.19 -14.00) (end -7.59 14.00) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
        pcb_lines.append(f'    (fp_rect (start 7.59 -14.00) (end 10.19 14.00) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
    else:
        cw, ch = c["cy"][0] / 2.0, c["cy"][1] / 2.0
        pcb_lines.append(f'    (fp_rect (start {-cw:.2f} {-ch:.2f}) (end {cw:.2f} {ch:.2f}) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
    for p in c["pads"]:
        if p["npth"]:
            pcb_lines.append(f'    (pad "" np_thru_hole circle (at {p["lx"]:.3f} {p["ly"]:.3f}) (size {p["drill"]:.2f} {p["drill"]:.2f}) (drill {p["drill"]:.2f}) (layers "*.Cu" "*.Mask") (uuid "{uid()}"))')
            continue
        nid = NET_ID[p["net"]]
        nc = f'(net {nid} "{p["net"]}")' if p["net"] else ""
        if p["drill"] > 0:
            drill = f'oval {p["slot"][0]:.2f} {p["slot"][1]:.2f}' if p["slot"] else f'{p["drill"]:.2f}'
            zc = " (zone_connect 2)" if (c["ref"], p["num"]) in {("J4", "1"), ("J_CAP", "S1"), ("J_EXT1", "4")} else ""
            pcb_lines.append(f'    (pad "{p["num"]}" thru_hole {p["shape"]} (at {p["lx"]:.3f} {p["ly"]:.3f}{pad_rot_s}) (size {p["w"]:.3f} {p["h"]:.3f}) (drill {drill}) (layers "*.Cu" "*.Mask") {nc}{zc} (uuid "{uid()}"))')
        else:
            pcb_lines.append(f'    (pad "{p["num"]}" smd {p["shape"]} (at {p["lx"]:.3f} {p["ly"]:.3f}{pad_rot_s}) (size {p["w"]:.3f} {p["h"]:.3f}) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.2) {nc} (uuid "{uid()}"))')
    pcb_lines.append('  )')

for net, layer, width, pts in TRACKS:
    nid = NET_ID[net]
    for a, b in zip(pts, pts[1:]):
        pcb_lines.append(f'  (segment (start {a[0]:.3f} {a[1]:.3f}) (end {b[0]:.3f} {b[1]:.3f}) (width {width:.3f}) (layer "{layer}") (net {nid}) (uuid "{uid()}"))')
for net, vx, vy, sz, dr in VIAS:
    pcb_lines.append(f'  (via (at {vx:.3f} {vy:.3f}) (size {sz:.3f}) (drill {dr:.3f}) (layers "F.Cu" "B.Cu") (net {NET_ID[net]}) (uuid "{uid()}"))')

zone_pts = (
    f"(xy 0.5 0.5) (xy {cx - 0.5:.2f} 0.5) (xy {cx - 0.5:.2f} {cy + 0.5:.2f}) "
    f"(xy {w - 0.5:.2f} {cy + 0.5:.2f}) (xy {w - 0.5:.2f} {h - 0.5:.2f}) (xy 0.5 {h - 0.5:.2f}) "
    f"(xy 0.5 {ATX_ISO_Y_MAX:.2f}) (xy {ATX_ISO_X_MAX:.2f} {ATX_ISO_Y_MAX:.2f}) "
    f"(xy {ATX_ISO_X_MAX:.2f} {ATX_ISO_Y_MIN:.2f}) (xy 0.5 {ATX_ISO_Y_MIN:.2f})"
)

pcb_lines.append(f'''  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "{uid()}")
    (hatch edge 0.5)
    (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
    (polygon (pts (xy 35.80 47.65) (xy 37.86 47.65) (xy 37.86 49.85) (xy 35.80 49.85)))
  )''')

pcb_lines.append(f'''  (zone (net {NET_ID["WIFI_3V3"]}) (net_name "WIFI_3V3") (layer "F.Cu") (uuid "{uid()}") (priority 1)
    (hatch edge 0.5) (connect_pads yes (clearance 0.20)) (min_thickness 0.18)
    (fill yes (thermal_gap 0.22) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts (xy 27.1 48.8) (xy 31.4 48.8) (xy 31.4 53.3) (xy 27.1 53.3)))
  )''')
pcb_lines.append(f'''  (zone (net {NET_ID["GND"]}) (net_name "GND") (layer "F.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.20)) (min_thickness 0.18)
    (fill yes (thermal_gap 0.22) (thermal_bridge_width 0.30) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

pcb_lines.append(f'''  (zone (net {NET_ID["GND"]}) (net_name "GND") (layer "In1.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

pcb_lines.append(f'''  (zone (net {NET_ID["VBUS_EXT"]}) (net_name "VBUS_EXT") (layer "In2.Cu") (uuid "{uid()}") (priority 1)
    (hatch edge 0.5) (connect_pads yes (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts (xy 7.50 1.80) (xy 15.80 1.80) (xy 15.80 5.75) (xy 10.60 5.75) (xy 10.60 18.20) (xy 7.50 18.20)))
  )''')
pcb_lines.append(f'''  (zone (net {NET_ID["VBUS_OR"]}) (net_name "VBUS_OR") (layer "In2.Cu") (uuid "{uid()}") (priority 1)
    (hatch edge 0.5) (connect_pads yes (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts (xy 8.60 58.20) (xy 12.80 58.20) (xy 12.80 6.45) (xy 18.40 6.45) (xy 18.40 1.70) (xy 21.60 1.70) (xy 21.60 8.20) (xy 15.80 8.20) (xy 15.80 60.80) (xy 8.60 60.80)))
  )''')
wifi_pts_str = " ".join(f"(xy {x:.2f} {y:.2f})" for x, y in WIFI_3V3_IN2_PTS)
pcb_lines.append(f'''  (zone (net {NET_ID["WIFI_3V3"]}) (net_name "WIFI_3V3") (layer "In2.Cu") (uuid "{uid()}") (priority 1)
    (hatch edge 0.5) (connect_pads yes (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts {wifi_pts_str}))
  )''')
pcb_lines.append(f'''  (zone (net {NET_ID["VBUS_5V"]}) (net_name "VBUS_5V") (layer "In2.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

pcb_lines.append(f'''  (zone (net {NET_ID["GND"]}) (net_name "GND") (layer "B.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.20)) (min_thickness 0.18)
    (fill yes (thermal_gap 0.22) (thermal_bridge_width 0.30) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

pcb_lines.append(')')
pcb_path = os.path.join(OUT_DIR, "luckfox_kvm_carrier.kicad_pcb")
with open(pcb_path, "w", encoding="utf-8") as f:
    f.write("\n".join(pcb_lines) + "\n")

pro_data = {
    "board": {
        "design_settings": {
            "defaults": {"board_outline_line_width": 0.15, "copper_line_width": 0.2},
            "rules": {
                "min_clearance": 0.15,
                "min_copper_edge_clearance": 0.35,
                "min_hole_clearance": 0.20,
                "min_hole_to_hole": 0.25,
                "min_silk_clearance": 0.0,
                "min_text_height": 0.80,
                "min_track_width": 0.15,
                "min_via_annular_width": 0.125,
                "min_via_diameter": 0.55,
                "solder_mask_min_width": 0.08,
            },
        }
    },
    "meta": {"filename": "luckfox_kvm_carrier.kicad_pro", "version": 1},
    "net_settings": {
        "classes": [{
            "clearance": 0.15,
            "diff_pair_gap": 0.15,
            "diff_pair_via_gap": 0.25,
            "diff_pair_width": 0.19,
            "name": "Default",
            "track_width": 0.19,
            "via_diameter": 0.60,
            "via_drill": 0.30,
        }]
    },
}
with open(os.path.join(OUT_DIR, "luckfox_kvm_carrier.kicad_pro"), "w", encoding="utf-8") as f:
    json.dump(pro_data, f, indent=2)

# Automated KiCad 10 CCW Round-Trip Self-Test
with open(pcb_path, "r", encoding="utf-8") as f:
    pcb_text = f.read()
fp_blocks = re.split(r'\n  \(footprint ', pcb_text)[1:]
rt_checked, rt_max_err = 0, 0.0
for blk in fp_blocks:
    m_fp = re.search(r'\(at\s+([-\d.]+)\s+([-\d.]+)(?:\s+([-\d.]+))?\)', blk.split('\n')[0])
    m_ref = re.search(r'\(property\s+"Reference"\s+"([^"]+)"', blk)
    fx, fy, frot = float(m_fp.group(1)), float(m_fp.group(2)), float(m_fp.group(3) or 0.0)
    ref = m_ref.group(1)
    rad_k = math.radians(frot)
    ck, sk = math.cos(rad_k), math.sin(rad_k)
    npth_ids = iter(p["num"] for p in ALL_PADS if p["ref"] == ref and p["npth"])
    for m_p in re.finditer(r'\(pad\s+"([^"]*)"\s+(\S+)\s+\S+\s+\(at\s+([-\d.]+)\s+([-\d.]+)(?:\s+([-\d.]+))?\)\s+\(size\s+([-\d.]+)\s+([-\d.]+)\)', blk):
        pnum, pkind = m_p.group(1), m_p.group(2)
        if pkind == "np_thru_hole":
            pnum = next(npth_ids)
        lx, ly, prot = float(m_p.group(3)), float(m_p.group(4)), float(m_p.group(5) or 0.0)
        pw, ph = float(m_p.group(6)), float(m_p.group(7))
        kx = fx + lx * ck + ly * sk
        ky = fy - lx * sk + ly * ck
        kww, kwh = (ph, pw) if (int(round(prot)) % 180 == 90) else (pw, ph)
        exp = PAD_BY_KEY[(ref, pnum)]
        err = max(abs(kx - exp["wx"]), abs(ky - exp["wy"]), abs(kww - exp["ww"]), abs(kwh - exp["wh"]))
        rt_max_err = max(rt_max_err, err)
        if err > 0.002:
            raise RuntimeError(f"KiCad CCW Round-Trip MISMATCH on {ref}.{pnum}: err={err:.4f}mm")
        rt_checked += 1
if rt_checked != len(ALL_PADS):
    raise RuntimeError(f"KiCad CCW Round-Trip count mismatch: {rt_checked} vs {len(ALL_PADS)}")
print(f"KiCad 10 CCW Round-Trip Self-Test: PASSED ({rt_checked}/{len(ALL_PADS)} pads verified, max_err={rt_max_err:.5f} mm!)")

# Schematic diagram (.kicad_sch) + PNG preview
SCH_BLOCKS = [
    ("1. Dual-Source 5V Auto-OR (J1 OR J_HID Single-Cable!), PTC, TVS & LDO", 14, 16, 160, 122, [
        ("J1 (Ext 5V) + D4 SS54\nJ_HID (PC 5V) + D3 SS54\nAuto-OR (C22452 SMA)", 20, 34, 58, 76),
        ("F1 1812 PTC 2.6A\nVBUS_OR -> VBUS_5V\n(C519813)", 62, 34, 100, 56),
        ("D2 SMBJ5.0A TVS\nC1 10uF + C2 100nF\n(C320217)", 62, 62, 100, 82),
        ("D1 B5819W (C8598)\nVBUS_5V->MINI_5V\nC29 10uF (Anti-Backfeed)", 56, 88, 102, 112),
        ("U8 LDL1117S33R (C435835)\n1.2A 350mV Low-Dropout!\nC17 100uF Tant (C16133)\nC18 100nF | C19/C20 10uF", 106, 34, 155, 112),
    ]),
    ("2. Dual Isolated ATX Optos (4-Layer Moat + NPTH H3)", 14, 130, 160, 208, [
        ("J2 ATX 1x4 90° RA\n1:PWR- 2:PWR+\n3:RST- 4:RST+", 22, 146, 54, 198),
        ("U2 EL357N (C29981)\nGPIO56 ATX PWR", 64, 146, 104, 168),
        ("U3 EL357N (C29981)\nGPIO57 ATX RST", 64, 176, 104, 198),
        ("R4 330R", 116, 150, 150, 164),
        ("R5 330R", 116, 180, 150, 194),
    ]),
    ("3. Debug UART2, OLED, RO Lock & 4-Pos Host SW3", 14, 216, 160, 278, [
        ("J5 UART2 / J3 OLED\nI2C3 R8/R9 4.7k\nSW2+R23 100R", 22, 234, 62, 270),
        ("SW1 SK12D07VG4\nRO Lock (GPIO54)\nLED2 R7 330R", 68, 234, 108, 270),
        ("SW3 6-Pin (14.2mm)\nR18 5.1k R19 2.2k(403)\nR20 6.8k(683) C15 100n", 114, 234, 154, 270),
    ]),
    ("U1: Mini B (U1.1 = MINI_5V via D1)", 174, 44, 244, 210, []),
    ("6. SI24R1 2.4G Multi-Host HID (Std Bottom-Pin UP)", 174, 218, 244, 278, [
        ("J4 SI24R1 2x4 Fem\nSPI0(GP2-5) C4 10uF\nR17 10k CE->3.3V\n1:GND(NE) ANT->REAR", 180, 234, 238, 272),
    ]),
    ("4. SL2.1A 4-Port Hub (No C10/C11) + TPS2553 USB-A Limit", 260, 16, 408, 150, [
        ("J_HOST USB4110-GF-A\nAll-SMT 16P (VBUS NC)\nR13/R14 5.1k | 5cm C-C", 268, 34, 332, 74),
        ("U4 SL2.1A Hub (C192893)\nX1 12MHz (NO C10/C11!)\nR24 4R7 | C32/C33 100n", 268, 82, 336, 140),
        ("U14 TPS2553 (SOT-23-6)\n1.295A Limit + 200uF\nJ_CAP + J_EXT1 2xUSB-A", 344, 34, 402, 80),
        ("P4: U7 BL-M8821CU1\n2.4G/5G Wi-Fi 5 + BT 4.2\n0.32mm RF -> U.FL", 344, 86, 402, 140),
    ]),
    ("5. WCH CH9329 Wired HID + TXU0202 Ioff + ±15kV ESD", 260, 158, 408, 278, [
        ("U9 TXU0202DCUR\nC5186957 UART4 Ioff\nC23/C24 100nF", 268, 176, 336, 224),
        ("U5 CH9329 (C2838834)\nC12 100nF + C22 10uF\nMode 0: Kbd+Abs+Rel", 268, 232, 336, 270),
        ("U6 USBLC6-2SC6 (C7519)\n±15kV Flow-Thru ESD\nJ_HID USB4110-GF-A", 344, 176, 402, 270),
    ]),
]
SCH_WIRES = [
    ((56, 45), (62, 45), "VBUS_EXT"), ((100, 45), (108, 45), "VBUS_5V"),
    ((102, 100), (174, 62), "MINI_5V"),
    ((150, 157), (174, 153), "ATX_PWR(56)"), ((150, 187), (174, 165), "ATX_RST(57)"),
    ((244, 72), (268, 54), "USB2 OTG"), ((300, 74), (300, 82), "USB_H 90R"),
    ((336, 98), (344, 56), "P1/P2/P3 90R"), ((336, 114), (344, 114), "P4: Wi-Fi5+BT"),
    ((244, 132), (268, 198), "UART4_TX/RX"), ((300, 224), (300, 232), "CH_TXD/RXD"),
    ((336, 250), (344, 225), "USB_HID 90R"),
    ((209, 210), (209, 234), "SPI0_M0"),
]

sch_lines = [
    '(kicad_sch (version 20231120) (generator "luckfox_kvm_cad") (generator_version "3.6.3")',
    f'  (uuid "{uid()}")', '  (paper "A3")',
    '  (title_block (title "Luckfox Pico Mini B IP KVM Carrier v3.6.3 — 4-Layer JLC04161H-7628 ENIG (All-SMT USB4110 + Zero WSON)") (rev "v3.6.3") (company "Luckfox KVM Open-Source"))',
    '  (lib_symbols)',
]
for title, x0, y0, x1, y1, subs in SCH_BLOCKS:
    sch_lines.append(f'  (rectangle (start {x0} {y0}) (end {x1} {y1}) (stroke (width 0.3) (type solid)) (fill (type none)) (uuid "{uid()}"))')
    sch_lines.append(f'  (text "{title}" (exclude_from_sim no) (at {x0 + 2} {y0 + 4} 0) (effects (font (size 1.5 1.5) bold) (justify left)) (uuid "{uid()}"))')
    for stxt, sx0, sy0, sx1, sy1 in subs:
        esc = stxt.replace("\n", "\\n")
        sch_lines.append(f'  (rectangle (start {sx0} {sy0}) (end {sx1} {sy1}) (stroke (width 0.25) (type solid)) (fill (type none)) (uuid "{uid()}"))')
        sch_lines.append(f'  (text "{esc}" (exclude_from_sim no) (at {sx0 + 2} {sy0 + 4} 0) (effects (font (size 1.25 1.25)) (justify left)) (uuid "{uid()}"))')
for (x1, y1), (x2, y2), lbl in SCH_WIRES:
    mx = round((x1 + x2) / 2.0, 2)
    sch_lines.append(f'  (wire (pts (xy {x1} {y1}) (xy {mx} {y1}) (xy {mx} {y2}) (xy {x2} {y2})) (stroke (width 0.2) (type default)) (uuid "{uid()}"))')
    sch_lines.append(f'  (label "{lbl}" (at {mx} {round((y1 + y2) / 2.0, 2)} 0) (effects (font (size 1.2 1.2))) (uuid "{uid()}"))')
sch_lines.append(')')
with open(os.path.join(OUT_DIR, "luckfox_kvm_carrier.kicad_sch"), "w", encoding="utf-8") as f:
    f.write("\n".join(sch_lines) + "\n")

sfig, sax = plt.subplots(figsize=(13.5, 9.2), dpi=170)
sfig.patch.set_facecolor("#0f172a"); sax.set_facecolor("#0f172a")
for title, x0, y0, x1, y1, subs in SCH_BLOCKS:
    sax.add_patch(patches.Rectangle((x0, y0), x1 - x0, y1 - y0, facecolor="#1e293b", edgecolor="#38bdf8", linewidth=1.4, alpha=0.88))
    sax.text(x0 + 2.5, y0 + 4.5, title, color="#7dd3fc", fontsize=7.6, fontweight="bold", va="top")
    for stxt, sx0, sy0, sx1, sy1 in subs:
        sax.add_patch(patches.Rectangle((sx0, sy0), sx1 - sx0, sy1 - sy0, facecolor="#0f172a", edgecolor="#94a3b8", linewidth=1.0))
        sax.text((sx0 + sx1) / 2, (sy0 + sy1) / 2, stxt, color="#f8fafc", fontsize=5.9, ha="center", va="center")
for k in range(11):
    pl, pr = k + 1, 22 - k; py = 62 + k * 13.2
    sax.text(177, py, f"{pl:2d}:{LUCKFOX_PINS[pl][0]}", color="#a7f3d0", fontsize=5.8, va="center")
    sax.text(241, py, f"{LUCKFOX_PINS[pr][0]}:{pr:2d}", color="#fde68a", fontsize=5.8, va="center", ha="right")
for (x1, y1), (x2, y2), lbl in SCH_WIRES:
    mx = (x1 + x2) / 2.0
    sax.plot([x1, mx, mx, x2], [y1, y1, y2, y2], color="#22d3ee", linewidth=1.1, alpha=0.85)
    ly_off = 10.5 if lbl == "UART4_TX/RX" else -1.8
    lx_off = -2.0 if lbl == "UART4_TX/RX" else 0.0
    sax.text(mx + lx_off, (y1 + y2) / 2 + ly_off, lbl, color="#fbbf24", fontsize=5.5, ha="center",
             bbox=dict(boxstyle="round,pad=0.12", fc="#0f172a", ec="none", alpha=0.85))
sax.set_xlim(5, 418); sax.set_ylim(288, 6); sax.set_aspect("equal"); sax.axis("off")
sax.set_title("Luckfox Pico Mini B IP KVM Carrier v3.6.3 — 4-Layer ENIG (All-SMT USB4110 + Zero WSON + TPS2553)", color="#f8fafc", fontsize=9.8, pad=8)
plt.tight_layout()
plt.savefig(os.path.join(OUT_DIR, "schematic_preview.png"), dpi=170, facecolor=sfig.get_facecolor())
plt.close()

# Merged BOM_JLCPCB.csv, BOM_SMT_JLCPCB.csv, CPL_JLCPCB.csv
bom_groups = {}
for c in COMPONENTS:
    if c["mount"] in ("NPTH", "PTH_MH"):
        continue
    key = (c["value"], c["fp"], c["lcsc"], c["mount"])
    group = bom_groups.setdefault(key, {"refs": [], "desc": c["desc"]})
    group["refs"].append(c["ref"])
    if group["desc"] != c["desc"]:
        group["desc"] = f'{c["value"]} / {c["fp"]}'


def write_bom(filename, *, smt_only):
    def sort_key(item):
        value, _, code, mount = item[0]
        return mount != "SMT", code or "ZZZ", value

    with open(os.path.join(OUT_DIR, filename), "w", newline="", encoding="utf-8-sig") as stream:
        writer = csv.writer(stream)
        writer.writerow(["Comment", "Designator", "Footprint", "Quantity", "LCSC Part #", "Mount Type", "Description"])
        for (value, fp, code, mount), info in sorted(bom_groups.items(), key=sort_key):
            if smt_only and mount != "SMT":
                continue
            refs = info["refs"]
            writer.writerow([value, ",".join(refs), fp, len(refs), code, mount, info["desc"]])


write_bom("BOM_JLCPCB.csv", smt_only=False)
write_bom("BOM_SMT_JLCPCB.csv", smt_only=True)

with open(os.path.join(OUT_DIR, "CPL_JLCPCB.csv"), "w", newline="", encoding="utf-8-sig") as f:
    wcsv = csv.writer(f)
    wcsv.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
    for c in COMPONENTS:
        if c["mount"] != "SMT":
            continue
        wcsv.writerow([c["ref"], f"{c['x']:.2f}mm", f"{BOARD_H - c['y']:.2f}mm", "Top", c["cpl_rot"]])

# PCB Preview PNG
fig, ax = plt.subplots(figsize=(13.0, 10.6), dpi=180)
fig.patch.set_facecolor("#0b1220"); ax.set_facecolor("#0b1220")
l_pts = [(0, 0), (CUT_X, 0), (CUT_X, CUT_Y), (BOARD_W, CUT_Y), (BOARD_W, BOARD_H), (0, BOARD_H)]
ax.add_patch(patches.Polygon(l_pts, closed=True, facecolor="#0d3b2e", edgecolor="#38bdf8", linewidth=1.8, zorder=1))
ax.add_patch(patches.Rectangle((CUT_X + 0.5, 0.5), BOARD_W - CUT_X - 1.0, CUT_Y - 1.0,
                               facecolor="#172554", edgecolor="#60a5fa", linestyle="--", linewidth=1.3, alpha=0.42, zorder=1))
ax.text((CUT_X + BOARD_W) / 2, 22.0,
        "OPEN CAPTURE STICK BAY\n(v3.6.3 4-Layer JLC04161H-7628 ENIG)\n\n3x GCT USB4110-GF-A All-SMT 16P\nZERO WSON/QFN (Hotplate Friendly!)\nU14 TPS2553 + D1 B5819W + U9 TXU0202",
        color="#93c5fd", fontsize=7.5, fontweight="bold", ha="center", va="center", zorder=2)
ax.add_patch(patches.Polygon(WIFI_3V3_IN2_PTS, closed=True, facecolor="#0ea5e9", edgecolor="#38bdf8", linestyle=":", linewidth=1.0, alpha=0.16, zorder=1))
ax.add_patch(patches.Rectangle((0.5, ATX_ISO_Y_MIN), ATX_ISO_X_MAX - 0.5, ATX_ISO_Y_MAX - ATX_ISO_Y_MIN,
                               facecolor="#3b1d2a", edgecolor="#fb7185", linestyle="--", linewidth=1.2, alpha=0.60, zorder=2))
ax.text(5.2, ATX_ISO_Y_MIN + 0.9, "ATX 4L ISO", color="#fda4af", fontsize=5.5, fontweight="bold", ha="center", zorder=3)
ax.add_patch(patches.Rectangle((LF_X0, LF_Y0), 21.02, 28.16, facecolor="#115e4b", edgecolor="#7dd3fc", linestyle=":", linewidth=1.2, alpha=0.42, zorder=2))
ax.add_patch(patches.Rectangle((32.5, 32.3), 13.0, 12.2, facecolor="#1e3a5f", edgecolor="#38bdf8", linestyle="-", linewidth=1.4, alpha=0.45, zorder=2))
ax.text(39.0, 38.4, "U7: BL-M8821CU1\n5G Wi-Fi + BT 4.2\n(P4)", color="#e0f2fe", fontsize=5.6, fontweight="bold", ha="center", va="center", zorder=10)

for net, layer, width, pts in TRACKS:
    xs = [p[0] for p in pts]; ys = [p[1] for p in pts]
    if net == "RF_ANT": color = "#facc15"
    elif net in USB_HS_NETS: color = "#22d3ee" if layer == "F.Cu" else "#a855f7"
    else: color = "#ef4444" if layer == "F.Cu" else "#38bdf8"
    ax.plot(xs, ys, color=color, linewidth=max(1.0, width * 4.0), solid_capstyle="round", solid_joinstyle="round",
            alpha=0.92 if layer == "F.Cu" else 0.72, zorder=4 if layer == "B.Cu" else 5)
for net, vx, vy, sz, dr in VIAS:
    vcol = "#38bdf8" if net == "WIFI_3V3" else ("#f43f5e" if net == "VBUS_5V" else "#f59e0b")
    ax.add_patch(patches.Circle((vx, vy), sz / 2, facecolor=vcol, edgecolor="#1e293b", linewidth=0.38, zorder=6))
    ax.add_patch(patches.Circle((vx, vy), dr / 2, facecolor="#0b1220", zorder=7))
for c in COMPONENTS:
    if c["ref"] != "U1":
        w2, h2 = c["cy_w"] / 2, c["cy_h"] / 2
        ax.add_patch(patches.Rectangle((c["x"] - w2, c["y"] - h2), c["cy_w"], c["cy_h"], facecolor="none", edgecolor="#cbd5e1", linewidth=0.65, alpha=0.6, zorder=6))
    for p in c["pads"]:
        if p["npth"]:
            ax.add_patch(patches.Circle((p["wx"], p["wy"]), p["drill"] / 2, facecolor="#0b1220", edgecolor="#94a3b8", linestyle="--", linewidth=0.8, zorder=9))
            continue
        if p["drill"] > 0:
            col = "#eab308"
            if p["shape"] == "oval":
                ax.add_patch(patches.FancyBboxPatch((p["wx"] - p["ww"] / 2, p["wy"] - p["wh"] / 2), p["ww"], p["wh"],
                             boxstyle=f"round,pad=0,rounding_size={min(p['ww'], p['wh']) / 2:.2f}",
                             facecolor=col, edgecolor="#0f172a", linewidth=0.35, zorder=8))
            else:
                ax.add_patch(patches.Circle((p["wx"], p["wy"]), p["w"] / 2, facecolor=col, edgecolor="#0f172a", linewidth=0.35, zorder=8))
            dw, dh = p["slot"] or (p["drill"], p["drill"])
            if c["rot"] % 180 == 90:
                dw, dh = dh, dw
            ax.add_patch(patches.FancyBboxPatch(
                (p["wx"] - dw / 2, p["wy"] - dh / 2), dw, dh,
                boxstyle=f"round,pad=0,rounding_size={p['drill'] / 2}",
                linewidth=0, facecolor="#0b1220", zorder=9))
        else:
            ax.add_patch(patches.Rectangle((p["wx"] - p["ww"] / 2, p["wy"] - p["wh"] / 2), p["ww"], p["wh"], facecolor="#fbbf24", edgecolor="#0f172a", linewidth=0.25, zorder=8))
    if c["ref"] not in ("U1", "U7"):
        tx, ty = REF_WORLD_OVERRIDE.get(c["ref"], (c["x"], c["y"] - c["cy_h"] / 2 - 0.85))
        ax.text(tx, ty, c["ref"], color="#f8fafc", fontsize=5.8, fontweight="bold", ha="center", va="center", zorder=10)

ax.set_xlim(-2.5, BOARD_W + 2.5); ax.set_ylim(BOARD_H + 2.5, -2.5); ax.set_aspect("equal")
ax.set_xlabel("X (mm)", color="#94a3b8"); ax.set_ylabel("Y (mm)", color="#94a3b8"); ax.tick_params(colors="#94a3b8")
ax.set_title(f"Carrier PCB v3.6.3 — 4-Layer JLC04161H-7628 ENIG (78x65mm | {len(COMPONENTS)} Parts | {len(bom_groups)} Merged BOM Rows | Min Gap: {min_overall:.2f}mm)",
             color="#f8fafc", fontsize=8.8, pad=10)
plt.tight_layout()
plt.savefig(os.path.join(OUT_DIR, "pcb_preview.png"), dpi=180, facecolor=fig.get_facecolor())
plt.close()

with open(os.path.join(OUT_DIR, "carrier_layout.json"), "w", encoding="utf-8") as f:
    json.dump({
        "version": "3.6.3_4layer_enig_jlc04161h_7628_usb4110_zero_wson",
        "layers": 4,
        "stackup": "JLC04161H-7628 (L1:F.Cu, L2:In1.Cu Solid GND, L3:In2.Cu VBUS_EXT+VBUS_5V+WIFI_3V3 Power, L4:B.Cu)",
        "board_w": BOARD_W, "board_h": BOARD_H, "cut_x": CUT_X, "cut_y": CUT_Y, "corner_r": CORNER_R,
        "lf_x0": LF_X0, "lf_y0": LF_Y0, "lf_left_x": LF_LEFT_X,
        "lf_right_x": LF_RIGHT_X, "lf_pin1_y": LF_PIN1_Y,
        "components": COMPONENTS,
        "bom_merged_rows": len(bom_groups),
        "drc_violations": drc_issues, "unconnected_nets": unconnected_nets,
        "kicad10_roundtrip_verified_pads": rt_checked, "kicad10_roundtrip_max_err_mm": round(rt_max_err, 5),
        "min_track_track_mm": round(min_tt_clr, 3), "min_track_pad_mm": round(min_tp_clr, 3),
        "min_via_clr_mm": round(min_via_clr, 3), "min_overall_clearance_mm": round(min_overall, 3),
        "rf_ant_length_mm": rf_len, "rf_ant_width_mm": 0.32,
        "usb_pair_lengths_mm": usb_lengths, "track_count": len(TRACKS), "via_count": len(VIAS),
        "smt_count": sum(1 for c in COMPONENTS if c["mount"] == "SMT"),
        "tht_count": sum(1 for c in COMPONENTS if c["mount"] == "THT"),
    }, f, indent=2)

print(f"CARRIER v3.6.3 4-LAYER ENIG PCB + PRO + SCH + MERGED BOM ({len(bom_groups)} rows) + CPL GENERATED SUCCESSFULLY!")
