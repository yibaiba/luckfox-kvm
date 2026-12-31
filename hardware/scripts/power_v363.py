"""v3.6.3 practical zero-WSON power domains & SL2.1A hub decoupling. Top view in mm.

Design goals:
- Works with ANY 5V/2A+ charger OR PC USB 3.0 / Type-C port (C-to-C AND A-to-C cables!).
- ZERO pinless QFN/WSON packages (100% hotplate + knife-tip soldering iron friendly!).
- D1 (B5819W SOD-123 Basic) isolates Mini B U1.1 against ADB-to-carrier backfeed.
- U14 (TPS2553DBVR SOT-23-6) provides soft-start + 1.295A grouped current limiting + 200uF
  low-ESR polymer storage for J_CAP + J_EXT1 so USB hot-plug never browns out Mini B.
- U4 (SL2.1A) follows CoreChips Figure 18: no C10/C11 load caps, R24 4.7R + C7 4.7uF on pin 11,
  and 4.7uF + 100nF local decoupling on pins 13 (HUB_3V3) & 14 (HUB_1V8).
"""

NETS = ("MINI_5V", "PORT_5V", "PORT_ILIM", "HUB_5V")

PASSIVES = {
    "bypass": ("100nF/50V", "C14663"),
    "input": ("4.7uF/16V", "C19666"),
    "bulk10": ("10uF/25V", "C15850"),
    "limit": ("20k", "C4184"),
    "filter": ("4.7R", "C23164"),
}


def land(number, xy, size, net):
    return (str(number), *xy, *size, 0.0, "roundrect", net)


def passive(add, ref, kind, *, at, nets, purpose):
    value, code = PASSIVES[kind]
    fp = "C_0805_2012Metric" if kind == "bulk10" else ref[0] + "_0603_1608Metric"
    span, pw, ph, cy = (2.0, 1.1, 1.3, (3.6, 1.9)) if kind == "bulk10" else (1.6, 0.9, 0.95, (3.0, 1.45))
    pads = [
        land(1, (-span / 2, 0), (pw, ph), nets[0]),
        land(2, (+span / 2, 0), (pw, ph), nets[1]),
    ]
    add(ref, value, fp, *at, pads, cy, code, "SMT", purpose, silk_kind="smd2")


def bulk_polymer(add, ref, at, *, rail):
    pads = [
        land(1, (-1.54, 0), (1.34, 2.39), rail),
        land(2, (+1.54, 0), (1.34, 2.39), "GND"),
    ]
    add(
        ref,
        "T520B107M006ATE070",
        "CP_EIA-3528-21_Kemet-B",
        *at,
        pads,
        (4.8, 3.2),
        "C156457",
        "SMT",
        "100uF 6.3V low-ESR polymer 70mOhm (Pin1=+ Left)",
        cpl_offset=180,
        silk_kind="polymer",
    )


def sot6(nets):
    pads = []
    for index, net in enumerate(nets):
        left = index < 3
        row = index if left else 5 - index
        xy = (-1.35 if left else +1.35, (row - 1) * 0.95)
        pads.append(land(index + 1, xy, (1.1, 0.6), net))
    return pads


def add_input(add):
    # Low-inrush VBUS_5V input decoupling after F1 + D1 B5819W anti-backfeed diode to Mini B U1.1
    passive(add, "C1", "bulk10", at=(23.8, 4.0, 0), nets=("VBUS_5V", "GND"),
            purpose="Main 5V input bulk cap right after F1")
    passive(add, "C2", "bypass", at=(23.8, 7.0, 0), nets=("VBUS_5V", "GND"),
            purpose="Main 5V HF bypass cap")
    # D1: B5819W (LCSC C8598 Basic, SOD-123, 1A/40V Schottky)
    # Pin 1 = Cathode (Left -X) -> MINI_5V (U1.1); Pin 2 = Anode (Right +X) -> VBUS_5V!
    add(
        "D1",
        "B5819W",
        "D_SOD-123",
        17.2,
        7.6,
        0,
        [
            land(1, (-1.65, 0), (1.20, 1.10), "MINI_5V"),
            land(2, (+1.65, 0), (1.20, 1.10), "VBUS_5V"),
        ],
        (5.2, 2.2),
        "C8598",
        "SMT",
        "Anti-Backfeed Schottky VBUS_5V(A)->MINI_5V(K, U1.1) prevents ADB-to-carrier backfeed (JLCPCB Basic)",
        silk_kind="diode_l",
    )
    passive(add, "C29", "bulk10", at=(17.2, 11.0, 0), nets=("MINI_5V", "GND"),
            purpose="Luckfox Mini B local 5V bulk decoupling after D1")


