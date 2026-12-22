# PAP benchmark harness

This folder measures the screenshot loop (0.4.0) against the text-first PAP
loop on the practice app. It records tokens, speed, success, fallbacks and
the input helper's CPU, memory and wakeups. It was built in stage 1 (Task 7)
and is reused in stages 2 to 7.

| File | What it is |
|---|---|
| `tasks.json` | The fixed task list: id, practice page (or `app:<name>`, a built-in app), goal, the paths it runs on, success lines, and the questions to approve |
| `run_bench.sh` | Runs every task on each path, each run its own `pikko do` session |
| `sample_helper.py` | Samples the helper from `/proc` at 10 Hz |
| `report.py` | Prints the markdown table; `--per-task` prints one line per task and path; `--self-test` checks its arithmetic |
| `../../cc-tests/scripts/bench-<task>-<path>.json` | The scripted model's answers, one file per task and path |
| `../../cc-tests/t_pap_bench.sh` | The CI smoke: one scripted run of everything |

## The web bench (Task 44h)

`web/` compares the two ways the assistant reads a page in Firefox: the
accessibility bridge, and the Plutos add-on with its native host. Five tasks
on local pages (`web/serve.py`): find and open, fill a form, a 2,000-row
table, a long article, and a page that changes while it is read. Each runs
in a fresh Firefox ESR profile, both ways, alternating, with agentd's bench
log on and the helper and Firefox's whole process tree sampled.
`web/report_web.py` prints the tables and says whether the add-on meets its
bar.

```sh
desktop/docker/ui-run.sh bash -c "npm ci && PIKKO_UI_ONLY=addon node build.mjs && npm run build:test"
os/pikko-labwc/build-run.sh --test-hooks
desktop/docker/rig-run.sh true
docker build -t pikko-rig-webbench -f desktop/docker/rig/bench/web/firefox.Dockerfile os/image/apt
RIG_IMAGE=pikko-rig-webbench desktop/docker/rig-run.sh desktop/docker/rig/bench/web/run_web.sh --runs 3
```

`--model local` uses the on-device model Task 39 measured instead of the
scripted one (`PAP_WEB_MODEL=DIR`, filled by `rig/offline/fetch_model.sh`).
The scripts for the scripted model are `cc-tests/scripts/bench-web-<task>.json`,
the same for both ways.

Firefox opens maximised and without its preloaded new-tab page: as it comes,
neither way can act in it (design section 10, "Found on the way").
`PAP_WEB_UNMAXIMISED=1` and `PAP_WEB_PRELOAD=1` put Firefox's defaults back.
`PAP_WEB_DIAG=1` prints the windows, the accessibility apps, the native
host's traffic and the add-on's messages (on a copy of the add-on that logs
them; never shipped). `--tasks probe` runs a task that only tries a few
actions, to see what each way allows.

## Running it

### Scripted, in the rig (CI, or any machine with Docker)

The scripted model calls no model and spends nothing. It gives the protocol
side's numbers: read, build, action, settle, bytes, success, fallbacks and
laptop cost. Tokens say "no data".

```sh
chmod -R a+rwX desktop/ui
desktop/docker/ui-run.sh npm ci
desktop/docker/ui-run.sh npm run build
os/pikko-labwc/build-run.sh --test-hooks
desktop/docker/ui-run.sh npm run build:test
desktop/docker/rig-run.sh desktop/docker/rig/bench/run_bench.sh --runs 5 --model script
```

The report is printed at the end and saved as `out/<time>-script/report.md`,
with the per-task table beside it in `per-task.md`.

### Stage 4: wait-for latency (Task 30)

```sh
desktop/docker/rig-run.sh desktop/docker/rig/bench/run_bench.sh --stage 4 --runs 5 --model script
```

This runs every task, plus `notes-trip`: Notes, the built-in app, on the
PAP path only, fresh for each run, read over its own ring as
`t_pap_offline.sh` reads it. Its test build (`pikko-app` with test hooks)
stamps each idle frame with the time it was sent
(`Settle.test_sent_unix_us`), and agentd logs the time from that frame to
its wake. The practice pages send no idle frames, so their settles are the
helper looking again, and the report sets the two side by side.

