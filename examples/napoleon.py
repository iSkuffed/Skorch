#!/usr/bin/env python3
"""Animates "Napoleon Overlooking the Burning City" through Skorch's AI tools.

    gpu python3 examples/napoleon.py PICTURE OUT_DIR [--export]

Runs the app on a private X server. Writes views of the result, napoleon.skorch, and with
--export the MP4, WebM and GIF. `--areas` only draws the areas over the picture (no app needed).
"""
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
W, H = 1672, 941
LOOP = 8
NAME = "napoleon"

# in pixels of the picture
AREAS = {
    "Fire": (4, [(890, 436), (905, 340), (960, 330), (1090, 330), (1200, 330), (1290, 250), (1400, 175),
                  (1480, 125), (1530, 125), (1545, 215), (1440, 290), (1430, 340), (1560, 355), (1640, 385),
                  (1660, 425), (1540, 425), (1380, 440), (1200, 425), (1090, 440), (960, 436)],
             # the cathedral stands still
             ("subtract", [(1343, 446), (1343, 354), (1353, 343), (1359, 312), (1370, 312), (1377, 343),
                           (1386, 354), (1386, 446)])),
    "Smoke": (45, [(740, 0), (1672, 0), (1672, 330), (1500, 345), (1410, 255), (1320, 255), (1200, 340),
                   (1080, 350), (960, 370), (860, 370), (760, 330), (730, 200)]),
    "Grey sky": (40, [(215, 0), (740, 0), (720, 330), (690, 330), (700, 250), (650, 180), (585, 160),
                      (510, 190), (470, 290), (440, 340), (400, 330), (300, 240), (215, 130)]),
    "River": (3, [(1062, 524), (1096, 513), (1118, 513), (1112, 531), (1072, 528)],  # water, no bridges
              ("add", [(1153, 529), (1200, 531), (1206, 541), (1153, 543)]),
              ("add", [(1172, 567), (1284, 567), (1278, 598), (1246, 599), (1230, 585), (1184, 573)])),
    "Flag": (14, [(172, 160), (240, 215), (305, 270), (365, 318), (350, 375), (322, 440), (300, 545),
                  (235, 520), (165, 495), (105, 455), (135, 300)]),
    "Far flag": (5, [(940, 658), (996, 692), (988, 768), (932, 742)]),
}

ORANGE = {"color": [235, 95, 30], "tolerance": 0.33, "exclude": False}
# (kind, area, filter, settings), drawn in this order
EFFECTS = [
    ("Sway", "Smoke", None, dict(amount=0.009, scale=0.42, speed=0.25, direction=315)),
    ("Sway", "Fire", ORANGE, dict(amount=0.005, scale=0.09, speed=1.1, direction=270)),
    ("Sway", "River", None, dict(amount=0.0016, scale=0.05, speed=0.5, direction=0)),
    ("Sway", "Flag", None, dict(amount=0.0095, scale=0.34, speed=0.38, direction=0)),
    ("Sway", "Far flag", None, dict(amount=0.004, scale=0.1, speed=0.5, direction=0)),
    ("Fog", "Grey sky", None, dict(density=0.45, direction=180, speed=0.02, scale=0.7, turbulence=0.5,
                                   opacity=0.25, color=[70, 62, 62])),
    ("Fog", "Smoke", {**ORANGE, "exclude": True}, dict(density=0.6, direction=135, speed=0.05, scale=0.45,
                                                        turbulence=0.8, opacity=0.7, color=[16, 11, 10])),
    # smoke lit from below by the fire, so its rolling can be seen
    ("Fog", "Smoke", {**ORANGE, "exclude": True}, dict(density=0.42, direction=135, speed=0.075, scale=0.3,
                                                        turbulence=0.9, opacity=0.3, color=[128, 62, 38])),
    ("Bloom", "Fire", ORANGE, dict(intensity=0.4, radius=0.045, threshold=0.5, color=[255, 130, 50],
                                   pulse=0.6, period=1.6)),
    ("Bloom", "Fire", ORANGE, dict(intensity=0.28, radius=0.014, threshold=0.55, color=[255, 190, 90],
                                   pulse=0.9, period=0.57)),
    ("Bloom", "River", ORANGE, dict(intensity=0.4, radius=0.02, threshold=0.5, color=[255, 130, 50],
                                    pulse=0.7, period=1.14)),
    ("Embers", "Smoke", None, dict(density=0.4, size=0.0022, speed=0.09, turbulence=0.8, brightness=0.9,
                                   flicker=0.7, lifetime=4)),
    ("Embers", None, None, dict(density=0.12, size=0.0028, speed=0.12, turbulence=0.8, brightness=0.7,
                                flicker=0.6, lifetime=5, color=[255, 96, 28])),
]


