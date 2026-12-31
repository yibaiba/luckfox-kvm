"""v3.6.2 power domains and dedicated breakouts. Top view in mm."""

NETS = ("FUSED_IN", "CC1_REF", "CC2_REF", "CC1_OK", "CC2_OK", "MAIN_EN",
        "MAIN_CT", "MINI_5V", "DFP_REF", "PORT_5V", "PORT_ILIM", "HUB_5V")

# value, order code, footprint, pad span, pad size, courtyard
PASSIVES = {
    "bypass": ("100nF/50V", "C14663"),
    "input": ("4.7uF/16V", "C19666"),
    "timing": ("4.7nF/50V", "C53987"),
    "limit": ("20k", "C4184"),
    "ref": ("100k 0.1%", "C4223546"),
    "off": ("10k", "C25804"),
    "filter": ("4.7R", "C23164"),
}


def land(number, xy, size, net):
    return (str(number), *xy, *size, 0.0, "roundrect", net)


def passive(add, ref, kind, *, at, nets, purpose):
    value, code = PASSIVES[kind]
    pads = [land(i, (x, 0), (0.9, 0.95), net)
            for i, (x, net) in enumerate(zip((-0.8, 0.8), nets, strict=True), 1)]
    add(ref, value, ref[0] + "_0603_1608Metric", *at, pads, (3.0, 1.45), code,
        "SMT", purpose, silk_kind="smd2")


def bulk(add, ref, at, *, rail):
    pads = [land(1, (-1.54, 0), (1.34, 2.39), rail),
            land(2, (1.54, 0), (1.34, 2.39), "GND")]
    add(ref, "T520B107M006ATE070", "CP_EIA-3528-21_Kemet-B", *at, pads,
        (4.8, 3.2), "C156457", "SMT", "100uF 6.3V polymer 70mOhm, pad 1 positive",
        cpl_offset=180, silk_kind="polymer")


def dual_row(nets, *, span, size, pitch, exposed=None):
    count = len(nets) // 2
    pads = []
    for index, net in enumerate(nets):
        left = index < count
        row = index if left else len(nets) - index - 1
        xy = (-span/2 if left else span/2, (row - (count-1)/2)*pitch)
        pads.append(land(index + 1, xy, size, net))
    if exposed:
        pads.append(land(len(nets)+1, (0, 0), exposed, "GND"))
    return pads


def sot6(nets):
    return dual_row(nets, span=2.7, size=(1.1, 0.6), pitch=0.95)


def add_input(add):
    # Rd stays on each CC. Only the active CC with 3 A advertisement passes 1.242 V.
    for channel, x in ((1, 15.6), (2, 20.2)):
        key = f"CC{channel}"
        nets = [key+"_OK", "GND", key+"_PWR", key+"_REF", key+"_REF", "FUSED_IN"]
        add(f"U{9+channel}", "TLV3012AIDBVRG4", "SOT-23-6_DBV", x, 12.5, 0,
            sot6(nets), (4.1, 3.3), "C62505", "SMT", key+" 1.242V comparator",
            cpl_offset=270, silk_kind="power_ic")
        passive(add, f"C{24+channel}", "bypass", at=(x, 9.8, 180),
                nets=("FUSED_IN", "GND"), purpose="Comparator supply bypass")
    pads = [land(1, (-1.3, -0.95), (1.1, 0.6), "CC1_OK"),
            land(2, (-1.3, 0.95), (1.1, 0.6), "CC2_OK"),
            land(3, (1.3, 0), (1.1, 0.6), "MAIN_EN")]
    add("D3", "BAT54C", "SOT-23_BAT54C", 15.55, 7.0, 0, pads, (4.0, 3.3),
        "C2135", "SMT", "Common cathode CC detect OR", cpl_offset=180, silk_kind="power_ic")
    passive(add, "R25", "off", at=(20.3, 7.95, 0), nets=("MAIN_EN", "GND"),
            purpose="Default main switch off")
    nets = ["FUSED_IN", "FUSED_IN", "MAIN_EN", "FUSED_IN",
            "GND", "MAIN_CT", "VBUS_5V", "VBUS_5V"]
    pads = dual_row(nets, span=1.9, size=(0.52, 0.25), pitch=0.5, exposed=(0.9, 1.6))
    add("U12", "TPS22975DSGR", "WSON-8_DSG_EP", 22, 3.5, 0, pads,
        (2.8, 2.5), "C524777", "SMT", "Main 5V slew control", silk_kind="power_ic")
    passive(add, "C1", "input", at=(19.6, 6.0, 0), nets=("FUSED_IN", "GND"),
            purpose="Unswitched input")
    passive(add, "C2", "timing", at=(25.4, 4.45, 0), nets=("MAIN_CT", "GND"),
            purpose="TPS22975 slew rate")
    bulk(add, "C27", (25.35, 7.45, 0), rail="VBUS_5V")
    bulk(add, "C28", (25.35, 10.95, 0), rail="VBUS_5V")


