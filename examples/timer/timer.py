#!/usr/bin/env python3
"""Timer: an example app.

A small GTK 4 app that a person and an assistant can both use. The comments
marked 1 to 5 are what it adds to the shopping list example.

    sudo apt install python3-gi gir1.2-gtk-4.0
    python3 timer.py
"""

import sys
import time

APP_ID = "org.example.Timer"


def time_left(seconds: float) -> str:
    seconds = max(0, round(seconds))
    hours, rest = divmod(seconds, 3600)
    if hours:
        return f"{hours}:{rest // 60:02}:{rest % 60:02}"
    return f"{rest // 60}:{rest % 60:02}"


def status(name: str, left: float | None, total: float) -> str:
    name = name or "Timer"
    if left is None:
        return f"{name}: {time_left(total)}, not started"
    if left <= 0:
        return f"{name}: time is up"
    return f"{name}: {time_left(left)} left"


def main() -> int:
    import gi

    gi.require_version("Gtk", "4.0")
    from gi.repository import GLib, Gtk

    class Window(Gtk.ApplicationWindow):
        def __init__(self, app: Gtk.Application) -> None:
            super().__init__(application=app, title="Timer")
            self.set_default_size(360, 260)
            self.ends: float | None = None
            self.left: float | None = None
            self.tick = 0

            name_label = Gtk.Label(label="_Name", use_underline=True, xalign=0)
            self.name = Gtk.Entry(text="Tea", hexpand=True)
            name_label.set_mnemonic_widget(self.name)
            self.name.connect("changed", lambda _e: self.show())

            # 1. A number is a spin button, not a text field, so its value
            #    and its range can be read and set.
            minutes_label = Gtk.Label(label="_Minutes", use_underline=True, xalign=0)
            self.minutes = Gtk.SpinButton.new_with_range(1, 180, 1)
            self.minutes.set_value(5)
            minutes_label.set_mnemonic_widget(self.minutes)
            self.minutes.connect("value-changed", lambda _s: self.show())

            # 2. One button that says what it will do next: "Start" or "Stop".
            self.start = Gtk.Button(label="Start")
            self.start.connect("clicked", self.start_or_stop)

            # 3. Resetting a running timer loses the time left, so its name
            #    says so: "Discard" makes Plutos ask first. A stopped timer
            #    loses nothing, and its button just says "Reset".
            self.reset = Gtk.Button(label="Reset", sensitive=False)
            self.reset.connect("clicked", self.do_reset)

            # 4. The time left is a label whose text changes, so it can be read.
            self.status = Gtk.Label(xalign=0)

            grid = Gtk.Grid(row_spacing=12, column_spacing=12)
            grid.attach(name_label, 0, 0, 1, 1)
            grid.attach(self.name, 1, 0, 1, 1)
            grid.attach(minutes_label, 0, 1, 1, 1)
            grid.attach(self.minutes, 1, 1, 1, 1)
            buttons = Gtk.Box(spacing=6)
            buttons.append(self.start)
            buttons.append(self.reset)
            page = Gtk.Box(
                orientation=Gtk.Orientation.VERTICAL,
                spacing=12,
                margin_top=18,
                margin_bottom=18,
                margin_start=18,
                margin_end=18,
            )
            for part in (grid, buttons, self.status):
                page.append(part)
            self.set_child(page)
            self.show()

        def running(self) -> bool:
            return self.ends is not None

        def show(self) -> None:
            total = self.minutes.get_value_as_int() * 60
            if self.running():
                left = self.ends - time.monotonic()
            else:
                left = self.left
            self.status.set_label(status(self.name.get_text().strip(), left, total))
            self.start.set_label("Stop" if self.running() else "Start")
            self.reset.set_label("Discard time left" if self.running() else "Reset")
            self.reset.set_sensitive(left is not None)
            self.minutes.set_sensitive(left is None)

        def start_or_stop(self, _button: Gtk.Button) -> None:
            if self.running():
                self.left = self.ends - time.monotonic()
                self.ends = None
                GLib.source_remove(self.tick)
            else:
                if self.left is None or self.left <= 0:
                    self.left = self.minutes.get_value_as_int() * 60
                self.ends = time.monotonic() + self.left
                self.tick = GLib.timeout_add(250, self.on_tick)
            self.show()

        def on_tick(self) -> bool:
            if self.ends - time.monotonic() > 0:
                self.show()
                return GLib.SOURCE_CONTINUE
            # 5. When time is up, the text says so, and the window rings and
            #    asks to come forward, to be noticed from another app. A
            #    label that changes is not spoken by a screen reader in
            #    another app, so GTK 4.14 and later also announce the text
            #    with high priority. Older GTK has no announce(): skipped.
            self.ends, self.left = None, 0
            self.show()
            if hasattr(self, "announce"):
                self.announce(
                    self.status.get_label(),
                    Gtk.AccessibleAnnouncementPriority.HIGH,
                )
            self.error_bell()
            self.present()
            return GLib.SOURCE_REMOVE

        def do_reset(self, _button: Gtk.Button) -> None:
            if self.running():
                GLib.source_remove(self.tick)
            self.ends = self.left = None
            self.show()

    app = Gtk.Application(application_id=APP_ID)
    app.connect("activate", lambda a: (a.get_active_window() or Window(a)).present())
    return app.run(sys.argv)


if __name__ == "__main__":
    sys.exit(main())
