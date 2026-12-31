"""Check v3.6.3 exports against all intended electrical, zero-WSON, USB4110 and enclosure invariants."""

from collections import Counter
import csv
import json
import re
from pathlib import Path
from zipfile import ZipFile

from verify_v361 import LAYERS, check, check_assembly, check_copper, check_thermal_vias, drills

PCB = Path(__file__).resolve().parents[1] / "v3.6.3" / "pcb"
ARCHIVE = PCB / "luckfox_kvm_carrier_v363_4L_ENIG_JLCPCB_Gerber.zip"
SLOT_SIZES_V363 = {(1.6, 0.8): 2}  # SW1 only; all 3x USB-C (GCT USB4110-GF-A) are 100% All-SMT!
NPTH_COUNT_V363 = 7                # H3 (Ø3.0) + 6x USB4110 locating peg holes (Ø0.65)

PINOUTS = {
    "D4": "VBUS_OR VBUS_EXT",
    "D3": "VBUS_OR VBUS_HID",
    "F1": "VBUS_OR VBUS_5V",
    "D1": "MINI_5V VBUS_5V",
    "R1": "CC1_PWR GND",
    "R2": "CC2_PWR GND",
    "R13": "CC1_HOST GND",
    "R14": "CC2_HOST GND",
    "U14": "VBUS_5V GND VBUS_5V - PORT_ILIM PORT_5V",
    "U4": ("USB_P4_DM USB_P4_DP USB_P3_DM USB_P3_DP USB_P2_DM USB_P2_DP USB_P1_DM USB_P1_DP "
           "USB_H_DM USB_H_DP HUB_5V GND HUB_3V3 HUB_1V8 XOUT_12M XIN_12M"),
    "R23": "SW2_BTN RECOVERY_1V8",
    "R24": "VBUS_5V HUB_5V",
    "R27": "PORT_ILIM GND",
    "R19": "SW3_T2 GND",
    "R20": "SW3_T3 GND",
}
CAP_RAILS = {
    "VBUS_5V": "C1 C2 C19 C31",
    "MINI_5V": "C29",
    "PORT_5V": "C14 C16",
    "HUB_5V": "C7",
    "HUB_3V3": "C8 C33",
    "HUB_1V8": "C9 C32",
}
EXCLUSIVE = {
    "VBUS_EXT": "J1.A4B9 J1.B4A9 D4.2",
    "VBUS_OR": "D3.1 D4.1 F1.1",
    "MINI_5V": "D1.1 U1.1 C29.1",
    "PORT_5V": "U14.6 J_CAP.1 J_EXT1.1 J_EXT1.5 C14.1 C16.1",
    "HUB_5V": "R24.2 U4.11 C7.1",
}
ORDER_CODES = {
    "C5143397": "J1 J_HOST J_HID",
    "C22452": "D3 D4",
    "C435835": "U8",
    "C8598": "D1",
    "C55266": "U14",
    "C22775": "R23",
    "C23164": "R24",
    "C4184": "R27",
    "C4190": "R19",
    "C23212": "R20",
    "C19666": "C7 C8 C9",
    "C156457": "C14 C16",
    "C14663": "C2 C31 C32 C33",
    "C15850": "C1 C29",
}


def check_v363(parts):
    nets = {f"{ref}.{pad['num']}": pad["net"] for ref, c in parts.items() for pad in c["pads"]}
    for ref, c in parts.items():
        check("WSON" not in c["fp"] and "QFN" not in c["fp"], f"Pinless package forbidden: {ref} {c['fp']}")
    for usbc in ("J1", "J_HOST", "J_HID"):
        check(parts[usbc]["lcsc"] == "C5143397", f"{usbc} must be GCT USB4110-GF-A (C5143397)")
        for sp in ("S1", "S2", "S3", "S4"):
            pad = next(p for p in parts[usbc]["pads"] if p["num"] == sp)
            check(pad["drill"] == 0.0, f"{usbc}.{sp} must be all-SMT")
    expected = {
        "U1.1": "MINI_5V",
        "J_HOST.A4B9": "", "J_HOST.B4A9": "",
        "J_HOST.A5": "CC1_HOST", "J_HOST.B5": "CC2_HOST",
        "J_HID.A4B9": "VBUS_HID", "J_HID.B4A9": "VBUS_HID",
    }
    for ref, pins in PINOUTS.items():
        for pin, net in enumerate(pins.split(), 1):
            expected[f"{ref}.{pin}"] = "" if net == "-" else net
    for rail, refs in CAP_RAILS.items():
        for ref in refs.split():
            expected.update({ref + ".1": rail, ref + ".2": "GND"})
    for pad, net in expected.items():
        check(nets[pad] == net, f"{pad} requires {net!r}, found {nets[pad]!r}")
    for rail, pins in EXCLUSIVE.items():
        actual = {pad for pad, net in nets.items() if net == rail}
        check(actual == set(pins.split()), f"{rail} unexpected pin set {actual}")


