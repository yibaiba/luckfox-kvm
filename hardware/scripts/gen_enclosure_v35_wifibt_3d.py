import os, json, math, time
import numpy as np
import trimesh
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from mpl_toolkits.mplot3d.art3d import Poly3DCollection

from build123d import (
    BuildPart, BuildSketch, BuildLine, Locations, Location, Pos, Rot, Axis, Plane, Align, Mode,
    Box, Cylinder, Rectangle, RectangleRounded, Circle, SlotOverall, Polyline, make_face,
    Compound, Solid, Shape, extrude, fillet, chamfer,
    import_step, export_step, export_stl
)

from pathlib import Path

REVISION = Path(os.environ.get("KVM_CAD_OUTPUT", Path(__file__).resolve().parents[1] / "v3.6.3"))
OUT_DIR = REVISION / "enclosure"
OUT_DIR.mkdir(parents=True, exist_ok=True)
STEP_IN = os.environ.get("LUCKFOX_STEP", r"C:\luckfox-cad\Luckfox_Pico_Mini.step")
LAYOUT_JSON = REVISION / "pcb" / "carrier_layout.json"

with open(LAYOUT_JSON, "r", encoding="utf-8") as f:
    LAYOUT = json.load(f)

BOARD_W = LAYOUT["board_w"]       # 78.0 mm
BOARD_H = LAYOUT["board_h"]       # 65.0 mm
CUT_X   = LAYOUT["cut_x"]         # 47.0 mm
CUT_Y   = LAYOUT["cut_y"]         # 44.0 mm
CORNER_R = LAYOUT["corner_r"]     # 2.0 mm
PCB_T = 1.6
LF_X0 = LAYOUT["lf_x0"]           # 10.50 mm
LF_Y0 = LAYOUT["lf_y0"]           # 1.00 mm
LF_LEFT_X = LAYOUT["lf_left_x"]   # 11.60 mm
LF_RIGHT_X = LAYOUT["lf_right_x"] # 29.38 mm
LF_PIN1_Y = LAYOUT["lf_pin1_y"]   # 2.39 mm

def ky(y_kicad):
    return round(BOARD_H - y_kicad, 3)

# =============================================================================
# v3.6.2 Built-In Dual-Band Wi-Fi 5 + BT 4.2 Pocket Enclosure (83.0 x 70.0 x 29.0 mm)
#   - Same compact 83.0 x 70.0 x 29.0 mm outer dimensions.
#   - Models built-in U7 BL-M8821CU1 shielded RF can (13.0 x 12.2 x 1.6 mm),
#     J_ANT Hirose U.FL socket, U8 AMS1117-3.3 1A LDO, AND internal 32x7mm Dual-Band
#     2.4G/5G stick-on FPC antenna adhered to the flat RF-transparent Left Inner Wall
#     (30+mm clear of rear SI24R1 & 48+mm clear of right MS2130 aluminum stick!).
#   - Full 20-pair nominal-envelope OpenCASCADE B-Rep interference audit!
# =============================================================================
FEM_HDR_H = 8.5
MALE_HDR_SPACER = 2.5
LF_PCB_BOTTOM_Z = PCB_T + FEM_HDR_H + MALE_HDR_SPACER  # 12.60 mm
LF_SHIFT_X = LF_X0
LF_SHIFT_Y = BOARD_H - LF_Y0                           # 64.00 mm
LF_SHIFT_Z = LF_PCB_BOTTOM_Z + 1.0                     # 13.60 mm

H_PCB = [(c["x"], ky(c["y"])) for c in LAYOUT["components"] if c["ref"].startswith("H")]
H_FR   = [(75.8, ky(3.8))]
ALL_CASE_BOLTS = H_PCB + H_FR

CAVITY_CLR = 0.50
WALL_T = 2.00
FLOOR_T = 2.00
ROOF_T = 2.00
UNDER_PCB_Z = 3.50
Z_BOT_OUTER = -(UNDER_PCB_Z + FLOOR_T)  # -5.50 mm
Z_SPLIT = 8.80
Z_CEIL = 21.50
Z_TOP_OUTER = Z_CEIL + ROOF_T           # 23.50 mm -> Total Height = 29.00 mm!

IN_X0, IN_X1 = -CAVITY_CLR, BOARD_W + CAVITY_CLR
IN_Y0, IN_Y1 = -CAVITY_CLR, BOARD_H + CAVITY_CLR
OUT_X0, OUT_X1 = IN_X0 - WALL_T, IN_X1 + WALL_T
OUT_Y0, OUT_Y1 = IN_Y0 - WALL_T, IN_Y1 + WALL_T
CX, CY = (OUT_X0 + OUT_X1) / 2.0, (OUT_Y0 + OUT_Y1) / 2.0
OUT_W, OUT_H = OUT_X1 - OUT_X0, OUT_Y1 - OUT_Y0
IN_W, IN_H = IN_X1 - IN_X0, IN_Y1 - IN_Y0
OUT_R, IN_R = 3.8, 1.8

t0 = time.time()
print("=== Step 1: Loading Official Luckfox_Pico_Mini.step ===")
lf_raw = import_step(STEP_IN)
lf_moved = lf_raw.moved(Location((LF_SHIFT_X, LF_SHIFT_Y, LF_SHIFT_Z)))
lf_bb = lf_moved.bounding_box()
print(f"Luckfox STEP: X=[{lf_bb.min.X:.2f}, {lf_bb.max.X:.2f}], Y=[{lf_bb.min.Y:.2f}, {lf_bb.max.Y:.2f}], Z=[{lf_bb.min.Z:.2f}, {lf_bb.max.Z:.2f}]")

def mk_box(cx, cy, z0, w, d, h):
    with BuildPart() as bp:
        with Locations((cx, cy, z0 + h / 2.0)):
            Box(w, d, h)
    return bp.part

with BuildPart() as lf_env_bp:
    with Locations((LF_SHIFT_X + 10.49, LF_SHIFT_Y - 14.08, LF_SHIFT_Z - 0.50)): Box(21.02, 28.16, 1.00)
    with Locations((LF_SHIFT_X + 10.49, LF_SHIFT_Y - 2.82,  LF_SHIFT_Z + 1.60)): Box(11.50,  7.60, 3.25)
    with Locations((LF_SHIFT_X + 10.45, LF_SHIFT_Y - 25.15, LF_SHIFT_Z + 2.05)): Box(15.52,  3.50, 4.10)
    with Locations((LF_SHIFT_X + 10.84, LF_SHIFT_Y - 3.18,  LF_SHIFT_Z - 2.38)): Box(11.40,  5.50, 2.65)
    with Locations((LF_SHIFT_X + 10.33, LF_SHIFT_Y - 17.35, LF_SHIFT_Z - 1.45)): Box( 9.00,  9.00, 0.89)
    with Locations((LF_SHIFT_X + 16.35, LF_SHIFT_Y - 11.90, LF_SHIFT_Z + 1.25)): Box( 3.00,  4.65, 2.50)
lf_envelope = lf_env_bp.part

# =============================================================================
# Step 2: L-Shaped Carrier PCB + Built-In Wi-Fi 5/BT 4.2 + Internal FPC Antenna!
# =============================================================================
print("=== Step 2: Building v3.6.3 Carrier PCB (USB4110 All-SMT + Zero-WSON + BL-M8821CU1 + MS2130) ===")
cut_y3d = ky(CUT_Y)
with BuildPart() as pcb_bp:
    with BuildSketch(Plane.XY):
        with BuildLine():
            Polyline(
                (0.0, 0.0), (BOARD_W, 0.0), (BOARD_W, cut_y3d),
                (CUT_X, cut_y3d), (CUT_X, BOARD_H), (0.0, BOARD_H),
                close=True
            )
        make_face()
    extrude(amount=PCB_T)
    fillet(pcb_bp.edges().filter_by(Axis.Z), radius=CORNER_R)
    with BuildSketch(Plane.XY):
        for part in LAYOUT["components"]:
            if part["ref"].startswith("H"):
                with Locations((part["x"], ky(part["y"]))):
                    Circle(radius=part["pads"][0]["drill"] / 2)
    extrude(amount=PCB_T, mode=Mode.SUBTRACT)
pcb_fr4 = pcb_bp.part

comp_black, comp_metal, comp_smd = [], [], []
comp_by_ref = {c["ref"]: c for c in LAYOUT["components"]}

