#!/usr/bin/env python3
"""End to end: the real app in a private X server, driven over MCP through `skorch mcp`.

    cpu cargo build -p skorch && gpu python3 app/tests/mcp_drive.py

The app gets its own HOME, XDG_RUNTIME_DIR, X server and D-Bus session, so nothing reaches the
desktop. Screenshots and views land in docs/shots/mcp-*.png. Needs Xvfb, dbus-run-session,
ffmpeg, ImageMagick's import and xdotool.

    gpu python3 app/tests/mcp_drive.py --minimised

checks that calls are still answered while the window is minimised, on a private headless KWin
(the graphics card and compositor of a KDE Wayland desktop, without the desktop).
"""
import base64
import json
import os
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APP = Path(os.environ.get("SKORCH_BIN", ROOT / "target/debug/skorch"))
SHOTS = ROOT / "docs/shots"
SCRATCH = Path.home() / "tmp-overflow/skorch-remote"
# where the title bar's "AI" button and the switch in its popup are, in a 1280x820 window
AI_BUTTON = (852, 30)
AI_SWITCH = (845, 69)


def picture(path, width=960, height=600):
    """A sunset: sky, two hills, a house with lit windows."""
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            t = y / height
            c = (int(70 + 170 * t), int(100 + 90 * t), int(190 - 20 * t))
            if (x - 700) ** 2 + (y - 190) ** 2 < 45**2:
                c = (255, 236, 170)
            if y > 390 - 90 * max(0.0, 1 - abs(x - 260) / 330):
                c = (52, 58, 84)
            if y > 440 - 60 * max(0.0, 1 - abs(x - 720) / 300):
                c = (30, 42, 40)
            if 150 < x < 270 and 400 < y < 500:
                c = (24, 20, 26)
                if (170 < x < 195 or 225 < x < 250) and 430 < y < 458:
                    c = (255, 196, 90)
            rows += bytes(c)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 6))
        + chunk(b"IEND", b"")
    )


