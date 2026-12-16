"""Run under a private dbus-run-session + headless Mutter (see README)."""

import os
import queue
import re
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

from gi.repository import Gio, GLib

name = "org.gnome.NautilusPreviewer"
path = "/org/gnome/NautilusPreviewer"
iface = name + "2"
bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def call(method, args=None, interface=iface):
    return bus.call_sync(
        name,
        path,
        interface,
        method,
        args,
        None,
        Gio.DBusCallFlags.NO_AUTO_START,
        3000,
        None,
    )


def trace(pipe, frames):
    surfaces = set()
    attached = set()
    for line in pipe:
        if "get_xdg_surface(" in line:
            surfaces.update(re.findall(r"wl_surface[#@](\d+)", line))
        m = re.search(r"wl_surface[#@](\d+)\.(attach|commit|destroy)\(", line)
        if not m or m[1] not in surfaces:
            if "request " in line and (
                "content ready" in line
                or "content drawn" in line
                or "thumbnail drawn" in line
            ):
                print(line.strip(), file=sys.stderr)
            continue
        if m[2] == "attach" and "wl_buffer" in line:
            attached.add(m[1])
        if m[2] == "destroy":
            surfaces.discard(m[1])
        if m[2] == "commit" and m[1] in attached:
            attached.remove(m[1])
            frames.put(time.monotonic())


def direct(cmd, files):
    for file in files:
        times = []
        for _ in range(5):
            frames = queue.Queue()
            start = time.monotonic()
            proc = subprocess.Popen(
                [*cmd, str(Path(file).resolve())],
                stderr=subprocess.PIPE,
                text=True,
                errors="replace",
                env=dict(os.environ, WAYLAND_DEBUG="client"),
            )
            threading.Thread(
                target=trace, args=(proc.stderr, frames), daemon=True
            ).start()
            try:
                times.append(round((frames.get(timeout=5) - start) * 1000, 1))
            finally:
                proc.terminate()
                proc.wait(timeout=3)
        print(
            cmd[0],
            Path(file).name,
            "first commit ms",
            times,
            "median",
            statistics.median(times),
        )


def measure(cmd, files):
    frames = queue.Queue()
    launch = time.monotonic()
    proc = subprocess.Popen(
        cmd,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        env=dict(os.environ, WAYLAND_DEBUG="client"),
    )
    threading.Thread(target=trace, args=(proc.stderr, frames), daemon=True).start()
    try:
        Gio.bus_watch_name_on_connection(
            bus, name, Gio.BusNameWatcherFlags.NONE, lambda *_: loop.quit(), None
        )
        loop = GLib.MainLoop()
        GLib.timeout_add_seconds(5, loop.quit)
        loop.run()
        call("Ping", interface="org.freedesktop.DBus.Peer")
        print(cmd[0], "launch to ping ms", round(1000 * (time.monotonic() - launch), 1))
        reopen = not os.environ.get("SWITCH")
        for file in files:
            args = GLib.Variant(
                "(ssbs)", (Path(file).resolve().as_uri(), "", reopen, "")
            )
            start = time.monotonic()
            call("ShowFile", args)
            while (first := frames.get(timeout=5)) < start:
                pass
            time.sleep(0.4)
            commits = [first]
            while not frames.empty():
                commits.append(frames.get())
            print(
                Path(file).name,
                "commits ms",
                [round(1000 * (t - start), 1) for t in commits[:5]],
            )
            if not reopen:
                continue
            call("Close")
            time.sleep(0.15)
            if cmd[0].endswith("sashimi"):
                visible = call(
                    "Get",
                    GLib.Variant("(ss)", (iface, "Visible")),
                    "org.freedesktop.DBus.Properties",
                ).unpack()[0]
                assert not visible
    finally:
        proc.terminate()
        proc.wait(timeout=3)


if __name__ == "__main__":
    if os.environ.get("WAYLAND_DISPLAY") != "sashimi-test":
        sys.exit("Use the isolated Mutter command in README")
    cmd = {
        "sushi": ["/usr/lib/org.gnome.NautilusPreviewer"],
        "sashimi": ["target/release/sashimi", "--service"],
        "standalone": ["target/release/sashimi"],
        "loupe": ["loupe"],
        "papers": ["papers"],
        "mpv": ["mpv", "--no-config", "--pause", "--no-audio"],
    }[sys.argv[1]]
    run = measure if sys.argv[1] in ("sushi", "sashimi") else direct
    run(cmd, sys.argv[2:])
