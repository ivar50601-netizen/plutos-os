# Troubleshooting

## The command

### "I couldn't reach the assistant. Is it running?"

`pikko` talks to the assistant, a service called `pikko-agentd`. This means the service isn't running. See whether it is, and why it stopped:

```sh
systemctl --user status pikko-agentd
```

Start it again with:

```sh
systemctl --user restart pikko-agentd
```

It starts by itself at every login, and again after a crash. If it keeps stopping, [open an issue](https://github.com/plutos-operating-system/plutos-os/issues/new) with what `status` shows.

On a Mac, the service is started by Homebrew: `brew services restart pikko`.

### "I couldn't find where the assistant listens"

`pikko` looks for the assistant in your session's runtime folder (`$XDG_RUNTIME_DIR`). That folder isn't set under `sudo`, or in some SSH sessions. Commands that talk to the assistant, such as `pikko ask`, need your own session: run them without `sudo`.

### `unrecognized subcommand 'pap'`

Your version is older than 0.4.1. Update Plutos, then try again.

### Screen access is off

Run `pikko screen-access on`, or switch it on in Settings.

### "I can't reach the screen yet because the desktop isn't ready"

The command works only inside the Plutos desktop. If you're there, wait a moment after signing in and try again. Over SSH, or on another desktop, it won't work.

### "The screen is too big to print at once"

Print one window: `pikko pap dump --window "TITLE"`.

### The list is empty

`--window` needs the whole title, with the same capitals. Look at the titles with:

```sh
pikko pap dump | jq -r '.[].nodes[] | select(.role == "Window") | .name'
```

## The window is missing or empty

Plutos hides a window that it can't read completely. Go through these in order.

1. **Is it minimised?** Minimised windows aren't read.
2. **Is the word "Private" or "Incognito" in its title, or is it a browser's private window in another language?** Then it's hidden on purpose, also when the word is part of a longer title.
3. **Is it on the person's own list?** Look in `~/.config/pikko/never-show.toml`.
4. **Does the app answer?** If it does slow work on its main thread, it can't answer in time. Move that work to another thread.
5. **Is it very large?** A table that puts every row in the window can go over the [limits](limits-and-rules.md#reading-a-window). Use a control that makes only the visible rows.
6. **Do two processes own it?** If two of your processes register with the accessibility bus under the same app, Plutos can't tell which one the window belongs to.
7. **Was it started in an unusual way?** In a container or through a wrapper, the window and the app can end up with different process ids. Start it from its launcher and look again.

## A part has no name

See [Give everything a name](name-everything.md). The usual reasons are a button that shows only a picture, and a label that stands next to a field without being tied to it.

## A part isn't in the list at all

You probably draw it yourself. Toolkits describe only their own controls. Use a real control, or [describe yours](name-everything.md#things-that-can-be-ticked-opened-or-chosen).

## An Electron app shows almost nothing

Start it with `--force-renderer-accessibility`. If that helps, call `app.setAccessibilitySupportEnabled(true)` in your app.

## Plutos asks about a harmless button

Its name has one of the [words that make Plutos ask](limits-and-rules.md#words-that-make-plutos-ask). "Order by name" has "order" in it, for example. "Sort by name" says the same without it.

## Plutos asks at every key press

Your app id has a word in it that Plutos takes for a terminal, such as `console`. See [apps that run commands](limits-and-rules.md#apps-that-run-commands).

## Plutos doesn't ask when it should

Say what the button does, with one of the words on the list. If it already does, please [tell us](https://github.com/plutos-operating-system/plutos-os/issues/new). If something was sent, deleted or paid without a question, [report it in private](../../SECURITY.md).

## The assistant stops with "This needs you"

It reached something that only a person may do: a password, a secret code, card details, or a sign-in page. Check your window's title too. If it still says "Sign in" after signing in, the assistant stays locked out.

## The assistant presses something twice

It didn't notice that the first press worked. Write the result down in words, where it stays for a while.

## The app isn't in the launcher, or has no icon

Check the launcher with `desktop-file-validate`. Its file name and the icon's must be your app id. [Fit into the desktop](fit-the-desktop.md) has the folders.

## Still stuck?

[Open an issue](https://github.com/plutos-operating-system/plutos-os/issues/new) with your toolkit and its version, and what `pikko pap dump` prints for the part that's wrong. Look through the output first: it holds the text of your window.