hdr_cy = ky(LF_PIN1_Y + 5 * 2.54)
for hx in (LF_LEFT_X, LF_RIGHT_X):
    comp_black.append(mk_box(hx, hdr_cy, PCB_T, 2.54, 27.94, FEM_HDR_H))
    comp_black.append(mk_box(hx, hdr_cy, PCB_T + FEM_HDR_H, 2.54, 27.94, MALE_HDR_SPACER))

# GCT USB4110-GF-A All-SMT 16P (7.35 x 8.94 x 3.26 mm body flush at board edge + 11.30 mm gull-wing mounting ears!)
j1 = comp_by_ref["J1"]
comp_metal.append(mk_box(3.675, ky(j1["y"]), PCB_T, 7.35, 8.94, 3.26))
comp_metal.append(mk_box(4.80,  ky(j1["y"]), PCB_T, 5.95, 11.30, 0.85))
j_hid = comp_by_ref["J_HID"]
comp_metal.append(mk_box(3.675, ky(j_hid["y"]), PCB_T, 7.35, 8.94, 3.26))
comp_metal.append(mk_box(4.80,  ky(j_hid["y"]), PCB_T, 5.95, 11.30, 0.85))
j_host = comp_by_ref["J_HOST"]
comp_metal.append(mk_box(j_host["x"], BOARD_H - 3.675, PCB_T, 8.94, 7.35, 3.26))
comp_metal.append(mk_box(j_host["x"], BOARD_H - 4.80,  PCB_T, 11.30, 5.95, 0.85))

j_cap = comp_by_ref["J_CAP"]
comp_metal.append(mk_box(j_cap["x"], ky(j_cap["y"]) + 3.10, PCB_T, 14.4, 14.10, 7.0))
j_ext1 = comp_by_ref["J_EXT1"]
comp_metal.append(mk_box(j_ext1["x"], ky(j_ext1["y"]) - 1.55, PCB_T, 14.52, 17.46, 16.16))

j2 = comp_by_ref["J2"]
comp_black.append(mk_box(j2["x"], ky(j2["y"]), PCB_T, 2.54, 10.16, 2.8))
for dy_p in (-3.81, -1.27, +1.27, +3.81): comp_metal.append(mk_box(j2["x"] - 3.5, ky(j2["y"]) + dy_p, PCB_T + 1.5, 5.5, 0.64, 0.64))
j5 = comp_by_ref["J5"]
comp_black.append(mk_box(j5["x"], ky(j5["y"]), PCB_T, 7.62, 2.54, 2.8))
for dx_p in (-2.54, 0.0, +2.54): comp_metal.append(mk_box(j5["x"] + dx_p, ky(j5["y"]) - 3.2, PCB_T + 1.5, 0.64, 5.2, 0.64))
j3 = comp_by_ref["J3"]; comp_black.append(mk_box(j3["x"], ky(j3["y"]) - 2.2, PCB_T, 10.16, 7.2, 2.8))

# v3.6.2 Built-In Dual-Band Wi-Fi 5 + Bluetooth 4.2 Module (U7 BL-M8821CU1 shielded RF can) + U.FL + U8 AMS1117-3.3!
u7 = comp_by_ref["U7"]
wifi_mod_can = mk_box(u7["x"], ky(u7["y"]), PCB_T, 13.0, 12.2, 1.65)
j_ant = comp_by_ref["J_ANT"]
wifi_ufl = mk_box(j_ant["x"], ky(j_ant["y"]), PCB_T, 3.0, 3.1, 1.95)
u8 = comp_by_ref["U8"]
comp_black.append(mk_box(u8["x"], ky(u8["y"]), PCB_T, 6.5, 3.5, 1.8))
u9 = comp_by_ref["U9"]
comp_black.append(mk_box(u9["x"], ky(u9["y"]), PCB_T, 2.0, 2.3, 1.1))

# Internal Peel-and-Stick Dual-Band 2.4G/5G FPC Antenna (32 x 7 x 0.45 mm) adhered on flat RF-transparent Left Inner Wall!
# Sits at X=[-0.42..-0.02] (0.08mm off inner wall X=-0.50 for clean adhesive separation), Y=[26.0..58.0], Z=[12.5..19.5]!
wifi_fpc_ant = mk_box(-0.22, 42.0, 12.5, 0.40, 32.0, 7.0)
wifi_solids = [wifi_mod_can, wifi_ufl, wifi_fpc_ant]

# J4: SI24R1 / NRF24L01+ 2.4G Wireless HID Module
j4 = comp_by_ref["J4"]
j4_x, j4_y3d = j4["x"], ky(j4["y"])
comp_black.append(mk_box(j4_x, j4_y3d, PCB_T, 10.16, 5.08, FEM_HDR_H))
comp_black.append(mk_box(j4_x, j4_y3d, PCB_T + FEM_HDR_H, 10.16, 5.08, MALE_HDR_SPACER))

RF_PCB_Z0 = LF_PCB_BOTTOM_Z
RF_Y_FRONT = j4_y3d + 3.30
RF_LEN, RF_WID = 28.5, 15.2
RF_CY = RF_Y_FRONT - RF_LEN / 2.0
si24r1_pcb = mk_box(j4_x, RF_CY, RF_PCB_Z0, RF_WID, RF_LEN, 1.6)
si24r1_ic  = mk_box(j4_x, RF_CY + 2.0, RF_PCB_Z0 + 1.6, 10.0, 11.0, 2.4)
si24r1_ant = mk_box(j4_x, RF_Y_FRONT - RF_LEN + 3.2, RF_PCB_Z0 + 1.6, 13.0, 5.6, 0.35)
si24r1_solids = [si24r1_pcb, si24r1_ic, si24r1_ant]

# 3x Color-Coded CH552G Nano 2.4G Multi-Host Receiver Dongles
DONGLE_CX = 60.0
DONGLE_SLOT_W, DONGLE_SLOT_H, DONGLE_SLOT_D = 15.4, 6.8, 17.5
DONGLE_Z0 = 14.0

ch1_body = mk_box(DONGLE_CX, -3.8 + 6.5 / 2.0, DONGLE_Z0, 14.4, 6.5, 5.8)
ch1_plug = mk_box(DONGLE_CX,  2.7 + 12.0 / 2.0, DONGLE_Z0 + 0.6, 12.0, 12.0, 4.5)

CH2_CY, CH3_CY = 29.8, 47.6
ch2_body = mk_box(75.3 + 6.5 / 2.0, CH2_CY, DONGLE_Z0, 6.5, 14.4, 5.8)
ch2_plug = mk_box(63.3 + 12.0 / 2.0, CH2_CY, DONGLE_Z0 + 0.6, 12.0, 12.0, 4.5)

ch3_body = mk_box(75.3 + 6.5 / 2.0, CH3_CY, DONGLE_Z0, 6.5, 14.4, 5.8)
ch3_plug = mk_box(63.3 + 12.0 / 2.0, CH3_CY, DONGLE_Z0 + 0.6, 12.0, 12.0, 4.5)

ch552g_ch1_solids = [ch1_body, ch1_plug]
ch552g_ch2_solids = [ch2_body, ch2_plug]
ch552g_ch3_solids = [ch3_body, ch3_plug]
ch552g_all_solids = ch552g_ch1_solids + ch552g_ch2_solids + ch552g_ch3_solids

# SW1 Rear RO Lock (Factory-verified SK12D07VG4 C393937: 8.7x4.4x4.4mm body + 4mm side knob reaching Y=-4.40!) + SW3 + SW2
sw1 = comp_by_ref["SW1"]
comp_metal.append(mk_box(sw1["x"], ky(sw1["y"]), PCB_T, 8.7, 4.4, 4.4))
comp_black.append(mk_box(sw1["x"] + 1.0, ky(sw1["y"]) - 4.2, PCB_T + 1.2, 2.0, 4.0, 2.0))

sw3 = comp_by_ref["SW3"]
sw3_y3d = ky(sw3["y"])
comp_metal.append(mk_box(sw3["x"], sw3_y3d, PCB_T, 4.6, 14.5, 4.7))
sw3_knob_visual  = mk_box(79.9, sw3_y3d + 3.0, PCB_T + 1.2, 4.0, 2.8, 2.3)
sw3_knob_all_pos = [mk_box(79.9, sw3_y3d + dy, PCB_T + 1.2, 4.0, 2.8, 2.3) for dy in (-3.0, -1.0, +1.0, +3.0)]
sw3_knob_swept   = mk_box(79.9, sw3_y3d, PCB_T + 1.2, 4.0, 8.8, 2.3)
comp_smd.append(sw3_knob_visual)