def add_mini_source(add):
    # CHG low, EN high. U1.1 stays isolated. VBUS leaves only through J_HOST.
    nets = ["VBUS_5V", "VBUS_5V", "GND", "VBUS_5V", "", "", "", "DFP_REF",
            "CC1_HOST", "GND", "CC2_HOST", "MINI_5V"]
    pads = dual_row(nets, span=1.9, size=(0.5, 0.25), pitch=0.5, exposed=(1, 2.65))
    add("U13", "TPS25821DSSR", "WSON-12_DSS_EP", 33.2, 12.35, 0, pads,
        (2.8, 3.6), "C2861545", "SMT", "USB-C source for Mini B only, USB2 default current", cpl_offset=270,
        silk_kind="power_ic")
    passive(add, "R26", "ref", at=(34.0, 15.55, 180), nets=("DFP_REF", "GND"),
            purpose="TPS25821 REF precision resistor")
    passive(add, "C29", "input", at=(32.55, 9.35, 0), nets=("VBUS_5V", "GND"),
            purpose="Mini supply input")
    passive(add, "C30", "bypass", at=(39.2, 10.5, 0), nets=("MINI_5V", "GND"),
            purpose="Mini supply output")


def add_ports(add):
    nets = ["VBUS_5V", "GND", "VBUS_5V", "", "PORT_ILIM", "PORT_5V"]
    add("U14", "TPS2553DBVR", "SOT-23-6_DBV", 66.7, 59.8, 180, sot6(nets),
        (4.1, 3.3), "C55266", "SMT", "Grouped USB-A protection, 1.295A typical",
        cpl_offset=180, silk_kind="power_ic")
    passive(add, "R27", "limit", at=(66.7, 63.45, 0), nets=("PORT_ILIM", "GND"),
            purpose="USB-A group current limit")
    passive(add, "C31", "bypass", at=(62.85, 59.45, 180), nets=("VBUS_5V", "GND"),
            purpose="USB-A switch input")
    bulk(add, "C14", (52.35, 59.7, 0), rail="PORT_5V")
    bulk(add, "C16", (52.35, 63.05, 0), rail="PORT_5V")


def add_hub(add):
    for ref, net, y in (("C9", "HUB_1V8", 21.6), ("C8", "HUB_3V3", 24.1)):
        passive(add, ref, "input", at=(44.95, y, 0), nets=(net, "GND"),
                purpose="SL2.1A regulator bulk bypass")
    for ref, net, y in (("C32", "HUB_1V8", 21.9), ("C33", "HUB_3V3", 23.65)):
        passive(add, ref, "bypass", at=(41.9, y, 0), nets=(net, "GND"),
                purpose="SL2.1A local HF bypass")
    passive(add, "C7", "input", at=(41.9, 26.35, 0), nets=("HUB_5V", "GND"),
            purpose="SL2.1A filtered input")
    passive(add, "R24", "filter", at=(41.9, 28.15, 180), nets=("VBUS_5V", "HUB_5V"),
            purpose="SL2.1A pin 11 supply only")


