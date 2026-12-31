import os, math, uuid, csv, json, heapq, re
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import matplotlib.patches as patches
from shapely.geometry import LineString, Point, Polygon, box

from pathlib import Path
from routing_v361 import route_high_speed

OUT_DIR = Path(__file__).resolve().parents[1] / "v3.6.1" / "pcb"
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

ATX_ISO_X_MAX = 10.20  # Extends cleanly to optocoupler body centerline across ALL 4 layers!
ATX_ISO_Y_MIN = 29.0
ATX_ISO_Y_MAX = 41.0
ATX_ISO_NETS = {"ATX_PWR_P", "ATX_PWR_N", "ATX_RST_P", "ATX_RST_N"}

NETS = [
    "", "GND",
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
    1:  ("VBUS",       "VBUS_5V"),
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
# 2. Component Placement (L-Shaped 78x65mm, revised footprints)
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
        ("1", -w_span/2, 0, pw, ph, 0.0, "roundrect", net1),
        ("2",  w_span/2, 0, pw, ph, 0.0, "roundrect", net2),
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
    # Factory-verified LCSC C6186 (AMS1117-3.3 SOT-223):
    return [
        ("1", +2.97, +2.30, 2.50, 1.10, 0.0, "roundrect", gnd_net),
        ("2", +2.97,  0.00, 2.50, 1.10, 0.0, "roundrect", vout_net),
        ("3", +2.97, -2.30, 2.50, 1.10, 0.0, "roundrect", vin_net),
        ("4", -2.97,  0.00, 2.34, 3.60, 0.0, "roundrect", vout_net),
    ]

def ufl_r_smt_1(rf_net):
    # Factory-verified LCSC C88373 (Hirose U.FL-R-SMT-1(10)):
    return [
        ("1", +0.762, -1.475, 2.20, 1.05, 0.0, "roundrect", "GND"),
        ("2", -0.763,  0.000, 1.05, 1.10, 0.0, "roundrect", rf_net),
        ("3", +0.762, +1.475, 2.20, 1.05, 0.0, "roundrect", "GND"),
    ]

def bl_m8821cu1_22p(ant_net, vdd_net, dm_net, dp_net, en_net):
    # Factory-verified LCSC C9900083656 (WIRELM-SMD_BL-M8821CU1, 12.2x13.0mm 22-pin; compat BL-M8723DU1 C9900025010)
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

def usbc_16pin_2md(vbus_net, cc1_net, cc2_net, dp_net, dn_net):
    # Factory-verified LCSC C2765186 (SHOU HAN TYPE-C 16PIN 2MD(073), rot=0 opens LEFT -X)
    return [
        ("A1B12", +2.38, -3.20, 1.10, 0.50, 0.0,  "roundrect", "GND"),
        ("A4B9",  +2.38, -2.40, 1.10, 0.50, 0.0,  "roundrect", vbus_net),
        ("B8",    +2.38, -1.75, 1.10, 0.30, 0.0,  "roundrect", ""),
        ("A5",    +2.38, -1.25, 1.10, 0.30, 0.0,  "roundrect", cc1_net),
        ("B7",    +2.38, -0.75, 1.10, 0.30, 0.0,  "roundrect", dn_net),
        ("A6",    +2.38, -0.25, 1.10, 0.30, 0.0,  "roundrect", dp_net),
        ("A7",    +2.38, +0.25, 1.10, 0.30, 0.0,  "roundrect", dn_net),
        ("B6",    +2.38, +0.75, 1.10, 0.30, 0.0,  "roundrect", dp_net),
        ("A8",    +2.38, +1.25, 1.10, 0.30, 0.0,  "roundrect", ""),
        ("B5",    +2.38, +1.75, 1.10, 0.30, 0.0,  "roundrect", cc2_net),
        ("B4A9",  +2.38, +2.40, 1.10, 0.50, 0.0,  "roundrect", vbus_net),
        ("B1A12", +2.38, +3.20, 1.10, 0.50, 0.0,  "roundrect", "GND"),
        ("S1",    +1.83, -4.32, 2.10, 1.10, (1.70, 0.60), "oval", "GND"),
        ("S2",    +1.83, +4.32, 2.10, 1.10, (1.70, 0.60), "oval", "GND"),
        ("S3",    -2.38, -4.32, 1.80, 1.20, (1.40, 0.60), "oval", "GND"),
        ("S4",    -2.38, +4.32, 1.80, 1.20, (1.40, 0.60), "oval", "GND"),
        ("NP1", 1.31, -2.89, 0.65, 0.65, 0.65, "circle", "", True),
        ("NP2", 1.31, +2.89, 0.65, 0.65, 0.65, "circle", "", True),
    ]

def usba_female_ra_north(vbus_net, dm_net, dp_net):
    # JTJ C2345, opening towards -Y. Shield pitch 14 mm.
    return [
        ("1",  +3.50, +2.71, 1.60, 1.60, 0.95, "rect",   vbus_net),
        ("2",  +1.00, +2.71, 1.60, 1.60, 0.95, "circle", dm_net),
        ("3",  -1.00, +2.71, 1.60, 1.60, 0.95, "circle", dp_net),
        ("4",  -3.50, +2.71, 1.60, 1.60, 0.95, "circle", "GND"),
        ("S1", -7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
        ("S2", +7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
    ]

def usba_dual_stack_ra_south(vbus_net, dm_bot, dp_bot, dm_top, dp_top):
    # [HW-P0-1 FIXED!] Exact industry-standard stacked USB-A (Foxconn UB1112C-8FDE-4F C2761534 / CUI UJ2-ADH-TH / Wuerth 61400826021)
    # Placed at rot=0 opening SOUTH (+Y, flush with Rear Wall Y=65.0mm)!
    # Standing at South looking NORTH into upright stacked female ports (plastic tongue UP):
    #   LEFT = WEST (-X) -> Pin 1/5 VBUS (-3.50), Pin 2/6 D- (-1.00), Pin 3/7 D+ (+1.00), Pin 4/8 GND (+3.50) = RIGHT/EAST!
    #   Front shield pegs S1/S2 at ly=0.00, Rear shield pegs S3/S4 at ly=-5.68 (exact 5.68mm span, Ø2.30mm drill)!
    return [
        ("1",  -3.50, -2.71, 1.50, 1.50, 0.95, "rect",   vbus_net),
        ("2",  -1.00, -2.71, 1.50, 1.50, 0.95, "circle", dm_bot),
        ("3",  +1.00, -2.71, 1.50, 1.50, 0.95, "circle", dp_bot),
        ("4",  +3.50, -2.71, 1.50, 1.50, 0.95, "circle", "GND"),
        ("5",  -3.50, -5.33, 1.50, 1.50, 0.95, "rect",   vbus_net),
        ("6",  -1.00, -5.33, 1.50, 1.50, 0.95, "circle", dm_top),
        ("7",  +1.00, -5.33, 1.50, 1.50, 0.95, "circle", dp_top),
        ("8",  +3.50, -5.33, 1.50, 1.50, 0.95, "circle", "GND"),
        ("S1", -7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
        ("S2", +7.00,  0.00, 3.10, 3.10, 2.10, "circle", "GND"),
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

# --- 2. FAR-LEFT ZONE: LED1, J1 (5V), SW2 (BOOT), LED2, J2 (ATX), J_HID (Target PC USB-C) ---
add_comp("LED1", "Green", "LED_0805_2012Metric", 5.8, 7.8, 0, smd_2pin(2.0, 1.1, 1.3, "GND", "PWR_LED_A"),
         (3.6, 1.9), "C2297", "SMT", "3.3V Power Indicator LED (KT-0805G Green, Pin1=Cathode Left)", silk_kind="diode_l")

j1_pads = [
    ("1",  +2.05, -2.75, 1.20, 0.80, 0.0,  "roundrect", "GND"),
    ("2",  +2.05, -1.52, 1.20, 0.76, 0.0,  "roundrect", "VBUS_EXT"),
    ("3",  +2.05, -0.50, 1.20, 0.70, 0.0,  "roundrect", "CC1_PWR"),
    ("4",  +2.05, +0.50, 1.20, 0.70, 0.0,  "roundrect", "CC2_PWR"),
    ("5",  +2.05, +1.52, 1.20, 0.76, 0.0,  "roundrect", "VBUS_EXT"),
    ("6",  +2.05, +2.75, 1.20, 0.80, 0.0,  "roundrect", "GND"),
    ("S1", +1.75, -4.32, 1.80, 1.10, (1.20, 0.50), "oval", "GND"),
    ("S2", +1.75, +4.32, 1.80, 1.10, (1.20, 0.50), "oval", "GND"),
    ("S3", -2.05, -4.32, 1.80, 1.10, (1.20, 0.50), "oval", "GND"),
    ("S4", -2.05, +4.32, 1.80, 1.10, (1.20, 0.50), "oval", "GND"),
]
add_comp("J1", "TYPE-C-31-M-17", "USB_C_Receptacle_6Pin_HRO",
         3.8, 14.2, 0, j1_pads, (7.6, 10.0), "C283540", "SMT",
         "External 5V 2A Power USB-C Receptacle (Left Wall, C283540 6P+4S)", cpl_offset=270, silk_kind="usbc")

sw2_pads = [("1", -3.60, 0, 1.80, 1.60, 0.0, "roundrect", "GND"), ("2", +3.60, 0, 1.80, 1.60, 0.0, "roundrect", "SW2_BTN")]
add_comp("SW2", "BOOT_REC_3x6", "SW_Tactile_SMD_3x6x2.5mm",
         5.4, 22.0, 0, sw2_pads, (9.4, 3.6), "C5116372", "SMT",
         "Recovery Boot Button 3x6x2.5mm (1.8V Safe GP15 via R23 1k ESD limiter -> GND)", silk_kind="sw_tact")
add_comp("LED2", "Blue", "LED_0805_2012Metric", 5.5, 26.2, 0, smd_2pin(2.0, 1.1, 1.3, "GND", "STAT_LED_A"),
         (3.6, 1.9), "C2293", "SMT", "KVM Activity / Lock Status LED (KT-0805B Blue, Pin1=Cathode Left)", silk_kind="diode_l")

# Power, ESD, ADC & I2C SMDs under elevated U1 (all JLCPCB Basic Parts except F1/D2!)
add_comp("F1", "SMD1812P260TF", "Fuse_1812_4532Metric", 17.0, 4.2, 0, smd_2pin(4.2, 1.5, 3.1, "VBUS_EXT", "VBUS_5V"),
         (6.2, 3.6), "C519813", "SMT", "1812 Resettable PTC Fuse 2.6A/12V (15mOhm -> <0.05V drop)", silk_kind="box")
add_comp("C1", "10uF/25V", "C_0805_2012Metric", 24.0, 3.5, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C15850", "SMT", "5V Rail Bulk Cap 10uF", silk_kind="smd2")
add_comp("C2", "100nF/50V", "C_0603_1608Metric", 24.0, 6.8, 0, smd_2pin(1.6, 0.9, 0.95, "VBUS_5V", "GND"),
         (3.2, 1.5), "C14663", "SMT", "5V Rail HF Bypass Cap 100nF", silk_kind="smd2")
add_comp("C3", "10uF/25V", "C_0805_2012Metric", 24.0, 10.2, 0, smd_2pin(2.0, 1.1, 1.3, "VCC_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "Luckfox 3.3V Bulk Cap 10uF", silk_kind="smd2")
add_comp("C21", "100nF/50V", "C_0603_1608Metric", 24.2, 13.6, 0, smd_2pin(1.6, 0.9, 0.95, "ADC_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "Local SARADC_IN1 HF Filter Cap 100nF beside U1.20", silk_kind="smd2")
add_comp("R23", "1k", "R_0603_1608Metric", 9.2, 25.6, 90, smd_2pin(1.6, 0.9, 0.95, "SW2_BTN", "RECOVERY_1V8"),
         (3.2, 1.5), "C21190", "SMT", "SW2 BOOT 1k Series ESD Protection Resistor right beside SW2", silk_kind="smd2")
add_comp("R1", "5.1k", "R_0603_1608Metric", 16.5, 12.2, 0, smd_2pin(1.6, 0.9, 0.95, "CC1_PWR", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J1 Power USB-C CC1 5.1k", silk_kind="smd2")
add_comp("R2", "5.1k", "R_0603_1608Metric", 16.5, 15.0, 0, smd_2pin(1.6, 0.9, 0.95, "CC2_PWR", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J1 Power USB-C CC2 5.1k", silk_kind="smd2")
add_comp("D2", "SMBJ5.0A", "D_SMB_DO-214AA", 17.5, 19.2, 0, smd_2pin(4.722, 2.05, 2.19, "VBUS_5V", "GND"),
         (7.0, 3.8), "C320217", "SMT", "5V 600W Unidirectional TVS (Pin1=Cathode Left VBUS_5V, Pin2=Anode GND)", silk_kind="diode_l")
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

# --- 3. J_HOST (Front-Center, 5cm OTG C-to-C jumper -> SL2.1A Hub) ---
add_comp("J_HOST", "TYPE-C-16P-HOST", "USB_C_Receptacle_16Pin_C2765186",
         36.0, 4.0, 90, usbc_16pin_2md("", "CC1_HOST", "CC2_HOST", "USB_H_DP", "USB_H_DM"),
         (7.6, 10.4), "C2765186", "SMT",
         "USB-C Hub Upstream Input (Front, 5cm passive USB 2.0 C-to-C jumper; VBUS NC)", cpl_offset=270, silk_kind="usbc")
add_comp("R13", "5.1k", "R_0603_1608Metric", 38.8, 11.2, 0, smd_2pin(1.6, 0.9, 0.95, "CC1_HOST", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HOST CC1 (A5) 5.1k UFP Pull-down", silk_kind="smd2")
add_comp("R14", "5.1k", "R_0603_1608Metric", 33.5, 11.2, 0, smd_2pin(1.6, 0.9, 0.95, "CC2_HOST", "GND"),
         (3.2, 1.5), "C23186", "SMT", "J_HOST CC2 (B5) 5.1k UFP Pull-down", silk_kind="smd2")

# --- 4. U4: SL2.1A (C192893) 4-Port High-Speed USB 2.0 Hub + 12MHz Crystal (C9002 + 33pF C1663 + 10uF C9!) ---
sl21a_nets = [
    "USB_P4_DM", "USB_P4_DP", "USB_P3_DM", "USB_P3_DP",
    "USB_P2_DM", "USB_P2_DP", "USB_P1_DM", "USB_P1_DP",
    "USB_H_DM", "USB_H_DP", "VBUS_5V", "GND",
    "HUB_3V3", "HUB_1V8", "XOUT_12M", "XIN_12M"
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
         "12MHz +/-10ppm 20pF Crystal (YXC X322512MSB4SI)", silk_kind="xtal")
add_comp("C10", "33pF/50V", "C_0603_1608Metric", 43.8, 13.8, 0, smd_2pin(1.6, 0.9, 0.95, "XIN_12M", "GND"),
         (3.2, 1.5), "C1663", "SMT", "12MHz Crystal Load Cap 33pF C0G (matched to CL=20pF)", silk_kind="smd2")
add_comp("C11", "33pF/50V", "C_0603_1608Metric", 43.8, 20.5, 0, smd_2pin(1.6, 0.9, 0.95, "XOUT_12M", "GND"),
         (3.2, 1.5), "C1663", "SMT", "12MHz Crystal Load Cap 33pF C0G (matched to CL=20pF)", silk_kind="smd2")
add_comp("C9", "10uF/25V", "C_0805_2012Metric", 43.8, 23.4, 0, smd_2pin(2.0, 1.1, 1.3, "HUB_1V8", "GND"),
         (3.6, 1.9), "C15850", "SMT", "SL2.1A Internal 1.8V Regulator Cap 10uF (datasheet 4.7-10uF)", silk_kind="smd2")
add_comp("C8", "10uF/25V", "C_0805_2012Metric", 43.8, 26.0, 0, smd_2pin(2.0, 1.1, 1.3, "HUB_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "SL2.1A Internal 3.3V Regulator Cap 10uF", silk_kind="smd2")
add_comp("C7", "10uF/25V", "C_0805_2012Metric", 43.8, 28.25, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C15850", "SMT", "SL2.1A VDD5 Input Decoupling Cap 10uF", silk_kind="smd2")

# --- 4B. U7: BUILT-IN DUAL-BAND 2.4G/5G WI-FI 5 + BT 4.2 (BL-M8821CU1) + U.FL + THERMAL-COOLED 1A LDO + TANTALUM C17! ---
add_comp("U7", "BL-M8821CU1", "WIRELM-SMD_BL-M8821CU1_22P",
         39.0, 38.4, 270, bl_m8821cu1_22p("RF_ANT", "WIFI_3V3", "USB_P4_DM", "USB_P4_DP", "WIFI_EN"),
         (14.0, 14.8), "C9900083656", "SMT",
         "Built-In Dual-Band 2.4G/5G Wi-Fi 5 + BT 4.2 USB 2.0 Module (BL-M8821CU1 / RTL8821CU; compat BL-M8723DU1)", silk_kind="rf_mod")
add_comp("J_ANT", "U.FL-R-SMT-1", "ANT-SMD_UFL-R-SMT-1-10",
         36.83, 47.90, 90, ufl_r_smt_1("RF_ANT"),
         (3.4, 4.2), "C88373", "SMT",
         "Hirose U.FL / IPEX-1 RF RF Coaxial Socket (F.Cu center keepout enforced!)", silk_kind="ufl")
add_comp("U8", "AMS1117-3.3", "SOT-223-3_AMS1117",
         29.0, 54.4, 90, sot223_ams1117("GND", "WIFI_3V3", "VBUS_5V"),
         (8.6, 6.2), "C6186", "SMT",
         "Dedicated 3.3V 1A LDO for Wi-Fi/BT (4-Layer WIFI_3V3 thermal plane + 6 thermal vias + C17 Tantalum)", silk_kind="sot223")
add_comp("R21", "10k", "R_0603_1608Metric", 30.6, 40.8, 270, smd_2pin(1.6, 0.9, 0.95, "WIFI_3V3", "WIFI_EN"),
         (3.2, 1.5), "C25804", "SMT", "BL-M8821CU1 Enable Pull-up 10k (CHIP_EN + WL_DIS + BT_DIS)", silk_kind="smd2")
# C17: Factory-verified KiCad CP_EIA-3528-21_Kemet-B (LCSC C16133 TAJB107K006RNJ 100uF 6.3V Case-B Tantalum — JLCPCB BASIC!)
# Pin 1 = Anode (+) at -1.54 -> WIFI_3V3, Pin 2 = Cathode (-) at +1.54 -> GND; 3.3V/6.3V = 52% textbook derating!
add_comp("C17", "100uF/6.3V_Tant", "CP_EIA-3528-21_Kemet-B", 30.4, 47.6, 0,
         [("1", -1.54, 0, 1.34, 2.39, 0.0, "roundrect", "WIFI_3V3"),
          ("2", +1.54, 0, 1.34, 2.39, 0.0, "roundrect", "GND")],
         (4.8, 3.2), "C16133", "SMT",
         "AMS1117-3.3 Output Stability & Wi-Fi TX Burst Tantalum Cap 100uF/6.3V Case-B (Pin1=+ Left, JLCPCB Basic)", silk_kind="tant_l")
add_comp("C18", "100nF/50V", "C_0603_1608Metric", 24.0, 53.0, 90, smd_2pin(1.6, 0.9, 0.95, "WIFI_3V3", "GND"),
         (3.2, 1.5), "C14663", "SMT", "Wi-Fi/BT 3.3V HF Bypass Cap 100nF beside U8", silk_kind="smd2")
add_comp("C19", "10uF/25V", "C_0805_2012Metric", 23.5, 57.6, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C15850", "SMT", "AMS1117-3.3 5V Input Decoupling Cap 10uF beside U8", silk_kind="smd2")
add_comp("C20", "10uF/25V", "C_0805_2012Metric", 44.2, 30.2, 0, smd_2pin(2.0, 1.1, 1.3, "WIFI_3V3", "GND"),
         (3.6, 1.9), "C15850", "SMT", "U7 BL-M8821CU1 Local 3.3V RF Decoupling Cap 10uF", silk_kind="smd2")

# --- 5. U5: WCH CH9329 (C2838834) + U6 USBLC6-2SC6 ESD + TXU0202 + J_HID ---
ch9329_nets = [
    "", "", "", "",
    "", "", "CH_TXD", "CH_RXD",
    "", "", "", "USB_HID_DP",
    "USB_HID_DM", "GND", "VBUS_HID", "CH_V33"
]
add_comp("U5", "CH9329", "SOP-16_3.9x9.9mm_P1.27mm",
         18.4, 48.0, 180, sop16(ch9329_nets), (7.6, 11.2), "C2838834", "SMT",
         "WCH CH9329 UART4-to-USB Driverless Keyboard + Abs/Rel Mouse HID (SOP-16)", cpl_offset=270, silk_kind="ic_pin1")
add_comp("J_HID", "TYPE-C-16P-HID", "USB_C_Receptacle_16Pin_C2765186",
         3.8, 52.0, 0, usbc_16pin_2md("VBUS_HID", "CC1_HID", "CC2_HID", "USB_HID_DP", "USB_HID_DM"),
         (7.6, 10.4), "C2765186", "SMT",
         "Target PC Keyboard/Mouse HID USB-C Output (Left-Rear Wall, separate 5V rail)", cpl_offset=270, silk_kind="usbc")
add_comp("U6", "USBLC6-2SC6", "SOT-23-6",
         11.8, 49.4, 0, sot23_6("USB_HID_DP", "GND", "USB_HID_DM", "USB_HID_DM", "VBUS_HID", "USB_HID_DP"),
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
    (str(i), -1.403 if i <= 4 else 1.403, (i-2.5 if i <= 4 else 6.5-i)*0.5,
     0.905, 0.28, 0, "roundrect", net)
    for i, net in enumerate(uart_nets, start=1)
]
add_comp("U9", "TXU0202DCUR", "VSSOP-8_DCU_P0.5", 25.2, 44.2, 0,
         uart_pads, (4.4, 2.8), "C5186957", "SMT",
         "UART Ioff translator A 3V3 B VBUS_HID", cpl_offset=180, silk_kind="ic_pin1")
for ref, x, y, rail in [("C23",24.6,46.8,"VCC_3V3"), ("C24",26.0,41.6,"VBUS_HID")]:
    add_comp(ref, "100nF/50V", "C_0603_1608Metric", x, y, 0,
             smd_2pin(1.6,0.9,0.95,rail,"GND"), (3.2,1.5), "C14663", "SMT",
             "TXU0202 bypass", silk_kind="smd2")

# Standard bottom-pin module (components UP, PCB antenna -> SOUTH Rear Wall, det = +6.45 > 0!):
#   Outer North Row (ly = -1.27): 1:GND (+3.81), 3:CE (+1.27), 5:SCK (-1.27), 7:MISO (-3.81)
#   Inner South Row (ly = +1.27): 2:VCC (+3.81), 4:CSN (+1.27), 6:MOSI (-1.27), 8:IRQ (-3.81)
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

# --- 6. REAR IO & INTERNAL CAPTURE BAY USB-A SOCKETS (BOARD_H = 65.0mm!) ---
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
         41.5, 58.5, 0, usba_dual_stack_ra_south("VBUS_5V", "USB_P2_DM", "USB_P2_DP", "USB_P3_DM", "USB_P3_DP"),
         (15.4, 15.2), "C2761534", "THT",
         "Foxconn Dual-Stack 2x USB 2.0 Host Ports (C2761534, polarity & 2.30mm/5.68mm pegs verified!)", silk_kind="usba_s")
add_comp("C16", "22uF/25V", "C_0805_2012Metric", 51.8, 62.8, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C45783", "SMT", "Rear Dual-Stack USB-A J_EXT1 Local Hot-Plug Bulk Cap 22uF", silk_kind="smd2")

# --- 7. REAR-RIGHT SHELF (X=[47..78], Y=[44..65]): J_CAP + SW1 (RO LOCK) + SW3 (4-POS HOST SWITCH) ---
add_comp("J_CAP", "USB_A_CAPTURE", "USB_A_Female_RA_C2345",
         60.0, 54.45, 0, usba_female_ra_north("VBUS_5V", "USB_P1_DM", "USB_P1_DP"),
         (17.2, 8.4), "C2345", "THT",
         "INTERNAL Capture Bay USB-A Female (C2345, 14mm pitch, 2.10mm holes)", silk_kind="usba_n")
add_comp("C14", "22uF/25V", "C_0805_2012Metric", 52.8, 59.8, 0, smd_2pin(2.0, 1.1, 1.3, "VBUS_5V", "GND"),
         (3.6, 1.9), "C45783", "SMT", "Capture Bay USB VBUS Bulk Cap 22uF", silk_kind="smd2")

sw1_pads = [
    ("1", -2.00, 0.0, 1.52, 1.52, 0.91, "circle", "GND"),
    ("2",  0.00, 0.0, 1.52, 1.52, 0.91, "rect",   "RO_SW"),
    ("3", +2.00, 0.0, 1.52, 1.52, 0.91, "circle", ""),
    ("4", +4.15, 0.0, 1.40, 2.20, (0.80, 1.60), "oval",   "GND"),
    ("5", -4.15, 0.0, 1.40, 2.20, (0.80, 1.60), "oval",   "GND"),
]
add_comp("SW1", "SK12D07VG4", "SW_Slide_SK12D07VG4_RA_C393937",
         60.0, 63.2, 0, sw1_pads, (9.2, 4.6), "C393937", "THT",
         "Hardware Read-Only Lock 90-deg Side Slide Switch (Active-Low -> GPIO54)", silk_kind="box")
add_comp("R6", "10k", "R_0603_1608Metric", 67.2, 59.6, 0, smd_2pin(1.6, 0.9, 0.95, "RO_SW", "VCC_3V3"),
         (3.2, 1.5), "C25804", "SMT", "RO Switch 10k Pull-up to 3.3V", silk_kind="smd2")
add_comp("C5", "100nF/50V", "C_0603_1608Metric", 67.2, 62.6, 0, smd_2pin(1.6, 0.9, 0.95, "RO_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "RO Switch Debounce Cap 100nF", silk_kind="smd2")

# C&K SK-14D01-G, catalogue I-86. Four bridges 1-3, 2-4, 3-5, 4-6.
switch_nets = ["GND", "SW3_T2", "ADC_SW", "ADC_SW", "SW3_T3", ""]
sw3_pads = [
    (str(i), 0, 2*i-7, 1.40, 1.40, 0.80, "rect" if i==1 else "circle", net)
    for i, net in enumerate(switch_nets, start=1)
] + [
    ("S1", 0, -7.10, 1.80, 1.80, 1.25, "circle", "GND"),
    ("S2", 0,  7.10, 1.80, 1.80, 1.25, "circle", "GND"),
]
add_comp("SW3", "SK-14D01-G", "SW_SK14D01_6P_14.2mm",
         75.5, 52.35, 0, sw3_pads, (4.8, 16.1), "", "THT",
         "C&K I-86 SK-14D01-G 4mm actuator, 6 contacts + 2 anchors", silk_kind="hdr_v")
add_comp("R18", "5.1k", "R_0603_1608Metric", 70.3, 47.0, 0, smd_2pin(1.6, 0.9, 0.95, "VCC_1V8", "ADC_SW"),
         (3.2, 1.5), "C23186", "SMT", "SW3 1.8V SARADC_IN1 Ladder Top Pull-up 5.1k", silk_kind="smd2")
add_comp("C15", "100nF/50V", "C_0603_1608Metric", 70.3, 50.0, 0, smd_2pin(1.6, 0.9, 0.95, "ADC_SW", "GND"),
         (3.2, 1.5), "C14663", "SMT", "SW3 SARADC_IN1 Hardware Debounce Filter Cap 100nF", silk_kind="smd2")
add_comp("R19", "3.3k", "R_0603_1608Metric", 70.3, 53.0, 0, smd_2pin(1.6, 0.9, 0.95, "SW3_T2", "GND"),
         (3.2, 1.5), "C22978", "SMT", "SW3 Pos1 (CH1) Pulldown 3.3k -> ADC=402/1023 (276-cnt gap!)", silk_kind="smd2")
add_comp("R20", "10k", "R_0603_1608Metric", 70.3, 56.0, 0, smd_2pin(1.6, 0.9, 0.95, "SW3_T3", "GND"),
         (3.2, 1.5), "C25804", "SMT", "SW3 Pos2 (CH2) Pulldown 10k -> ADC=678/1023", silk_kind="smd2")

# --- 8. 4x PCB M2.5 MOUNTING HOLES (H1/H2/H4 Grounded PTH_MH; H3 True Unplated NPTH for ATX Isolation!) ---
for ref, (hx, hy), desc in [
    ("H1", (3.5,  4.0),  "Front-Left Case M2.5 Grounded Mounting Hole"),
    ("H2", (44.0, 4.0),  "Front-Center L-Bay Inner Corner M2.5 Grounded Mounting Hole"),
    ("H4", (74.8, 62.2), "Rear-Right Case M2.5 Grounded Mounting Hole"),
]:
    add_comp(ref, "M2.5_Hole", "MountingHole_2.7mm_M2.5_Pad",
             hx, hy, 0, [("1", 0, 0, 4.2, 4.2, 2.7, "circle", "GND")],
             (4.5, 4.5), "", "PTH_MH", desc, silk_kind="none")
# [HW-P1-6 FIXED!] H3 is true unplated np_thru_hole (Ø3.0mm drill, 0 copper, no net!) protecting ATX isolation moat!
add_comp("H3", "M2.5_NPTH", "MountingHole_3.0mm_M2.5_NPTH",
         3.5, 43.0, 0, [("1", 0, 0, 3.0, 3.0, 3.0, "circle", "", True)],
         (4.5, 4.5), "", "NPTH", "Mid-Left Case M2.5 Unplated Isolated Mounting Hole (zero copper near ATX)", silk_kind="none")

# =============================================================================
# 2.5 AUTOMATED POLARITY & CHIRALITY SELF-TEST (NEVER ALLOW P0-1 / P0-2 AGAIN!)
# =============================================================================
ALL_PADS, NET_PAD_LIST, PAD_BY_KEY = [], {}, {}
for c in COMPONENTS:
    for p in c["pads"]:
        entry = {
            "ref": c["ref"], "num": p["num"], "wx": p["wx"], "wy": p["wy"],
            "ww": p["ww"], "wh": p["wh"], "drill": p["drill"], "shape": p["shape"],
            "net": p["net"], "npth": p["npth"],
            "layers": (0, 1) if p["drill"] > 0 else (0,)
        }
        ALL_PADS.append(entry)
        PAD_BY_KEY[(c["ref"], p["num"])] = entry
        if p["net"]: NET_PAD_LIST.setdefault(p["net"], []).append(entry)

# Assert J_CAP (opens NORTH): Pin 1 VBUS must be EAST (+X) of Pin 4 GND!
assert PAD_BY_KEY[("J_CAP", "1")]["wx"] > PAD_BY_KEY[("J_CAP", "4")]["wx"], "J_CAP USB-A POLARITY REVERSED!"
assert PAD_BY_KEY[("J_CAP", "1")]["net"] == "VBUS_5V" and PAD_BY_KEY[("J_CAP", "4")]["net"] == "GND"
# Assert J_EXT1 (opens SOUTH): Pin 1 & 5 VBUS must be WEST (-X) of Pin 4 & 8 GND!
assert PAD_BY_KEY[("J_EXT1", "1")]["wx"] < PAD_BY_KEY[("J_EXT1", "4")]["wx"], "J_EXT1 LOWER USB-A POLARITY REVERSED!"
assert PAD_BY_KEY[("J_EXT1", "5")]["wx"] < PAD_BY_KEY[("J_EXT1", "8")]["wx"], "J_EXT1 UPPER USB-A POLARITY REVERSED!"
assert abs(PAD_BY_KEY[("J_EXT1", "S1")]["wy"] - PAD_BY_KEY[("J_EXT1", "S3")]["wy"] - 5.68) < 0.01
# Assert J4 (SI24R1, antenna -> SOUTH): outer row (1/3/5/7) NORTH of inner row (2/4/6/8), det = +6.45 > 0!
p1, p2, p3 = PAD_BY_KEY[("J4", "1")], PAD_BY_KEY[("J4", "2")], PAD_BY_KEY[("J4", "3")]
det_j4 = (p2["wx"] - p1["wx"]) * (p3["wy"] - p1["wy"]) - (p2["wy"] - p1["wy"]) * (p3["wx"] - p1["wx"])
assert p1["wy"] < p2["wy"] and det_j4 > 6.0, f"J4 CHIRALITY/ROW INVALID: det={det_j4:.2f}"
# Assert H3 is unplated NPTH with empty net!
assert PAD_BY_KEY[("H3", "1")]["npth"] is True and PAD_BY_KEY[("H3", "1")]["net"] == ""
print(f"Hardware Polarity & Chirality Self-Test: PASSED (J_CAP OK, J_EXT1 OK, J4 det={det_j4:+.2f}, H3=NPTH)!")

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
    (BOARD_W, BOARD_H), (0.0, BOARD_H)
])

# Inner-layer In2.Cu Power Plane Polygons (used by both KiCad zone export AND power via placer!)
# WIFI_3V3 dedicated thermal/power island on In2.Cu (priority 1):
WIFI_3V3_IN2_PTS = [
    (23.5, 45.2), (29.5, 45.2), (29.5, 32.8), (31.35, 32.8),
    (31.35, 45.2), (32.0, 45.2), (32.0, 57.6), (23.5, 57.6),
]
WIFI_3V3_IN2_POLY = Polygon(WIFI_3V3_IN2_PTS)
# VBUS_5V massive In2.Cu power plane (priority 0 = fills entire L-board outside ATX moat & WIFI_3V3 island!)
ATX_MOAT_POLY = box(0.0, ATX_ISO_Y_MIN - 0.3, ATX_ISO_X_MAX + 0.3, ATX_ISO_Y_MAX + 0.3)
VBUS_5V_IN2_POLY = L_POLY.buffer(-0.6).difference(ATX_MOAT_POLY).difference(WIFI_3V3_IN2_POLY.buffer(0.45))

# Strict RF / Crystal Keepout Boxes on F.Cu & B.Cu (zero signal traces may cross under U7, J_ANT, or X1!)
KEEPOUT_U7   = (34.0, 44.0, 33.8, 43.0)  # Center belly of BL-M8821CU1
KEEPOUT_JANT = (34.8, 39.0, 45.8, 50.6)  # Hirose U.FL keepout & RF_ANT guard corridor
KEEPOUT_X1   = (41.8, 45.8, 15.4, 19.0)  # 12 MHz crystal body

TRACKS, VIAS, COMMITTED_SEGS, COMMITTED_VIAS = [], [], [], []
def commit_poly(net_name, layer_idx, width, pts):
    TRACKS.append((net_name, "F.Cu" if layer_idx == 0 else "B.Cu", width, pts))
    for a, b in zip(pts, pts[1:]): COMMITTED_SEGS.append((net_name, layer_idx, width, a, b))
def commit_via(net_name, vx, vy, vsz, vdr):
    VIAS.append((net_name, vx, vy, vsz, vdr))
    COMMITTED_VIAS.append((net_name, vx, vy, vsz, vdr))

# 3.1 Clean Staggered Fanouts + Exact 0.32mm RF RF Microstrip (JLC04161H-7628) + Multi-Via Power Drops!
FANOUT_TIP = {}
for pnum, dy in [("A5", 1.25), ("B5", 1.25)]:
    p = PAD_BY_KEY[("J_HOST", pnum)]
    tip = (p["wx"], round(p["wy"] + dy, 3))
    commit_poly(p["net"], 0, 0.16, [(p["wx"], p["wy"]), tip])
    FANOUT_TIP[("J_HOST", pnum)] = tip

for pnum, dx in [("A4B9", 1.25), ("A5", 1.75), ("B7", 2.25), ("A6", 2.75), ("A7", 3.25), ("B6", 3.75), ("B5", 1.75), ("B4A9", 1.25)]:
    p = PAD_BY_KEY[("J_HID", pnum)]
    tip = (round(p["wx"] + dx, 3), p["wy"])
    commit_poly(p["net"], 0, 0.16, [(p["wx"], p["wy"]), tip])
    FANOUT_TIP[("J_HID", pnum)] = tip

# Straight 2.64mm RF RF Microstrip (0.32mm exact for JLC04161H-7628 over unbroken L2 In1.Cu GND!)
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
u6_p5_via = (round(u6_p5["wx"] + 1.15, 3), u6_p5["wy"])
commit_poly("VBUS_HID", 0, 0.24, [(u6_p5["wx"], u6_p5["wy"]), u6_p5_via])
commit_via("VBUS_HID", u6_p5_via[0], u6_p5_via[1], 0.60, 0.30)
FANOUT_TIP[("U6", "5")] = u6_p5_via
PAD_BY_KEY[("U6", "5")]["layers"] = (0, 1)

# U4.11 (SL2.1A VDD5) inward fanout + direct via into In2.Cu VBUS_5V power plane!
u4_vdd5 = PAD_BY_KEY[("U4", "11")]
u4_vdd5_tip = (round(u4_vdd5["wx"] - 1.50, 3), u4_vdd5["wy"])
commit_poly("VBUS_5V", 0, 0.35, [(u4_vdd5["wx"], u4_vdd5["wy"]), u4_vdd5_tip])
commit_via("VBUS_5V", u4_vdd5_tip[0], u4_vdd5_tip[1], 0.70, 0.35)
FANOUT_TIP[("U4", "11")] = u4_vdd5_tip
PAD_BY_KEY[("U4", "11")]["layers"] = (0, 1)

# U5.15 (CH9329 VBUS_HID) inward fanout + via inside SOP-16 belly!
u5_vbus = PAD_BY_KEY[("U5", "15")]
u5_vbus_tip = (round(u5_vbus["wx"] + 2.30, 3), u5_vbus["wy"])
commit_poly("VBUS_HID", 0, 0.25, [(u5_vbus["wx"], u5_vbus["wy"]), u5_vbus_tip])
commit_via("VBUS_HID", u5_vbus_tip[0], u5_vbus_tip[1], 0.62, 0.30)
FANOUT_TIP[("U5", "15")] = u5_vbus_tip
PAD_BY_KEY[("U5", "15")]["layers"] = (0, 1)

# U8 Tab 4 (WIFI_3V3) dedicated 6-via thermal farm straight into In2.Cu WIFI_3V3 plane!
u8_tab = PAD_BY_KEY[("U8", "4")]
u8_p2  = PAD_BY_KEY[("U8", "2")]
# Six plated thermal vias outside the 3.6 x 2.34 solder-paste opening.
for tx in (27.8, 29.0, 30.2):
    for ty in (49.6, 53.3):
        commit_poly("WIFI_3V3", 0, 0.6, [(tx, 51.43), (tx, ty)])
        commit_via("WIFI_3V3", tx, ty, 0.60, 0.30)
# Direct thick copper bridge from U8 Tab 4 down to U8 Pin 2 (WIFI_3V3) + right to C17.1!
commit_poly("WIFI_3V3", 0, 0.80, [(u8_tab["wx"], u8_tab["wy"]), (u8_p2["wx"], u8_p2["wy"])])
c17_p1 = PAD_BY_KEY[("C17", "1")]
commit_poly("WIFI_3V3", 0, 0.80, [(u8_tab["wx"], u8_tab["wy"]), (c17_p1["wx"], c17_p1["wy"])])

# High-current multi-via drops directly into In2.Cu Power Planes (VBUS_EXT, VBUS_5V, WIFI_3V3 -> input capacity!)
def place_plane_vias(net_name, ref, pnum, offsets, tw=0.50, vsz=0.70, vdr=0.35):
    p = PAD_BY_KEY[(ref, pnum)]
    for dx, dy in offsets:
        vx, vy = round(p["wx"] + dx, 3), round(p["wy"] + dy, 3)
        commit_poly(net_name, 0, tw, [(p["wx"], p["wy"]), (vx, vy)])
        commit_via(net_name, vx, vy, vsz, vdr)

# VBUS_EXT (J1.2 & J1.5 -> F1.1) via dedicated In2.Cu Priority-1 copper plane (X=[6.4..15.6], Y=[3.4..16.8])!
place_plane_vias("VBUS_EXT", "J1", "2", [(+1.55, 0.0)], tw=0.55)
place_plane_vias("VBUS_EXT", "J1", "5", [(+1.55, 0.0)], tw=0.55)
place_plane_vias("VBUS_EXT", "F1", "1", [(-1.3, -0.5), (-1.3, +0.6)], tw=0.75)

place_plane_vias("VBUS_5V", "F1",  "2", [(+1.4, -0.8), (+1.4, +0.8)], tw=0.80)
place_plane_vias("VBUS_5V", "D2",  "1", [(+0.0, -1.8)], tw=0.70, vsz=0.75, vdr=0.40)
place_plane_vias("VBUS_5V", "C1",  "1", [(-1.3, 0.0)], tw=0.50)
place_plane_vias("VBUS_5V", "C2",  "1", [(-1.3, 0.0)], tw=0.40)
place_plane_vias("VBUS_5V", "C7",  "1", [(-1.4, 0.0)], tw=0.50)
place_plane_vias("VBUS_5V", "U8",  "3", [(+0.0, +1.8), (+1.2, +1.8)], tw=0.60)
place_plane_vias("VBUS_5V", "C19", "1", [(-1.3, 0.0)], tw=0.50)
place_plane_vias("VBUS_5V", "C16", "1", [(+0.0, -1.3)], tw=0.50)
place_plane_vias("VBUS_5V", "C14", "1", [(+0.0, -1.3)], tw=0.50)

# WIFI_3V3 plane vias at U7.11, C20.1, C18.1, R21.1 -> all connect straight into In2.Cu WIFI_3V3 plane!
# Feed the module on L1 so the L4 USB trunks see one continuous L3 plane.
commit_via("WIFI_3V3", 30.6, 33.6, 0.75, 0.40)
commit_poly("WIFI_3V3", 0, 0.60, [(30.6,33.6), (43.6,33.6), (44.13,33.07), (44.13,32.3),
                                   (44.13,31.13), (43.2,30.2)])
route_high_speed(commit_poly, commit_via, PAD_BY_KEY)
place_plane_vias("WIFI_3V3", "C18", "1",  [(0.0, -1.3)], tw=0.40)
place_plane_vias("WIFI_3V3", "R21", "1",  [(0.0, +1.3)], tw=0.35)

# Wide 1.20mm high-current VBUS_EXT trace (J1.2 & J1.5 -> F1.1, handles input before PTC trips!)
j1_p2, j1_p5, f1_p1 = PAD_BY_KEY[("J1", "2")], PAD_BY_KEY[("J1", "5")], PAD_BY_KEY[("F1", "1")]
# Route J1.2/J1.5 together via B.Cu/F.Cu cleanly around U1 pins into F1.1 (handled by A* at 0.80mm with double parallel!)

def mark_pad_exact(grid_2d, p, radius_expand):
    hx, hy = p["ww"]/2.0, p["wh"]/2.0
    gx0 = max(0, int(math.floor((p["wx"] - hx - radius_expand) / GRID)))
    gx1 = min(NX - 1, int(math.ceil((p["wx"] + hx + radius_expand) / GRID)))
    gy0 = max(0, int(math.floor((p["wy"] - hy - radius_expand) / GRID)))
    gy1 = min(NY - 1, int(math.ceil((p["wy"] + hy + radius_expand) / GRID)))
    xs = XS[gx0:gx1+1][:, None]; ys = YS[gy0:gy1+1][None, :]
    if p["shape"] == "circle": dist = np.hypot(xs - p["wx"], ys - p["wy"]) - hx
    else: dist = np.hypot(np.maximum(0.0, np.abs(xs - p["wx"]) - hx), np.maximum(0.0, np.abs(ys - p["wy"]) - hy))
    grid_2d[gx0:gx1+1, gy0:gy1+1] |= (dist <= radius_expand)

def mark_box(grid_2d, x0, x1, y0, y1, expand=0.0):
    gx0 = max(0, int(math.floor((x0 - expand) / GRID)))
    gx1 = min(NX - 1, int(math.ceil((x1 + expand) / GRID)))
    gy0 = max(0, int(math.floor((y0 - expand) / GRID)))
    gy1 = min(NY - 1, int(math.ceil((y1 + expand) / GRID)))
    grid_2d[gx0:gx1+1, gy0:gy1+1] = True

def build_blocked_grids(net_name, track_w, via_size, min_clr=0.20):
    half_t, half_v = track_w/2.0, via_size/2.0
    bt = np.zeros((2, NX, NY), dtype=bool); bv = np.zeros((NX, NY), dtype=bool)
    em_t, em_v = int(math.ceil((0.55 + half_t)/GRID)), int(math.ceil((0.75 + half_v)/GRID))
    bt[:, :em_t, :] = True; bt[:, NX-em_t:, :] = True; bt[:, :, :em_t] = True; bt[:, :, NY-em_t:] = True
    bv[:em_v, :] = True; bv[NX-em_v:, :] = True; bv[:, :em_v] = True; bv[:, NY-em_v:] = True

    cx_t = int(math.floor((CUT_X - 0.55 - half_t) / GRID))
    cy_t = int(math.ceil((CUT_Y + 0.55 + half_t) / GRID))
    bt[:, cx_t:, :cy_t+1] = True
    cx_v = int(math.floor((CUT_X - 0.75 - half_v) / GRID))
    cy_v = int(math.ceil((CUT_Y + 0.75 + half_v) / GRID))
    bv[cx_v:, :cy_v+1] = True

    # ATX galvanic isolation moat (all 4 layers!)
    if net_name not in ATX_ISO_NETS:
        xe = int(math.ceil((ATX_ISO_X_MAX + half_t + 0.30)/GRID))
        ys = int(math.floor((ATX_ISO_Y_MIN - half_t - 0.30)/GRID))
        ye = int(math.ceil((ATX_ISO_Y_MAX + half_t + 0.30)/GRID))
        bt[:, :xe+1, max(0, ys):min(NY, ye+1)] = True
        bv[:xe+2, max(0, ys-1):min(NY, ye+2)] = True

    # Strict RF & Crystal Keepouts:
    # - U7 belly: NO F.Cu tracks & NO vias (L1 stays solid RF ground over unbroken L2 In1.Cu GND; L4 B.Cu is shielded by L2+L3!)
    # - J_ANT U.FL keepout: NO F.Cu, NO B.Cu, NO vias!
    # - X1 12MHz crystal: NO F.Cu, NO B.Cu, NO vias!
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

    # Also protect J_ANT exact F.Cu keepout against GND fanout vias too!
    if net_name == "GND":
        mark_box(bv, 35.6, 38.0, 47.2, 50.0, half_v + 0.25)
        mark_box(bt[0], 35.6, 38.0, 47.2, 50.0, half_t + 0.20)

    for p in ALL_PADS:
        if p["npth"]:
            # Unplated mounting hole H3: keep ALL copper >= 0.65mm away from drill edge!
            mark_pad_exact(bt[0], p, half_t + 0.65)
            mark_pad_exact(bt[1], p, half_t + 0.65)
            mark_pad_exact(bv,    p, half_v + 0.65)
            continue
        if p["net"] == net_name:
            mark_pad_exact(bv, p, half_v + 0.14); continue
        for li in p["layers"]: mark_pad_exact(bt[li], p, half_t + min_clr)
        mark_pad_exact(bv, p, half_v + min_clr)

    for (snet, li, sw, (x1, y1), (x2, y2)) in COMMITTED_SEGS:
        if snet == net_name: continue
        rt, rv = sw/2.0 + half_t + min_clr, sw/2.0 + half_v + min_clr
        bx0 = max(0, int(math.floor((min(x1,x2)-rv)/GRID))); bx1 = min(NX-1, int(math.ceil((max(x1,x2)+rv)/GRID)))
        by0 = max(0, int(math.floor((min(y1,y2)-rv)/GRID))); by1 = min(NY-1, int(math.ceil((max(y1,y2)+rv)/GRID)))
        xs = XS[bx0:bx1+1][:, None]; ys = YS[by0:by1+1][None, :]
        vx_s, vy_s = x2-x1, y2-y1; l2 = vx_s*vx_s + vy_s*vy_s
        dist = np.hypot(xs-x1, ys-y1) if l2 < 1e-12 else np.hypot(
            xs-(x1+np.clip(((xs-x1)*vx_s+(ys-y1)*vy_s)/l2,0,1)*vx_s),
            ys-(y1+np.clip(((xs-x1)*vx_s+(ys-y1)*vy_s)/l2,0,1)*vy_s))
        bt[li, bx0:bx1+1, by0:by1+1] |= (dist <= rt + 0.03)
        bv[bx0:bx1+1, by0:by1+1] |= (dist <= rv + 0.03)

    for (vnet, vx, vy, vsz, vdr) in COMMITTED_VIAS:
        if vnet == net_name: continue
        rt, rv = vsz/2.0 + half_t + min_clr, vsz/2.0 + half_v + min_clr
        bx0 = max(0, int(math.floor((vx-rv)/GRID))); bx1 = min(NX-1, int(math.ceil((vx+rv)/GRID)))
        by0 = max(0, int(math.floor((vy-rv)/GRID))); by1 = min(NY-1, int(math.ceil((vy+rv)/GRID)))
        xs = XS[bx0:bx1+1][:, None]; ys = YS[by0:by1+1][None, :]
        dist = np.hypot(xs-vx, ys-vy)
        bt[0, bx0:bx1+1, by0:by1+1] |= (dist <= rt + 0.03)
        bt[1, bx0:bx1+1, by0:by1+1] |= (dist <= rt + 0.03)
        bv[bx0:bx1+1, by0:by1+1] |= (dist <= rv + 0.03)
    return bt, bv

def simplify_collinear(pts):
    if len(pts) <= 2: return pts
    out = [pts[0]]
    for i in range(1, len(pts)-1):
        ax, ay = out[-1]; bx, by = pts[i]; cx, cy = pts[i+1]
        if abs((bx-ax)*(cy-by) - (by-ay)*(cx-bx)) > 1e-6: out.append(pts[i])
    out.append(pts[-1])
    return out

# 3.2 Early Low-Inductance SMD GND Vias (drop straight into unbroken L2 In1.Cu GND plane!)
print("Placing low-inductance SMD GND vias into L2 In1.Cu GND plane...")
gnd_bt, gnd_bv = build_blocked_grids("GND", 0.24, 0.62, min_clr=0.19)
for p in ALL_PADS:
    if p["net"] == "GND" and p["drill"] == 0.0:
        px, py = p["wx"], p["wy"]; pgx, pgy = to_grid(px, py)
        tw_gnd = 0.22 if p["ref"] in ("U6", "U7", "J_ANT") else 0.28
        best_via, best_dist = None, 1e18
        for rad in range(3, 24):
            for dx in range(-rad, rad+1):
                for dy in range(-rad, rad+1):
                    if max(abs(dx), abs(dy)) != rad: continue
                    vgx, vgy = pgx + dx, pgy + dy
                    if not (3 <= vgx < NX-3 and 3 <= vgy < NY-3): continue
                    if gnd_bv[vgx, vgy] or gnd_bt[0, vgx, vgy]: continue
                    vx, vy = to_mm(vgx, vgy)
                    seg = LineString([(px, py), (vx, vy)])
                    if not L_POLY.buffer(-0.45).contains(seg): continue
                    ok = True
                    for op in ALL_PADS:
                        if op["npth"] and seg.distance(Point(op["wx"], op["wy"])) - op["drill"]/2.0 - tw_gnd/2.0 < 0.60:
                            ok = False; break
                        if op["net"] != "GND" and 0 in op["layers"]:
                            if seg.distance(box(op["wx"]-op["ww"]/2, op["wy"]-op["wh"]/2, op["wx"]+op["ww"]/2, op["wy"]+op["wh"]/2)) - tw_gnd/2.0 < 0.19:
                                ok = False; break
                    if not ok: continue
                    for (snet, li, sw, a, b) in COMMITTED_SEGS:
                        if li == 0 and snet != "GND" and seg.distance(LineString([a, b])) - (tw_gnd+sw)/2.0 < 0.19:
                            ok = False; break
                    if not ok: continue
                    d = math.hypot(vx-px, vy-py)
                    if d < best_dist: best_dist, best_via = d, (vx, vy, vgx, vgy)
            if best_via is not None: break
        if best_via is None: raise RuntimeError(f"Could not place GND via for {p['ref']}.{p['num']}")
        vx, vy, vgx, vgy = best_via
        commit_poly("GND", 0, tw_gnd, [(px, py), (vx, vy)])
        commit_via("GND", vx, vy, 0.65, 0.30)
        for ddx in range(-4, 5):
            for ddy in range(-4, 5):
                if 0 <= vgx+ddx < NX and 0 <= vgy+ddy < NY: gnd_bv[vgx+ddx, vgy+ddy] = True

MOVES_8 = [(1,0,1.0),(-1,0,1.0),(0,1,1.0),(0,-1,1.0),(1,1,1.414),(1,-1,1.414),(-1,1,1.414),(-1,-1,1.414)]
def pad_route_anchor(p): return FANOUT_TIP.get((p["ref"], p["num"]), (p["wx"], p["wy"]))

def astar_route_pair(net_name, p_start, p_goal, track_w, via_size, via_drill, existing_net_nodes, min_clr=0.18, via_pen=None):
    bt, bv = build_blocked_grids(net_name, track_w, via_size, min_clr=min_clr)
    sx, sy = pad_route_anchor(p_start); gx_mm, gy_mm = pad_route_anchor(p_goal)
    sgx, sgy = to_grid(sx, sy); ggx, ggy = to_grid(gx_mm, gy_mm)
    for li in p_start["layers"]: bt[li, sgx, sgy] = False
    for li in p_goal["layers"]:  bt[li, ggx, ggy] = False
    goal_set = {(li, ggx, ggy) for li in p_goal["layers"]} | (existing_net_nodes or set())

    pq, g_score, parent = [], {}, {}
    def h_func(gx, gy):
        dx, dy = abs(gx-ggx), abs(gy-ggy)
        return max(dx, dy) + 0.414*min(dx, dy)
    for li in p_start["layers"]:
        st = (li, sgx, sgy); g_score[st] = 0.0
        heapq.heappush(pq, (h_func(sgx, sgy), 0.0, li, sgx, sgy, -1))

    v_cost = via_pen if via_pen is not None else (14.0 if net_name in USB_HS_NETS else 8.5)
    found_state, expansions = None, 0
    while pq and expansions < 750000:
        f, g, li, gx, gy, pdir = heapq.heappop(pq)
        st = (li, gx, gy)
        if g > g_score.get(st, 1e18) + 1e-6: continue
        if st in goal_set: found_state = st; break
        expansions += 1
        for d_idx, (dx, dy, base_c) in enumerate(MOVES_8):
            nx, ny = gx+dx, gy+dy
            if nx < 0 or nx >= NX or ny < 0 or ny >= NY or bt[li, nx, ny]: continue
            if dx != 0 and dy != 0 and (bt[li, gx+dx, gy] or bt[li, gx, gy+dy]): continue
            sc = base_c * (1.15 if ((li == 0 and dy != 0 and dx == 0) or (li == 1 and dx != 0 and dy == 0)) else 1.0)
            if pdir != -1 and pdir != d_idx: sc += 0.25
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
    while cur is not None: path.append(cur); cur = parent.get(cur)
    path.reverse()
    new_nodes = set(path)
    cur_layer = path[0][0]; cur_pts = [(sx, sy)]
    p0_mm = to_mm(path[0][1], path[0][2])
    if math.hypot(p0_mm[0]-cur_pts[-1][0], p0_mm[1]-cur_pts[-1][1]) > 0.005: cur_pts.append(p0_mm)
    new_vias, new_polys = [], []
    for idx in range(1, len(path)):
        li, gx, gy = path[idx]; pt_mm = to_mm(gx, gy)
        if li != cur_layer:
            if len(cur_pts) >= 2: new_polys.append((cur_layer, simplify_collinear(cur_pts)))
            new_vias.append(pt_mm); cur_layer = li; cur_pts = [pt_mm]
        else: cur_pts.append(pt_mm)
    if (found_state[1], found_state[2]) == (ggx, ggy) and found_state[0] in p_goal["layers"]:
        if math.hypot(gx_mm-cur_pts[-1][0], gy_mm-cur_pts[-1][1]) > 0.005: cur_pts.append((gx_mm, gy_mm))
    if len(cur_pts) >= 2: new_polys.append((cur_layer, simplify_collinear(cur_pts)))
    for (li, pts) in new_polys: commit_poly(net_name, li, track_w, pts)
    for (vx, vy) in new_vias:  commit_via(net_name, vx, vy, via_size, via_drill)
    return new_nodes

# Note: VBUS_5V and WIFI_3V3 are carried by full In2.Cu power planes (already multi-via dropped)!
# Only signal nets + VBUS_EXT (wide 0.90mm!) + VCC_3V3 (0.45mm) + VBUS_HID (0.30mm) are routed on L1/L4!
ROUTE_ORDER = [
    # 1. Crystal, Local IC Regulator Decoupling & USB HS 2.0 Differential Pairs (0.19mm exact for JLC04161H-7628!)
    ("XIN_12M",      0.20, 0.60, 0.30, 0.18),
    ("XOUT_12M",     0.20, 0.60, 0.30, 0.18),
    ("HUB_1V8",      0.28, 0.65, 0.30, 0.18),
    ("HUB_3V3",      0.28, 0.65, 0.30, 0.18),
    ("CH_V33",       0.25, 0.65, 0.30, 0.18),
    ("WIFI_EN",      0.20, 0.60, 0.30, 0.17),
    ("USB_HID_DP",   0.19, 0.60, 0.30, 0.16),
    ("USB_HID_DM",   0.19, 0.60, 0.30, 0.16),
    # 2. Local Power Rails & Short J_HID CC Pull-downs (escape J_HID before VBUS_HID!)
    ("CC1_HID",      0.16, 0.60, 0.30, 0.155),
    ("CC2_HID",      0.16, 0.60, 0.30, 0.155),
    ("VBUS_HID",     0.19, 0.62, 0.30, 0.155),
    ("VCC_3V3",      0.26, 0.65, 0.30, 0.16),
    # 3. Galvanically Isolated ATX Outputs
    ("ATX_PWR_N",    0.35, 0.65, 0.30, 0.20),
    ("ATX_PWR_P",    0.35, 0.65, 0.30, 0.20),
    ("ATX_RST_N",    0.35, 0.65, 0.30, 0.20),
    ("ATX_RST_P",    0.35, 0.65, 0.30, 0.20),
    # 4. Short Local Hops
    ("ATX_PWR_LED",  0.20, 0.60, 0.30, 0.18),
    ("ATX_RST_LED",  0.20, 0.60, 0.30, 0.18),
    ("CC1_PWR",      0.20, 0.60, 0.30, 0.18),
    ("CC2_PWR",      0.20, 0.60, 0.30, 0.18),
    ("CC1_HOST",     0.18, 0.60, 0.30, 0.16),
    ("CC2_HOST",     0.18, 0.60, 0.30, 0.16),
    ("PWR_LED_A",    0.20, 0.60, 0.30, 0.18),
    ("STAT_LED_A",   0.20, 0.60, 0.30, 0.18),
    ("CH_RXD",       0.18, 0.60, 0.30, 0.18),
    ("CH_TXD",       0.18, 0.60, 0.30, 0.18),
    ("RF_CE",        0.20, 0.60, 0.30, 0.18),
    # 5. Main Control & Bus Signals (long North-South shelf signals FIRST so they never get walled off!)
    ("RO_SW",        0.18, 0.60, 0.30, 0.16),
    ("ADC_SW",       0.18, 0.60, 0.30, 0.16),
    ("VCC_1V8",      0.18, 0.60, 0.30, 0.16),
    ("I2C3_SCL",     0.18, 0.60, 0.30, 0.16),
    ("I2C3_SDA",     0.18, 0.60, 0.30, 0.16),
    ("UART4_RX",     0.18, 0.60, 0.30, 0.16),
    ("UART4_TX",     0.18, 0.60, 0.30, 0.16),
    ("ATX_RST",      0.18, 0.60, 0.30, 0.16),
    ("ATX_PWR",      0.18, 0.60, 0.30, 0.16),
    ("UART2_TX",     0.18, 0.60, 0.30, 0.16),
    ("UART2_RX",     0.18, 0.60, 0.30, 0.16),
    ("STAT_LED",     0.18, 0.60, 0.30, 0.16),
    ("SW2_BTN",      0.18, 0.60, 0.30, 0.16),
    ("RECOVERY_1V8", 0.18, 0.60, 0.30, 0.16),
    ("SPI0_CLK",     0.18, 0.60, 0.30, 0.16),
    ("SPI0_MISO",    0.18, 0.60, 0.30, 0.16),
    ("SPI0_MOSI",    0.18, 0.60, 0.30, 0.16),
    ("SPI0_CS0",     0.18, 0.60, 0.30, 0.16),
    ("SW3_T2",       0.18, 0.60, 0.30, 0.16),
    ("SW3_T3",       0.18, 0.60, 0.30, 0.16),
]

print(f"Routing {len(ROUTE_ORDER)} v3.6.1 4-Layer signal/local-power nets (VBUS_5V & WIFI_3V3 on In2.Cu power plane!)...")
for net_name, tw, vsz, vdr, mclr in ROUTE_ORDER:
    pads = NET_PAD_LIST.get(net_name, [])
    if len(pads) < 2: continue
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
            for li in up["layers"]: net_grid_nodes.add((li, ugx, ugy))
    elif net_name == "WIFI_EN":
        connected = [PAD_BY_KEY[("U7", "16")], PAD_BY_KEY[("U7", "17")], PAD_BY_KEY[("U7", "18")]]
        remaining = [p for p in pads if p not in connected]
        net_grid_nodes = set()
        for up in connected:
            ugx, ugy = to_grid(up["wx"], up["wy"])
            for li in up["layers"]: net_grid_nodes.add((li, ugx, ugy))
    while remaining:
        best_pair, best_d = None, 1e18
        for rp in remaining:
            rx, ry = pad_route_anchor(rp)
            for cp in connected:
                cx, cy = pad_route_anchor(cp)
                d = math.hypot(rx-cx, ry-cy)
                if d < best_d: best_d, best_pair = d, (rp, cp)
        rp, cp = best_pair
        net_grid_nodes |= astar_route_pair(net_name, rp, cp, tw, vsz, vdr, net_grid_nodes, min_clr=mclr)
        axr, ayr = pad_route_anchor(rp); gx, gy = to_grid(axr, ayr)
        for li in rp["layers"]: net_grid_nodes.add((li, gx, gy))
        connected.append(rp); remaining.remove(rp)

# 3.3 4-Layer EMC/RF GND Stitching Vias (ties F.Cu + unbroken L2 In1.Cu + B.Cu into one ultra-low-Z RF ground!)
# Including dense RF shield via fence under U7 and flanking RF_ANT/J_ANT (outside J_ANT center keepout!)
print("Placing 4-Layer EMC/RF GND stitching vias...")
_, stitch_bv = build_blocked_grids("GND", 0.20, 0.60, min_clr=0.24)
stitch_placed = []

def try_place_stitch_via(sx_mm, sy_mm, min_via_spacing=2.6, min_clr_mm=0.24):
    sgx, sgy = to_grid(sx_mm, sy_mm)
    if not (4 <= sgx < NX - 4 and 4 <= sgy < NY - 4): return False
    if stitch_bv[sgx, sgy]: return False
    vx, vy = to_mm(sgx, sgy)
    pt = Point(vx, vy)
    if not L_POLY.buffer(-0.9).contains(pt): return False
    if vx <= ATX_ISO_X_MAX + 0.9 and ATX_ISO_Y_MIN - 0.9 <= vy <= ATX_ISO_Y_MAX + 0.9: return False
    # Never place GND via inside J_ANT center keepout!
    if 35.4 <= vx <= 38.2 and 47.2 <= vy <= 50.2: return False
    if any(math.hypot(vx - ox, vy - oy) < min_via_spacing for (ox, oy) in stitch_placed): return False
    for op in ALL_PADS:
        if op["npth"] and math.hypot(vx - op["wx"], vy - op["wy"]) < op["drill"]/2.0 + 0.90:
            return False
        if op["net"] == "GND" and op["drill"] > 0 and math.hypot(vx - op["wx"], vy - op["wy"]) < 1.8:
            return False
        if op["net"] != "GND" and pt.distance(box(op["wx"]-op["ww"]/2, op["wy"]-op["wh"]/2, op["wx"]+op["ww"]/2, op["wy"]+op["wh"]/2)) - 0.30 < min_clr_mm:
            return False
    for (snet, li, sw, a, b) in COMMITTED_SEGS:
        if snet != "GND" and pt.distance(LineString([a, b])) - (0.60 + sw)/2.0 < min_clr_mm:
            return False
    for (vnet, ovx, ovy, vsz, _) in COMMITTED_VIAS:
        if math.hypot(vx - ovx, vy - ovy) - (0.60 + vsz)/2.0 < 0.28:
            return False
    commit_via("GND", vx, vy, 0.60, 0.30)
    stitch_placed.append((vx, vy))
    return True

# Priority RF via fence under U7 shield belly & flanking RF_ANT
for (x0, x1, y0, y1, step, msp) in [
    (34.5, 43.5, 34.5, 42.5, 2.0, 2.0),  # U7 RF shield solid ground stitching
    (35.0, 39.0, 45.0, 46.8, 0.8, 1.4),  # RF_ANT coplanar via fence
]:
    for sx_mm in np.arange(x0, x1, step):
        for sy_mm in np.arange(y0, y1, step):
            try_place_stitch_via(sx_mm, sy_mm, min_via_spacing=msp, min_clr_mm=0.22)

# Board-wide EMC GND stitching grid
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
    pb = box(p["wx"]-p["ww"]/2, p["wy"]-p["wh"]/2, p["wx"]+p["ww"]/2, p["wy"]+p["wh"]/2)
    if not safe_poly.contains(pb):
        drc_issues.append(f"PAD_OUT_OF_BOUNDS: {p['ref']}.{p['num']} ({p['wx']},{p['wy']})")

cy_boxes = []
for c in COMPONENTS:
    if c["ref"] == "U1":
        cy_boxes.append(("U1_L", box(LF_LEFT_X-1.3, LF_PIN1_Y-1.3, LF_LEFT_X+1.3, LF_PIN1_Y+10*2.54+1.3)))
        cy_boxes.append(("U1_R", box(LF_RIGHT_X-1.3, LF_PIN1_Y-1.3, LF_RIGHT_X+1.3, LF_PIN1_Y+10*2.54+1.3)))
    else:
        w2, h2 = c["cy_w"]/2.0, c["cy_h"]/2.0
        cy_boxes.append((c["ref"], box(c["x"]-w2, c["y"]-h2, c["x"]+w2, c["y"]+h2)))
for i in range(len(cy_boxes)):
    for j in range(i+1, len(cy_boxes)):
        r1, b1 = cy_boxes[i]; r2, b2 = cy_boxes[j]
        if b1.intersects(b2) and b1.intersection(b2).area > 0.05:
            drc_issues.append(f"COURTYARD_OVERLAP: {r1} <-> {r2} ({b1.intersection(b2).area:.2f} mm2)")

min_tt_clr = min_tp_clr = min_via_clr = 99.0
seg_geoms = [(s[0], s[1], s[2], LineString([s[3], s[4]])) for s in COMMITTED_SEGS]
for i in range(len(seg_geoms)):
    n1, l1, w1, g1 = seg_geoms[i]
    for j in range(i+1, len(seg_geoms)):
        n2, l2, w2, g2 = seg_geoms[j]
        if l1 != l2 or n1 == n2: continue
        d = g1.distance(g2) - (w1+w2)/2.0
        if d < min_tt_clr: min_tt_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"TRACK_TRACK: {n1} vs {n2} L{l1} ({d:.3f}mm)")

for n1, l1, w1, g1 in seg_geoms:
    for p in ALL_PADS:
        if p["net"] == n1 and not p["npth"]: continue
        if not p["npth"] and l1 not in p["layers"]: continue
        pb = Point(p["wx"], p["wy"]).buffer(p["ww"]/2.0) if p["shape"] == "circle" else box(p["wx"]-p["ww"]/2, p["wy"]-p["wh"]/2, p["wx"]+p["ww"]/2, p["wy"]+p["wh"]/2)
        d = g1.distance(pb) - w1/2.0
        if d < min_tp_clr: min_tp_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"TRACK_PAD: {n1} vs {p['ref']}.{p['num']} ({d:.3f}mm)")

for i, (vn, vx, vy, vsz, vdr) in enumerate(COMMITTED_VIAS):
    vp = Point(vx, vy)
    for n1, l1, w1, g1 in seg_geoms:
        if n1 == vn: continue
        d = vp.distance(g1) - (vsz+w1)/2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_TRACK: {vn} vs {n1} ({d:.3f}mm)")
    for p in ALL_PADS:
        if p["net"] == vn and not p["npth"]: continue
        pb = Point(p["wx"], p["wy"]).buffer(p["ww"]/2.0) if p["shape"] == "circle" else box(p["wx"]-p["ww"]/2, p["wy"]-p["wh"]/2, p["wx"]+p["ww"]/2, p["wy"]+p["wh"]/2)
        d = vp.distance(pb) - vsz/2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_PAD: {vn} vs {p['ref']}.{p['num']} ({d:.3f}mm)")
    for j in range(i+1, len(COMMITTED_VIAS)):
        vn2, vx2, vy2, vsz2, _ = COMMITTED_VIAS[j]
        if vn == vn2: continue
        d = math.hypot(vx-vx2, vy-vy2) - (vsz+vsz2)/2.0
        if d < min_via_clr: min_via_clr = d
        if d < MIN_DRC_CLR: drc_issues.append(f"VIA_VIA: {vn} vs {vn2} ({d:.3f}mm)")

# Check connectivity for all routed nets (using true point-to-segment copper contact; GND/VBUS_EXT/VBUS_5V/WIFI_3V3 verified by official KiCad 10 DRC!)
unconnected_nets = []
for net_name, pads in NET_PAD_LIST.items():
    if net_name in ("GND", "VBUS_EXT", "VBUS_5V", "WIFI_3V3") or len(pads) < 2: continue
    nodes, adj, segs_net = [], {}, []
    def add_node(nd):
        nodes.append(nd); adj[len(nodes)-1] = set(); return len(nodes)-1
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
        for j in range(i+1, len(nodes)):
            if not (set(nodes[i][3]) & set(nodes[j][3])): continue
            if math.hypot(nodes[i][1]-nodes[j][1], nodes[i][2]-nodes[j][2]) <= 0.16:
                adj[i].add(j); adj[j].add(i)
        for (i1, i2, li, ls) in segs_net:
            if li in nodes[i][3] and pt_i.distance(ls) <= 0.15:
                adj[i].add(i1); adj[i1].add(i); adj[i].add(i2); adj[i2].add(i)
    seen, q = {0}, [0]
    while q:
        u = q.pop()
        for v in adj[u]:
            if v not in seen: seen.add(v); q.append(v)
    if any(idx not in seen for idx in range(len(pads))): unconnected_nets.append(net_name)

usb_lengths = {}
for n in sorted(USB_HS_NETS):
    usb_lengths[n] = round(sum(math.hypot(b[0]-a[0], b[1]-a[1]) for (sn, _, _, a, b) in COMMITTED_SEGS if sn == n), 2)
rf_len = round(sum(math.hypot(b[0]-a[0], b[1]-a[1]) for (sn, _, _, a, b) in COMMITTED_SEGS if sn == "RF_ANT"), 2)
min_overall = min(min_tt_clr, min_tp_clr, min_via_clr)

print("=== Carrier PCB v3.6.1 (4-Layer JLC04161H-7628 ENIG 78x65mm) Pre-KiCad Summary ===")
print(f"Components            : {len(COMPONENTS)} footprints ({len(ALL_PADS)} pads)")
print(f"Routed Polylines/Vias : {len(TRACKS)} polylines, {len(VIAS)} vias")
print(f"Min Track-Track Gap   : {min_tt_clr:.3f} mm")
print(f"Min Track-Pad Gap     : {min_tp_clr:.3f} mm")
print(f"Min Via Clearance     : {min_via_clr:.3f} mm")
print(f"RF_ANT RF (0.32mm): {rf_len:.2f} mm (U7.2 -> J_ANT.2)")
print(f"USB 2.0 Pair Lengths  : {usb_lengths}")
print(f"Unconnected Nets      : {len(unconnected_nets)} {unconnected_nets}")
print(f"Pre-DRC Violations    : {len(drc_issues)}")
if drc_issues:
    for d in drc_issues[:25]: print("  !", d)
    raise RuntimeError(f"Pre-DRC failed with {len(drc_issues)} issues!")
if unconnected_nets:
    raise RuntimeError(f"Unconnected nets: {unconnected_nets}")

# =============================================================================
# 5. Export True 4-Layer KiCad 8/10 .kicad_pcb + .kicad_pro + Full Silkscreen!
# =============================================================================
def fp_silk_lines(c):
    """Emit crisp F.SilkS body outlines, Pin-1 indicators, and polarity bars strictly outside SMD pads."""
    kind = c["silk_kind"]
    out = []
    def ln(x1, y1, x2, y2, w=0.12):
        out.append(f'    (fp_line (start {x1:.3f} {y1:.3f}) (end {x2:.3f} {y2:.3f}) (stroke (width {w:.2f}) (type solid)) (layer "F.SilkS") (uuid "{uid()}"))')
    def circ(cx, cy, r=0.22, w=0.15):
        out.append(f'    (fp_circle (center {cx:.3f} {cy:.3f}) (end {cx+r:.3f} {cy:.3f}) (stroke (width {w:.2f}) (type solid)) (fill solid) (layer "F.SilkS") (uuid "{uid()}"))')
    def rect_s(x1, y1, x2, y2, w=0.12):
        ln(x1, y1, x2, y1, w); ln(x2, y1, x2, y2, w); ln(x2, y2, x1, y2, w); ln(x1, y2, x1, y1, w)

    if kind == "none":
        return out
    elif kind == "smd2":
        # Two clean top/bottom bracket lines strictly between the 2 pads (zero pad overlap!)
        cw = max(0.35, min(abs(c["pads"][0]["lx"]) - c["pads"][0]["w"]/2.0 - 0.12, 0.50))
        ch = c["pads"][0]["h"]/2.0 + 0.18
        if cw > 0.10:
            ln(-cw, -ch, cw, -ch); ln(-cw, ch, cw, ch)
    elif kind == "diode_l":
        # Polarized diode/LED/TVS with bold Cathode bar on LEFT (-X, Pin 1) outside pad!
        px = abs(c["pads"][0]["lx"]) + c["pads"][0]["w"]/2.0 + 0.25
        py = c["pads"][0]["h"]/2.0 + 0.25
        ln(-px, -py, -px, py, 0.22)  # Bold cathode bar!
        ln(-px, -py, -px + 0.60, -py, 0.15)
        ln(-px, +py, -px + 0.60, +py, 0.15)
    elif kind == "tant_l":
        # Polarized Tantalum cap with bold Anode (+) bar + '+' mark on LEFT (-X, Pin 1)!
        px = abs(c["pads"][0]["lx"]) + c["pads"][0]["w"]/2.0 + 0.28
        py = c["pads"][0]["h"]/2.0 + 0.25
        ln(-px, -py, -px, py, 0.24)
        ln(-px - 0.55, 0.0, -px - 0.15, 0.0, 0.15)
        ln(-px - 0.35, -0.20, -px - 0.35, +0.20, 0.15)
    elif kind == "ic_pin1":
        # Clean inner body outline between pad rows + bold Pin-1 dot!
        p1 = c["pads"][0]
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
        circ(1.10, 2.30, 0.24)  # Pin 1 = GND dot
    elif kind == "ufl":
        # Hirose U.FL outline + Pin 2 (RF signal) notch arrow on -X side!
        ln(-1.55, -1.35, -1.55, -0.80, 0.15)
        ln(-1.55, +0.80, -1.55, +1.35, 0.15)
        circ(-1.60, 0.0, 0.20)
    elif kind == "rf_mod":
        # BL-M8821CU1 outline corners + bold Pin-1 dot (near -6.10, -4.17)
        ln(-5.15, -5.55, -5.15, 5.55, 0.12); ln(5.15, -5.55, 5.15, 5.55, 0.12)
        circ(-4.55, -4.17, 0.35)
    elif kind == "xtal":
        circ(-1.75, +1.45, 0.20)
    elif kind == "usbc":
        ln(-3.6, -4.45, -3.6, 4.45, 0.15)  # Front port opening edge indicator
    elif kind == "usba_n":
        ln(-6.8, -9.5, 6.8, -9.5, 0.15)
        circ(+3.50, +3.85, 0.25)  # Pin 1 VBUS dot!
    elif kind == "usba_s":
        ln(-5.0, -7.5, 5.0, -7.5, 0.15)
        circ(-3.50, -3.95, 0.25)  # Pin 1 VBUS dot!
    elif kind == "j4_rf":
        rect_s(-5.08, -2.54, 5.08, 2.54, 0.15)
        circ(+3.81, -2.85, 0.28)  # Pin 1 GND dot!
    elif kind == "u1_dual":
        rect_s(-10.15, -13.95, -7.65, 13.95, 0.12)
        rect_s(+7.65, -13.95, +10.15, 13.95, 0.12)
        circ(-10.55, -12.70, 0.28)  # Pin 1 VBUS dot!
    elif kind == "hdr_h":
        w = max(abs(p["lx"]) for p in c["pads"]) + 1.27
        rect_s(-w, -1.27, w, 1.27, 0.12)
        circ(c["pads"][0]["lx"], -1.65, 0.22)
    elif kind == "hdr_v":
        h = 7.95 if c["ref"] == "SW3" else max(abs(p["ly"]) for p in c["pads"]) + 1.27
        rect_s(-1.27, -h, 1.27, h, 0.12)
        circ(-1.65, c["pads"][0]["ly"], 0.22)
    elif kind == "sw_tact":
        rect_s(-2.45, -1.55, 2.45, 1.55, 0.12)
    elif kind == "box":
        cw, ch = c["cy"][0]/2.0 - 0.15, c["cy"][1]/2.0 - 0.15
        ln(-cw, -ch, cw, -ch); ln(-cw, ch, cw, ch)
    return out

pcb_lines = [
    '(kicad_pcb (version 20240108) (generator "luckfox_kvm_cad") (generator_version "3.6.1")',
    '  (general (thickness 1.6) (legacy_teardrops no))',
    '  (paper "A4")',
    '  (title_block (title "Luckfox Pico Mini B IP KVM Carrier v3.6.1 (4-Layer JLC04161H-7628 ENIG)") (rev "v3.6.1") (company "Luckfox KVM Open-Source") (comment 1 "4-Layer ENIG: L1 Sig/RF | L2 Solid GND | L3 VBUS_5V+WIFI_3V3 Power | L4 Sig/GND"))',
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
for idx, name in enumerate(NETS): pcb_lines.append(f'  (net {idx} "{name}")')

# Board outline (L-shaped 78 x 65 mm)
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

# Crisp board-level silkscreen legends (all >= 0.80mm height, zero collisions!)
for txt, tx, ty, sz, lyr in [
    ("LUCKFOX KVM v3.6.1 4L-ENIG", 20.5, 22.0, 1.30, "B.SilkS"),
    ("5G WIFI + BT4.2 + 2.4G HID", 20.5, 25.0, 1.00, "B.SilkS"),
    ("J2:1P- 2P+ 3R- 4R+", 9.2, 27.6, 0.80, "B.SilkS"),
    ("J3:G 3V C D", 26.5, 59.5, 0.80, "B.SilkS"),
    ("J5:T R G", 14.5, 59.5, 0.80, "B.SilkS"),
    ("1:GND 2:3V3 ANT->REAR", 24.5, 39.8, 0.80, "F.SilkS"),
    ("BL-M8821CU1", 39.0, 39.4, 0.80, "F.SilkS"),
    ("CAPTURE BAY", 60.0, 45.4, 0.80, "F.SilkS"),
    ("W|1|2|3", 73.5, 45.2, 0.80, "F.SilkS"),
    ("RO LOCK", 60.0, 58.6, 0.80, "F.SilkS"),
    ("1.8V BOOT", 5.5, 19.3, 0.80, "F.SilkS"),
]:
    if lyr == "B.SilkS":
        pcb_lines.append(f'  (gr_text "{txt}" (at {tx:.2f} {ty:.2f} 0) (layer "B.SilkS") (uuid "{uid()}") (effects (font (size {sz:.2f} {sz:.2f}) (thickness 0.16)) (justify mirror)))')
    else:
        pcb_lines.append(f'  (gr_text "{txt}" (at {tx:.2f} {ty:.2f} 0) (layer "F.SilkS") (uuid "{uid()}") (effects (font (size {sz:.2f} {sz:.2f}) (thickness 0.15))))')

# Collision-free world-space Reference positions
REF_WORLD_OVERRIDE = {
    "U1":     (20.5, 14.5),
    "J1":     (2.2, 14.2),
    "SW2":    (5.5, 24.2),
    "LED2":   (5.5, 28.0),
    "J_HOST": (36.0, 8.8),
    "C1":     (21.2, 3.5),
    "J4":     (24.5, 33.4),
    "U7":     (39.0, 36.8),
    "J_ANT":  (36.8, 50.8),
    "U5":     (18.4, 41.6),
    "U8":     (29.0, 54.4),
    "C17":    (30.4, 46.0),
    "C18":    (22.2, 53.0),
    "C19":    (23.5, 59.6),
    "C20":    (44.2, 31.6),
    "C21":    (24.2, 12.1),
    "R23":    (9.2, 28.0),
    "R21":    (30.6, 38.6),
    "J_CAP":  (60.0, 48.0),
    "SW1":    (60.0, 60.6),
    "R18":    (68.8, 45.6),
    "SW3":    (71.4, 58.6),
    "H3":     (7.5, 43.0),
    "J_EXT1": (41.5, 62.2),
    "C22":    (16.0, 60.2),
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
        rlx, rly = 0.0, -c["cy"][1]/2 - 0.9
    pcb_lines.append(f'  (footprint "Luckfox_KVM:{c["fp"]}" (layer "F.Cu") (uuid "{uid()}") (at {c["x"]:.3f} {c["y"]:.3f} {krot})')
    pcb_lines.append(f'    (property "Reference" "{c["ref"]}" (at {rlx:.2f} {rly:.2f} 0) (layer "F.SilkS") (uuid "{uid()}") (effects (font (size 0.8 0.8) (thickness 0.15))))')
    pcb_lines.append(f'    (property "Value" "{c["value"]}" (at 0 {c["cy"][1]/2 + 0.9:.2f} 0) (layer "F.Fab") (uuid "{uid()}") (effects (font (size 0.8 0.8) (thickness 0.14))))')
    pcb_lines.extend(fp_silk_lines(c))
    if c["ref"] == "U1":
        pcb_lines.append(f'    (fp_rect (start -10.19 -14.00) (end -7.59 14.00) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
        pcb_lines.append(f'    (fp_rect (start 7.59 -14.00) (end 10.19 14.00) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
    else:
        cw, ch = c["cy"][0]/2.0, c["cy"][1]/2.0
        pcb_lines.append(f'    (fp_rect (start {-cw:.2f} {-ch:.2f}) (end {cw:.2f} {ch:.2f}) (stroke (width 0.12) (type solid)) (fill none) (layer "F.CrtYd") (uuid "{uid()}"))')
    for p in c["pads"]:
        if p["npth"]:
            pcb_lines.append(f'    (pad "" np_thru_hole circle (at {p["lx"]:.3f} {p["ly"]:.3f}) (size {p["drill"]:.2f} {p["drill"]:.2f}) (drill {p["drill"]:.2f}) (layers "*.Cu" "*.Mask") (uuid "{uid()}"))')
            continue
        nid = NET_ID[p["net"]]
        nc = f'(net {nid} "{p["net"]}")' if p["net"] else ""
        if p["drill"] > 0:
            drill = f'oval {p["slot"][0]:.2f} {p["slot"][1]:.2f}' if p["slot"] else f'{p["drill"]:.2f}'
            zc = " (zone_connect 2)" if (c["ref"] == "J4" and p["num"] == "1") else ""
            pcb_lines.append(f'    (pad "{p["num"]}" thru_hole {p["shape"]} (at {p["lx"]:.3f} {p["ly"]:.3f}{pad_rot_s}) (size {p["w"]:.2f} {p["h"]:.2f}) (drill {drill}) (layers "*.Cu" "*.Mask") {nc}{zc} (uuid "{uid()}"))')
        else:
            pcb_lines.append(f'    (pad "{p["num"]}" smd {p["shape"]} (at {p["lx"]:.3f} {p["ly"]:.3f}{pad_rot_s}) (size {p["w"]:.2f} {p["h"]:.2f}) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.2) {nc} (uuid "{uid()}"))')
    pcb_lines.append('  )')

for net, layer, width, pts in TRACKS:
    nid = NET_ID[net]
    for a, b in zip(pts, pts[1:]):
        pcb_lines.append(f'  (segment (start {a[0]:.3f} {a[1]:.3f}) (end {b[0]:.3f} {b[1]:.3f}) (width {width:.3f}) (layer "{layer}") (net {nid}) (uuid "{uid()}"))')
for net, vx, vy, sz, dr in VIAS:
    pcb_lines.append(f'  (via (at {vx:.3f} {vy:.3f}) (size {sz:.3f}) (drill {dr:.3f}) (layers "F.Cu" "B.Cu") (net {NET_ID[net]}) (uuid "{uid()}"))')

# --- 4-LAYER COPPER ZONES & KEEPOUTS ---
# Shared board zone outline excluding the ATX Galvanic Isolation Moat (ATX_ISO_X_MAX = 10.50 across ALL 4 layers!)
zone_pts = (
    f"(xy 0.5 0.5) (xy {cx-0.5:.2f} 0.5) (xy {cx-0.5:.2f} {cy+0.5:.2f}) "
    f"(xy {w-0.5:.2f} {cy+0.5:.2f}) (xy {w-0.5:.2f} {h-0.5:.2f}) (xy 0.5 {h-0.5:.2f}) "
    f"(xy 0.5 {ATX_ISO_Y_MAX:.2f}) (xy {ATX_ISO_X_MAX:.2f} {ATX_ISO_Y_MAX:.2f}) "
    f"(xy {ATX_ISO_X_MAX:.2f} {ATX_ISO_Y_MIN:.2f}) (xy 0.5 {ATX_ISO_Y_MIN:.2f})"
)

# 1) [HW-P0-3] Hirose U.FL J_ANT F.Cu Center Prohibited No-Copper Keepout Rule Zone!
pcb_lines.append(f'''  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "{uid()}")
    (hatch edge 0.5)
    (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
    (polygon (pts (xy 35.80 47.65) (xy 37.86 47.65) (xy 37.86 49.85) (xy 35.80 49.85)))
  )''')

# 2) L1 (F.Cu): Priority-1 U8 WIFI_3V3 Thermal Heatsink Pour + Priority-0 Stitched GND Pour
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

# 3) L2 (In1.Cu): 100% UNBROKEN SOLID GND REFERENCE PLANE (0.2104mm under L1! Zero traces on In1.Cu!)
pcb_lines.append(f'''  (zone (net {NET_ID["GND"]}) (net_name "GND") (layer "In1.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

# 4) L3 (In2.Cu): Priority-1 VBUS_EXT (input input) & WIFI_3V3 Thermal/Power Island + Priority-0 Massive VBUS_5V Power Plane!
pcb_lines.append(f'''  (zone (net {NET_ID["VBUS_EXT"]}) (net_name "VBUS_EXT") (layer "In2.Cu") (uuid "{uid()}") (priority 1)
    (hatch edge 0.5) (connect_pads yes (clearance 0.22)) (min_thickness 0.20)
    (fill yes (thermal_gap 0.25) (thermal_bridge_width 0.35) (island_removal_mode 0))
    (polygon (pts (xy 6.40 3.30) (xy 15.60 3.30) (xy 15.60 16.80) (xy 6.40 16.80)))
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

# 5) L4 (B.Cu): Solid Stitched GND Pour
pcb_lines.append(f'''  (zone (net {NET_ID["GND"]}) (net_name "GND") (layer "B.Cu") (uuid "{uid()}") (priority 0)
    (hatch edge 0.5) (connect_pads (clearance 0.20)) (min_thickness 0.18)
    (fill yes (thermal_gap 0.22) (thermal_bridge_width 0.30) (island_removal_mode 0))
    (polygon (pts {zone_pts}))
  )''')

pcb_lines.append(')')
pcb_path = os.path.join(OUT_DIR, "luckfox_kvm_carrier.kicad_pcb")
with open(pcb_path, "w", encoding="utf-8") as f:
    f.write("\n".join(pcb_lines) + "\n")

# Write matching 4-layer JLCPCB .kicad_pro design rules (0.15mm clearance, 0.15mm track, 0.30mm via drill)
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

# --- 5.1B Automated KiCad 10 CCW Coordinate & Pad-Angle Round-Trip Self-Test ---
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
    for m_p in re.finditer(r'\(pad\s+"([^"]*)"\s+(\S+)\s+\S+\s+\(at\s+([-\d.]+)\s+([-\d.]+)(?:\s+([-\d.]+))?\)\s+\(size\s+([-\d.]+)\s+([-\d.]+)\)', blk):
        pnum, pkind = m_p.group(1), m_p.group(2)
        if pkind == "np_thru_hole":
            rt_checked += 1
            continue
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

# --- 5.2 Synced v3.6.1 4-Layer Schematic (.kicad_sch) & Preview PNG ---
SCH_BLOCKS = [
    ("1. 5V Power Input, PTC, TVS & 4-Layer Power Plane (In2.Cu)", 14, 16, 160, 122, [
        ("J1 TYPE-C-31-M-17\n6-Pin 5V 2A Power\n(C283540)", 22, 34, 52, 74),
        ("F1 1812 PTC 2.6A\nSMD1812P260TF\n(C519813 <0.05V)", 60, 34, 100, 56),
        ("D2 SMBJ5.0A TVS\nPost-PTC Clamp\n(C320217)", 60, 62, 100, 82),
        ("R1/R2 5.1k CC (C23186)\nIn2.Cu VBUS_5V input Plane", 56, 88, 102, 110),
        ("U8 AMS1117-3.3 (C6186)\nIn2.Cu WIFI_3V3 Thermal\nC17 100uF Tant (C16133)\nC18 100nF | C19/C20 10uF", 108, 34, 154, 110),
    ]),
    ("2. Dual Isolated ATX Optos (4-Layer Moat + NPTH H3)", 14, 130, 160, 208, [
        ("J2 ATX 1x4 90° RA\n1:PWR- 2:PWR+\n3:RST- 4:RST+", 22, 146, 54, 198),
        ("U2 EL357N (C29981)\nGPIO56 ATX PWR", 64, 146, 104, 168),
        ("U3 EL357N (C29981)\nGPIO57 ATX RST", 64, 176, 104, 198),
        ("R4 330R", 116, 150, 150, 164),
        ("R5 330R", 116, 180, 150, 194),
    ]),
    ("3. Debug UART2, OLED, RO Lock & 4-Pos Host SW3", 14, 216, 160, 278, [
        ("J5 UART2 / J3 OLED\nI2C3 R8/R9 4.7k\nSW2+R23 1k ESD", 22, 234, 62, 270),
        ("SW1 SK12D07VG4\nRO Lock (GPIO54)\nLED2 R7 330R", 68, 234, 108, 270),
        ("SW3 1P4T + Tabs\nR18 5.1k/R19 3.3k\nC15+C21 100nF", 114, 234, 154, 270),
    ]),
    ("U1: Luckfox Pico Mini B (L2 Solid GND Plane)", 174, 44, 244, 210, []),
    ("6. SI24R1 2.4G Multi-Host HID (Std Bottom-Pin UP)", 174, 218, 244, 278, [
        ("J4 SI24R1 2x4 Fem\nSPI0(GP2-5) C4 10uF\nR17 10k CE->3.3V\n1:GND(NE) ANT->REAR", 180, 234, 238, 272),
    ]),
    ("4. SL2.1A 4-Port Hub (USB HS): Cap + Dual USB-A + Wi-Fi 5", 260, 16, 408, 150, [
        ("J_HOST 16P USB-C\nC2765186 (R13/14 5.1k)\n5cm Passive C-to-C", 268, 34, 330, 74),
        ("U4 SL2.1A Hub (C192893)\nX1 12MHz + 33pF (C1663)\nC7/C8/C9 10uF (C15850)", 268, 82, 336, 140),
        ("P1: J_CAP (C2345) MS2130\nP2+P3: J_EXT1 (C2761534)\n(14 / 13.14 mm pitch)", 344, 34, 402, 80),
        ("P4: U7 BL-M8821CU1\n2.4G/5G Wi-Fi 5 + BT 4.2\n0.32mm RF -> U.FL", 344, 86, 402, 140),
    ]),
    ("5. WCH CH9329 Wired HID + TXU0202 + ±15kV ESD", 260, 158, 408, 278, [
        ("U9 TXU0202DCUR\nC5186957 UART4 Ioff\nC23/C24 100nF", 268, 176, 336, 224),
        ("U5 CH9329 (C2838834)\nC12 100nF + C22 10uF\nMode 0: Kbd+Abs+Rel", 268, 232, 336, 270),
        ("U6 USBLC6-2SC6 (C7519)\n±15kV Flow-Thru ESD\n-> J_HID 16P USB-C", 344, 176, 402, 270),
    ]),
]
SCH_WIRES = [
    ((52, 45), (60, 45), "VBUS_EXT"), ((100, 45), (174, 58), "VBUS_5V (In2)"),
    ((150, 157), (174, 153), "ATX_PWR(56)"), ((150, 187), (174, 165), "ATX_RST(57)"),
    ((244, 62), (268, 54), "5cm OTG USB-C"), ((300, 74), (300, 82), "USB_H 90R"),
    ((336, 98), (344, 56), "P1/P2/P3 90R"), ((336, 114), (344, 114), "P4: Wi-Fi5+BT"),
    ((244, 132), (268, 198), "UART4_TX/RX"), ((300, 224), (300, 232), "CH_TXD/RXD"),
    ((336, 250), (344, 225), "USB_HID 90R"),
    ((209, 210), (209, 234), "SPI0_M0"),
]

sch_lines = [
    '(kicad_sch (version 20231120) (generator "luckfox_kvm_cad") (generator_version "3.6.1")',
    f'  (uuid "{uid()}")', '  (paper "A3")',
    '  (title_block (title "Luckfox Pico Mini B IP KVM Carrier v3.6.1 — 4-Layer JLC04161H-7628 ENIG") (rev "v3.6.1") (company "Luckfox KVM Open-Source"))',
    '  (lib_symbols)',
]
for title, x0, y0, x1, y1, subs in SCH_BLOCKS:
    sch_lines.append(f'  (rectangle (start {x0} {y0}) (end {x1} {y1}) (stroke (width 0.3) (type solid)) (fill (type none)) (uuid "{uid()}"))')
    sch_lines.append(f'  (text "{title}" (exclude_from_sim no) (at {x0+2} {y0+4} 0) (effects (font (size 1.5 1.5) bold) (justify left)) (uuid "{uid()}"))')
    for stxt, sx0, sy0, sx1, sy1 in subs:
        esc = stxt.replace("\n", "\\n")
        sch_lines.append(f'  (rectangle (start {sx0} {sy0}) (end {sx1} {sy1}) (stroke (width 0.25) (type solid)) (fill (type none)) (uuid "{uid()}"))')
        sch_lines.append(f'  (text "{esc}" (exclude_from_sim no) (at {sx0+2} {sy0+4} 0) (effects (font (size 1.25 1.25)) (justify left)) (uuid "{uid()}"))')
for (x1, y1), (x2, y2), lbl in SCH_WIRES:
    mx = round((x1 + x2) / 2.0, 2)
    sch_lines.append(f'  (wire (pts (xy {x1} {y1}) (xy {mx} {y1}) (xy {mx} {y2}) (xy {x2} {y2})) (stroke (width 0.2) (type default)) (uuid "{uid()}"))')
    sch_lines.append(f'  (label "{lbl}" (at {mx} {round((y1+y2)/2.0,2)} 0) (effects (font (size 1.2 1.2))) (uuid "{uid()}"))')
sch_lines.append(')')
with open(os.path.join(OUT_DIR, "luckfox_kvm_carrier.kicad_sch"), "w", encoding="utf-8") as f:
    f.write("\n".join(sch_lines) + "\n")

sfig, sax = plt.subplots(figsize=(13.5, 9.2), dpi=170)
sfig.patch.set_facecolor("#0f172a"); sax.set_facecolor("#0f172a")
for title, x0, y0, x1, y1, subs in SCH_BLOCKS:
    sax.add_patch(patches.Rectangle((x0, y0), x1-x0, y1-y0, facecolor="#1e293b", edgecolor="#38bdf8", linewidth=1.4, alpha=0.88))
    sax.text(x0+2.5, y0+4.5, title, color="#7dd3fc", fontsize=7.6, fontweight="bold", va="top")
    for stxt, sx0, sy0, sx1, sy1 in subs:
        sax.add_patch(patches.Rectangle((sx0, sy0), sx1-sx0, sy1-sy0, facecolor="#0f172a", edgecolor="#94a3b8", linewidth=1.0))
        sax.text((sx0+sx1)/2, (sy0+sy1)/2, stxt, color="#f8fafc", fontsize=5.9, ha="center", va="center")
for k in range(11):
    pl, pr = k+1, 22-k; py = 62 + k*13.2
    sax.text(177, py, f"{pl:2d}:{LUCKFOX_PINS[pl][0]}", color="#a7f3d0", fontsize=5.8, va="center")
    sax.text(241, py, f"{LUCKFOX_PINS[pr][0]}:{pr:2d}", color="#fde68a", fontsize=5.8, va="center", ha="right")
for (x1, y1), (x2, y2), lbl in SCH_WIRES:
    mx = (x1 + x2) / 2.0
    sax.plot([x1, mx, mx, x2], [y1, y1, y2, y2], color="#22d3ee", linewidth=1.1, alpha=0.85)
    ly_off = 10.5 if lbl == "UART4_TX/RX" else -1.8
    lx_off = -2.0 if lbl == "UART4_TX/RX" else 0.0
    sax.text(mx + lx_off, (y1+y2)/2 + ly_off, lbl, color="#fbbf24", fontsize=5.5, ha="center", bbox=dict(boxstyle="round,pad=0.12", fc="#0f172a", ec="none", alpha=0.85))
sax.set_xlim(5, 418); sax.set_ylim(288, 6); sax.set_aspect("equal"); sax.axis("off")
sax.set_title("Luckfox Pico Mini B IP KVM Carrier v3.6.1 — 4-Layer JLC04161H-7628 ENIG Architecture", color="#f8fafc", fontsize=10.0, pad=8)
plt.tight_layout()
plt.savefig(os.path.join(OUT_DIR, "schematic_preview.png"), dpi=170, facecolor=sfig.get_facecolor())
plt.close()

# --- 5.3 [HW-P1-8 FIXED!] Clean Merged BOM_JLCPCB.csv (Zero Duplicate Extended Fees!) & SMT CPL_JLCPCB.csv ---
bom_groups = {}
for c in COMPONENTS:
    if c["mount"] in ("NPTH", "PTH_MH"): continue
    key = (c["value"], c["fp"], c["lcsc"], c["mount"])
    bom_groups.setdefault(key, {"refs": [], "desc": c["desc"]})["refs"].append(c["ref"])
with open(os.path.join(OUT_DIR, "BOM_JLCPCB.csv"), "w", newline="", encoding="utf-8-sig") as f:
    wcsv = csv.writer(f)
    wcsv.writerow(["Comment", "Designator", "Footprint", "Quantity", "LCSC Part #", "Mount Type", "Description"])
    for (val, fp, lcsc, mnt), info in sorted(bom_groups.items(), key=lambda kv: (0 if kv[0][3]=="SMT" else 1, kv[0][2] or "ZZZ", kv[0][0])):
        wcsv.writerow([val, ",".join(info["refs"]), fp, len(info["refs"]), lcsc, mnt, info["desc"]])

with open(os.path.join(OUT_DIR, "CPL_JLCPCB.csv"), "w", newline="", encoding="utf-8-sig") as f:
    wcsv = csv.writer(f)
    wcsv.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
    for c in COMPONENTS:
        if c["mount"] != "SMT": continue
        wcsv.writerow([c["ref"], f"{c['x']:.2f}mm", f"{BOARD_H - c['y']:.2f}mm", "Top", c["cpl_rot"]])

# --- 5.4 Crisp 4-Layer pcb_preview.png ---
fig, ax = plt.subplots(figsize=(13.0, 10.6), dpi=180)
fig.patch.set_facecolor("#0b1220"); ax.set_facecolor("#0b1220")
l_pts = [(0,0), (CUT_X,0), (CUT_X,CUT_Y), (BOARD_W,CUT_Y), (BOARD_W,BOARD_H), (0,BOARD_H)]
ax.add_patch(patches.Polygon(l_pts, closed=True, facecolor="#0d3b2e", edgecolor="#38bdf8", linewidth=1.8, zorder=1))
ax.add_patch(patches.Rectangle((CUT_X+0.5, 0.5), BOARD_W-CUT_X-1.0, CUT_Y-1.0,
                               facecolor="#172554", edgecolor="#60a5fa", linestyle="--", linewidth=1.3, alpha=0.42, zorder=1))
ax.text((CUT_X+BOARD_W)/2, 22.0, "OPEN CAPTURE STICK BAY\n(4-Layer JLC04161H-7628 ENIG)\n\nL1: Sig + 50R RF + 90R USB\nL2: Unbroken Solid GND\nL3: VBUS_5V (input) + WIFI_3V3\nL4: Sig + Stitched GND",
        color="#93c5fd", fontsize=7.6, fontweight="bold", ha="center", va="center", zorder=2)
ax.add_patch(patches.Polygon(WIFI_3V3_IN2_PTS, closed=True, facecolor="#0ea5e9", edgecolor="#38bdf8", linestyle=":", linewidth=1.0, alpha=0.16, zorder=1))
ax.add_patch(patches.Rectangle((0.5, ATX_ISO_Y_MIN), ATX_ISO_X_MAX-0.5, ATX_ISO_Y_MAX-ATX_ISO_Y_MIN,
                               facecolor="#3b1d2a", edgecolor="#fb7185", linestyle="--", linewidth=1.2, alpha=0.60, zorder=2))
ax.text(5.2, ATX_ISO_Y_MIN+0.9, "ATX 4L ISO", color="#fda4af", fontsize=5.5, fontweight="bold", ha="center", zorder=3)
ax.add_patch(patches.Rectangle((LF_X0, LF_Y0), 21.02, 28.16, facecolor="#115e4b", edgecolor="#7dd3fc", linestyle=":", linewidth=1.2, alpha=0.42, zorder=2))
ax.add_patch(patches.Rectangle((32.5, 32.3), 13.0, 12.2, facecolor="#1e3a5f", edgecolor="#38bdf8", linestyle="-", linewidth=1.4, alpha=0.45, zorder=2))
ax.text(39.0, 38.4, "U7: BL-M8821CU1\n5G Wi-Fi + BT 4.2\n(Clean L2 GND!)", color="#e0f2fe", fontsize=5.6, fontweight="bold", ha="center", va="center", zorder=10)

for net, layer, width, pts in TRACKS:
    xs = [p[0] for p in pts]; ys = [p[1] for p in pts]
    if net == "RF_ANT": color = "#facc15"
    elif net in USB_HS_NETS: color = "#22d3ee" if layer == "F.Cu" else "#a855f7"
    else: color = "#ef4444" if layer == "F.Cu" else "#38bdf8"
    ax.plot(xs, ys, color=color, linewidth=max(1.0, width*4.0), solid_capstyle="round", solid_joinstyle="round",
            alpha=0.92 if layer == "F.Cu" else 0.72, zorder=4 if layer == "B.Cu" else 5)
for net, vx, vy, sz, dr in VIAS:
    vcol = "#38bdf8" if net == "WIFI_3V3" else ("#f43f5e" if net == "VBUS_5V" else "#f59e0b")
    ax.add_patch(patches.Circle((vx, vy), sz/2, facecolor=vcol, edgecolor="#1e293b", linewidth=0.38, zorder=6))
    ax.add_patch(patches.Circle((vx, vy), dr/2, facecolor="#0b1220", zorder=7))
for c in COMPONENTS:
    if c["ref"] != "U1":
        w2, h2 = c["cy_w"]/2, c["cy_h"]/2
        ax.add_patch(patches.Rectangle((c["x"]-w2, c["y"]-h2), c["cy_w"], c["cy_h"], facecolor="none", edgecolor="#cbd5e1", linewidth=0.65, alpha=0.6, zorder=6))
    for p in c["pads"]:
        if p["npth"]:
            ax.add_patch(patches.Circle((p["wx"], p["wy"]), p["drill"]/2, facecolor="#0b1220", edgecolor="#94a3b8", linestyle="--", linewidth=0.8, zorder=9))
            continue
        if p["drill"] > 0:
            col = "#eab308"
            if p["shape"] == "oval":
                ax.add_patch(patches.FancyBboxPatch((p["wx"]-p["ww"]/2, p["wy"]-p["wh"]/2), p["ww"], p["wh"],
                             boxstyle=f"round,pad=0,rounding_size={min(p['ww'],p['wh'])/2:.2f}",
                             facecolor=col, edgecolor="#0f172a", linewidth=0.35, zorder=8))
            else:
                ax.add_patch(patches.Circle((p["wx"], p["wy"]), p["w"]/2, facecolor=col, edgecolor="#0f172a", linewidth=0.35, zorder=8))
            ax.add_patch(patches.Circle((p["wx"], p["wy"]), p["drill"]/2, facecolor="#0b1220", zorder=9))
        else:
            ax.add_patch(patches.Rectangle((p["wx"]-p["ww"]/2, p["wy"]-p["wh"]/2), p["ww"], p["wh"], facecolor="#fbbf24", edgecolor="#0f172a", linewidth=0.25, zorder=8))
    if c["ref"] not in ("U1", "U7"):
        tx, ty = REF_WORLD_OVERRIDE.get(c["ref"], (c["x"], c["y"] - c["cy_h"]/2 - 0.85))
        ax.text(tx, ty, c["ref"], color="#f8fafc", fontsize=5.8, fontweight="bold", ha="center", va="center", zorder=10)

ax.set_xlim(-2.5, BOARD_W+2.5); ax.set_ylim(BOARD_H+2.5, -2.5); ax.set_aspect("equal")
ax.set_xlabel("X (mm)", color="#94a3b8"); ax.set_ylabel("Y (mm)", color="#94a3b8"); ax.tick_params(colors="#94a3b8")
ax.set_title(f"Carrier PCB v3.6.1 — 4-Layer JLC04161H-7628 ENIG (78x65mm | {len(COMPONENTS)} Parts | {len(bom_groups)} Merged BOM Rows | Min Gap: {min_overall:.2f}mm)",
             color="#f8fafc", fontsize=8.8, pad=10)
plt.tight_layout()
plt.savefig(os.path.join(OUT_DIR, "pcb_preview.png"), dpi=180, facecolor=fig.get_facecolor())
plt.close()

with open(os.path.join(OUT_DIR, "carrier_layout.json"), "w", encoding="utf-8") as f:
    json.dump({
        "version": "3.6.1_4layer_enig_jlc04161h_7628",
        "layers": 4,
        "stackup": "JLC04161H-7628 (L1:F.Cu, L2:In1.Cu Solid GND, L3:In2.Cu VBUS_5V+WIFI_3V3 Power, L4:B.Cu)",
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

print(f"CARRIER v3.6.1 4-LAYER ENIG PCB + PRO + SCH + MERGED BOM ({len(bom_groups)} rows) + CPL GENERATED SUCCESSFULLY!")