def inside(picture, out, export):
    sys.path.insert(0, str(ROOT / "app/tests"))
    import mcp_drive

    mcp_drive.SHOTS = out
    log = open(out / "app.log", "wb")
    app = subprocess.Popen([mcp_drive.APP], stdout=log, stderr=log)
    mcp = mcp_drive.Mcp()
    try:
        until = time.monotonic() + 30
        while mcp.call("get_state")[0]:
            assert app.poll() is None and time.monotonic() < until, "the app didn't start"
            time.sleep(0.2)
        mcp.ok("open", path=str(picture))
        mcp.ok("set_loop", seconds=LOOP)
        ids = {None: None}
        for name, (feather, points, *more) in AREAS.items():
            mcp.ok("select", shape="lasso", mode="new", points=[[x / W, y / H] for x, y in points])
            ids[name] = max(m["id"] for m in mcp.ok("get_state")["masks"])
            for mode, part in more:
                mcp.ok("select", shape="lasso", mode=mode, mask=ids[name], points=[[x / W, y / H] for x, y in part])
            mcp.ok("set_mask", id=ids[name], name=name, feather=feather)
        for kind, area, colours, settings in EFFECTS:
            extra = {"filter": colours} if colours else {}
            mcp.ok("add_effect", kind=kind, mask=ids[area], settings=settings, **extra)
        mcp.view("still.png", times=[0], original=True, max_side=1672)
        mcp.view("moment.png", times=[2.0], max_side=1672)
        mcp.view("sheet.png", times=[0, 1, 2, 3, 4, 5, 6, 7], max_side=1000)
        mcp.ok("save", path=str(out / f"{NAME}.skorch"), overwrite=True)
        mcp_drive.screenshot("window.png")
        for format in ("mp4", "webm", "gif") if export else ():
            size = {} if format != "gif" else {"size": [836, 470], "fps": 20}
            mcp.ok("export", path=str(out / f"{NAME}.{format}"), format=format, overwrite=True, **size)
            while (state := mcp.ok("export_status"))["state"] == "running":
                time.sleep(0.3)
            assert state["state"] == "done", state
    finally:
        app.kill()
        mcp.process.kill()


def areas(picture, out):
    draw = []
    for i, (_, first, *more) in enumerate(AREAS.values()):
        hue = i * 45
        for points in [first, *(part for _, part in more)]:
            path = " ".join(f"{x},{y}" for x, y in points)
            draw += ["-fill", f"hsla({hue},100%,50%,0.25)", "-stroke", f"hsl({hue},100%,60%)", "-draw", f"polygon {path}"]
    subprocess.run(["magick", picture, *draw, "-quality", "85", out / "areas.jpg"], check=True)


def main():
    picture, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    if "--areas" in sys.argv:
        return areas(picture, out)
    if "--inside" in sys.argv:
        return inside(picture, out, "--export" in sys.argv)
    overflow = Path.home() / "tmp-overflow"
    work = Path(tempfile.mkdtemp(prefix="skorch-napoleon-", dir=overflow))
    try:
        for name in ("run", "home", "config/skorch"):
            (work / name).mkdir(parents=True, mode=0o700)
        (work / "config/skorch/ai").write_text("on\n")
        env = {
            "PATH": os.environ["PATH"], "SKORCH_BIN": os.environ.get("SKORCH_BIN", str(ROOT / "target/debug/skorch")), "LANG": "C.UTF-8", "HOME": str(work / "home"),
            "XDG_RUNTIME_DIR": str(work / "run"), "XDG_CONFIG_HOME": str(work / "config"),
            "LIBGL_ALWAYS_SOFTWARE": "1", "__GLX_VENDOR_LIBRARY_NAME": "mesa",
        }
        command = ["xvfb-run", "-a", "-s", "-screen 0 1280x820x24 -nolisten tcp", "dbus-run-session", "--",
                   sys.executable, str(Path(sys.argv[0]).resolve()), *sys.argv[1:], "--inside"]
        sys.exit(subprocess.run(command, env=env, timeout=600).returncode)
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