def route_input(track, via):
    track("FUSED_IN", 0, 0.75, [(18.7, 3.35), (20.2, 3.1)])
    for y in (2.75, 3.25):
        track("FUSED_IN", 0, 0.3, [(20.2, 3.1), (20.55, y), (21.05, y)])
        track("VBUS_5V", 0, 0.3, [(22.95, y), (23.5, y)])
    track("VBUS_5V", 0, 0.48, [(23.5, 3.25), (23.5, 2.4), (24.5, 2.4)])
    for x in (23.5, 24.5):
        via("VBUS_5V", x, 2.4, 0.7, 0.35)
    track("FUSED_IN", 0, 0.4, [(18.7, 3.35), (18.7, 6.0), (18.8, 6.0)])
    track("MAIN_CT", 0, 0.18, [(22.95, 3.75), (23.6, 3.75), (24.3, 4.45), (24.6, 4.45)])
    track("MAIN_EN", 0, 0.16, [(21.05, 3.75), (20.35, 3.75), (19.8, 4.3), (19.8, 5.05)])
    for x, channel in ((16.95, 1), (21.55, 2)):
        track(f"CC{channel}_REF", 0, 0.25, [(x, 12.5), (x, 13.45)])


def route_mini(track, via, tips):
    # CHG and ground join the exposed pad, with the via outside its paste.
    track("GND", 0, 0.23, [(32.25, 12.1), (34.15, 12.1)])
    track("GND", 0, 0.46, [(33.2, 12.1), (33.2, 14.35)])
    via("GND", 33.2, 14.35, 0.6, 0.3)
    for y in (11.1, 11.6, 12.6):
        track("VBUS_5V", 0, 0.25, [(32.25, y), (31.5, y)])
    track("VBUS_5V", 0, 0.45, [(31.5, 11.1), (31.5, 12.6)])
    via("VBUS_5V", 31.5, 11.1, 0.6, 0.3)
    track("MINI_5V", 0, 0.25, [(34.15, 11.1), (34.55, 11.1)])
    tips["U13", "12"] = (34.55, 11.1)
    track("CC2_HOST", 0, 0.16, [(34.25, 7.63), (35.04, 8.42), (35.04, 11.56), (35, 11.6)])
    for number, y in (("8", 13.1), ("9", 12.6), ("11", 11.6)):
        track("DFP_REF" if number == "8" else "CC1_HOST" if number == "9" else "CC2_HOST",
              0, 0.16, [(34.15, y), (35, y)])
        tips["U13", number] = (35, y)
    track("MINI_5V", 0, 0.3, [(33.6, 6.38), (33.6, 5.86), (33.94, 5.52), (33.94, 4.05), (38.06, 4.05), (38.06, 5.52), (38.4, 5.86), (38.4, 6.38)])
    track("MINI_5V", 0, 0.42, [(38.4, 6.38), (38.4, 10.5)])
    track("MINI_5V", 0, 0.42, [(33.6, 6.38), (33.6, 7.8), (34.55, 8.75), (34.55, 11.1)])


def route_ports(track, via):
    track("VBUS_5V", 0, 0.35, [(68.05, 58.85), (69.05, 58.85), (69.05, 60.75), (68.05, 60.75)])
    via("VBUS_5V", 69.05, 58.85, 0.7, 0.35)
    track("PORT_5V", 0, 0.55, [(65.35, 60.75), (64.25, 60.75)])
    via("PORT_5V", 64.25, 60.75, 0.75, 0.4)
    track("PORT_5V", 1, 0.8, [(64.25, 60.75), (63, 59.5), (52.71, 59.5), (50.81, 61.4),
                              (41.71, 61.4), (38, 57.69), (38, 55.79), (38, 53.17)])
    track("PORT_5V", 1, 0.6, [(63.5, 56.46), (63.5, 59), (63, 59.5)])
    track("PORT_5V", 0, 0.7, [(50.81, 59.7), (50.81, 63.05)])
    via("PORT_5V", 50.81, 61.4, 0.7, 0.35)
