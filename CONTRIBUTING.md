# Contributing

Thanks for helping. Plutos OS is pre-1.0, so there is plenty to shape. You don't have to write code: testing on your own laptop, design, words and translation help just as much.

## Good places to start

- **Test it.** Try the assistant, then [open an issue](https://github.com/plutos-operating-system/plutos-os/issues) with what you did, what you expected and what happened.
- **Fix something small.** An unclear message or a missing test is a fine first pull request.
- **Build an app.** The [shopping list](examples/shopping-list/) is a small one that people and assistants can both use.
- **Build part of the Plutos Agent Protocol.** A GTK or Qt provider, a library for web apps, or the conformance tests.

For anything large, open an issue before you start, so nobody's work is wasted.

## Your first pull request

Issues labelled [good first issue](https://github.com/plutos-operating-system/plutos-os/labels/good%20first%20issue) are small and say which files to look at. Most take an hour or two. Comment on one to say you're taking it, so two people don't do the same work. If you get stuck, ask in the issue: questions are welcome, and nobody minds a draft pull request that isn't finished.

Issues labelled [help wanted](https://github.com/plutos-operating-system/plutos-os/labels/help%20wanted) are bigger, like a whole app. Talk to us in the issue before you start one.

## Set up

You need [Rust](https://rustup.rs) 1.93.1, the version CI uses (`rustup toolchain install 1.93.1 --component clippy,rustfmt`). Tests of the desktop also need Docker; the interface is built and tested inside it, so you don't need Node on your computer.

```sh
# The assistant's core, on Linux or a Mac
cd core && cargo test --workspace

# The interface, from the repository root
desktop/docker/ui-run.sh npm ci
desktop/docker/ui-run.sh npm run build:test
desktop/docker/ui-run.sh npx playwright test
```

On a Mac, the core, the `pikko` command and the desktop's logic build and test as on Linux, once Apple's command-line tools are installed (`xcode-select --install`). The desktop itself, its screens and the full system test need Linux.

`agentd --fake-system` uses pretend tools and a pretend home folder, so it is safe to run anywhere. [`core/README.md`](core/README.md) has an example. `tools/full-test.sh` runs everything CI checks, on a Linux x86_64 machine with Docker and KVM.

## Before you open a pull request

Run the checks for the part you changed. CI runs the same ones and fails on any warning.

```sh
# Rust, here for core/. For desktop/ and os/, .github/workflows/ci.yml lists the packages CI checks.
cargo fmt --manifest-path core/Cargo.toml --all --check
cargo +1.93.1 clippy --manifest-path core/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo +1.93.1 test --manifest-path core/Cargo.toml --workspace --locked

# The interface
desktop/docker/ui-run.sh npm run lint
desktop/docker/ui-run.sh npm run typecheck
```

Commit `Cargo.lock` and `package-lock.json` when you change a dependency, since CI builds with `--locked` and `npm ci`. Then run `tools/third-party-notices.sh` and commit the notices file it updates; CI fails when that file is out of date.

## Pull requests and commits

- Make a branch from `main` and open the pull request against `main`. The template asks what changed, why, and how you tested it.
- Start each commit's first line with the part you changed, then what changed, in under 72 characters: `Clock: snooze for 10 minutes`, `pikko: add --version`. Explain why in the body if it isn't obvious.
- CI runs on every pull request. If a check fails and you can't see why, say so in the pull request and we'll help.
- A maintainer reviews every pull request. Expect questions, not a quick merge, for anything that touches safety or permissions.

## Ground rules

- **Safety first.** Code that changes the system goes through the permission levels and can be undone. Pull requests that let the AI run free-form shell commands won't be merged.
- **Plain language.** Everything a person sees is written for someone who has never used Linux.
- **Small pull requests.** Say what changed, why, and how you tested it. Add a test for a bug you fix.
- **Be kind.** Disagree with ideas, not people. Everyone here follows the [Code of Conduct](CODE_OF_CONDUCT.md).

Security problems go through [SECURITY.md](SECURITY.md), never a public issue.

## Licence of contributions

By contributing you agree that your contribution is licensed under the [Apache-2.0](LICENSE) licence.