`--model cloud` skips the built-in app tasks: an installed app sends no
stamps, and the harness never touches the person's own notes. On the
reference laptop, stage 4 needs a test-hooks build of `pikko-app` and the
rig's way of starting it; that run is still to do.

### With the real model, on the 8 GB reference laptop (Task 8)

This run spends real money, so the founder approves the spend first. It never
runs in CI or in a container; the script refuses there.

The practice pages are not one of Plutos's apps, so the first pap run on a
laptop gets their first-use question ("Let Plutos see and use CcPractice?").
The harness answers it Always, once, and says so for that run (its first
steps used pictures). Remove `[apps."org.pikkoos.CcPractice"]` from
`~/.config/pikko/pap-rights.toml` afterwards if you like. In the rig the
practice app is allowed from the start (`rig/pap-rights.toml`).

1. Install the branch build.
2. Run (the harness sets the `[pap]` keys it needs, for each run):

   ```sh
   desktop/docker/rig/bench/run_bench.sh --runs 5 --model cloud
   ```

The harness uses the running agentd and whatever cloud vision model it already
uses. It never reads, prints or logs a key. It opens the practice pages on
your desktop, so leave the mouse and keyboard alone while it runs: any input
pauses the session. When it ends, or on Ctrl-C or `kill`, it puts your
`config.toml` back as it was.

**If it is killed with SIGKILL** (`kill -9`, or the machine stops), it can't
clean up: `config.toml` keeps the `[pap]` keys it set (`bench_log`,
`bench_task`, `bench_run` and `text_loop`), and every session goes on
writing its timings to `bench_log`. To undo it, copy back the saved file the
script named when it started
(`$TMPDIR/pap-bench.XXXXXX/config.toml.orig`), or delete those lines from
the `[pap]` table yourself, then restart agentd.
The practice app needs Python's GTK 4 and WebKitGTK 6 bindings
(`python3-gi`, `gir1.2-gtk-4.0`, `gir1.2-webkit-6.0`).

### Options

| Option | Default | What it does |
|---|---|---|
| `--runs N` | 5 | Runs of each task on each path |
| `--paths screenshot,pap` | both | Which loops to run |
| `--model script\|cloud` | `script` | The pretend model, or the real one |
| `--tasks id,id` | every task up to `--stage` | Run only these tasks |
| `--stage N` | 1 | Run the tasks of stages 1 to N, and print stage N's rows |
| `--out DIR` | `bench/out/<time>-<model>` | Where everything goes; it must be new |
| `--idle-s S` | 60 | Seconds of the idle sample after each path; 0 skips it |

`PAP_BENCH_RUN_TIMEOUT` (seconds, default 240) stops a run that never ends; it
is recorded as `Timeout`.

To print the table again from a folder:

```sh
python3 desktop/docker/rig/bench/report.py OUT --stage 1
python3 desktop/docker/rig/bench/report.py OUT --per-task
```

The per-task table has, for each task and path: success, end phases, steps a
run, seconds a step, read and act (mean and p95), build, settle, bytes a step,
picture steps and fallbacks.

## What one run does

1. **Config.** It writes agentd's `[pap]` table and keeps any other `[pap]`
   keys there, such as tuning values. It sets:
   - `text_loop` to true on the PAP path, false on the screenshot path;
   - `bench_log` to `OUT/steps.jsonl`;
   - `bench_task` and `bench_run` to the run's labels.

   Each session reads `[pap]` when it starts. In script mode, agentd starts
   fresh for each run, with that path's script.
2. **Page.** It opens the task's practice page with `--log`.
3. **Session.** It runs `pikko do "<goal>"` and approves the start question.
4. **Helper sample.** It samples the helper (`pikko-input-helper`, the child of
   agentd) until the session ends.
5. **Questions.** The session's questions are approved when they hold all of
   the task's `approve` words; any other question is declined. For example,
   mail-send approves the Send card.
6. **Judging.** It judges the run against the practice log and the end phase,
   then appends one line to `OUT/runs.jsonl`.

After each path's last run, it samples the helper for `--idle-s` seconds with
no session. In the real build the helper closes after 30 s idle; the sample
then ends `gone`, and the helper costs nothing from then on.

## The files in OUT

### `steps.jsonl`: agentd's bench log

The bench log has one line per step (`computer::bench::StepTiming`):

