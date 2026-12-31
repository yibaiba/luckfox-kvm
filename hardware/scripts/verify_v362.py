"""Check v3.6.2 exports against the intended electrical and assembly changes."""

import csv
import json
from pathlib import Path

from verify_v361 import check, verify_package

PCB = Path(__file__).resolve().parents[1] / "v3.6.2" / "pcb"
ARCHIVE = PCB / "luckfox_kvm_carrier_v362_4L_ENIG_PROTO_Gerber.zip"

# Numeric pin order, including the grounded exposed pads. "-" is physically open.
PINOUTS = {
    "F1": "VBUS_EXT FUSED_IN",
    "R1": "CC1_PWR GND",
    "R2": "CC2_PWR GND",
    "U10": "CC1_OK GND CC1_PWR CC1_REF CC1_REF FUSED_IN",
    "U11": "CC2_OK GND CC2_PWR CC2_REF CC2_REF FUSED_IN",
    "D3": "CC1_OK CC2_OK MAIN_EN",
    "U12": "FUSED_IN FUSED_IN MAIN_EN FUSED_IN GND MAIN_CT VBUS_5V VBUS_5V GND",
    "U13": "VBUS_5V VBUS_5V GND VBUS_5V - - - DFP_REF CC1_HOST GND CC2_HOST MINI_5V GND",
    "U14": "VBUS_5V GND VBUS_5V - PORT_ILIM PORT_5V",
    "U4": ("USB_P4_DM USB_P4_DP USB_P3_DM USB_P3_DP USB_P2_DM USB_P2_DP USB_P1_DM USB_P1_DP "
           "USB_H_DM USB_H_DP HUB_5V GND HUB_3V3 HUB_1V8 XOUT_12M XIN_12M"),
    "R23": "SW2_BTN RECOVERY_1V8",
    "R24": "VBUS_5V HUB_5V",
    "R25": "MAIN_EN GND",
    "R26": "DFP_REF GND",
    "R27": "PORT_ILIM GND",
}
CAP_RAILS = {
    "FUSED_IN": "C1 C25 C26", "MAIN_CT": "C2", "VBUS_5V": "C27 C28 C29 C31",
    "MINI_5V": "C30", "PORT_5V": "C14 C16", "HUB_5V": "C7",
    "HUB_3V3": "C8 C33", "HUB_1V8": "C9 C32",
}
EXCLUSIVE = {
    "VBUS_EXT": "J1.2 J1.5 F1.1",
    "MINI_5V": "U13.12 J_HOST.A4B9 J_HOST.B4A9 C30.1",
    "PORT_5V": "U14.6 J_CAP.1 J_EXT1.1 J_EXT1.5 C14.1 C16.1",
    "HUB_5V": "R24.2 U4.11 C7.1",
}
ORDER_CODES = {
    "C62505": "U10 U11", "C2135": "D3", "C524777": "U12", "C2861545": "U13",
    "C55266": "U14", "C22775": "R23", "C23164": "R24", "C25804": "R25",
    "C4223546": "R26", "C4184": "R27", "C53987": "C2", "C19666": "C1 C7 C8 C9 C29",
    "C156457": "C14 C16 C27 C28", "C14663": "C25 C26 C30 C31 C32 C33",
}


def check_power(parts):
    nets = {f"{ref}.{pad['num']}": pad["net"] for ref, c in parts.items() for pad in c["pads"]}
    expected = {"U1.1": "", "J_HOST.A5": "CC1_HOST", "J_HOST.B5": "CC2_HOST",
                "J_HID.A4B9": "VBUS_HID", "J_HID.B4A9": "VBUS_HID"}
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
    check(not parts.keys() & {"R13", "R14", "C10", "C11"}, "Obsolete components restored")
    for code, refs in ORDER_CODES.items():
        for ref in refs.split():
            check(parts[ref]["lcsc"] == code, f"{ref} requires {code}")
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


def main():
    parts = verify_package(PCB, ARCHIVE)
    check_power(parts)
    check_population(parts)
    check_case(json.loads((PCB.parent / "enclosure/enclosure_audit.json").read_text()))
    print("v3.6.2 power domains, population and enclosure report checked")


if __name__ == "__main__":
    main()