sw2 = comp_by_ref["SW2"]
comp_black.append(mk_box(sw2["x"], ky(sw2["y"]), PCB_T, 6.0, 3.5, 2.5))
comp_metal.append(mk_box(sw2["x"], ky(sw2["y"]), PCB_T + 2.5, 2.4, 1.8, 1.0))

for ref in ("U4", "U5"): c = comp_by_ref[ref]; comp_black.append(mk_box(c["x"], ky(c["y"]), PCB_T, 6.0, 9.9, 1.75))
u6 = comp_by_ref["U6"]; comp_black.append(mk_box(u6["x"], ky(u6["y"]), PCB_T, 2.9, 2.8, 1.25))
for ref in ("U2", "U3"): c = comp_by_ref[ref]; comp_black.append(mk_box(c["x"], ky(c["y"]), PCB_T, 4.6, 4.4, 2.0))
x1 = comp_by_ref["X1"]; comp_metal.append(mk_box(x1["x"], ky(x1["y"]), PCB_T, 3.2, 2.5, 0.8))
f1 = comp_by_ref["F1"]; comp_smd.append(mk_box(f1["x"], ky(f1["y"]), PCB_T, 4.6, 3.3, 1.35))
d2 = comp_by_ref["D2"]; comp_black.append(mk_box(d2["x"], ky(d2["y"]), PCB_T, 4.7, 3.6, 2.3))
if "D1" in comp_by_ref:
    d1 = comp_by_ref["D1"]; comp_black.append(mk_box(d1["x"], ky(d1["y"]), PCB_T, 3.7, 1.8, 1.15))
for ref in ("D3", "D4"):
    if ref in comp_by_ref and comp_by_ref[ref]["fp"] == "D_SMA":
        di = comp_by_ref[ref]; comp_black.append(mk_box(di["x"], ky(di["y"]), PCB_T, 4.5, 2.6, 2.3))
for ref in ("U10", "U11", "U12", "U13", "U14"):
    if ref not in comp_by_ref:
        continue
    part = comp_by_ref[ref]
    height = 0.8 if ref in ("U12", "U13") else 1.45
    comp_black.append(mk_box(part["x"], ky(part["y"]), PCB_T, part["cy_w"], part["cy_h"], height))
if "D3" in comp_by_ref and comp_by_ref["D3"]["fp"] != "D_SMA":
    part = comp_by_ref["D3"]
    comp_black.append(mk_box(part["x"], ky(part["y"]), PCB_T, part["cy_w"], part["cy_h"], 1.45))

for ref, c in comp_by_ref.items():
    if ref.startswith(("R", "C", "LED")):
        w = 2.0 if "0805" in c["fp"] else 1.6
        d = 1.25 if "0805" in c["fp"] else 0.8
        h = 1.0 if "0805" in c["fp"] else 0.6
        if "3528" in c["fp"]:
            w, d, h = 3.5, 2.8, 2.1
        if c["rot"] % 180 == 90:
            w, d = d, w
        comp_smd.append(mk_box(c["x"], ky(c["y"]), PCB_T, w, d, h))

CAP_CX = j_cap["x"]
STICK_W, STICK_D, STICK_H = 24.0, 44.0, 10.6
STICK_Z0 = 5.0 - STICK_H / 2.0
STICK_Y0 = ky(j_cap["y"]) + 10.15 + 0.1  # nominal mating gap
with BuildPart() as stick_bp:
    with BuildSketch(Plane.XY.offset(STICK_Z0)):
        with Locations((CAP_CX, STICK_Y0 + STICK_D / 2.0)):
            RectangleRounded(STICK_W, STICK_D, 2.5)
    extrude(amount=STICK_H)
cap_stick_body = stick_bp.part
cap_stick_hdmi = mk_box(CAP_CX, STICK_Y0 + STICK_D - 1.5, 5.0 - 2.6, 14.5, 3.2, 5.2)
cap_stick_solids = [cap_stick_body, cap_stick_hdmi]

with BuildPart() as probe_bp:
    with BuildSketch(Plane.XY.offset(5.2)):
        with Locations((sw2["x"], ky(sw2["y"]))):
            Circle(radius=1.2)
    extrude(amount=18.0)
boot_probe = probe_bp.part

pcb_all_solids = [pcb_fr4, wifi_mod_can, wifi_ufl] + comp_black + comp_metal + comp_smd
export_step(Compound(children=pcb_all_solids), os.path.join(OUT_DIR, "carrier_pcb_3d.step"))

# =============================================================================
# Step 3: Sleek v3.6.3 Pocket Enclosure (83.0 x 70.0 x 29.0 mm, Support-Free!)
# =============================================================================
print(f"=== Step 3: Building v3.6.3 Wi-Fi 5 + BT 4.2 Enclosure ({OUT_W:.1f} x {OUT_H:.1f} x {Z_TOP_OUTER-Z_BOT_OUTER:.1f} mm) ===")
LIP_H, LIP_CLEAR, LIP_Z_CLR = 1.4, 0.20, 0.15

with BuildPart() as bot_bp:
    with BuildSketch(Plane.XY.offset(Z_BOT_OUTER)):
        with Locations((CX, CY)):
            RectangleRounded(OUT_W, OUT_H, OUT_R)
    extrude(amount=Z_SPLIT - Z_BOT_OUTER)

    with BuildSketch(Plane.XY.offset(-UNDER_PCB_Z)):
        with Locations((CX, CY)):
            RectangleRounded(IN_W, IN_H, IN_R)
    extrude(amount=Z_SPLIT - (-UNDER_PCB_Z), mode=Mode.SUBTRACT)

    lip_w = IN_W + 2.0 * (WALL_T / 2.0 - LIP_CLEAR / 2.0)
    lip_h = IN_H + 2.0 * (WALL_T / 2.0 - LIP_CLEAR / 2.0)
    with BuildSketch(Plane.XY.offset(Z_SPLIT)):
        with Locations((CX, CY)):
            RectangleRounded(lip_w, lip_h, IN_R + 0.85)
            RectangleRounded(IN_W, IN_H, IN_R, mode=Mode.SUBTRACT)
    extrude(amount=LIP_H - LIP_Z_CLR)

    with BuildSketch(Plane.XY.offset(-UNDER_PCB_Z)):
        with Locations(*H_PCB):
            Circle(radius=2.6)
    extrude(amount=UNDER_PCB_Z)

    with BuildSketch(Plane.XY.offset(-UNDER_PCB_Z)):
        with Locations(*H_FR):
            Circle(radius=2.65)
    extrude(amount=Z_SPLIT - (-UNDER_PCB_Z))

    with BuildSketch(Plane.XY.offset(-4.4)):
        with Locations(*H_PCB):
            Circle(radius=1.70)
    extrude(amount=4.6, mode=Mode.SUBTRACT)

    with BuildSketch(Plane.XY.offset(Z_SPLIT - 4.6)):
        with Locations(*H_FR):
            Circle(radius=1.70)
    extrude(amount=4.8, mode=Mode.SUBTRACT)

    for ry in (29.0, 51.0):
        with Locations((CAP_CX, ry, (-UNDER_PCB_Z + (STICK_Z0 - 0.3)) / 2.0)):
            Box(18.0, 3.0, (STICK_Z0 - 0.3) - (-UNDER_PCB_Z))

    # Left Wall (-X): J1 + J2 + J_HID
    with Locations((OUT_X0 + WALL_T/2.0, ky(j1["y"]), (-0.5 + Z_SPLIT + 2.0)/2.0)):
        Box(WALL_T + 3.0, 13.6, (Z_SPLIT + 2.0) - (-0.5), mode=Mode.SUBTRACT)
    with Locations((OUT_X0 + WALL_T/2.0, ky(j2["y"]), (1.2 + Z_SPLIT + 2.0)/2.0)):
        Box(WALL_T + 3.0, 12.0, (Z_SPLIT + 2.0) - 1.2, mode=Mode.SUBTRACT)
    with Locations((OUT_X0 + WALL_T/2.0, ky(j_hid["y"]), (-0.5 + Z_SPLIT + 2.0)/2.0)):
        Box(WALL_T + 3.0, 13.6, (Z_SPLIT + 2.0) - (-0.5), mode=Mode.SUBTRACT)

    # Right Wall (+X): SW3 4-Position Hardware Host Switch
    with Locations((OUT_X1 - WALL_T/2.0, sw3_y3d, (1.4 + Z_SPLIT + 2.0)/2.0)):
        Box(WALL_T + 3.0, 16.0, (Z_SPLIT + 2.0) - 1.4, mode=Mode.SUBTRACT)

    # Rear Wall (-Y): J5 + J3 + J_EXT1 + SW1
    with Locations((21.5, OUT_Y0 + WALL_T/2.0, (1.2 + Z_SPLIT + 2.0)/2.0)):
        Box(23.5, WALL_T + 3.0, (Z_SPLIT + 2.0) - 1.2, mode=Mode.SUBTRACT)
    with Locations((j_ext1["x"], OUT_Y0 + WALL_T/2.0, (0.0 + Z_SPLIT + 2.0)/2.0)):
        Box(16.0, WALL_T + 3.0, (Z_SPLIT + 2.0) - 0.0, mode=Mode.SUBTRACT)
    with Locations((sw1["x"], OUT_Y0 + WALL_T/2.0, (1.4 + Z_SPLIT + 2.0)/2.0)):
        Box(10.2, WALL_T + 3.0, (Z_SPLIT + 2.0) - 1.4, mode=Mode.SUBTRACT)

    # Front Wall (+Y): J_HOST + Capture Stick Window + Continuous Lip Relief
    with Locations((j_host["x"], OUT_Y1 - WALL_T/2.0, (-0.5 + Z_SPLIT + 2.0)/2.0)):
        Box(13.6, WALL_T + 3.0, (Z_SPLIT + 2.0) - (-0.5), mode=Mode.SUBTRACT)
    with Locations((CAP_CX, OUT_Y1 - WALL_T/2.0, (-0.8 + Z_SPLIT + 2.0)/2.0)):
        Box(26.0, WALL_T + 3.0, (Z_SPLIT + 2.0) - (-0.8), mode=Mode.SUBTRACT)
    with Locations((29.0, OUT_Y1 - WALL_T/2.0, Z_SPLIT + LIP_H/2.0)):
        Box(31.0, WALL_T + 2.5, LIP_H + 1.0, mode=Mode.SUBTRACT)

    bot_edges = bot_bp.edges().filter_by(lambda e: abs(e.bounding_box().min.Z - Z_BOT_OUTER) < 0.05 and abs(e.bounding_box().max.Z - Z_BOT_OUTER) < 0.05)
    chamfer(bot_edges, length=0.8)

    # BOTTOM FLOOR: 16x Chimney Intake Louvers (1.6mm width > 1.5mm JLC 3D DFM, 2.4mm solid ribs!)
    # Strictly clear of ATX isolation (X<=10.2), 4 corner foot pads, all 5 M2.5 standoffs, and capture cradles (Y=29,51).
    with BuildSketch(Plane.XY.offset(Z_BOT_OUTER - 0.2)):
        # Zone A1: Directly beneath U8 (LDL1117S33R) & U7 (BL-M8821CU1) thermal area
        for vy in (11.0, 15.0, 19.0, 23.0, 27.0, 31.0):
            with Locations((30.0, vy)):
                SlotOverall(width=16.0, height=1.6)
        # Zone A2: Beneath U1 (Luckfox Mini B), aligned with top exhaust louvers
        for vy in (39.0, 43.0, 47.0, 51.0, 55.0):
            with Locations((23.0, vy)):
                SlotOverall(width=14.0, height=1.6)
        # Zone B: Direct impingement beneath open L-bay MS2109/MS2130 capture stick (clear of Y=29 & Y=51 cradles!)
        for vy in (34.0, 38.0, 42.0, 46.0, 56.0):
            with Locations((59.5, vy)):
                SlotOverall(width=15.0, height=1.6)
    extrude(amount=FLOOR_T + 0.4, mode=Mode.SUBTRACT)