```json
{"path":"pap","task":"list-150","run":1,"step":3,"read_ms":1.5,"redact_ms":0.3,
 "model_ms":640.0,"act_ms":4.0,"settle_ms":180.0,"settle_reads":4,
 "settle_read_ms":120.5,"settle_changes":1,"idle_wake_ms":null,
 "idle_stable_ms":null,"prompt_tokens":321,"screen_bytes":77,
 "picture":false,"fallback":null}
```

**Which line is which**
- **Step lines.** A step is one model call.
- **Step 0.** This is the calibration call: one per session, made before the
  first step. It uses the path's own prompt and tools, the goal, an empty
  outline, no picture and no history. Its tokens are the fixed part of every
  call.
- **A yes's action.** When a step asks first and the person says yes, the
  action that follows is logged on a second line. It has the same step
  number and no model call; the report adds the two lines together.

**What each field measures**
- **read_ms:** reading the screen. On the screenshot path, that is the
  picture and the element list. On the PAP path, it is the PAP read, plus a
  picture when one goes too.
- **redact_ms:** redacting, and building the outline or diff.
- **act_ms:** checking and doing the action.
- **settle_ms:** the PAP loop's wait for the screen to settle. The screenshot
  loop has none.
- **settle_reads, settle_read_ms, settle_changes:** inside `settle_ms`, the
  settle's calls to the helper: since Task 29 a settle is one `pap_wait` (two
  when the model's own condition can't be waited for), timed here. The helper
  watches the apps' frames itself, so agentd sees no changes and
  `settle_changes` is 0. The next step's `read_ms` is a real read of the whole
  desktop.
- **idle_wake_ms, idle_stable_ms** (stage 4): when an app said idle after the
  step's action began, the time from its idle frame to agentd waking from
  the wait, and from that frame to the screen's last change before it
  settled (null when the frame came before the wait began). Only test builds
  of apps stamp their idle frames, and only test builds of the helper and
  agentd use the stamp (ADR-0038), so both are null anywhere else, and on
  the practice pages.
- **screen_bytes:** what the step sent about the screen. On the screenshot
  path, that is the PNG and the element list. On the PAP path, it is the
  outline or diff text, plus any picture.
- **fallback:** set on the PAP path only, when the action was not done by
  name:
  - `point`: a click at a node's centre;
  - `shortcut`: the verb's shortcut;
  - `guessed_point`: a click at a point over a node the model could have
    named;
  - `picture`: a click at a point over no node.

**Privacy:** the log never holds screen text, names or values. It holds
numbers, two enums, and the task label. `bench_task` only takes 1 to 64 ASCII
letters, digits, dots, dashes or underscores. `computer_bench.rs` and
`t_pap_bench.sh` both test this.

### `runs.jsonl`

`runs.jsonl` has one line per run. It holds the task, path and run, the end
phase, `success`, the missing and unwanted log lines, the seconds the run
took, and how many questions were asked.

### `helper/<path>-<task>-<run>.jsonl` and `helper/idle-<path>.jsonl`

These hold the samples from `sample_helper.py`.

- **CPU:** `utime + stime` from `/proc/<pid>/stat`.
- **Memory:** `VmRSS` from `/proc/<pid>/status`.
- **Wakeups:** voluntary plus nonvoluntary context switches, read per thread
  from `/proc/<pid>/task/*/status` (`tids`). `/proc/<pid>/status` alone counts
  only the main thread, which misses the tokio workers. report.py takes each
  thread's own change, so threads that start or end don't skew it.
- **The end line** says why sampling stopped: `stopped`, `time`, `gone` (the
  helper was seen, then went) or `not found` (it never showed; no header).

### `meta.json`

`meta.json` records the model mode, the run count, the tasks, the date, the
machine (CPU and RAM), and any kept `[pap]` tuning keys.

### `practice/<path>-<task>-<run>.log`

The practice app's lines for each run: `click:`, `field:`, `toggle:`, `row:`
and `scroll:` lines with labels only, never what was typed.

### AT-SPI read counts in `agentd.log`

In script mode the harness sets `PIKKO_ATSPI_STATS=1`, so the helper logs one
line per AT-SPI read: `atspi read: asked A, kept K, changed C, full F`. A is
the objects read in full, K the objects kept from the last read (their states
and extents asked again), C the objects the apps' events said changed, and F
whether everything was read again. Counts only, never names.

