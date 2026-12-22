# The `pikko` command

`pikko` talks to the assistant from a terminal. The name comes from before Plutos was called Plutos. This page lists every command in version 0.4.1.

`pikko --help`, and `--help` after any command, shows the same on your computer.

## For people who make apps

| Command | What it does |
|---|---|
| `pikko pap dump` | Prints the screen as the assistant can read it, as [JSON](screen-json.md) |
| `pikko pap dump --window "TITLE"` | The same, for windows with exactly this title |
| `pikko screen-access` | Says whether the assistant may see and use the screen |
| `pikko screen-access on` or `off` | Changes it |
| `pikko do "GOAL"` | Asks the assistant to do something on the screen |
| `pikko do --even-while-sharing "GOAL"` | The same, also while the screen is shared or a call is on |
| `pikko stop` | Stops what it's doing on the screen |
| `pikko look` | Looks at the screen and says what's there. Add `--window "TITLE"` for one window |

`pap dump` uses no model and sends nothing off the computer. `do` and `look` use the model that the person connected.

## Asking, and answering

| Command | What it does |
|---|---|
| `pikko ask "TEXT"` | Asks for something |
| `pikko pending` | Lists what is waiting for a yes or a no. `--ids` prints only the ids |
| `pikko approve ID` | Says yes |
| `pikko decline ID` | Says no |
| `pikko history` | Shows what has been done |
| `pikko undo` | Puts back the last change that Plutos made |

## Settings

| Command | What it does |
|---|---|
| `pikko tiers` | Shows what the assistant may do on its own |
| `pikko tiers set ACTION "just does it"` | Also `"asks first"` and `off`. Actions that send, delete or spend never go below "asks first" |
| `pikko tiers ok` | Confirms your settings after Plutos found them damaged |
| `pikko device-only on` or `off` | With `on`, nothing goes to a model outside this computer |
| `pikko models` | Shows the model that reads the screen |
| `pikko models set KEY ID` | Chooses it |
| `pikko updates` | Shows whether Plutos updates itself |
| `pikko updates on` or `off` | Changes it. `off` needs `sudo` |
| `pikko updates channel stable` or `testing` | Which versions you get. Needs `sudo` |
| `pikko updates now` | Updates right away. Needs `sudo` |
| `pikko empty-staging` | Deletes for good what "Free up space" put aside. It asks first |

## Tab completion

| Command | What it does |
|---|---|
| `pikko completions bash` | Prints what bash needs to finish `pikko` commands when you press Tab. Also `zsh` and `fish` |

For bash, save it where bash looks: `pikko completions bash > ~/.local/share/bash-completion/completions/pikko`, then open a new terminal.

## Options

| Option | What it does |
|---|---|
| `--socket PATH` | Where the assistant listens. It's found by itself, so you need this only for tests. `PIKKO_SOCKET` does the same |
| `--help` | Help for the command |

## How a command ends

| Code | Meaning |
|---|---|
| `0` | It worked |
| `1` | Something went wrong, such as the assistant not running |
| `2` | Plutos refused, or the command was written wrongly |

Results go to standard output, and errors to standard error.

## Is there an API?

Not one to build on yet. The command talks to a service called agentd over a local socket, one JSON object per line. That format is for Plutos's own programs, and it isn't a promise to anyone else. In scripts, use the command.