case_bottom = bot_bp.part

def add_right_wall_deboss_bar(y0, y1, z0, z1, depth=0.45):
    with Locations((OUT_X1 - depth/2.0 + 0.075, (y0 + y1)/2.0, (z0 + z1)/2.0)):
        Box(depth + 0.15, abs(y1 - y0), abs(z1 - z0), mode=Mode.SUBTRACT)

with BuildPart() as top_bp:
    with BuildSketch(Plane.XY.offset(Z_SPLIT)):
        with Locations((CX, CY)):
            RectangleRounded(OUT_W, OUT_H, OUT_R)
    extrude(amount=Z_TOP_OUTER - Z_SPLIT)

    with BuildSketch(Plane.XY.offset(Z_SPLIT)):
        with Locations((CX, CY)):
            RectangleRounded(IN_W, IN_H, IN_R)
    extrude(amount=Z_CEIL - Z_SPLIT, mode=Mode.SUBTRACT)

    rec_w = IN_W + 2.0 * (WALL_T / 2.0 + LIP_CLEAR / 2.0)
    rec_h = IN_H + 2.0 * (WALL_T / 2.0 + LIP_CLEAR / 2.0)
    with BuildSketch(Plane.XY.offset(Z_SPLIT)):
        with Locations((CX, CY)):
            RectangleRounded(rec_w, rec_h, IN_R + 1.10)
    extrude(amount=LIP_H, mode=Mode.SUBTRACT)

    # Narrow just the tip of H4 next to U14. Keep a concentric 0.85 mm wall.
    h4 = comp_by_ref["H4"]
    h4_center = (h4["x"], ky(h4["y"]))
    tip_height = 2.1
    with BuildSketch(Plane.XY.offset(PCB_T)):
        with Locations(*[point for point in H_PCB if point != h4_center]):
            Circle(radius=2.45)
        with Locations(h4_center):
            Circle(radius=2.25)
    extrude(amount=Z_CEIL - PCB_T + 0.4)
    with BuildSketch(Plane.XY.offset(PCB_T + tip_height)):
        with Locations(h4_center):
            Circle(radius=2.45)
    extrude(amount=Z_CEIL - PCB_T - tip_height + 0.4)

    with BuildSketch(Plane.XY.offset(Z_SPLIT)):
        with Locations(*H_FR):
            Circle(radius=2.45)
    extrude(amount=Z_CEIL - Z_SPLIT + 0.4)

    with BuildSketch(Plane.XY.offset(PCB_T - 0.2)):
        with Locations(*H_PCB):
            Circle(radius=1.40)
    extrude(amount=Z_TOP_OUTER - PCB_T + 0.5, mode=Mode.SUBTRACT)

    with BuildSketch(Plane.XY.offset(Z_SPLIT - 0.2)):
        with Locations(*H_FR):
            Circle(radius=1.40)
    extrude(amount=Z_TOP_OUTER - Z_SPLIT + 0.5, mode=Mode.SUBTRACT)

    with BuildSketch(Plane.XY.offset(Z_TOP_OUTER - 1.6)):
        with Locations(*ALL_CASE_BOLTS):
            Circle(radius=2.40)
    extrude(amount=1.8, mode=Mode.SUBTRACT)

    with Locations((LF_X0 + 10.5, OUT_Y1 - WALL_T/2.0, (9.0 + 18.6)/2.0)):
        Box(14.6, WALL_T + 3.0, 18.6 - 9.0, mode=Mode.SUBTRACT)
    with Locations((CAP_CX, OUT_Y1 - WALL_T/2.0, (Z_SPLIT - 0.5 + 13.0)/2.0)):
        Box(26.0, WALL_T + 3.0, 13.0 - (Z_SPLIT - 0.5), mode=Mode.SUBTRACT)
    with Locations((j_ext1["x"], OUT_Y0 + WALL_T/2.0, (Z_SPLIT - 0.5 + 18.6)/2.0)):
        Box(16.0, WALL_T + 3.0, 18.6 - (Z_SPLIT - 0.5), mode=Mode.SUBTRACT)

    # Built-In 3-Slot CH552G 2.4G Multi-Host Magazine
    MAG_Z0 = 12.2
    GARAGE_OUT_W = DONGLE_SLOT_W + 3.2
    with Locations((DONGLE_CX, (IN_Y0 + 16.6)/2.0, (MAG_Z0 + Z_CEIL + 0.3)/2.0)):
        Box(GARAGE_OUT_W, 16.6 - IN_Y0, (Z_CEIL + 0.3) - MAG_Z0)
    with Locations((DONGLE_CX, (-3.5 + 15.0)/2.0, (13.5 + 20.3)/2.0)):
        Box(DONGLE_SLOT_W, 15.0 - (-3.5), 20.3 - 13.5, mode=Mode.SUBTRACT)

    with Locations(((61.4 + IN_X1 + 0.2)/2.0, (20.5 + 56.9)/2.0, (MAG_Z0 + Z_CEIL + 0.3)/2.0)):
        Box((IN_X1 + 0.2) - 61.4, 56.9 - 20.5, (Z_CEIL + 0.3) - MAG_Z0)
    for slot_cy in (CH2_CY, CH3_CY):
        with Locations(((63.0 + OUT_X1 + 1.5)/2.0, slot_cy, (13.5 + 20.3)/2.0)):
            Box((OUT_X1 + 1.5) - 63.0, DONGLE_SLOT_W, 20.3 - 13.5, mode=Mode.SUBTRACT)

    with Locations((OUT_X1 - WALL_T/2.0, 39.0, 10.5)):
        Box(WALL_T + 3.0, 30.0, 1.6, mode=Mode.SUBTRACT)

    # Upright non-mirrored tactile '3 2 1 W' markings + alignment ticks above SW3
    for idx_i, ty in enumerate((sw3_y3d + dy for dy in (3, 1, -1, -3))):
        tick_h = 2.0 if idx_i == 0 else 1.4
        add_right_wall_deboss_bar(ty - 0.32, ty + 0.32, 9.6, 9.6 + tick_h)

    sw = 0.55
    zb, zt = 12.6, 16.2
    zm = (zb + zt) / 2.0
    add_right_wall_deboss_bar(7.8, 9.8, zt - sw, zt)
    add_right_wall_deboss_bar(8.0, 9.8, zm - sw/2, zm + sw/2)
    add_right_wall_deboss_bar(7.8, 9.8, zb, zb + sw)
    add_right_wall_deboss_bar(9.8 - sw, 9.8, zb, zt)
    add_right_wall_deboss_bar(10.7, 12.7, zt - sw, zt)
    add_right_wall_deboss_bar(12.7 - sw, 12.7, zm - sw/2, zt)
    add_right_wall_deboss_bar(10.7, 12.7, zm - sw/2, zm + sw/2)
    add_right_wall_deboss_bar(10.7, 10.7 + sw, zb, zm + sw/2)
    add_right_wall_deboss_bar(10.7, 12.7, zb, zb + sw)
    add_right_wall_deboss_bar(14.4 - sw/2, 14.4 + sw/2, zb, zt)
    add_right_wall_deboss_bar(13.7, 14.4, zt - sw, zt)
    add_right_wall_deboss_bar(16.3, 16.3 + sw, zb, zt)
    add_right_wall_deboss_bar(17.5 - sw/2, 17.5 + sw/2, zb, zt - 1.1)
    add_right_wall_deboss_bar(18.7 - sw, 18.7, zb, zt)
    add_right_wall_deboss_bar(16.3, 18.7, zb, zb + sw)

    # TOP ROOF: Dual Cooling Louvers (1.6mm slot width > 1.5mm JLC 3D Free-Print DFM rule!)
    with BuildSketch(Plane.XY.offset(Z_CEIL - 0.2)):
        for vy in (38.0, 41.5, 45.0, 48.5, 52.0, 55.5):
            with Locations((21.0, vy)):
                SlotOverall(width=14.0, height=1.6)
        for vy in (27.0, 31.0, 35.0, 39.0, 43.0, 47.0, 51.0, 55.0):
            with Locations((53.5, vy)):
                SlotOverall(width=11.0, height=1.6)
    extrude(amount=ROOF_T + 0.5, mode=Mode.SUBTRACT)

    led1 = comp_by_ref["LED1"]; led2 = comp_by_ref["LED2"]
    with BuildSketch(Plane.XY.offset(Z_CEIL - 0.2)):
        with Locations((sw2["x"], ky(sw2["y"]))): Circle(radius=1.5)
        with Locations((led1["x"], ky(led1["y"])), (led2["x"], ky(led2["y"]))): Circle(radius=1.0)
    extrude(amount=ROOF_T + 0.5, mode=Mode.SUBTRACT)

    top_edges = top_bp.edges().filter_by(lambda e: abs(e.bounding_box().min.Z - Z_TOP_OUTER) < 0.05 and abs(e.bounding_box().max.Z - Z_TOP_OUTER) < 0.05)
    outer_top_edges = [e for e in top_edges if (
        e.bounding_box().min.X < OUT_X0 + 0.5 or e.bounding_box().max.X > OUT_X1 - 0.5 or
        e.bounding_box().min.Y < OUT_Y0 + 0.5 or e.bounding_box().max.Y > OUT_Y1 - 0.5
    )]
    chamfer(outer_top_edges, length=1.0)