class Mcp:
    def __init__(self):
        self.process = subprocess.Popen(
            [APP, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.n = 0
        self.slowest = (0.0, "")

    def rpc(self, method, params=None):
        self.n += 1
        message = {"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}
        self.process.stdin.write((json.dumps(message) + "\n").encode())
        self.process.stdin.flush()
        reply = json.loads(self.process.stdout.readline())
        assert reply["id"] == self.n, reply
        return reply["result"]

    def call(self, name, /, **args):
        start = time.monotonic()
        result = self.rpc("tools/call", {"name": name, "arguments": args})
        self.slowest = max(self.slowest, (time.monotonic() - start, name))
        texts = [c["text"] for c in result["content"] if c["type"] == "text"]
        images = [base64.b64decode(c["data"]) for c in result["content"] if c["type"] == "image"]
        return result["isError"], texts, images

    def ok(self, name, /, **args):
        error, texts, _ = self.call(name, **args)
        assert not error, f"{name} {args}: {texts}"
        return json.loads(texts[0])

    def refused(self, says, name, /, **args):
        error, texts, _ = self.call(name, **args)
        assert error and says in texts[0], f"{name} {args} should say {says!r}: {texts}"
        print(f"  refused {name}: {texts[0]}")

    def view(self, shot, /, **args):
        error, texts, images = self.call("view", **args)
        assert not error and images, texts
        (SHOTS / shot).write_bytes(images[0])
        width, height = struct.unpack(">II", images[0][16:24])
        print(f"  {shot}: {width}x{height}: {texts[0]}")
        return images[0]


def screenshot(name):
    time.sleep(0.6)
    subprocess.run(["import", "-window", "root", SHOTS / name], check=True)


def click(x, y):
    subprocess.run(["xdotool", "mousemove", str(x), str(y)], check=True)
    time.sleep(0.2)
    subprocess.run(["xdotool", "click", "1"], check=True)
    time.sleep(0.4)


def drive(work):
    tools_wanted = 21
    art, song = work / "sunset.png", work / "beat.wav"
    picture(art)
    subprocess.run(
        ["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
         "aevalsrc='sin(2*PI*60*t)*lt(mod(t,0.5),0.15)':d=8", song],
        check=True,
    )
    mcp = Mcp()
    mcp.refused("isn't open", "get_state")
    log = open(work / "app.log", "wb")
    app = subprocess.Popen([APP], stdout=log, stderr=log)
    try:
        socket = Path(os.environ["XDG_RUNTIME_DIR"]) / "skorch/window.sock"
        until = time.monotonic() + 20
        while not socket.exists():
            assert time.monotonic() < until and app.poll() is None, (work / "app.log").read_text()
            time.sleep(0.05)

        hello = mcp.rpc("initialize", {"protocolVersion": "2025-11-25"})
        assert hello["serverInfo"]["name"] == "skorch"
        tools = mcp.rpc("tools/list")["tools"]
        assert len(tools) == tools_wanted
        used = set()
        real = mcp.call

        def counting(name, /, **args):
            used.add(name)
            return real(name, **args)

        mcp.call = counting

        assert mcp.ok("get_state")["open"] is False
        mcp.refused("No picture is open", "add_effect", kind="Fog")
        mcp.refused("whole path", "open", path="sunset.png")
        mcp.refused("no file", "open", path=str(work / "nothing.png"))
        state = mcp.ok("open", path=str(art))
        assert state["picture"] == {"width": 960, "height": 600} and not state["unsaved_changes"]
        described = mcp.ok("describe_effects")
        assert len(described["effects"]) == 9 and len(described["presets"]) == 8

        sky = mcp.ok("select", shape="wand", points=[[0.3, 0.1]], tolerance=0.35)
        assert 0.4 < sky["coverage"] < 0.6, sky
        top = sky["coverage"]
        sky = mcp.ok("select", shape="wand", points=[[0.5, 0.58]], tolerance=0.2, mode="add")
        assert top < sky["coverage"] < 0.75, sky
        mcp.view("mcp-view-selection.png", show_selection=True, times=[0])
        fog = mcp.ok("add_effect", kind="Fog",
                     settings={"opacity": 0.75, "density": 0.7, "speed": 0.12})
        assert fog["mask"] == sky["id"]
        mcp.view("mcp-view-fog.png", times=[0, 1.5, 3, 4.5])
        mcp.view("mcp-view-original.png", original=True, max_side=480)

        mcp.refused("opacity", "set_effect", index=0, settings={"opacty": 1})
        mcp.refused("from 0 to 1", "set_effect", index=0, settings={"opacity": 3})
        mcp.refused("Unknown setting `colour`", "set_effect", index=0, colour=1)
        mcp.refused("from 0 to 0", "remove_effect", index=9)
        mcp.refused("max_side", "view", max_side=100000)
        mcp.refused("`times`", "view", times=list(range(20)))

        snow = mcp.ok("add_effect", kind="Snow", mask=None, settings={"density": 0.5})
        assert snow["mask"] is None and snow["index"] == 1
        changed = mcp.ok("set_effect", index=1, settings={"color": [200, 220, 255]}, beat=0.8,
                         filter={"color": [30, 42, 40], "tolerance": 0.4, "exclude": True})
        assert changed["settings"]["color"] == [200, 220, 255] and changed["filter"]["exclude"]
        moved = mcp.ok("move_effect", **{"from": 1, "to": 0})
        assert [e["kind"] for e in moved["effects"]] == ["Snow", "Fog"]
        preset = mcp.ok("apply_preset", name="warm pulse", mask=None)
        assert preset["effects"][-1]["kind"] == "Bloom"
        removed = mcp.ok("remove_effect", index=2)
        assert removed["removed"] == "Bloom"

        house = mcp.ok("select", shape="rectangle", points=[[0.15, 0.66], [0.29, 0.84]])
        assert house["id"] != sky["id"]
        both = mcp.ok("select", shape="ellipse", points=[[0.6, 0.2], [0.8, 0.4]], mode="add")
        assert both["coverage"] > house["coverage"]
        less = mcp.ok("select", shape="brush", points=[[0.6, 0.3], [0.8, 0.3]],
                      mode="subtract", size=0.1)
        assert less["coverage"] < both["coverage"]
        cut = mcp.ok("select", shape="lasso", points=[[0, 0], [0.4, 0], [0.4, 1], [0, 1]],
                     mode="intersect")
        assert cut["coverage"] < less["coverage"] and cut["bounds"][2] <= 0.41
        soft = mcp.ok("set_mask", id=house["id"], name="House", feather=8, inverted=False)
        assert soft["name"] == "House" and soft["feather"] == 8
        mcp.ok("add_effect", kind="Glow", mask=house["id"])
        gone = mcp.ok("remove_mask", id=house["id"])
        assert gone["effects_switched_off"] == [2]
        mcp.refused("mask was removed", "set_effect", index=2, on=True)

        before = len(mcp.ok("get_state")["masks"])
        back = mcp.ok("undo")
        assert back["undone"] == "AI: remove an area" and len(back["masks"]) == before + 1
        assert mcp.ok("redo")["redone"] == "AI: remove an area"
        mcp.ok("undo")
        mcp.ok("undo")
        assert len(mcp.ok("get_state")["effects"]) == 2

        assert mcp.ok("set_loop", seconds=4)["loop_seconds"] == 4
        mcp.refused("from 1 to 60", "set_loop", seconds=0)
        assert mcp.ok("play", playing=False, time=1.25) == {"playing": False, "time": 1.25}
        mcp.refused("under 4.00", "play", playing=True, time=4)

        mcp.refused("unsaved changes", "open", path=str(art))
        mcp.refused("no project file", "save")
        project = work / "sunset.skorch"
        assert mcp.ok("save", path=str(project))["saved"] == str(project)
        mcp.refused("overwrite", "save")
        mcp.ok("save", overwrite=True)
        mcp.refused(".skorch", "save", path=str(art), overwrite=True)
        assert mcp.ok("open", path=str(project))["effects"][0]["kind"] == "Snow"

        mcp.ok("play", playing=True)
        screenshot("mcp-window.png")

        # a song: its beat reaches the views
        mcp.ok("set_song", path=str(song))
        until = time.monotonic() + 10
        while mcp.ok("get_state")["song_seconds"] is None:
            assert time.monotonic() < until
            time.sleep(0.1)
        mcp.ok("set_effect", index=1, beat=1)
        mcp.view("mcp-view-song.png", times=[0.45, 0.55], max_side=360)
        mcp.ok("set_song", path=None)

        movie = work / "out.mp4"
        mcp.refused("end in .mp4", "export", path=str(work / "out.gif"), format="mp4")
        mcp.ok("export", path=str(movie), format="mp4", size=[320, 200], fps=15, seconds=4)
        until = time.monotonic() + 20
        while (status := mcp.ok("export_status"))["state"] == "running":
            assert time.monotonic() < until, status
            time.sleep(0.2)
        assert status["state"] == "done", status
        probe = subprocess.run(
            ["ffprobe", "-v", "error", "-count_frames", "-select_streams", "v",
             "-show_entries", "stream=width,height,nb_read_frames", "-of", "csv=p=0", movie],
            check=True, capture_output=True, text=True,
        ).stdout.strip()
        print(f"  exported {probe}")
        assert probe == "320,200,60", probe
        mcp.refused("already exists", "export", path=str(movie), format="mp4")
        mcp.refused("No export is running", "cancel_export")
        mcp.ok("export", path=str(work / "long.gif"), format="gif", size=[640, 400], seconds=60)
        mcp.refused("already running", "export", path=str(work / "b.gif"), format="gif")
        assert mcp.ok("cancel_export")["state"] == "idle"
        assert not (work / "long.gif").exists()

        click(*AI_BUTTON)
        screenshot("mcp-ai-popup.png")
        click(*AI_SWITCH)
        mcp.refused("switched off", "get_state")
        assert (Path(os.environ["XDG_CONFIG_HOME"]) / "skorch/ai").read_text() == "off\n"
        screenshot("mcp-ai-off.png")
        click(*AI_SWITCH)
        assert mcp.ok("get_state")["open"]

        missing = {t["name"] for t in tools} - used
        assert not missing, f"not driven: {missing}"
        print(f"all {len(tools)} tools driven; slowest call {mcp.slowest[1]} {mcp.slowest[0]:.2f} s")
    finally:
        app.terminate()
        app.wait(timeout=10)
        mcp.process.stdin.close()
        mcp.process.wait(timeout=10)
        errors = [l for l in (work / "app.log").read_text(errors="replace").splitlines()
                  if "panic" in l or "ERROR" in l]
        print("app log errors:", errors[:5] or "none")


def kwin_script(work, name, js):
    path = work / f"{name}.js"
    path.write_text(js)
    bus = ["qdbus-qt6", "org.kde.KWin", "/Scripting"]
    subprocess.run([*bus, "org.kde.kwin.Scripting.loadScript", path, name], check=True,
                   stdout=subprocess.DEVNULL)
    subprocess.run([*bus, "org.kde.kwin.Scripting.start"], check=True, stdout=subprocess.DEVNULL)
    time.sleep(0.5)


def drive_minimised(work):
    art = work / "sunset.png"
    picture(art)
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    kwin_log = open(work / "kwin.log", "wb")
    kwin = subprocess.Popen(
        ["kwin_wayland", "--virtual", "--socket", "skorch-test", "--width", "1600",
         "--height", "900", "--no-lockscreen", "--no-global-shortcuts"],
        stdout=kwin_log, stderr=kwin_log,
    )
    app = None
    try:
        until = time.monotonic() + 20
        while not (runtime / "skorch-test").exists():
            assert time.monotonic() < until and kwin.poll() is None, (work / "kwin.log").read_text()
            time.sleep(0.05)
        time.sleep(1)
        app = subprocess.Popen([APP, art], env={**os.environ, "WAYLAND_DISPLAY": "skorch-test"},
                               stdout=subprocess.DEVNULL)
        while not (runtime / "skorch/window.sock").exists():
            assert time.monotonic() < until and app.poll() is None
            time.sleep(0.05)
        mcp = Mcp()
        while not mcp.ok("get_state")["open"]:
            assert time.monotonic() < until
            time.sleep(0.1)
        maps = Path(f"/proc/{app.pid}/maps").read_text()
        print("  GL:", "NVIDIA" if "libEGL_nvidia" in maps else "Mesa")
        # something that moves, so the window goes on drawing
        mcp.ok("add_effect", kind="Snow", mask=None)
        time.sleep(1)
        kwin_script(work, "hide", """
            print("windows: " + workspace.windowList().map(w => w.resourceClass).join(", "));
            for (const w of workspace.windowList())
                if (w.resourceClass == "skorch") {
                    w.minimized = true;
                    print("skorch minimised " + w.minimized);
                }
        """)
        said = (work / "kwin.log").read_text(errors="replace")
        assert "skorch minimised true" in said, f"not minimised: {said[-2000:]}"
        time.sleep(1)
        mcp.slowest = (0.0, "")
        for i in range(5):
            time.sleep(0.4)
            mcp.ok("set_loop", seconds=3 + i)
            mcp.view("mcp-view-minimised.png", times=[0, 1], max_side=320)
        out = work / "min.mp4"
        mcp.ok("export", path=str(out), format="mp4", size=[320, 200], fps=15)
        until = time.monotonic() + 20
        while (status := mcp.ok("export_status"))["state"] == "running":
            assert time.monotonic() < until, status
            time.sleep(0.2)
        assert status["state"] == "done", status
        slow, name = mcp.slowest
        print(f"minimised: every call answered, export finished; slowest {name} {slow:.2f} s")
        assert slow < 2.0
    except AssertionError:
        # where a stuck UI thread is stuck
        if app and shutil.which("eu-stack"):
            stacks = subprocess.run(["eu-stack", "-p", str(app.pid), "-n", "24"],
                                    capture_output=True, text=True, timeout=20)
            print("\nTID".join(stacks.stdout.split("\nTID")[:2]), stacks.stderr[-500:])
        raise
    finally:
        for process in (app, kwin):
            if process:
                process.kill()
                process.wait()


def main():
    minimised = "--minimised" in sys.argv
    if "--inside" in sys.argv:
        # a call that is never answered must still reach the cleanup
        def give_up(*_):
            raise TimeoutError("the run hung")

        signal.signal(signal.SIGALRM, give_up)
        signal.alarm(75)
        (drive_minimised if minimised else drive)(Path(sys.argv[-1]))
        return
    SCRATCH.mkdir(parents=True, exist_ok=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="t-", dir=SCRATCH))
    for name in ("run", "config/skorch", "home"):
        (work / name).mkdir(parents=True)
    (work / "run").chmod(0o700)
    (work / "config/skorch/ai").write_text("on\n")
    env = {
        "PATH": os.environ["PATH"], "SKORCH_BIN": str(APP),
        "HOME": str(work / "home"),
        "XDG_RUNTIME_DIR": str(work / "run"),
        "XDG_CONFIG_HOME": str(work / "config"),
        "LANG": "C.UTF-8",
    }
    inside = ["/usr/bin/dbus-run-session", "--", sys.executable, __file__]
    inside += (["--minimised"] if minimised else []) + ["--inside", str(work)]
    start = time.monotonic()
    if minimised:
        env["QT_LOGGING_RULES"] = "kwin_scripting.debug=true;js.debug=true"
        # Fedora's Qt logs to the journal when stderr is a file; the script reads kwin.log
        env["QT_FORCE_STDERR_LOGGING"] = "1"
        try:
            result = subprocess.run(inside, env=env, timeout=90)
        finally:
            if "--keep" not in sys.argv:
                shutil.rmtree(work, ignore_errors=True)
        print(f"{time.monotonic() - start:.1f} s")
        sys.exit(result.returncode)
    read, write = os.pipe()
    x = subprocess.Popen(
        ["Xvfb", "-displayfd", str(write), "-screen", "0", "1280x820x24", "-nolisten", "tcp"],
        pass_fds=[write], stderr=subprocess.DEVNULL,
    )
    os.close(write)
    try:
        display = os.read(read, 16).decode().strip()
        env["DISPLAY"] = f":{display}"
        env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        env["__GLX_VENDOR_LIBRARY_NAME"] = "mesa"
        result = subprocess.run(inside, env=env, timeout=90)
    finally:
        x.terminate()
        x.wait()
        if "--keep" not in sys.argv:
            shutil.rmtree(work, ignore_errors=True)
    print(f"{time.monotonic() - start:.1f} s")
    sys.exit(result.returncode)


if __name__ == "__main__":
    main()
