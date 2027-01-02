# Shopping list

A small GTK 4 app that a person and an assistant can both use. The [Qt version](../shopping-list-qt/) does the same with PySide6.

## Run it

On Ubuntu or the Plutos desktop:

```sh
sudo apt install python3-gi gir1.2-gtk-4.0
python3 shopping_list.py
```

A window opens with a field, a button with a plus sign, and "The list is empty".

## What's here

| File | What it is |
|---|---|
| [`shopping_list.py`](shopping_list.py) | The whole app. The comments marked 1 to 5 are the five things that make it work for people and assistants alike |
| [`org.example.ShoppingList.desktop`](org.example.ShoppingList.desktop) | Its launcher |
| [`org.example.ShoppingList.svg`](org.example.ShoppingList.svg) | Its icon |

## Put it in the launcher

From this folder:

```sh
install -D shopping_list.py ~/.local/bin/shopping-list
install -Dm644 org.example.ShoppingList.desktop -t ~/.local/share/applications
install -Dm644 org.example.ShoppingList.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

Search for "Shopping list" in the launcher. If it is listed but doesn't start, log out and in once: `~/.local/bin` may be new.