case_top = top_bp.part

# =============================================================================
# Step 4: Full 20-Pair nominal-envelope B-Rep Interference Audit (Incl. Wi-Fi5+BT & FPC Ant!)
# =============================================================================
print("=== Step 4: Full 20-Pair nominal-envelope B-Rep Interference Audit ===")
def inter_vol(a, b):
    res = a.intersect(b)
    if res is None:
        return 0.0
    return sum(abs(solid.volume) for solid in res.solids())

def check_list_vol(solid_a, solid_list_b):
    return sum(inter_vol(solid_a, sb) for sb in solid_list_b)

def check_list_vs_list(list_a, list_b):
    return sum(inter_vol(a, b) for a in list_a for b in list_b)

audit_pairs = {
    "bottom_vs_top":                   inter_vol(case_bottom, case_top),
    "bottom_vs_pcb_and_parts":         check_list_vol(case_bottom, pcb_all_solids),
    "top_vs_pcb_and_parts":            check_list_vol(case_top, pcb_all_solids),
    "bottom_vs_luckfox":               inter_vol(case_bottom, lf_envelope),
    "top_vs_luckfox":                  inter_vol(case_top, lf_envelope),
    "bottom_vs_capture_stick":         check_list_vol(case_bottom, cap_stick_solids),
    "top_vs_capture_stick":            check_list_vol(case_top, cap_stick_solids),
    "pcb_parts_vs_capture_stick":      check_list_vs_list(pcb_all_solids, cap_stick_solids),
    "luckfox_vs_capture_stick":        check_list_vol(lf_envelope, cap_stick_solids),
    "si24r1_vs_case_top_bottom":       check_list_vol(case_top, si24r1_solids) + check_list_vol(case_bottom, si24r1_solids),
    "si24r1_vs_pcb_and_luckfox":       check_list_vs_list(pcb_all_solids, si24r1_solids) + check_list_vol(lf_envelope, si24r1_solids),
    "si24r1_vs_capture_stick":         check_list_vs_list(si24r1_solids, cap_stick_solids),
    "wifi_bt_fpc_ant_vs_case":         inter_vol(case_top, wifi_fpc_ant) + inter_vol(case_bottom, wifi_fpc_ant),
    "wifi_bt_fpc_ant_vs_internals":    inter_vol(wifi_fpc_ant, lf_envelope) + check_list_vol(wifi_fpc_ant, pcb_all_solids) + check_list_vol(wifi_fpc_ant, si24r1_solids) + inter_vol(wifi_fpc_ant, boot_probe),
    "ch552g_ch1_rear_vs_all":          check_list_vol(case_top, ch552g_ch1_solids) + check_list_vol(case_bottom, ch552g_ch1_solids) + check_list_vs_list(pcb_all_solids, ch552g_ch1_solids) + check_list_vs_list(cap_stick_solids, ch552g_ch1_solids),
    "ch552g_ch2_right_vs_all":         check_list_vol(case_top, ch552g_ch2_solids) + check_list_vol(case_bottom, ch552g_ch2_solids) + check_list_vs_list(pcb_all_solids, ch552g_ch2_solids) + check_list_vs_list(cap_stick_solids, ch552g_ch2_solids),
    "ch552g_ch3_right_vs_all":         check_list_vol(case_top, ch552g_ch3_solids) + check_list_vol(case_bottom, ch552g_ch3_solids) + check_list_vs_list(pcb_all_solids, ch552g_ch3_solids) + check_list_vs_list(cap_stick_solids, ch552g_ch3_solids),
    "sw3_all_4_detents_vs_case":       check_list_vol(case_bottom, sw3_knob_all_pos) + check_list_vol(case_top, sw3_knob_all_pos),
    "sw3_full_swept_travel_vs_case":   inter_vol(case_bottom, sw3_knob_swept) + inter_vol(case_top, sw3_knob_swept),
    "boot_probe_vs_internals":         inter_vol(boot_probe, lf_envelope) + check_list_vol(boot_probe, cap_stick_solids) + check_list_vol(boot_probe, si24r1_solids) + check_list_vol(boot_probe, ch552g_all_solids),
}