def add_ports(add):
    # U14: TI TPS2553DBVR (SOT-23-6, C55266) — exposed gull-wing leads, hotplate & knife-tip friendly!
    nets = ["VBUS_5V", "GND", "VBUS_5V", "", "PORT_ILIM", "PORT_5V"]
    add(
        "U14",
        "TPS2553DBVR",
        "SOT-23-6_DBV",
        66.7,
        59.8,
        180,
        sot6(nets),
        (4.1, 3.3),
        "C55266",
        "SMT",
        "Grouped USB-A soft-start & current-limit switch (1.295A typ, SOT-23-6)",
        cpl_offset=180,
        silk_kind="power_ic",
    )
    passive(add, "R27", "limit", at=(66.7, 63.45, 0), nets=("PORT_ILIM", "GND"),
            purpose="TPS2553 USB-A group current limit 20k -> 1.295A typ")
    passive(add, "C31", "bypass", at=(62.85, 59.45, 180), nets=("VBUS_5V", "GND"),
            purpose="TPS2553 input bypass cap 100nF")
    bulk_polymer(add, "C14", (52.35, 59.7, 0), rail="PORT_5V")
    bulk_polymer(add, "C16", (52.35, 63.05, 0), rail="PORT_5V")


def add_hub(add):
    # CoreChips SL2.1A Figure 18: 4.7uF + 100nF on pins 13/14, 4.7R + 4.7uF on pin 11, NO C10/C11!
    for ref, net, y in (("C9", "HUB_1V8", 21.6), ("C8", "HUB_3V3", 24.1)):
        passive(add, ref, "input", at=(44.95, y, 0), nets=(net, "GND"),
                purpose="SL2.1A regulator bulk bypass 4.7uF")
    for ref, net, y in (("C32", "HUB_1V8", 21.9), ("C33", "HUB_3V3", 23.65)):
        passive(add, ref, "bypass", at=(41.9, y, 0), nets=(net, "GND"),
                purpose="SL2.1A local HF bypass 100nF")
    passive(add, "C7", "input", at=(41.9, 26.35, 0), nets=("HUB_5V", "GND"),
            purpose="SL2.1A pin 11 filtered supply cap 4.7uF")
    passive(add, "R24", "filter", at=(41.9, 28.15, 180), nets=("VBUS_5V", "HUB_5V"),
            purpose="SL2.1A pin 11 supply filter resistor 4.7R")


def route_input(track, via):
    # F1.2 (19.3, 3.5) -> In2.Cu VBUS_5V power plane (dual heavy vias!)
    for dx, dy in ((+1.25, -0.5), (+1.25, +0.5)):
        track("VBUS_5V", 0, 0.75, [(19.3, 3.5), (19.3 + dx, 3.5 + dy)])
        via("VBUS_5V", 19.3 + dx, 3.5 + dy, 0.75, 0.40)
    # D1.2 Anode (18.85, 7.6) -> In2.Cu VBUS_5V plane via
    track("VBUS_5V", 0, 0.55, [(18.85, 7.6), (20.15, 7.6)])
    via("VBUS_5V", 20.15, 7.6, 0.70, 0.35)
    # D1.1 Cathode (15.55, 7.6) -> MINI_5V direct wide 0.50mm trace to U1.1 (11.60, 2.39) & C29.1 (16.20, 11.0)!
    track("MINI_5V", 0, 0.50, [(15.55, 7.6), (13.10, 7.6), (13.10, 3.89), (11.60, 2.39)])
    track("MINI_5V", 0, 0.45, [(15.55, 7.6), (15.55, 10.35), (16.20, 11.0)])


def route_ports(track, via):
    # Exact proven TPS2553 + PORT_5V bus from v3.6.2 (0 DRC!)
    track("VBUS_5V", 0, 0.35, [(68.05, 58.85), (69.05, 58.85), (69.05, 60.75), (68.05, 60.75)])
    via("VBUS_5V", 69.05, 58.85, 0.7, 0.35)
    track("PORT_5V", 0, 0.55, [(65.35, 60.75), (64.25, 60.75)])
    via("PORT_5V", 64.25, 60.75, 0.75, 0.4)
    track("PORT_5V", 1, 0.8, [
        (64.25, 60.75), (63.0, 59.5), (52.71, 59.5), (50.81, 61.4),
        (41.71, 61.4), (38.0, 57.69), (38.0, 55.79), (38.0, 53.17),
    ])
    track("PORT_5V", 1, 0.6, [(63.5, 56.46), (63.5, 59.0), (63.0, 59.5)])
    track("PORT_5V", 0, 0.7, [(50.81, 59.7), (50.81, 63.05)])
    via("PORT_5V", 50.81, 61.4, 0.7, 0.35)
