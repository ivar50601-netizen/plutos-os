#!/usr/bin/env python3
"""A bare, maximised GTK 4 window for rig tests that asks "did this click arrive here?".

    python3 desktop/docker/rig/clicklog.py FILE

Every left click on it appends "X Y" (window coordinates) to FILE. It has no
title bar and no widgets, so it takes the whole screen below any layer-shell
surface a test puts over it. Closing the window ends the process.
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk  # noqa: E402


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: clicklog.py FILE", file=sys.stderr)
        return 2
    path = sys.argv[1]
    app = Gtk.Application(application_id="org.pikkoos.ClickLog", flags=Gio.ApplicationFlags.NON_UNIQUE)

    def activate(app: Gtk.Application) -> None:
        win = Gtk.ApplicationWindow(application=app, title="ClickLog")
        win.set_decorated(False)
        area = Gtk.Box()
        area.set_hexpand(True)
        area.set_vexpand(True)
        click = Gtk.GestureClick()

        def pressed(_g: Gtk.GestureClick, _n: int, x: float, y: float) -> None:
            with open(path, "a", encoding="utf-8") as f:
                f.write(f"{int(x)} {int(y)}\n")

        click.connect("pressed", pressed)
        area.add_controller(click)
        win.set_child(area)
        win.maximize()
        win.present()

    app.connect("activate", activate)
    return app.run(None)


if __name__ == "__main__":
    sys.exit(main())