bot_valid = case_bottom.is_valid
top_valid = case_top.is_valid
pcb_valid = pcb_fr4.is_valid
stk_valid = cap_stick_body.is_valid
rf_valid  = si24r1_pcb.is_valid
wf_valid  = wifi_mod_can.is_valid
print(f"B-Rep Valid      : bottom={bot_valid}, top={top_valid}, pcb={pcb_valid}, stick={stk_valid}, si24r1={rf_valid}, wifi_bt={wf_valid}")
print(f"Volumes (mm3)    : bottom={case_bottom.volume:.1f}, top={case_top.volume:.1f}")
for k, v in audit_pairs.items():
    print(f"  [AUDIT] {k:32s} = {v:.4f} mm3")

if not all((bot_valid, top_valid, pcb_valid, stk_valid, rf_valid, wf_valid)):
    raise ValueError("Invalid B-Rep")
max_inter = max(audit_pairs.values())
if max_inter > 1e-3:
    raise RuntimeError(f"REAL-ASSEMBLY INTERFERENCE DETECTED ({max_inter:.4f} mm3)!")

# =============================================================================
# Step 5: Export Watertight STLs, STEPs, Multi-Material GLBs & Renders
# =============================================================================
bot_stl = os.path.join(OUT_DIR, "case_bottom.stl")
top_stl = os.path.join(OUT_DIR, "case_top.stl")
export_stl(case_bottom, bot_stl, tolerance=0.02, angular_tolerance=0.1)
export_stl(case_top,    top_stl, tolerance=0.02, angular_tolerance=0.1)
export_step(case_bottom, os.path.join(OUT_DIR, "case_bottom.step"))
export_step(case_top,    os.path.join(OUT_DIR, "case_top.step"))

tm_bot = trimesh.load(bot_stl, force="mesh")
tm_top = trimesh.load(top_stl, force="mesh")
bot_shells = len(tm_bot.split(only_watertight=False))
top_shells = len(tm_top.split(only_watertight=False))
tot_vol_cm3 = (float(case_bottom.volume) + float(case_top.volume)) / 1000.0
print(f"STL Watertight   : case_bottom={tm_bot.is_watertight} (faces={len(tm_bot.faces)}, shells={bot_shells}), case_top={tm_top.is_watertight} (faces={len(tm_top.faces)}, shells={top_shells})")
print(f"Nominal geometry: volume={tot_vol_cm3:.2f} cm3, bbox={OUT_W:.1f}x{OUT_H:.1f}x{Z_TOP_OUTER-Z_BOT_OUTER:.1f}mm")
assert bot_shells == 1 and top_shells == 1 and tm_bot.is_watertight and tm_top.is_watertight and tot_vol_cm3 < 70.0

assy_lite = Compound(children=[case_bottom, case_top, pcb_fr4, lf_envelope, wifi_mod_can, wifi_ufl, wifi_fpc_ant] + comp_black + comp_metal + comp_smd + cap_stick_solids + si24r1_solids + ch552g_all_solids)
export_step(assy_lite, os.path.join(OUT_DIR, "luckfox_kvm_assembly_lite.step"))

def shape_to_trimesh(shape_or_list, rgba, tol=0.06):
    shp = Compound(children=shape_or_list) if isinstance(shape_or_list, list) else shape_or_list
    if shp is None: return None
    verts, tris = shp.tessellate(tol)
    if not tris: return None
    v_arr = np.array([[v.X, v.Y, v.Z] for v in verts], dtype=np.float64)
    f_arr = np.array(tris, dtype=np.int64)
    m = trimesh.Trimesh(vertices=v_arr, faces=f_arr, process=False)
    m.visual.face_colors = np.tile(np.array(rgba, dtype=np.uint8), (len(m.faces), 1))
    return m

def build_glb(path, explode=False):
    scene = trimesh.Scene()
    dz_top = 25.0 if explode else 0.0
    dz_lf  = 11.0 if explode else 0.0
    dz_rf  = 11.0 if explode else 0.0
    dy_stk = 14.0 if explode else 0.0
    dy_ch1 = -16.0 if explode else 0.0
    dx_ch23 = 16.0 if explode else 0.0
    parts = [
        ("case_bottom",    case_bottom,    [55, 65, 81, 255],   (0, 0, 0)),
        ("case_top",       case_top,       [71, 85, 105, 255],  (0, 0, dz_top)),
        ("carrier_pcb",    pcb_fr4,        [16, 128, 72, 255],  (0, 0, 0)),
        ("headers_ics",    comp_black,     [24, 28, 36, 255],   (0, 0, 0)),
        ("usb_metal",      comp_metal,     [195, 203, 212, 255],(0, 0, 0)),
        ("smd_parts",      comp_smd,       [212, 165, 42, 255], (0, 0, 0)),
        ("wifi5_bt_mod",   wifi_mod_can,   [215, 224, 236, 255],(0, 0, 0)),
        ("wifi5_ufl",      wifi_ufl,       [234, 179, 8, 255],  (0, 0, 0)),
        ("wifi5_fpc_ant",  wifi_fpc_ant,   [245, 158, 11, 255], (0, 0, dz_top)),
        ("luckfox_mini",   lf_envelope,    [20, 130, 185, 255], (0, 0, dz_lf)),
        ("si24r1_pcb",     si24r1_pcb,     [110, 48, 168, 255], (0, 0, dz_rf)),
        ("si24r1_ic",      si24r1_ic,      [28, 32, 42, 255],   (0, 0, dz_rf)),
        ("si24r1_ant",     si24r1_ant,     [234, 179, 8, 255],  (0, 0, dz_rf)),
        ("ms2130_stick",   cap_stick_body, [120, 130, 145, 255],(0, dy_stk, 0)),
        ("ms2130_hdmi",    cap_stick_hdmi, [215, 220, 228, 255],(0, dy_stk, 0)),
        ("ch552g_ch1_cap", ch1_body,       [234, 88, 12, 255],  (0, dy_ch1, dz_top)),
        ("ch552g_ch1_usb", ch1_plug,       [210, 215, 224, 255],(0, dy_ch1, dz_top)),
        ("ch552g_ch2_cap", ch2_body,       [6, 182, 212, 255],  (dx_ch23, 0, dz_top)),
        ("ch552g_ch2_usb", ch2_plug,       [210, 215, 224, 255],(dx_ch23, 0, dz_top)),
        ("ch552g_ch3_cap", ch3_body,       [16, 185, 129, 255], (dx_ch23, 0, dz_top)),
        ("ch552g_ch3_usb", ch3_plug,       [210, 215, 224, 255],(dx_ch23, 0, dz_top)),
    ]
    for name, shp, col, (dx, dy, dz) in parts:
        m = shape_to_trimesh(shp, col, tol=0.05)
        if m is None: continue
        if dx or dy or dz: m.apply_translation([dx, dy, dz])
        scene.add_geometry(m, node_name=name, geom_name=name)
    scene.export(path)

build_glb(os.path.join(OUT_DIR, "luckfox_kvm_assembly.glb"), explode=False)
build_glb(os.path.join(OUT_DIR, "luckfox_kvm_exploded.glb"), explode=True)

def to_tris(shape_or_list, tol=0.14):
    shp = Compound(children=shape_or_list) if isinstance(shape_or_list, list) else shape_or_list
    if shp is None: return np.zeros((0, 3, 3))
    verts, tris = shp.tessellate(tol)
    if not tris: return np.zeros((0, 3, 3))
    v = np.array([[p.X, p.Y, p.Z] for p in verts], dtype=np.float32)
    return v[np.array(tris, dtype=np.int32)]

LIGHT_DIR = np.array([0.45, -0.55, 0.70]); LIGHT_DIR /= np.linalg.norm(LIGHT_DIR)
def shade_tris(tris, base_rgb, alpha=1.0):
    if len(tris) == 0: return np.zeros((0, 4))
    n = np.cross(tris[:, 1] - tris[:, 0], tris[:, 2] - tris[:, 0])
    nl = np.linalg.norm(n, axis=1, keepdims=True)
    n = np.divide(n, np.where(nl < 1e-8, 1.0, nl))
    shade = 0.42 + 0.58 * np.abs(n @ LIGHT_DIR)
    rgba = np.empty((len(tris), 4), dtype=np.float32)
    for c in range(3): rgba[:, c] = np.clip(base_rgb[c] * shade, 0.0, 1.0)
    rgba[:, 3] = alpha
    return rgba

