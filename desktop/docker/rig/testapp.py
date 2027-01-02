#!/usr/bin/env python3
"""A plain GTK 4 window for rig tests: app id org.pikkoos.TestApp, the
title from the first argument (taken as it is, any characters), one label.
Closing the window ends the process.

    python3 desktop/docker/rig/testapp.py "Some title"
    python3 desktop/docker/rig/testapp.py --refuse-close "Some title"

With --refuse-close (first), the window refuses every request to close (as
an app with unsaved work would while it shows its own save dialog); kill
the process to end it.

    python3 desktop/docker/rig/testapp.py --record FILE "Some title"

With --record FILE (first), the window is a text editor that takes every
key (Tab and Enter included) and writes all its text to FILE after each
change, so a test can see what was typed into it. Its text area is
#13579B, so a test can find it on screen and click into it.

--fullscreen before any of these covers the whole screen.
--fullscreen-on-usr1 there instead goes full screen when the process gets
SIGUSR1 (kill -USR1 PID), as a video player does on a key.

Each run is its own instance (NON_UNIQUE), so a test can open several.
"""

import signal
import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, GLib, Gtk  # noqa: E402

APP_ID = "org.pikkoos.TestApp"


def main() -> int:
    args = sys.argv[1:]
    whole_screen = bool(args) and args[0] == "--fullscreen"
    if whole_screen:
        args = args[1:]
    on_signal = bool(args) and args[0] == "--fullscreen-on-usr1"
    if on_signal:
        args = args[1:]
    refuse = bool(args) and args[0] == "--refuse-close"
    if refuse:
        args = args[1:]
    record = None
    if len(args) >= 2 and args[0] == "--record":
        record, args = args[1], args[2:]
    title = args[0] if args else "TestApp"
    app = Gtk.Application(application_id=APP_ID, flags=Gio.ApplicationFlags.NON_UNIQUE)

    def activate(app: Gtk.Application) -> None:
        win = Gtk.ApplicationWindow(application=app, title=title)
        win.set_default_size(480, 320)
        if record is None:
            win.set_child(Gtk.Label(label="TestApp"))
        else:
            view = Gtk.TextView()
            # A colour tests can find on screen (to click into the text).
            css = Gtk.CssProvider()
            css.load_from_string("textview text { background-color: #13579B; }")
            Gtk.StyleContext.add_provider_for_display(
                win.get_display(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
            )
            buf = view.get_buffer()

            def changed(b: Gtk.TextBuffer) -> None:
                with open(record, "w", encoding="utf-8") as f:
                    f.write(b.get_text(b.get_start_iter(), b.get_end_iter(), True))

            buf.connect("changed", changed)
            win.set_child(view)
            view.grab_focus()
        if refuse:
            # True: the close request is refused; the window stays.
            win.connect("close-request", lambda _w: True)
        if whole_screen:
            win.fullscreen()
        if on_signal:

            def go_full(*_a: object) -> bool:
                win.fullscreen()
                return GLib.SOURCE_CONTINUE

            GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR1, go_full)
        win.present()

    app.connect("activate", activate)
    # GTK must not read the title or any other argument as an option.
    return app.run([sys.argv[0]])


if __name__ == "__main__":
    sys.exit(main())
