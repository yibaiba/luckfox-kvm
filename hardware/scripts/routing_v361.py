"""Fixed USB2 routes in PCB millimetres, with paired layer transitions."""
TOP, BOTTOM = 0, 1
WIDTH = 0.19
VIA = (0.60, 0.30)

# U4 pin, connector pin, B.Cu path including breakout via. The inner
# power-plane boundary stays west of these paths from Y=32.8 onward.
DOWNSTREAM = {
    "USB_P3_DM": ("3", "2", [
        (31.85,22.095), (31.25,22.095), (30.55,22.795), (30.55,30.25),
        (33,32.7), (33,48.55), (35.10,50.65), (38.20,50.65),
        (39.06,51.51), (39.06,54.35)]),
    "USB_P3_DP": ("4", "3", [
        (32.45,23.365), (31.47,23.365), (30.93,23.905), (30.93,30.09),
        (33.38,32.54), (33.38,48.39), (35.26,50.27), (38.36,50.27),
        (39.44,51.35), (39.44,53.90), (39.83,54.29), (41,54.29)]),
    "USB_P2_DM": ("5", "6", [
        (31.6,24.635), (31.6,29.6), (37,35), (37,40),
        (40.5,43.5)]),
    "USB_P2_DP": ("6", "7", [
        (32.45,25.905), (31.98,26.375), (31.98,29.44), (37.38,34.84),
        (37.38,39.84), (40.88,43.34), (40.88,51.55)]),
    "USB_P1_DM": ("7", "2", [
        (32.58,27.175), (33.2,27.925), (33.2,28.5), (44.88,40.18),
        (44.88,43.64), (52.14,50.90), (56,50.90), (61,55.90)]),
    "USB_P1_DP": ("8", "3", [
        (32.58,28.445), (32.58,28.96), (44.5,40.88),
        (44.5,43.8), (51.98,51.28), (55.84,51.28), (59,54.44)]),
}

WIFI = {
    "USB_P4_DM": ("1", "12", [(35.5,19.555), (35.5,27.54), (38.22,30.26),
                             (40,30.26), (41.33,31.59)]),
    "USB_P4_DP": ("2", "13", [(35.12,20.825), (35.12,27.7), (37.83,30.41)]),
}

# Bridge reversible pins on opposite sides of the contact row. Keep the
# crossover on B.Cu local to the receptacle, both trunks on F.Cu.
HOST = {
    "USB_H_DM": ("A7","B7","9", [(35.75,5.28), (36.75,5.28)],
                 [(35.75,5.28), (35.65,5.38), (35.65,8.85)],
                 [(36.1,9.2), (36.1,26.90), (37.645,28.445)]),
    "USB_H_DP": ("A6","B6","10", [(36.25,7.52), (35.25,7.52)],
                 [(36.25,7.52), (36.55,7.82), (36.55,8.85)],
                 [(36.48,8.92), (36.48,26.74), (36.915,27.175)]),
}


def route_high_speed(commit_poly, commit_via, pads):
    def pin(ref, number, name):
        pad = pads[ref, number]
        if pad["net"] != name:
            raise ValueError(f"{ref}.{number} must be {name}")
        return (pad["wx"], pad["wy"])

    for net, (hub, end, path) in DOWNSTREAM.items():
        ref = "J_CAP" if net.startswith("USB_P1") else "J_EXT1"
        commit_poly(net, TOP, WIDTH, [pin("U4", hub, net), path[0]])
        commit_via(net, *path[0], *VIA)
        commit_poly(net, BOTTOM, WIDTH, [*path, pin(ref, end, net)])

    for net, (hub, end, path) in WIFI.items():
        commit_poly(net, TOP, WIDTH, [pin("U4", hub, net), *path, pin("U7", end, net)])

    for net, (a, b, hub, bridge, crossover, trunk) in HOST.items():
        commit_poly(net, TOP, WIDTH, [pin("J_HOST", a, net), *bridge, pin("J_HOST", b, net)])
        commit_via(net, *crossover[0], *VIA)
        commit_via(net, *crossover[-1], *VIA)
        commit_poly(net, BOTTOM, WIDTH, crossover)
        commit_poly(net, TOP, WIDTH, [crossover[-1], *trunk, pin("U4", hub, net)])
