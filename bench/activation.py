"""Exercise Nautilus' D-Bus sequence inside a throwaway session."""

import os
from pathlib import Path
from time import monotonic, sleep

from gi.repository import Gio, GLib

if os.environ.get("WAYLAND_DISPLAY") != "sashimi-test":
    raise SystemExit("Use the isolated Mutter command in README")

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
name = "org.gnome.NautilusPreviewer"
iface = name + "2"


def call(method, args=None, interface=iface):
    return bus.call_sync(
        name,
        "/org/gnome/NautilusPreviewer",
        interface,
        method,
        args,
        None,
        Gio.DBusCallFlags.NONE,
        3000,
        None,
    ).unpack()


def check(visible):
    deadline = monotonic() + 2
    while monotonic() < deadline:
        (props,) = call(
            "GetAll", GLib.Variant("(s)", (iface,)), "org.freedesktop.DBus.Properties"
        )
        if props["Visible"] == visible:
            assert props["ParentHandle"] == ("wayland:test" if visible else "")
            return
        sleep(0.01)
    raise AssertionError(props)


def show(file, toggle=True):
    call(
        "ShowFile",
        GLib.Variant(
            "(ssbs)",
            (
                Path(file).resolve().as_uri(),
                "wayland:test",
                toggle,
                "",
            ),
        ),
    )


call("Ping", interface="org.freedesktop.DBus.Peer")
check(False)
show("Cargo.toml")
check(True)
show("bench/preview.png", False)
sleep(0.3)
check(True)
show("bench/preview.png")
check(False)
show("Cargo.toml")
sleep(0.1)
check(True)
call("Close")
check(False)
print("Activation, selection change, toggle, reopen and Close passed.")
