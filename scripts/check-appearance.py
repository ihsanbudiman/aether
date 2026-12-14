#!/usr/bin/env python3
"""Exercise real XDG appearance signals without touching the desktop session."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


def main():
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, HOME=home, RUNE_API_DATA_DIR=home, RUNE_CPU_FIRST="only",
                   GIO_USE_VFS="local", XDG_RUNTIME_DIR=home)
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DBUS_SESSION_BUS_ADDRESS",
                    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "PYTHONOPTIMIZE"):
            env.pop(key, None)
        subprocess.run(["dbus-run-session", "--", "xvfb-run", "-a", "-s",
                        "-screen 0 1440x900x24 -nolisten tcp -noreset", sys.executable,
                        "-c", "import runpy,sys; runpy.run_path(sys.argv[1])['exercise']()",
                        __file__], env=env, check=True)


def exercise():
    import dbus.service
    from dbus.mainloop.glib import DBusGMainLoop
    from gi.repository import GLib

    DBusGMainLoop(set_as_default=True)
    interface = "org.freedesktop.portal.Settings"
    namespace = "org.freedesktop.appearance"

    class Settings(dbus.service.Object):
        scheme = 1

        @dbus.service.method(interface, in_signature="ss", out_signature="v")
        def ReadOne(self, group, key):
            if (group, key) == (namespace, "color-scheme"):
                return dbus.UInt32(self.scheme)
            raise dbus.exceptions.DBusException("Not set", name="org.freedesktop.portal.Error.NotFound")

        @dbus.service.signal(interface, signature="ssv")
        def SettingChanged(self, group, key, value):
            self.scheme = value

        def change(self, value):
            self.SettingChanged(namespace, "color-scheme", dbus.UInt32(value))

    name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus=dbus.SessionBus(), do_not_queue=True)
    portal = Settings(name, "/org/freedesktop/portal/desktop")
    loop = GLib.MainLoop()
    threading.Thread(target=loop.run, daemon=True).start()
    preference = Path(os.environ["RUNE_API_DATA_DIR"]) / "appearance.json"

    def x(*args):
        return subprocess.check_output(["xdotool", *map(str, args)], timeout=15, text=True).strip()

    def expect(mode, dark):
        deadline = time.monotonic() + 5
        while True:
            pixels = subprocess.check_output(["magick", "import", "-silent", "-window", window,
                                              "-resize", "1x1!", "-depth", "8", "gray:-"], timeout=8)
            saved = json.loads(preference.read_text()) if preference.exists() else None
            if saved == mode and (pixels[0] < 90 if dark else pixels[0] > 165):
                return
            if time.monotonic() >= deadline:
                raise AssertionError(f"wanted {mode=} {dark=}, got {saved=} brightness={pixels[0]}")
            time.sleep(.1)

    def command(choice):
        x("key", "ctrl+k")
        time.sleep(.15)
        x("type", "--delay", 20, f"Appearance: {choice}")
        x("key", "Return")

    for first_launch, initial in ((True, 2), (False, 1), (False, 2)):
        portal.change(initial)
        with subprocess.Popen([os.environ.get("RUNE_TEST_BIN", "target/debug/desktop")]) as app:
            try:
                window = x("search", "--sync", "--onlyvisible", "--pid", app.pid).splitlines()[0]
                x("windowfocus", window)
                if first_launch:
                    # Dark is the default even when Linux requests Light.
                    expect("dark", True)
                    command("System")
                expect("system", initial == 1)
                for value in (2, 1, 0):
                    portal.change(value)
                    expect("system", value == 1)
                for mode in ("Dark", "Light"):
                    command(mode)
                    expect(mode.lower(), mode == "Dark")
                    for value in (1, 2, 1):
                        portal.change(value)
                        time.sleep(.25)
                        expect(mode.lower(), mode == "Dark")
                # Select System from the workspace menu after explicit Light.
                x("mousemove", 200, 23, "click", 1)
                time.sleep(.25)
                x("mousemove", 190, 184, "click", 1)
                expect("system", True)
                portal.change(2)
                expect("system", False)
                # Settings changes apply without saving unrelated timeout/history edits.
                x("mousemove", 1420, 21, "click", 1)
                time.sleep(.25)
                x("mousemove", 465, 350, "click", 1)  # Appearance
                time.sleep(.2)
                x("mousemove", 1015, 345, "click", 1)  # Dark
                time.sleep(.2)
                x("key", "Escape")
                expect("dark", True)
                command("System")
                expect("system", False)
                x("key", "ctrl+q")
                assert app.wait(timeout=5) == 0
            finally:
                if app.poll() is None:
                    app.kill()
    loop.quit()
    print("System startup, live portal changes, explicit overrides and restart passed")


if __name__ == "__main__":
    main()