def plot_scene(ax, items, elev, azim, title):
    all_t, all_c = [], []
    for tris, rgb, alpha, (dx, dy, dz) in items:
        if len(tris) == 0: continue
        t = tris.copy()
        if dx: t[:, :, 0] += dx
        if dy: t[:, :, 1] += dy
        if dz: t[:, :, 2] += dz
        all_t.append(t); all_c.append(shade_tris(t, rgb, alpha))
    if all_t:
        T = np.concatenate(all_t, axis=0); C = np.concatenate(all_c, axis=0)
        poly = Poly3DCollection(T, facecolors=C, edgecolors="none", linewidth=0.0, zsort="average")
        ax.add_collection3d(poly)
        pts = T.reshape(-1, 3)
        mn, mx = pts.min(axis=0), pts.max(axis=0)
        ctr = (mn + mx) / 2.0; span = float((mx - mn).max()) * 0.55
        ax.set_xlim(ctr[0]-span, ctr[0]+span); ax.set_ylim(ctr[1]-span, ctr[1]+span); ax.set_zlim(ctr[2]-span, ctr[2]+span)
    ax.view_init(elev=elev, azim=azim)
    ax.set_facecolor("#0b1220"); ax.grid(False)
    for axis in (ax.xaxis, ax.yaxis, ax.zaxis): axis.pane.fill = False; axis.line.set_color("#0b1220")
    ax.set_xticks([]); ax.set_yticks([]); ax.set_zticks([])
    ax.set_title(title, color="#f8fafc", fontsize=9.0, fontweight="bold", pad=4)

t_bot = to_tris(case_bottom, 0.14); t_top = to_tris(case_top, 0.12)
t_pcb = to_tris(pcb_fr4, 0.18);     t_blk = to_tris(comp_black, 0.16)
t_mtl = to_tris(comp_metal, 0.16);  t_smd = to_tris(comp_smd, 0.18)
t_lf  = to_tris(lf_envelope, 0.14)
t_wf  = to_tris(wifi_mod_can, 0.14); t_ufl = to_tris(wifi_ufl, 0.14); t_fpc = to_tris(wifi_fpc_ant, 0.14)
t_stk = to_tris(cap_stick_body, 0.14); t_shd = to_tris(cap_stick_hdmi, 0.14)
t_rfp = to_tris(si24r1_pcb, 0.14);     t_rfi = to_tris(si24r1_ic, 0.14);  t_rfa = to_tris(si24r1_ant, 0.14)
t_ch1b = to_tris(ch1_body, 0.14);      t_ch1p = to_tris(ch1_plug, 0.14)
t_ch2b = to_tris(ch2_body, 0.14);      t_ch2p = to_tris(ch2_plug, 0.14)
t_ch3b = to_tris(ch3_body, 0.14);      t_ch3p = to_tris(ch3_plug, 0.14)

C_BOT = (0.34, 0.40, 0.50); C_TOP = (0.48, 0.56, 0.68); C_PCB = (0.10, 0.62, 0.36)
C_BLK = (0.15, 0.18, 0.24); C_MTL = (0.82, 0.86, 0.90); C_SMD = (0.88, 0.68, 0.18)
C_LF  = (0.14, 0.66, 0.92); C_STK = (0.56, 0.62, 0.72); C_WF  = (0.88, 0.91, 0.96); C_FPC = (0.96, 0.64, 0.10)
C_RF  = (0.54, 0.26, 0.82); C_ANT = (0.94, 0.74, 0.12)
C_CH1 = (0.92, 0.40, 0.10); C_CH2 = (0.04, 0.74, 0.86); C_CH3 = (0.08, 0.76, 0.52)

Z0 = (0,0,0)
closed_items = [
    (t_pcb, C_PCB, 1.0, Z0), (t_blk, C_BLK, 1.0, Z0), (t_mtl, C_MTL, 1.0, Z0), (t_smd, C_SMD, 1.0, Z0),
    (t_wf, C_WF, 1.0, Z0), (t_ufl, C_ANT, 1.0, Z0), (t_fpc, C_FPC, 1.0, Z0),
    (t_lf, C_LF, 1.0, Z0), (t_stk, C_STK, 1.0, Z0), (t_shd, C_MTL, 1.0, Z0),
    (t_rfp, C_RF, 1.0, Z0), (t_rfi, C_BLK, 1.0, Z0), (t_rfa, C_ANT, 1.0, Z0),
    (t_ch1b, C_CH1, 1.0, Z0), (t_ch1p, C_MTL, 1.0, Z0),
    (t_ch2b, C_CH2, 1.0, Z0), (t_ch2p, C_MTL, 1.0, Z0),
    (t_ch3b, C_CH3, 1.0, Z0), (t_ch3p, C_MTL, 1.0, Z0),
    (t_bot, C_BOT, 0.86, Z0), (t_top, C_TOP, 0.86, Z0),
]
exploded_items = [
    (t_bot, C_BOT, 0.92, Z0), (t_pcb, C_PCB, 1.0, Z0), (t_blk, C_BLK, 1.0, Z0), (t_mtl, C_MTL, 1.0, Z0),
    (t_smd, C_SMD, 1.0, Z0), (t_wf, C_WF, 1.0, Z0), (t_ufl, C_ANT, 1.0, Z0), (t_fpc, C_FPC, 1.0, (0,0,25)),
    (t_lf, C_LF, 1.0, (0,0,10)),
    (t_rfp, C_RF, 1.0, (0,0,10)), (t_rfi, C_BLK, 1.0, (0,0,10)), (t_rfa, C_ANT, 1.0, (0,0,10)),
    (t_stk, C_STK, 1.0, (0,12,0)), (t_shd, C_MTL, 1.0, (0,12,0)),
    (t_ch1b, C_CH1, 1.0, (0,-14,25)), (t_ch1p, C_MTL, 1.0, (0,-14,25)),
    (t_ch2b, C_CH2, 1.0, (14,0,25)),  (t_ch2p, C_MTL, 1.0, (14,0,25)),
    (t_ch3b, C_CH3, 1.0, (14,0,25)),  (t_ch3p, C_MTL, 1.0, (14,0,25)),
    (t_top, C_TOP, 0.90, (0,0,25)),
]
internals_items = [
    (t_pcb, C_PCB, 1.0, Z0), (t_blk, C_BLK, 1.0, Z0), (t_mtl, C_MTL, 1.0, Z0), (t_smd, C_SMD, 1.0, Z0),
    (t_wf, C_WF, 1.0, Z0), (t_ufl, C_ANT, 1.0, Z0), (t_fpc, C_FPC, 1.0, Z0),
    (t_lf, C_LF, 1.0, Z0), (t_stk, C_STK, 1.0, Z0), (t_shd, C_MTL, 1.0, Z0),
    (t_rfp, C_RF, 1.0, Z0), (t_rfi, C_BLK, 1.0, Z0), (t_rfa, C_ANT, 1.0, Z0),
    (t_ch1b, C_CH1, 1.0, Z0), (t_ch1p, C_MTL, 1.0, Z0),
    (t_ch2b, C_CH2, 1.0, Z0), (t_ch2p, C_MTL, 1.0, Z0),
    (t_ch3b, C_CH3, 1.0, Z0), (t_ch3p, C_MTL, 1.0, Z0),
]

fig = plt.figure(figsize=(14.0, 9.8), dpi=170)
fig.patch.set_facecolor("#0b1220")
plot_scene(fig.add_subplot(221, projection="3d"), closed_items,    22,   25, "1. Front-Right (Tactile 3 2 1 W + SW3 + CH2/CH3 + HDMI)")
plot_scene(fig.add_subplot(222, projection="3d"), closed_items,    24, -135, "2. Rear-Left (Internal FPC Ant + Dual FREE USB-A + CH1)")
plot_scene(fig.add_subplot(223, projection="3d"), exploded_items,  24,   45, "3. Exploded (Built-In Wi-Fi5+BT + Left FPC Ant + 3x Mag)")
plot_scene(fig.add_subplot(224, projection="3d"), internals_items, 28,   35, "4. Internals (BL-M8821CU1 Shield + U.FL + FPC + SI24R1)")
fig.suptitle(f"Luckfox KVM v3.6.3 All-SMT USB4110 + Zero-WSON ({OUT_W:.1f}x{OUT_H:.1f}x{Z_TOP_OUTER-Z_BOT_OUTER:.1f}mm | nominal envelope check)",
             color="#f8fafc", fontsize=10.0, fontweight="bold", y=0.98)
plt.tight_layout(rect=[0, 0, 1, 0.95])
plt.savefig(os.path.join(OUT_DIR, "enclosure_views.png"), dpi=170, facecolor=fig.get_facecolor())
plt.close()

def cut_x_ge(shp, x_cut):
    with BuildPart() as cb:
        with Locations((x_cut - 100.0, CY, 10.0)): Box(200.0, 200.0, 200.0)
    return shp - cb.part

