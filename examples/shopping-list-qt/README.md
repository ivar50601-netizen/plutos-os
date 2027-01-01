# Shopping list, in Qt

The [shopping list](../shopping-list) again, written with Qt 6 widgets (PySide6) in place of GTK 4. It does the same things, and its comments marked 1 to 5 are the same five things, done the Qt way.

## Run it

With PySide6 from pip, or your distribution's package (`python3-pyside6.qtwidgets` on Ubuntu 26.04):

```sh
pip install PySide6
python3 shopping_list.py
```

A window opens with a field, a button with a plus sign, and "The list is empty".

## What's here

| File | What it is |
|---|---|
| [`shopping_list.py`](shopping_list.py) | The whole app. The comments marked 1 to 5 are the five things that make it work for people and assistants alike |
| [`org.example.ShoppingListQt.desktop`](org.example.ShoppingListQt.desktop) | Its launcher |
| [`org.example.ShoppingListQt.svg`](org.example.ShoppingListQt.svg) | Its icon |

## The five things, in Qt

| | GTK 4 | Qt 6 |
|---|---|---|
| 1. Every field has a name | `set_mnemonic_widget` on the label | `QLabel.setBuddy`: the field takes the label's words as its name (without the `&`) |
| 2. A picture-only button has a name | `update_property` with `LABEL` | `setAccessibleName` (the button shows "+" where the icon theme has no plus sign) |
| 3. Real controls | `Gtk.CheckButton` | `QCheckBox` |
| 4. A button says what it does | "Delete ticked items" | the same |
| 5. Status in words | a `Gtk.Label` | a `QLabel` |

A label's text is its accessible name, and `setText` tells Qt's accessibility that the name changed. Through AT-SPI that arrives as a name change of the label. Orca speaks a name change only for the object with the focus ("Event is for object other than the locusOfFocus", `onNameChanged` in Orca 46.1's [`src/orca/scripts/default.py`](https://gitlab.gnome.org/GNOME/orca/-/blob/ORCA_46_1/src/orca/scripts/default.py)), so it says the status when the person reads that part of the window. Plutos reads it the next time it looks at the window. Qt 6.8 and later can also announce words the moment they change, with `QAccessibleAnnouncementEvent`; like the GTK example, this one leaves that out.

## What Plutos needs from a Qt app

Today the assistant reads Qt apps through AT-SPI, as it reads any Linux app: the helper gets elements "through AT-SPI" ([`core/pikko-input-helper/README.md`](../../core/pikko-input-helper/README.md)).

- **Nothing to turn on.** Qt joins AT-SPI only while the desktop's accessibility switch (`org.a11y.Status` `IsEnabled`) is on. The helper turns that switch on while it looks or works, and puts it back afterwards ([`a11y_switch.rs`](../../core/pikko-input-helper/src/pikko/a11y_switch.rs)). Qt picks it up even when the app is already running.
- **To check it yourself** with `accerciser` or Orca, where nothing has turned the switch on, start the app with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`, as the installer's tests do ([`os/calamares/tests/rig_screens.sh`](../../os/calamares/tests/rig_screens.sh)). It is listed as `shopping-list-qt`, the name `main()` gives it.

Plutos also has a Qt plugin, [`desktop/pap-qt`](../../desktop/pap-qt), that gives an assistant a Qt app's tree directly. The app needs no changes for it, but the plugin is not in the Plutos image yet: only the test rig builds it ([`desktop/docker/rig.Dockerfile`](../../desktop/docker/rig.Dockerfile)). To try it:

- Run on Wayland, under a compositor that offers `plutos_agent_provider_v1` (`pikko-labwc` does), with the plugin's folder on `QT_PLUGIN_PATH` ([`desktop/pap-qt/README.md`](../../desktop/pap-qt/README.md#use-it-in-a-qt-app)).
- Use the Qt the plugin was built against. On any other version it prints `pap-qt: built for Qt …, this app runs Qt …: not started` and does nothing ([`bridge.cpp`](../../desktop/pap-qt/src/bridge.cpp)). PySide6 from pip brings its own Qt, so use your distribution's PySide6 with a plugin built against your distribution's Qt, as the rig does.
- There is no switch to turn on: the plugin turns on Qt's accessibility itself ([`bridge.cpp`](../../desktop/pap-qt/src/bridge.cpp)).

## Put it in the launcher

From this folder:

```sh
install -D shopping_list.py ~/.local/bin/shopping-list-qt
install -Dm644 org.example.ShoppingListQt.desktop -t ~/.local/share/applications
install -Dm644 org.example.ShoppingListQt.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

Search for "Shopping list (Qt)" in the launcher. If it is listed but doesn't start, log out and in once: `~/.local/bin` may be new.
