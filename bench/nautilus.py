"""Run only in a private headless Mutter + dbus-run-session (see README)."""

import os
import subprocess
import time
from pathlib import Path
from gi.repository import Gio, GLib

if os.environ.get("WAYLAND_DISPLAY") != "sashimi-test":
    raise SystemExit("Expected private compositor")

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
remote = "org.gnome.Mutter.RemoteDesktop"
preview = "org.gnome.NautilusPreviewer"


def call(name, path, iface, method, args=None):
    return bus.call_sync(
        name, path, iface, method, args, None, Gio.DBusCallFlags.NONE, 3000, None
    ).unpack()


# Verify this is the child compositor before creating a virtual keyboard.
(pid,) = call(
    "org.freedesktop.DBus",
    "/org/freedesktop/DBus",
    "org.freedesktop.DBus",
    "GetConnectionUnixProcessID",
    GLib.Variant("(s)", (remote,)),
)
argv = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
assert b"--headless" in argv and b"sashimi-test" in argv and pid == os.getppid()
(session,) = call(remote, "/org/gnome/Mutter/RemoteDesktop", remote, "CreateSession")


def input_call(method, args=None):
    call(remote, session, remote + ".Session", method, args)


def key(sym):
    for down in (True, False):
        input_call("NotifyKeyboardKeysym", GLib.Variant("(ub)", (sym, down)))
        time.sleep(0.04)


def check(want):
    time.sleep(0.4)
    (props,) = call(
        preview,
        "/org/gnome/NautilusPreviewer",
        "org.freedesktop.DBus.Properties",
        "GetAll",
        GLib.Variant("(s)", (preview + "2",)),
    )
    print(props)
    assert props["Visible"] == want
    if want:
        assert props["ParentHandle"].startswith("wayland:")


input_call("Start")
key(0xFFE1)  # Bind the virtual keyboard to the headless seat before the first press.
child = subprocess.Popen(
    ["nautilus", "--select", str(Path("bench/preview.png").resolve())]
)
try:
    time.sleep(2)
    key(0x20)
    check(True)
    key(0xFF51)
    check(True)
    key(0x20)
    check(False)
finally:
    input_call("Stop")
    child.terminate()
