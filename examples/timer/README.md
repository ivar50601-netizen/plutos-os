# Timer

A countdown with a name, a second example after the [shopping list](../shopping-list). It shows a few more things: a number field, a button whose name changes with what it will do, and a reset that asks first while the timer runs.

## Run it

On Ubuntu or the Plutos desktop:

```sh
sudo apt install python3-gi gir1.2-gtk-4.0
python3 timer.py
```

A window opens with a name, minutes, Start and "Tea: 5:00, not started".

When time is up the window rings, asks to come forward and, on GTK 4.14 or later, announces "Tea: time is up" to screen readers with high priority. The label alone would not be heard from another app. Older GTK has no `announce`, so it does nothing extra there.

## What's here

| File | What it is |
|---|---|
| [`timer.py`](timer.py) | The whole app. The comments marked 1 to 5 are what it adds to the shopping list |
| [`org.example.Timer.desktop`](org.example.Timer.desktop) | Its launcher |
| [`org.example.Timer.svg`](org.example.Timer.svg) | Its icon |
| [`test_timer.py`](test_timer.py) | Tests for the time and status words. They need no display |

The timer takes up to 180 minutes. An hour or more is written `2:00:00`, shorter times `59:59`, which is easier to read and to hear.

## Test it

`time_left` and `status` sit above the GTK import, so they run without a display or GTK installed:

```sh
python3 -m unittest -v
```

## Put it in the launcher

From this folder:

```sh
install -D timer.py ~/.local/bin/timer
install -Dm644 org.example.Timer.desktop -t ~/.local/share/applications
install -Dm644 org.example.Timer.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

Search for "Timer" in the launcher. If it is listed but doesn't start, log out and in once: `~/.local/bin` may be new.
