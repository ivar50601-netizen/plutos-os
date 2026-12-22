<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/images/logo-on-dark.png">
  <img src="brand/images/logo-on-light.png" alt="Plutos" width="300">
</picture>

### The desktop that makes your apps

Plutos is a free, open-source Linux desktop for people who'd rather ask than click through menus. Ask for what you need, see what it will do, and say yes. Its assistant uses apps by name, not by guessing from screenshots, and sending, deleting and spending always wait for you.

[![CI](https://github.com/plutos-operating-system/plutos-os/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/plutos-operating-system/plutos-os/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/plutos-operating-system/plutos-os?label=release&color=1F4FC4)](https://github.com/plutos-operating-system/plutos-os/releases/latest)
[![License: Apache 2.0](https://img.shields.io/github/license/plutos-operating-system/plutos-os?color=0E1116)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)](core/)
[![Ubuntu 26.04](https://img.shields.io/badge/Ubuntu-26.04-E95420?logo=ubuntu&logoColor=white)](#ubuntu-2604)
[![Pull requests welcome](https://img.shields.io/badge/PRs-welcome-3E7D5A)](CONTRIBUTING.md)

[Website](https://plutos-os.com) ·
[Install](#install) ·
[Agent Protocol](#the-plutos-agent-protocol) ·
[Roadmap](#roadmap) ·
[Contributing](#contributing)

<img src="brand/images/demo.gif" alt="Making an app in Plutos: asked for an expense tracker, it says what the app could reach, waits for Make it, then adds 4.50 for coffee by pressing Add by name. An invoice window then shows the named list the assistant reads." width="800">

<sub>Design preview of the first public image. Making apps and PAP are being tested and aren't in a release yet. [What works today](#what-works-today).</sub>

</div>

> [!NOTE]
> **Plutos OS is an early preview (pre-1.0).** The assistant is released for Ubuntu and the Mac. The full desktop is being tested on real laptops, so try it on a spare computer first.

## What works today

| | Status |
|---|---|
| The assistant and the `pikko` command on Ubuntu 26.04 (and beside macOS) | **Released**, [0.4.1](https://github.com/plutos-operating-system/plutos-os/releases/latest) |
| The whole desktop, making apps, and the [Plutos Agent Protocol](#the-plutos-agent-protocol) | **In testing.** All three come out together in the first public image |
| Plutos Browser, where the assistant works on the websites you allow | **Being built** |
| The phone app and jobs that run while you're away | **Next**, after an outside security review |

## What is Plutos OS?

Plutos OS is a free desktop operating system for everyone, built on Ubuntu. Its home screen is a conversation: you ask, and the work comes back as cards you can open, approve or undo. Windows, files, apps and settings are all still there when you want them.

| You say | What happens |
|---|---|
| "Free up space" | It lists exactly what it would move, waits for your OK, and puts it all back if you change your mind. |
| "Find the holiday budget" | The file appears in the conversation, ready to open. |
| "Make 3 slides about my bakery" | A presentation is made for you, ready to export to PowerPoint or PDF. |
| "Make an expense tracker" | A small working app is made on the spot, and you can keep it or change it. (In testing.) |

"Free up space" works with no AI model at all. Finding files by asking needs a model, and making documents and apps needs a cloud one: see [Choose your model](#choose-your-model).

## Why Plutos

- **It asks first.** Every action has a permission level, and you decide what it may do without asking.
- **You can go back.** Changes are recorded, and cleaned-up files wait in a safe place until you empty it.
- **Your secrets stay yours.** It never types passwords or approves payments. Keys live in the system keyring.
- **Private when you want it.** One switch keeps everything on your device. Answers are labelled "on this device" or "cloud".
- **You choose the model.** Run one locally, or use your own key with a monthly spending limit.
- **Free and open.** Apache-2.0, no ads, and no selling your data.

<table>
  <tr>
    <td width="50%"><img src="brand/images/review.jpg" alt="A review card listing five changes to files, each with Open and Undo"></td>
    <td width="50%"><img src="brand/images/signin.png" alt="The Plutos sign-in screen: a large clock, a person’s name and the password field"></td>
  </tr>
  <tr>
    <td><b>Review</b>: check what a background job did, and undo one change or all of them. Part of agent mode, which is off by default while it is tested.</td>
    <td><b>Sign in</b>: the desktop has its own look from the first screen.</td>
  </tr>
</table>

<p align="center"><img src="brand/images/home.jpg" alt="The Plutos home screen: a morning brief, a spreadsheet that was asked for, a card asking before it deletes 14 old installers, and a list of running jobs on the left" width="900"></p>

<sub>Screenshots are the real interface with sample data.</sub>

## The Plutos Agent Protocol

Most assistants that use a computer work from pictures: take a screenshot, guess where the button is, click, look again. The **Plutos Agent Protocol (PAP)** lets an app tell the assistant what is on screen as a live, named tree, so it reads text and presses "Save" by name.

```mermaid
flowchart LR
  A["App<br/>publishes its tree"] -->|"only what changed"| G["Gate<br/>hides secrets, checks rights"]
  G -->|"short text"| M["Assistant"]
  M -->|"press Save"| R["Your rules<br/>ask first, undo"]
  R -->|"named action"| A
```

| Each step | Working from screenshots | PAP design target |
|---|---|---|
| What the model reads | An image, about 1,500 tokens | A text diff, about 125 tokens |
| Time | About 5.5 seconds | About 0.9 seconds |
| How it acts | A guessed point on the screen | A named action on a real control |
| Works offline | No | Yes, with a local text model |

These figures are **calculated, not measured yet**. The benchmark that will replace them is [in the repository](desktop/docker/rig/bench/).

**Safe by design**

- Every action carries a risk: read, change, send, delete or spend. An app can't lower its own risk to skip a question.
- Passwords and private windows are removed before the model sees anything.
- Sending, deleting and paying never fall back to a guessed click.

**Where it is today.** The schema, the tree and diff engine, and support in Plutos's own apps are in `main`, switched off by default. The Wayland protocol and shared-memory transport are being built now.

**Make your app work with it.** Start from the [shopping list](examples/shopping-list/) or the [timer](examples/timer/), small apps the assistant can use. It works today, with any Linux app.

**Build with us.** PAP is an open draft under Apache-2.0, and it isn't tied to Plutos's own apps. We're looking for people to own a GTK, Qt or web provider, or the conformance tests. Start with the [schema](core/pap-schema/proto/pap-v1.proto) and the [conformance app](core/pap-conformance/).

## Install

The project was called Pikko before, so the package and the command are still named `pikko`.

### Ubuntu 26.04

This adds the assistant to the Ubuntu you have. Your files, apps and settings stay as they are.

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://plutos-operating-system.github.io/plutos-os/pikko-archive-keyring.gpg | sudo tee /etc/apt/keyrings/pikko.gpg >/dev/null
printf 'Types: deb\nURIs: https://plutos-operating-system.github.io/plutos-os\nSuites: stable\nComponents: main\nSigned-By: /etc/apt/keyrings/pikko.gpg\n' | sudo tee /etc/apt/sources.list.d/pikko.sources
sudo apt update && sudo apt install pikko
```

Log out and in again, or run `systemctl --user start pikko-agentd`. To remove it, run `sudo apt purge pikko`.

### Mac

On a Mac, Plutos is an assistant beside macOS. It does not replace it.

```sh
brew install plutos-operating-system/plutos/pikko
brew services start pikko        # starts now and at every login
brew install brightness          # optional: lets Plutos change screen brightness
```

### Try it

```sh
pikko ask "free up space"     # shows what it would move, then waits
pikko approve <id>            # say yes, with the id it printed
pikko undo                    # put everything back
pikko history                 # see what has been done
```

### The full desktop

The USB image runs without installing, or installs beside Windows or on the whole disk. It needs a 64-bit Intel or AMD PC with 8 GB of memory and about 41 GB of free disk. The first public image will be linked here once it is signed. Until then, you can build it from [`os/image`](os/image/).

### Choose your model

| | What you need | What it does |
|---|---|---|
| **No model** | Nothing | Everyday requests such as volume, brightness and "free up space" |
| **On your device** | [Ollama](https://ollama.com) with a model that can call tools | Understands requests in your own words, offline |
| **Cloud** | Your own [OpenRouter](https://openrouter.ai) key, added in Settings on the full desktop | Writes documents, makes apps and reads the screen, within your monthly limit |

`pikko device-only on` keeps everything on your computer.

<details>
<summary><b>Automatic updates</b></summary>

<br>

Updates are on by default. After one, the assistant restarts when it is idle, never in the middle of a request.

- **Ubuntu:** updates arrive through Ubuntu's own `unattended-upgrades`. Turn them off with `sudo pikko updates off`.
- **Mac:** the assistant checks about every six hours and runs `brew upgrade`. The check sends nothing about you or your computer. Turn it off with `pikko updates off`.

`pikko updates` shows whether they are on, your version and the last check. If you have version 0.2, update once by hand; after that it updates itself.

</details>

## How it works

```mermaid
flowchart LR
  You(["You"]) --> UI["Desktop, command<br/>or Mac"]
  UI --> D["agentd<br/>the assistant's core"]
  D --> P{"Permission<br/>level"}
  P -->|"safe"| T["Typed tools<br/>files, apps, sound, storage"]
  P -->|"risky"| Q["Asks you first"] --> T
  T --> H["History and undo"]
  D <--> L["Local or<br/>cloud model"]
```

The model never gets a command line. It can only pick from a fixed list of typed tools, and `agentd` decides whether each one runs, asks or is refused.

| Folder | What is in it |
|---|---|
| [`core/`](core/) | `agentd`, the `pikko` command, tools, undo, models and the PAP libraries (Rust) |
| [`desktop/`](desktop/) | The shell, sign-in, built-in apps and their interface (Rust and TypeScript) |
| [`os/`](os/) | The USB image, installer, updates and recovery |
| [`windows/`](windows/) | The Windows program that moves a PC's files and Wi-Fi over to Plutos |
| [`examples/`](examples/) | Small apps the assistant can use, to start your own from |
| [`brand/`](brand/) | The logo and the README's pictures |
| [`tools/`](tools/) | Scripts for CI and for running every check locally |
| [plutos-mobile](https://github.com/plutos-operating-system/plutos-mobile) | The phone app, not published yet (React Native), in its own repository |

## Roadmap

| Version | What | Status |
|---|---|---|
| **0.3** | The assistant and the `pikko` command on Ubuntu and the Mac | Released |
| **0.4** | The whole desktop (conversation home, built-in apps, Office files, installer), making apps, and PAP, together in the first public image | 0.4.1 out, the disk image is in testing |
| **0.5** | The phone app and agent mode for everyone, after an outside security review | Next |
| **1.0** | Ready for everyday use | Planned |

The [Plutos Agent Protocol](#the-plutos-agent-protocol) is being built alongside these.

## Contributing

Help is welcome, whether you write code, design, test on your laptop or translate. Knowledge of Wayland, GTK or Qt, Ubuntu packaging, local models and accessibility is especially useful. Start with [CONTRIBUTING.md](CONTRIBUTING.md). The [good first issues](https://github.com/plutos-operating-system/plutos-os/labels/good%20first%20issue) are small and say where to look, or [open an issue](https://github.com/plutos-operating-system/plutos-os/issues) to say what you'd like to work on. Everyone here follows the [Code of Conduct](CODE_OF_CONDUCT.md).

To try the core safely, with pretend tools and a pretend home folder:

```sh
cd core
cargo test --workspace
cargo run -p agentd -- --socket /tmp/pikko/agentd.sock --fake-system &
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock ask "free up space"
```

## Security

Please don't open a public issue for a security problem. [SECURITY.md](SECURITY.md) explains how to report one privately.

## License

Plutos OS is licensed under [Apache-2.0](LICENSE). It includes other open-source projects under their own licences, listed in [NOTICE](NOTICE) and in full in [THIRD-PARTY-NOTICES.txt](core/packaging/THIRD-PARTY-NOTICES.txt).

<sub>Windows and PowerPoint are trademarks of Microsoft, Ubuntu of Canonical, and Mac and macOS of Apple. Plutos OS is not affiliated with or endorsed by any of them.</sub>
