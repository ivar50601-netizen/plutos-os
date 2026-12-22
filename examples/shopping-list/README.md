# Shopping list

A small GTK 4 app that a person and an assistant can both use. It's the example in the [developer tutorial](../../docs/developers/tutorial.md), which walks through the code.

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

To put it in the launcher, follow [step 6 of the tutorial](../../docs/developers/tutorial.md#6-put-it-in-the-launcher).
