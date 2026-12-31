"""Fixed USB 2.0 HS differential routes for v3.6.3 (GCT USB4110-GF-A at J_HOST=(37.30, 3.80, rot=90))."""
TOP, BOTTOM = 0, 1
WIDTH = 0.19
VIA = (0.60, 0.30)

# Proven paired B.Cu downstream routes (U4 -> J_CAP & J_EXT1) over unbroken L3 VBUS_5V plane
DOWNSTREAM = {
    "USB_P3_DM": ("3", "2", [
        (31.85, 22.095), (31.25, 22.095), (30.55, 22.795), (30.55, 30.25),
        (33.0, 32.7), (33.0, 48.55), (35.10, 50.65), (38.20, 50.65),
        (39.06, 51.51), (39.06, 54.35),
    ]),
    "USB_P3_DP": ("4", "3", [
        (32.45, 23.365), (31.47, 23.365), (30.93, 23.905), (30.93, 30.09),
        (33.38, 32.54), (33.38, 48.39), (35.26, 50.27), (38.36, 50.27),
        (39.44, 51.35), (39.44, 53.90), (39.83, 54.29), (41.0, 54.29),
    ]),
    "USB_P2_DM": ("5", "6", [
        (31.6, 24.635), (31.6, 29.6), (37.0, 35.0), (37.0, 40.0),
        (40.5, 43.5),
    ]),
    "USB_P2_DP": ("6", "7", [
        (32.45, 25.905), (31.98, 26.375), (31.98, 29.44), (37.38, 34.84),
        (37.38, 39.84), (40.88, 43.34), (40.88, 51.55),
    ]),
    "USB_P1_DM": ("7", "2", [
        (32.58, 27.175), (33.2, 27.925), (33.2, 28.5), (44.88, 40.18),
        (44.88, 43.64), (52.14, 50.90), (56.0, 50.90), (61.0, 55.90),
    ]),
    "USB_P1_DP": ("8", "3", [
        (32.58, 28.445), (32.58, 28.96), (44.5, 40.88),
        (44.5, 43.8), (51.98, 51.28), (55.84, 51.28), (59.0, 54.44),
    ]),
}

# Pure F.Cu zero-via differential route to onboard U7 (BL-M8821CU1 Wi-Fi 5 + BT 4.2)
WIFI = {
    "USB_P4_DM": ("1", "12", [
        (35.5, 19.555), (35.5, 27.54), (38.22, 30.26), (40.0, 30.26), (41.33, 31.59),
    ]),
    "USB_P4_DP": ("2", "13", [
        (35.12, 20.825), (35.12, 27.7), (37.83, 30.41),
    ]),
}

# GCT USB4110-GF-A at J_HOST=(37.30, 3.80, rot=90):
#   B6 (DP) = (36.55, 7.355), A7 (DM) = (37.05, 7.355), A6 (DP) = (37.55, 7.355), B7 (DM) = (38.05, 7.355)
#   NP1/NP2 (Ø0.65) = (34.41, 6.28) and (40.19, 6.28) — well clear!
# Zero-crossing matched 90-ohm F.Cu trunks (DM on WEST X=36.55 -> U4.9 Y=28.445; DP on EAST X=36.93 -> U4.10 Y=27.175)!
HOST = {
    "USB_H_DM": (
        "A7", "B7", "9",
        [(37.05, 6.20), (38.05, 6.20)],
        [(37.05, 6.20), (36.55, 6.70), (36.55, 9.80)],
        [(36.55, 9.80), (36.55, 27.30), (37.695, 28.445)],
    ),
    "USB_H_DP": (
        "A6", "B6", "10",
        [(37.55, 8.50), (36.55, 8.50)],
        [],
        [(37.55, 8.50), (37.55, 10.40), (36.93, 11.02), (36.93, 26.80), (37.305, 27.175)],
    ),
}


def route_high_speed(commit_poly, commit_via, pads):
    def pin(ref, number, name):
        pad = pads[ref, number]
        if pad["net"] != name:
            raise ValueError(f"{ref}.{number} must be {name}, got {pad['net']}")
        return (pad["wx"], pad["wy"])

    for net, (hub, end, path) in DOWNSTREAM.items():
        ref = "J_CAP" if net.startswith("USB_P1") else "J_EXT1"
        commit_poly(net, TOP, WIDTH, [pin("U4", hub, net), path[0]])
        commit_via(net, *path[0], *VIA)
        commit_poly(net, BOTTOM, WIDTH, [*path, pin(ref, end, net)])

    for net, (hub, end, path) in WIFI.items():
        commit_poly(net, TOP, WIDTH, [pin("U4", hub, net), *path, pin("U7", end, net)])

    # USB_H_DM: bridge on North (Y=6.20) -> B.Cu crossover -> WEST F.Cu trunk (X=36.55) to U4.9 (Y=28.445)
    a, b, hub, bridge, crossover, trunk = HOST["USB_H_DM"]
    commit_poly("USB_H_DM", TOP, WIDTH, [pin("J_HOST", a, "USB_H_DM"), bridge[0], bridge[1], pin("J_HOST", b, "USB_H_DM")])
    commit_via("USB_H_DM", *crossover[0], *VIA)
    commit_via("USB_H_DM", *crossover[-1], *VIA)
    commit_poly("USB_H_DM", BOTTOM, WIDTH, crossover)
    commit_poly("USB_H_DM", TOP, WIDTH, [*trunk, pin("U4", hub, "USB_H_DM")])

    # USB_H_DP: bridge on South (Y=8.50) -> EAST F.Cu trunk (X=36.93, exact 0.19mm pair gap!) to U4.10 (Y=27.175)
    a, b, hub, bridge, _crossover, trunk = HOST["USB_H_DP"]
    commit_poly("USB_H_DP", TOP, WIDTH, [pin("J_HOST", a, "USB_H_DP"), bridge[0], bridge[1], pin("J_HOST", b, "USB_H_DP")])
    commit_poly("USB_H_DP", TOP, WIDTH, [*trunk, pin("U4", hub, "USB_H_DP")])
