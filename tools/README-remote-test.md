# Remote tests

Runs a shell command on a GitHub Actions runner instead of your own machine.

## When to use it

Any test that needs Docker, the rig, or QEMU, especially when your disk is nearly full.

## How

1. Push your branch (the script refuses if you have unpushed commits, and never pushes for you).
2. Run: `tools/remote-test.sh [--ref REF] [--label TEXT] -- COMMAND...`

   Example: `tools/remote-test.sh --label rig-smoke -- desktop/docker/rig-run.sh ./test.sh`

The script prints the run URL, waits, prints the last 200 lines of the command's log, and exits with the run's status. Logs and any `**/test-artifacts/**` or `os/target/out/**` files are kept as an artifact for 7 days (`gh run download <id>`).

## On our own computers

`--runner remote` (the default of remote-test.yml; the old names `--runner hetzner` and `--runner pikko-box` mean the same) runs the command on the first free slot of the project's own computers instead of GitHub's machines. Set a computer up from the Mac with `tools/box-setup.sh --runner`, and take it off with `--remove-runner`. It has to be on and running Ubuntu; a run waits for it otherwise. Running `--runner` again adds the runners that are missing (`PIKKO_RUNNERS`, three by default) and leaves the others, and any run on them, alone.

Remote tests go to the runners labelled `remote`. Each computer also has a label of its own:

- `hetzner` (the Hetzner computer, three slots): ci.yml's unit jobs for pushes to main, `release/**` and `integration-*`. Every pull request, this repository's and a fork's, runs them on GitHub's `ubuntu-24.04` runners (ADR-0064). Only the third slot (`ubuntu-32gb-hel1-1-pikko-box-3`) also carries `remote`, so remote tests never hold more than one of the three and main always has two. Each test container may use 9 GB.
- `integration` (the home PC, three slots, with KVM, all three also `remote`): ci.yml's full runs, on every push to a `release/**` or `integration-*` branch, and remote tests when a slot is free.

Remote tests may use the home PC, and pull requests may not, because remote-test.yml can only be started by hand (`workflow_dispatch`), which needs write access to the repository; a pull request's code is not trusted that far. No ci.yml job asks for `remote` (workflow-test.sh checks this): the unit jobs ask for `hetzner`, and the full runs for `integration`. The cost: remote tests on the Hetzner computer go one at a time, and a release branch's full run may wait up to about an hour behind remote tests on the home PC. The labels are set on GitHub (Settings, Actions, Runners, or `gh api`), not by box-setup.sh.

Every CI job there starts from an empty workspace, but the build caches (cargo targets and registry, npm, sccache, images keyed by their Dockerfile) are shared between runs on one computer. That is acceptable only because nothing that signs or publishes runs there: releases, the testing channel and the add-on signing build and sign on GitHub's runners. What keeps a fork's pull request off these computers is the repository's rule that every outside contributor's run needs approval; never approve one that changes `.github/`.

## Limits

- About 14 GB or more of free disk after cleanup.
- 5-hour cap per run.
- KVM may or may not be available; the log says "KVM: usable" or "NOT usable".
- Only people with write access can start runs.

## Public results

This repo is public, so run logs and artifacts are public. Never put secrets in a command or in test output.