def cut_y_le(shp, y_cut):
    with BuildPart() as cb:
        with Locations((CX, y_cut + 100.0, 10.0)): Box(200.0, 200.0, 200.0)
    return shp - cb.part

sfig = plt.figure(figsize=(15.5, 5.4), dpi=170)
sfig.patch.set_facecolor("#0b1220")
x_cap_items = [
    (to_tris(cut_x_ge(case_bottom, DONGLE_CX), 0.14), C_BOT, 0.72, Z0),
    (to_tris(cut_x_ge(case_top,    DONGLE_CX), 0.14), C_TOP, 0.72, Z0),
    (to_tris(cut_x_ge(pcb_fr4,     DONGLE_CX), 0.16), C_PCB, 1.0,  Z0),
    (to_tris(cap_stick_body, 0.14), C_STK, 1.0, Z0),
    (to_tris(cap_stick_hdmi, 0.14), C_MTL, 1.0, Z0),
    (to_tris(mk_box(j_cap["x"], ky(j_cap["y"]) + 3.10, PCB_T, 14.4, 14.10, 7.0), 0.14), C_MTL, 1.0, Z0),
    (to_tris(ch1_body, 0.14), C_CH1, 1.0, Z0),
    (to_tris(ch1_plug, 0.14), C_MTL, 1.0, Z0),
]
plot_scene(sfig.add_subplot(131, projection="3d"), x_cap_items, 10, 174, "Cut 1: X=61mm (MS2130 + CH1 Rear Slot + 1.8mm Airflow)")

x_wf_items = [
    (to_tris(cut_x_ge(case_bottom, u7["x"]), 0.14), C_BOT, 0.72, Z0),
    (to_tris(cut_x_ge(case_top,    u7["x"]), 0.14), C_TOP, 0.72, Z0),
    (to_tris(cut_x_ge(pcb_fr4,     u7["x"]), 0.16), C_PCB, 1.0,  Z0),
    (to_tris(wifi_mod_can, 0.14), C_WF,  1.0, Z0),
    (to_tris(wifi_ufl,     0.14), C_ANT, 1.0, Z0),
    (to_tris(mk_box(j_ext1["x"], ky(j_ext1["y"]) - 1.55, PCB_T, 14.52, 17.46, 16.16), 0.14), C_MTL, 1.0, Z0),
]
plot_scene(sfig.add_subplot(132, projection="3d"), x_wf_items, 10, 174, "Cut 2: X=39mm (Built-In BL-M8821CU1 + U.FL + Dual USB-A)")

y_cut_items = [
    (to_tris(cut_y_le(case_bottom, 42.0), 0.14), C_BOT, 0.78, Z0),
    (to_tris(cut_y_le(case_top,    42.0), 0.14), C_TOP, 0.78, Z0),
    (to_tris(cut_y_le(pcb_fr4,     42.0), 0.16), C_PCB, 1.0,  Z0),
    (to_tris(cut_y_le(lf_envelope, 42.0), 0.14), C_LF,  1.0,  Z0),
    (to_tris(cut_y_le(wifi_fpc_ant, 42.0), 0.14), C_FPC, 1.0, Z0),
    (to_tris(cut_y_le(cap_stick_body, 42.0), 0.14), C_STK, 1.0, Z0),
]
plot_scene(sfig.add_subplot(133, projection="3d"), y_cut_items, 8, -90, "Cut 3: Y=42mm (Left FPC Ant | Luckfox | MS2130 Stick!)")

sfig.suptitle("v3.6.3 Built-In Wi-Fi 5 + BT 4.2 Cross-Section Audit (USB4110 + Zero-WSON + Left FPC Ant + 3x Mag)",
              color="#f8fafc", fontsize=10.0, fontweight="bold", y=0.97)
plt.tight_layout(rect=[0, 0, 1, 0.93])
plt.savefig(os.path.join(OUT_DIR, "enclosure_section.png"), dpi=170, facecolor=sfig.get_facecolor())
plt.close()

audit_out = {
    "version": "3.6.3_nominal_envelopes_usb4110_zero_wson",
    "builtin_wifi_bt": "U7 LB-Link BL-M8821CU1 (LCSC C9900083656, Realtek RTL8821CU Dual-Band 2.4G/5G Wi-Fi 5 + BT 4.2 on SL2.1A Port 4; pin-compatible w/ BL-M8723DU1 C9900025010) + U8 ST LDL1117S33R 1.2A Low-Dropout LDO (C435835, 350mV dropout) + J_ANT U.FL (C88373) + Internal 32x7mm Dual-Band FPC Antenna on RF-clear Left Inner Wall",
    "capture_sticks_supported": "Nominal 24 x 44 x 10.6 mm body, 0.1 mm mating gap. Measure actual stick.",
    "hardware_host_switch": "SW3 C&K SK-14D01-G 4-Position Right-Wall Slide Switch with upright debossed 3 2 1 W markings (R19=2.2k / R20=6.8k -> ADC 0/403/683/1023)",
    "ro_lock_switch": "SW1 Shou Han SK12D07VG4 (LCSC C393937) 90-deg Right-Angle Side-Actuated Slide Switch (2.0mm pitch + 2x mechanical shell tabs, knob protrudes 1.9mm outside Rear Wall)",
    "power_and_esd": "3x GCT USB4110-GF-A All-SMT 16P (C5143397) + D3/D4 SS54 Auto-OR (C22452, single-cable J_HID OR external J1!) + F1 1812 2.6A PTC (C519813) + D1 B5819W anti-backfeed (C8598) + D2 SMBJ5.0A TVS (C320217) + U14 TPS2553 SOT-23-6 1.295A USB-A limit + C14/C16 200uF polymer + U8 LDL1117S33R 1.2A LDO (C435835) + C17 100uF Tant + U6 USBLC6-2SC6 ESD + U9 TXU0202 Ioff (ZERO WSON/QFN!)",
    "cooling_vents": "16x bottom floor chimney intake louvers (1.6mm wide, ATX-safe, clear of standoffs/cradles/corner feet) + 14x top roof exhaust louvers + 30x1.6mm right side vent",
    "fastener_hardware": "4x M2.5x25mm (or M2.5x24mm) SHCS (H_PCB) + 1x M2.5x16mm SHCS (H_FR) + 5x M2.5x4mm OD3.5mm brass heat-set inserts",
    "wired_hid_chip": "WCH CH9329 (C2838834, UART4 -> Driverless USB Keyboard + Absolute/Relative Mouse)",
    "wireless_24g_multihost": "1x SI24R1/NRF24L01+ TX Socket J4 + Built-in 3-Slot CH552G Nano Receiver Magazine (CH1 Rear + CH2/CH3 Right)",
    "usb_hub_chip": "CoreChips SL2.1A (C192893, ALL 4 PORTS ACTIVE: P1=Capture, P2+P3=2x FREE Rear USB-A C2761534, P4=Built-In Wi-Fi 5 + BT 4.2)",
    "stl_shells": {"case_bottom": bot_shells, "case_top": top_shells},
    "outer_dimensions_mm": [round(OUT_W, 2), round(OUT_H, 2), round(Z_TOP_OUTER - Z_BOT_OUTER, 2)],
    "outer_volume_cm3": round(OUT_W * OUT_H * (Z_TOP_OUTER - Z_BOT_OUTER) / 1000.0, 1),
    "pcb_dimensions_mm": [BOARD_W, BOARD_H, PCB_T],
    "capture_bay_cutout_mm": [BOARD_W - CUT_X, CUT_Y],
    "brep_valid": {"case_bottom": bot_valid, "case_top": top_valid, "carrier_pcb": pcb_valid, "capture_stick": stk_valid, "si24r1_module": rf_valid, "wifi5_bt_mod": wf_valid},
    "interference_20_pairs_mm3": {k: round(v, 4) for k, v in audit_pairs.items()},
    "stl_watertight": {"case_bottom": bool(tm_bot.is_watertight), "case_top": bool(tm_top.is_watertight)},
    "volumes_mm3": {"case_bottom": round(float(case_bottom.volume), 1), "case_top": round(float(case_top.volume), 1)},
    "elapsed_s": round(time.time() - t0, 1),
}
with open(os.path.join(OUT_DIR, "enclosure_audit.json"), "w", encoding="utf-8") as f:
    json.dump(audit_out, f, indent=2)

print(f"V3.6.3 ALL-SMT USB4110 + ZERO-WSON ENCLOSURE COMPLETE in {audit_out['elapsed_s']}s!")
