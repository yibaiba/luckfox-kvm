"""Read back the actual KiCad X2 and metric G85 exports for the v3.6.1 prototype."""

import csv
import json
import math
import re
from collections import Counter
from pathlib import Path
from zipfile import ZipFile

PCB = Path(__file__).resolve().parents[1] / "v3.6.1" / "pcb"
ARCHIVE = PCB / "luckfox_kvm_carrier_v361_4L_ENIG_PROTO_Gerber.zip"
LAYERS = {"gtl", "g1", "g2", "gbl", "gts", "gbs", "gtp", "gbp", "gto", "gbo", "gm1", "gbrjob"}
SLOT_SIZES = {(1.2, 0.5): 4, (1.7, 0.6): 4, (1.4, 0.6): 4, (1.6, 0.8): 2}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def drills(text):
    check("METRIC" in text, "Expected metric drill file")
    tools = dict(re.findall(r"^(T\d+)C([\d.]+)", text, re.M))
    tool = None
    for line in text.splitlines():
        if line in tools:
            tool = float(tools[line])
        if not line.startswith("X"):
            continue
        coords = re.fullmatch(r"X([\d.]+)Y-([\d.]+)(?:G85X([\d.]+)Y-([\d.]+))?", line)
        check(coords and tool, f"Unexpected drill command {line}")
        x, y, end_x, end_y = coords.groups()
        x1, y1, x2, y2 = map(float, (x, y, end_x or x, end_y or y))
        yield tuple(round(v, 3) for v in (
            (x1+x2)/2, (y1+y2)/2, tool + abs(x1-x2), tool + abs(y1-y2)
        ))


def check_drills(archive, parts, board):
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
    check(bare == expected[True] and bare.total() == 5, "NPTH mismatch")
    check(plated == expected[False], f"PTH mismatch {plated - expected[False]}, {expected[False] - plated}")
    slots = Counter((max(w,h), min(w,h)) for _, _, w, h in plated.elements() if w != h)
    check(slots == SLOT_SIZES, f"Slot count or size mismatch {slots}")
    check(all((x, 53.75, 2.1, 2.1) in plated for x in (53, 67)), "C2345 anchors")
    check(all((x, y, 2.3, 2.3) in plated for x in (34.93, 48.07) for y in (52.82, 58.5)), "C2761534 anchors")
    print(f"{plated.total()} PTH including {slots.total()} slots and {len(vias)} vias, {bare.total()} NPTH")
    return vias


def check_thermal_vias(vias, paste):
    # KiCad X2 uses six decimals. D aperture number can change on regeneration.
    flash = re.search(r'D(\d+)\*\s+X29000000Y-51430000D03\*', paste)
    check(flash, "Missing U8 tab paste flash")
    aperture = re.search(r'%ADD' + flash[1] + r'RoundRect,([^*]+)', paste)
    check(aperture, "U8 paste aperture changed")
    radius, *points = map(float, aperture[1].split("X"))
    half_x = radius + max(map(abs, points[:8:2]))
    half_y = radius + max(map(abs, points[1:8:2]))
    holes = {(float(x), float(y)): float(d) for x, y, d in vias}
    for x in (27.8, 29, 30.2):
        for y in (49.6, 53.3):
            check(holes.get((x, y)) == 0.3, f"Missing U8 thermal via {x}, {y}")
    for (x, y), d in holes.items():
        gap = math.hypot(max(0, abs(x-29)-half_x), max(0, abs(y-51.43)-half_y)) - d/2
        check(gap > 0, f"Via in U8 paste aperture {x}, {y}")


def check_copper(top, parts):
    expected = {(c["ref"], p["num"]): p for c in parts.values() for p in c["pads"] if not p["npth"]}
    remaining = expected.copy()
    key, net = None, ""
    for line in top.splitlines():
        if line.startswith("%TO.P,"):
            key = tuple(line[6:-2].split(",")[:2])
        elif line.startswith("%TO.N,"):
            net = line[6:-2]
        elif line.startswith("%TD"):
            key, net = None, ""
        elif key and line.endswith("D03*"):
            pad = remaining.pop(key)
            x, y = map(int, re.findall(r"-?\d+", line)[:2])
            check((x/1e6, -y/1e6) == (pad["wx"], pad["wy"]), f"Pad shifted {key}")
            check(net == (pad["net"] or "N/C"), f"Wrong net {key} {net}")
    check(not remaining, f"Missing pads {remaining.keys()}")
    print(f"{len(expected)} copper pads, all net attributes matched")


def check_assembly(parts, pcb=PCB):
    with (pcb / "BOM_JLCPCB.csv").open(encoding="utf-8-sig") as f:
        bom = list(csv.DictReader(f))
    with (pcb / "CPL_JLCPCB.csv").open(encoding="utf-8-sig") as f:
        cpl = list(csv.DictReader(f))
    refs = []
    for row in bom:
        names = row["Designator"].split(",")
        check(len(names) == int(row["Quantity"]), f"BOM quantity {names}")
        for name in names:
            check(parts[name]["lcsc"] == row["LCSC Part #"], f"BOM part {name}")
        refs.extend(names)
    check(Counter(refs) == Counter(k for k,v in parts.items() if v["mount"] in ("THT","SMT")), "BOM references")
    smt = {k:v for k,v in parts.items() if v["mount"] == "SMT"}
    for row in cpl:
        part = smt.pop(row["Designator"])
        expected = (part["x"], round(65-part["y"], 2), part["cpl_rot"], "Top")
        actual = (float(row["Mid X"][:-2]), float(row["Mid Y"][:-2]), int(row["Rotation"]), row["Layer"])
        check(expected == actual, f"CPL placement {part['ref']}")
    check(not smt, f"Missing placements {smt.keys()}")
    print(f"{len(bom)} BOM rows, {len(cpl)} top placements")


def verify_package(pcb, archive_path):
    parts = {c["ref"]: c for c in json.loads((pcb / "carrier_layout.json").read_text())["components"]}
    board = (pcb / "luckfox_kvm_carrier.kicad_pcb").read_text()
    drc = json.loads((pcb / "kicad_drc.json").read_text())
    check(not drc["unconnected_items"], "Unconnected pads")
    check(all(v["severity"] == "warning" and v["type"] == "lib_footprint_issues" for v in drc["violations"]), "Review DRC findings")
    print(f"KiCad {drc['kicad_version']}, {len(drc['violations'])} library warnings")
    with ZipFile(archive_path) as archive:
        check(archive.testzip() is None and len(archive.namelist()) == 14, "Archive count or CRC")
        layers = {Path(k).suffix[1:]: k for k in archive.namelist() if not k.endswith(".drl")}
        check(layers.keys() == LAYERS, "Unexpected layer set")
        vias = check_drills(archive, parts, board)
        check_thermal_vias(vias, archive.read(layers["gtp"]).decode())
        check_copper(archive.read(layers["gtl"]).decode(), parts)
    check_assembly(parts, pcb)
    return parts


def main():
    verify_package(PCB, ARCHIVE)


if __name__ == "__main__":
    main()
