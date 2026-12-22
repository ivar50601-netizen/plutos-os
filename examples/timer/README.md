# Timer

A countdown with a name, a second example after the [shopping list](../shopping-list). It shows a few more things: a number field, a button whose name changes with what it will do, and a reset that asks first while the timer runs.

## Run it

On Ubuntu or the Plutos desktop:

```sh
sudo apt install python3-gi gir1.2-gtk-4.0
python3 timer.py
```

A window opens with a name, minutes, Start and "Tea: 5:00, not started".

## What's here

| File | What it is |
|---|---|
| [`timer.py`](timer.py) | The whole app. The comments marked 1 to 5 are what it adds to the shopping list |
| [`org.example.Timer.desktop`](org.example.Timer.desktop) | Its launcher |
| [`org.example.Timer.svg`](org.example.Timer.svg) | Its icon |

## Put it in the launcher

From this folder:

```sh
install -D timer.py ~/.local/bin/timer
install -Dm644 org.example.Timer.desktop -t ~/.local/share/applications
install -Dm644 org.example.Timer.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

Search for "Timer" in the launcher. If it is listed but doesn't start, log out and in once: `~/.local/bin` may be new.
