#!/usr/bin/env python3
"""Shopping list: an example app.

A small GTK 4 app that a person and an assistant can both use. The comments
marked 1 to 5 are the five things the documentation explains.

    sudo apt install python3-gi gir1.2-gtk-4.0
    python3 shopping_list.py
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk  # noqa: E402

APP_ID = "org.example.ShoppingList"


class Window(Gtk.ApplicationWindow):
    def __init__(self, app: Gtk.Application) -> None:
        super().__init__(application=app, title="Shopping list")
        self.set_default_size(420, 480)

        # 1. Every field has a name. The label is tied to the field, so both
        #    people and assistants know what to type in it.
        label = Gtk.Label(label="_Item", use_underline=True, xalign=0)
        self.item = Gtk.Entry(hexpand=True)
        label.set_mnemonic_widget(self.item)
        self.item.connect("activate", self.add)

        # 2. A button with only a picture gets a name of its own.
        add = Gtk.Button(icon_name="list-add-symbolic")
        add.update_property([Gtk.AccessibleProperty.LABEL], ["Add"])
        add.connect("clicked", self.add)

        # 3. Real controls: a check button, not a picture of one.
        self.list = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, vexpand=True)

        # 4. A button says what it does. "Delete" makes Plutos ask first;
        #    "OK" or "Done" would hide what is about to happen.
        self.delete = Gtk.Button(label="Delete ticked items", sensitive=False)
        self.delete.connect("clicked", self.delete_ticked)

        # 5. What happened is written down, not only shown by a colour.
        self.status = Gtk.Label(label="The list is empty", xalign=0)

        row = Gtk.Box(spacing=6)
        row.append(self.item)
        row.append(add)
        page = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
            margin_top=18,
            margin_bottom=18,
            margin_start=18,
            margin_end=18,
        )
        for part in (label, row, self.list, self.delete, self.status):
            page.append(part)
        self.set_child(page)
        self.item.grab_focus()

    def rows(self) -> list[Gtk.CheckButton]:
        out, child = [], self.list.get_first_child()
        while child is not None:
            out.append(child)
            child = child.get_next_sibling()
        return out

    def changed(self) -> None:
        rows = self.rows()
        ticked = sum(r.get_active() for r in rows)
        self.delete.set_sensitive(ticked > 0)
        if rows:
            self.status.set_label(f"{len(rows)} on the list, {ticked} ticked")
        else:
            self.status.set_label("The list is empty")

    def add(self, _from: Gtk.Widget) -> None:
        text = self.item.get_text().strip()
        if not text:
            return
        check = Gtk.CheckButton(label=text)
        check.connect("toggled", lambda _c: self.changed())
        self.list.append(check)
        self.item.set_text("")
        self.item.grab_focus()
        self.changed()

    def delete_ticked(self, _button: Gtk.Button) -> None:
        for row in self.rows():
            if row.get_active():
                self.list.remove(row)
        self.changed()


def main() -> int:
    app = Gtk.Application(application_id=APP_ID)
    app.connect("activate", lambda a: (a.get_active_window() or Window(a)).present())
    return app.run(sys.argv)


if __name__ == "__main__":
    sys.exit(main())
