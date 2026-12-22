# Plutos developer documentation

A Plutos app is a normal Linux app. Write it in GTK, Qt, Electron or whatever you like. There is no Plutos library to install.

What's different on Plutos is who uses your app. **A person can use it, and so can the assistant they chose.** The assistant reads the names of your buttons and fields, the same names a screen reader says out loud. Most of this documentation is about getting those names right, and about what Plutos does to keep people safe while an assistant works.

## Where to start

| You want to | Read |
|---|---|
| See your own app the way the assistant sees it, in five minutes | [Quick start](quick-start.md) |
| Build a small app from nothing | [Tutorial: a shopping list](tutorial.md) |
| Fix an app you already have | [Give everything a name](name-everything.md) |
| Know when Plutos stops and asks the person | [Actions that need a yes](risky-actions.md) |
| Look something up | [The `pikko` command](pikko-command.md), [limits and rules](limits-and-rules.md) |
| Find out why something doesn't work | [Troubleshooting](troubleshooting.md) |

## What works today

This documentation is for version 0.4.1. Plutos is an early preview, and some of what you may have read about it isn't finished.

| | Version 0.4.1 |
|---|---|
| Run any Linux app on the Plutos desktop | Yes |
| Be found in the Plutos App store, through Flathub, the Snap Store or Ubuntu | Yes |
| Let the assistant find and use your buttons and fields by name | Yes |
| Print what the assistant can read, with `pikko pap dump` | Yes |
| Small personal apps that the assistant writes for someone | Yes, for that person only |
| Offer the assistant commands of your own, such as "export as PDF" | Not yet. It's part of the [Plutos Agent Protocol](protocol.md), an open draft |
| Connect your app to the protocol directly | Not yet |

## What you need

- A computer running the Plutos desktop. The assistant alone, on Ubuntu's own desktop, can't read other apps' windows.
- Any language or toolkit that can make a Linux window and supports accessibility. GTK, Qt, Electron, Firefox and Chromium all do.

Plutos used to be called Pikko. The command, the package and the settings folder still use the old name: `pikko`, `~/.config/pikko`.

## All pages

**Start here**

- [Quick start](quick-start.md)
- [Tutorial: a shopping list](tutorial.md)

**How to**

- [Give everything a name](name-everything.md)
- [Actions that need a yes](risky-actions.md)
- [Keep private things private](private-data.md)
- [Test what the assistant reads](test-your-app.md)
- [Fit into the desktop](fit-the-desktop.md)
- [Publish your app](publish.md)

**How it works**

- [How the assistant uses your app](how-it-works.md)
- [What protects people](safety.md)
- [Apps the assistant makes](made-apps.md)

**Reference**

- [The `pikko` command](pikko-command.md)
- [The screen as JSON](screen-json.md)
- [Roles, states and actions](roles-and-states.md)
- [Limits and rules](limits-and-rules.md)

**Plutos Agent Protocol (draft)**

- [What it is](protocol.md)
- [Messages](protocol-messages.md)
- [Help build it](contribute.md)

**More**

- [Troubleshooting](troubleshooting.md)
- [Words we use](glossary.md)
- [Versions and changes](versions.md)
- [Work on Plutos from a Mac](contributing-on-a-mac.md)

## Get help

- Ask a question or report a mistake in [an issue](https://github.com/plutos-operating-system/plutos-os/issues). A confusing sentence counts as a bug.
- Report a security problem in private. [SECURITY.md](../../SECURITY.md) says how.