### `agentd.log` and `dump/<path>-<task>-<run>/`

These are written in script mode only. `dump/…/outline.txt` is what the
pretend model read last (the element list or the turns), and `last.png` is
the last picture it was shown: practice-app text only, for debugging a script.

## How report.py works out each row

| Row | How |
|---|---|
| Tokens per step (billed) | Mean prompt tokens over the steps that said them; when not all did, the cell says how many |
| Tokens per step (screen) | Billed minus the run's fixed part (never below 0) |
| Tokens per finished task | Sum over a successful run's steps, mean per task over its successful runs, then mean over the tasks finished on both paths only (the cell says how many). Billed and screen, as above |
| Steps per minute | 60,000 over the mean step time. A step's time is read + build + model + action + settle. The settle's own reads (how many, how long, how many changes) show inside it. The time waiting for the person is not counted |
| Task success rate | Successful runs out of runs |
| Fallback rate | PAP steps that sent a picture or had a `fallback`, out of PAP steps |
| Bytes per step | Mean `screen_bytes` |
| Laptop cost (working) | CPU as % of one core (ticks over time), mean and peak RSS, and wakeups per second, while sessions ran |
| Laptop cost (idle) | The same, with no session. A helper seen and then gone is "not running"; one never found is no data |
| Wait-for latency (stage 4) | The PAP path's settles in three groups: an app's stamped idle frame came during the wait (idle to awake, `idle_wake_ms`; idle to stable, `idle_stable_ms`; the settle), or after the action but before the wait (idle to awake and the settle), or not at all, where the helper looked again (the settle). Medians and 95th percentiles by nearest rank; under 20 values the largest in place of the 95th. The groups may be different apps, so no ratio is drawn. Report only |

**Targets**

| Row | Target | Pass when |
|---|---|---|
| Tokens | At least 10 times fewer | Screenshot ÷ PAP ≥ 10 |
| Steps per minute | At least 5 times | PAP ÷ screenshot ≥ 5 |
| Success | Not below the baseline | PAP rate ≥ screenshot rate |
| Fallback | Zero guessed points when the target has a node | No `guessed_point` |
| Idle | Idle unless something changes | Each path's idle helper is at most 1% of one core and at most 1 wakeup a second, or not running |

Bytes and working cost are report only. A row with nothing to go on says
"no data"; the scripted model, for example, reports no tokens. A scripted
run (`--model script`) measures no model, so its speed, success and token
rows say "scripted: not a measurement" in place of pass or miss.

`--stage 2` prints the fallback row. `--stage 3` prints the laptop cost rows,
plus the stage 3 rows (protocol overhead, snapshot time, ring overflow and
resync, invoke round trip) that this harness doesn't measure yet. Those are
**placeholders**: every cell says `placeholder` and the result says
`placeholder: not measured yet (Task 27)`, so nobody reads them as results.
The same goes for stages 6 and 7 (Tasks 37 and 39). `--stage 4` prints the
wait-for latency row.

## Known limits (stage 1)

These were seen on the first scripted runs (CI, 2026-12-16):

- **mail-send can't finish on the PAP path with AT-SPI apps.** Send, delete
  and spend never fall back to input on a bridge node (Task 17), so the
  approved Send hands over.
- **list-150 and the 40-children cap.** A list past `max_children` rows
  keeps the rows that matter: the ones holding the focus or a selection
  (and their neighbours), the ones on screen, and the ones the goal names
  ("Item 150"); each gap is one `… <n> more rows` line. A row off the
  window says `offscreen`, so the scripted run scrolls until Item 150's
  line no longer does, then clicks it.
- **A window too slow to read** (its app doesn't answer, or the read runs
  out of time) gets a picture step, as the screenshot loop takes it; the
  session goes on. A read that fails, or a settle read that fails, does the
  same. Such a step is logged on the PAP path with `picture: true`.
- **The screenshot loop lists rows the list clips.** The helper's element
  list holds every row on the screen, even the rows below the list's
  viewport, so a row is "shown" before it can be clicked. The scripted
  list-150 run on the screenshot path scrolls twice more once Item 150 is
  listed (3 notches are about 150 px in the rig's 1440x900 screen and 480x360
  window). A real model sees the picture.
- **The scripted model has no token counts.** Only `--model cloud` fills the
  token rows.