def check_population(parts):
    forbidden = {"U10", "U11", "U12", "U13", "R25", "R26", "C10", "C11", "C25", "C26", "C27", "C28", "C30"}
    check(not (parts.keys() & forbidden), f"Unexpected v3.6.2/obsolete parts present: {parts.keys() & forbidden}")
    for code, refs in ORDER_CODES.items():
        for ref in refs.split():
            check(parts[ref]["lcsc"] == code, f"{ref} requires {code}, found {parts[ref]['lcsc']}")
    with (PCB / "BOM_JLCPCB.csv").open(encoding="utf-8-sig") as f:
        expected = [row for row in csv.DictReader(f) if row["Mount Type"] == "SMT"]
    with (PCB / "BOM_SMT_JLCPCB.csv").open(encoding="utf-8-sig") as f:
        check(list(csv.DictReader(f)) == expected, "SMT-only BOM differs from full BOM")


def check_case(audit):
    check(all(audit["brep_valid"].values()), "Invalid solids")
    gaps = audit["interference_20_pairs_mm3"]
    check(len(gaps) == 20 and not any(gaps.values()), "Nominal envelope overlap")
    for half in ("case_bottom", "case_top"):
        check(audit["stl_watertight"][half] and audit["stl_shells"][half] == 1, half)


def check_drills_v363(archive, parts, board):
    def hits(suffix):
        return Counter(drills(archive.read("luckfox_kvm_carrier-" + suffix + ".drl").decode()))

    plated, bare = hits("PTH"), hits("NPTH")
    expected = {False: Counter(), True: Counter()}
    for c in parts.values():
        for p in c["pads"]:
            if p["drill"]:
                w, h = p["slot"] or (p["drill"], p["drill"])
                dims = (h, w) if c["rot"] % 180 else (w, h)
                expected[p["npth"]][p["wx"], p["wy"], *dims] += 1
    vias = re.findall(r'\(via\s+\(at ([\d.]+) ([\d.]+)\)\s+\(size [\d.]+\)\s+\(drill ([\d.]+)\)', board)
    for x, y, d in vias:
        expected[False][float(x), float(y), float(d), float(d)] += 1
    check(bare == expected[True] and bare.total() == NPTH_COUNT_V363,
          f"NPTH mismatch: got {bare.total()}, expected {NPTH_COUNT_V363} ({bare - expected[True]})")
    check(plated == expected[False], f"PTH mismatch {plated - expected[False]}, {expected[False] - plated}")
    slots = Counter((max(w, h), min(w, h)) for _, _, w, h in plated.elements() if w != h)
    check(slots == SLOT_SIZES_V363, f"Slot count or size mismatch {slots} vs {SLOT_SIZES_V363}")
    check(all((x, 53.75, 2.1, 2.1) in plated for x in (53, 67)), "C2345 anchors")
    check(all((x, y, 2.3, 2.3) in plated for x in (34.93, 48.07) for y in (52.82, 58.5)), "C2761534 anchors")
    print(f"{plated.total()} PTH including {slots.total()} slots (SW1 only) and {len(vias)} vias, {bare.total()} NPTH (H3 + 6 USB4110 pegs)")
    return vias


def verify_package_v363(pcb, archive_path):
    parts = {c["ref"]: c for c in json.loads((pcb / "carrier_layout.json").read_text())["components"]}
    board = (pcb / "luckfox_kvm_carrier.kicad_pcb").read_text()
    drc = json.loads((pcb / "kicad_drc.json").read_text())
    check(not drc["unconnected_items"], "Unconnected pads")
    check(all(v["severity"] == "warning" and v["type"] == "lib_footprint_issues" for v in drc["violations"]), "Review DRC findings")
    print(f"KiCad {drc['kicad_version']}, {len(drc['violations'])} library warnings, 0 errors, 0 unconnected")
    with ZipFile(archive_path) as archive:
        check(archive.testzip() is None and len(archive.namelist()) == 14, f"Archive count ({len(archive.namelist())}) or CRC")
        layers = {Path(k).suffix[1:]: k for k in archive.namelist() if not k.endswith(".drl")}
        check(layers.keys() == LAYERS, f"Unexpected layer set: {layers.keys()}")
        vias = check_drills_v363(archive, parts, board)
        check_thermal_vias(vias, archive.read(layers["gtp"]).decode())
        check_copper(archive.read(layers["gtl"]).decode(), parts)
    check_assembly(parts, pcb)
    return parts


def main():
    parts = verify_package_v363(PCB, ARCHIVE)
    check_v363(parts)
    check_population(parts)
    check_case(json.loads((PCB.parent / "enclosure/enclosure_audit.json").read_text()))
    print("v3.6.3 ALL-SMT USB4110 + ZERO-WSON power, population, Gerber & enclosure checks PASSED!")


if __name__ == "__main__":
    main()
