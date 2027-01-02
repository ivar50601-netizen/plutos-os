#!/usr/bin/env python3
"""The PAP benchmark's report (Task 7): one markdown table of the spec's
Benchmarks rows, screenshot loop against the PAP loop.

  report.py OUT [--stage 1] [--stage 2 ...]
  report.py OUT --per-task
  report.py --self-test

OUT is run_bench.sh's folder:
  steps.jsonl       agentd's bench log ([pap] bench_log): one line per step
  runs.jsonl        one line per run: task, path, run, phase, success
  helper/*.jsonl    sample_helper.py's samples: <path>-<task>-<run>.jsonl while
                    a session works, idle-<path>.jsonl with no session
  meta.json         how the bench was run (model, runs, machine)

How each row is worked out (see README.md):
- A step is one model call. Lines with the same path, task, run and step are
  one step (a yes's action finishes its step on a second line); step 0 is
  the run's calibration call, whose tokens are the fixed part.
- Tokens: billed is the model's prompt tokens; screen is billed minus the
  run's fixed part (never below 0), averaged over the steps that said their
  tokens (the cell says how many did when not all). Per finished task is the
  sum over a successful run's steps, averaged per task, then over the tasks
  finished on both paths only (the cell says how many).
- Steps per minute: 60,000 over the mean step time, the sum of read, build
  (redact, outline or diff), model, action and settle. The settle's own
  reads of the screen (how many, how long) are shown inside it.
- A scripted run (model script) measures no model: its speed, success and
  token rows say "scripted: not a measurement" in place of pass or miss.
- Success: the runs whose practice-app log and end phase met tasks.json.
- Fallback rate (PAP): steps that sent a picture or were not done by name
  (a point click, a shortcut, a click on the picture or a guessed point).
- Bytes: what a step sent about the screen.
- Laptop cost: CPU is ticks over time (% of one core), wakeups are context
  switches a second (per thread, so an ended thread loses nothing counted),
  memory is VmRSS; working is while a session runs, idle with none. A
  helper the sampler never found is no data; one it saw and then lost
  ("gone") was not running.

- Wait-for latency (stage 4, Task 30): the PAP path's settles, in three
  groups. Test builds of apps stamp their idle frames
  (Settle.test_sent_unix_us), and test builds of the helper and agentd log
  idle_wake_ms (from that frame to agentd waking from its wait) and
  idle_stable_ms (from it to the screen's last change before it settled,
  when it came during the wait). An idle frame during the wait gives the
  wait-for latency itself; one after the step's action began but before
  the wait gives the act's tail plus the whole wait. A settle with no such
  frame is the helper looking again: apps read through the accessibility
  bridge, or an app that was never busy. The groups may be different apps,
  so no ratio is drawn. Medians and 95th percentiles by nearest rank; under
  20 values, the largest in place of the 95th.

- Stages 3 and 6 (Tasks 27 and 37) are in stages.py: protocol overhead
  from the PAP steps (read, build and action; no model, no settle), and
  snapshot time, ring overflow and resync, invoke round trip and the
  damage-tile capture from stage3.sh's and stage6.sh's lines
  (stage3.jsonl, stage6.jsonl, helper/canvas-<case>.jsonl).

Rows a stage needs that this harness doesn't measure yet (stage 7's
offline task) are placeholders: every cell says "placeholder" and the
result names the task that will measure them, so nobody reads them as
results.

--per-task prints a second table instead: one line per task and path, with
success, steps a run, the parts of a step (mean, and p95 for read and act),
bytes, picture steps and fallbacks. run_bench.sh saves it as per-task.md.
"""
import argparse
import doctest
import glob
import json
import os
import sys
import tempfile

import stages

PATHS = ("screenshot", "pap")
PARTS = ("read_ms", "redact_ms", "model_ms", "act_ms", "settle_ms")
# Inside settle_ms: the settle's reads and the changes they saw (counts only).
SETTLE = ("settle_reads", "settle_read_ms", "settle_changes")
# Stage 4: from an app's idle frame to agentd waking, and to the screen's
# last change (null on a step with no stamped idle frame).
IDLE = ("idle_wake_ms", "idle_stable_ms")
SCRIPTED = "scripted: not a measurement"
IDLE_CPU_PCT_MAX = 1.0
IDLE_WAKEUPS_MAX = 1.0
TOKEN_GAIN = 10.0
SPEED_GAIN = 5.0

# Every stage 1 row, by its label (t_pap_bench.sh checks they are all printed).
STAGE1_ROWS = (
    "Tokens per step (billed)",
    "Tokens per step (screen)",
    "Tokens per finished task (billed)",
    "Tokens per finished task (screen)",
    "Steps per minute",
    "Task success rate",
    "Fallback rate",
    "Bytes per step",
    "Laptop cost (working)",
    "Laptop cost (idle)",
)

# Every stage 4 row (t_pap_bench.sh checks it is printed).
STAGE4_ROWS = ("Wait-for latency",)

# The spec's rows for later stages, with their targets and the plan task
# that measures them. A row not in MEASURED is a placeholder until then.
LATER_ROWS = (
    ("Offline task", (7,), "Pass", "Task 39"),
    ("Protocol overhead", (3,), "Under 10 ms per step", "Task 27"),
    ("Snapshot time", (3,), "Report only", "Task 27"),
    ("Ring overflow and resync", (3,), "Tune the 256 KB default", "Task 27"),
    ("Invoke round trip", (3,), "Tune the 2 second timeout", "Task 27"),
    ("Wait-for latency", (4,), "Report against the look-again loop", "Task 30"),
    ("Damage-tile capture", (6,), "Tune the cap", "Task 37"),
)
PLACEHOLDER = "placeholder"


def placeholder_result(task):
    return f"placeholder: not measured yet ({task})"


# ---------------------------------------------------------------- reading


def load_jsonl(path):
    """The JSON lines of a file; a line that isn't JSON is skipped.

    >>> import io, tempfile, os
    >>> d = tempfile.mkdtemp(); p = os.path.join(d, "x.jsonl")
    >>> _ = open(p, "w").write('{"a": 1}\\nnot json\\n\\n{"a": 2}\\n')
    >>> [x["a"] for x in load_jsonl(p)]
    [1, 2]
    >>> load_jsonl(os.path.join(d, "missing.jsonl"))
    []
    """
    out = []
    try:
        with open(path) as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                try:
                    out.append(json.loads(line))
                except ValueError:
                    pass
    except OSError:
        pass
    return out


def merge_steps(lines):
    """Steps by (path, task, run, step), a step's lines summed, and each
    run's fixed tokens from its calibration line (step 0).

    >>> steps, fixed = merge_steps([
    ...   {"path": "pap", "task": "t", "run": 1, "step": 0, "prompt_tokens": 90},
    ...   {"path": "pap", "task": "t", "run": 1, "step": 1, "read_ms": 1, "act_ms": 2,
    ...    "prompt_tokens": 100, "screen_bytes": 10, "picture": False, "fallback": None},
    ...   {"path": "pap", "task": "t", "run": 1, "step": 1, "act_ms": 5,
    ...    "prompt_tokens": None, "screen_bytes": 0, "picture": False, "fallback": "point"}])
    >>> s = steps[("pap", "t", 1, 1)]
    >>> (s["act_ms"], s["read_ms"], s["prompt_tokens"], s["fallback"], s["screen_bytes"])
    (7.0, 1.0, 100, 'point', 10)
    >>> fixed
    {('pap', 't', 1): 90}
    """
    steps, fixed = {}, {}
    for l in lines:
        path, task, run, n = l.get("path"), l.get("task", ""), l.get("run", 0), l.get("step")
        if path not in PATHS or not isinstance(n, int):
            continue
        if n == 0:
            if l.get("prompt_tokens") is not None:
                fixed[(path, task, run)] = l["prompt_tokens"]
            continue
        key = (path, task, run, n)
        s = steps.setdefault(key, {p: 0.0 for p in PARTS + SETTLE} | {
            "prompt_tokens": None, "screen_bytes": 0, "picture": False, "fallback": None}
            | {k: None for k in IDLE})
        for p in PARTS + SETTLE:
            s[p] += float(l.get(p) or 0.0)
        for k in IDLE:
            if l.get(k) is not None:
                s[k] = float(l[k])
        if s["prompt_tokens"] is None:
            s["prompt_tokens"] = l.get("prompt_tokens")
        s["screen_bytes"] += int(l.get("screen_bytes") or 0)
        s["picture"] = s["picture"] or bool(l.get("picture"))
        if s["fallback"] is None:
            s["fallback"] = l.get("fallback")
    return steps, fixed


def switches(a, b):
    """Context switches between two samples. Per thread when the samples
    have them: a thread new in `b` counts all of its own, one that ended
    takes nothing away. Else the totals, never below 0.

    >>> switches({"ctxsw": 10, "tids": {"1": 6, "2": 4}},
    ...          {"ctxsw": 9, "tids": {"1": 7, "3": 2}})
    3
    >>> switches({"ctxsw": 10}, {"ctxsw": 8})
    0
    """
    ta, tb = a.get("tids"), b.get("tids")
    if isinstance(ta, dict) and isinstance(tb, dict):
        return sum(max(0, n - ta.get(tid, 0)) for tid, n in tb.items())
    return max(0, b["ctxsw"] - a["ctxsw"])


def helper_cost(samples):
    """CPU % (of one core), wakeups a second, mean and peak RSS (MB) and
    seconds covered, from one sample file's lines, or None with fewer than
    two samples.

    >>> helper_cost([{"kind": "header", "clk_tck": 100},
    ...   {"t": 0, "ticks": 0, "ctxsw": 0, "rss_kb": 1024},
    ...   {"t": 2, "ticks": 4, "ctxsw": 10, "rss_kb": 3072},
    ...   {"t": 4, "ticks": 4, "ctxsw": 8, "rss_kb": 2048}])
    {'cpu_pct': 1.0, 'wakeups': 2.5, 'rss_mb': 2.0, 'rss_max_mb': 3.0, 'secs': 4.0}
    """
    clk = 100
    rows = []
    for s in samples:
        if s.get("kind") == "header":
            clk = s.get("clk_tck") or 100
        elif "ticks" in s:
            rows.append(s)
    if len(rows) < 2:
        return None
    ticks = ctx = 0
    for a, b in zip(rows, rows[1:]):
        ticks += max(0, b["ticks"] - a["ticks"])
        ctx += switches(a, b)
    secs = rows[-1]["t"] - rows[0]["t"]
    if secs <= 0:
        return None
    rss = [r["rss_kb"] / 1024.0 for r in rows]
    return {
        "cpu_pct": round(ticks / clk / secs * 100.0, 4),
        "wakeups": round(ctx / secs, 4),
        "rss_mb": round(sum(rss) / len(rss), 4),
        "rss_max_mb": round(max(rss), 4),
        "secs": round(float(secs), 4),
    }


def pool_cost(costs):
    """Several sample files' costs as one, weighted by time.

    >>> pool_cost([{"cpu_pct": 2.0, "wakeups": 1.0, "rss_mb": 10.0, "rss_max_mb": 12.0, "secs": 1.0},
    ...            {"cpu_pct": 5.0, "wakeups": 4.0, "rss_mb": 20.0, "rss_max_mb": 30.0, "secs": 2.0}])
    {'cpu_pct': 4.0, 'wakeups': 3.0, 'rss_mb': 16.6667, 'rss_max_mb': 30.0, 'secs': 3.0}
    >>> pool_cost([]) is None
    True
    """
    costs = [c for c in costs if c]
    if not costs:
        return None
    secs = sum(c["secs"] for c in costs)
    w = lambda k: round(sum(c[k] * c["secs"] for c in costs) / secs, 4)
    return {"cpu_pct": w("cpu_pct"), "wakeups": w("wakeups"), "rss_mb": w("rss_mb"),
            "rss_max_mb": max(c["rss_max_mb"] for c in costs), "secs": round(secs, 4)}


def load(out):
    lines = load_jsonl(os.path.join(out, "steps.jsonl"))
    steps, fixed = merge_steps(lines)
    runs = load_jsonl(os.path.join(out, "runs.jsonl"))
    working, idle = {p: [] for p in PATHS}, {p: [] for p in PATHS}
    by_task = {}
    idle_gone = {}
    canvas_cost = {}
    for f in sorted(glob.glob(os.path.join(out, "helper", "*.jsonl"))):
        name = os.path.basename(f)[:-len(".jsonl")]
        samples = load_jsonl(f)
        if name.startswith("canvas-"):
            # Stage 6's cases (stage6.sh): not a path's working cost.
            canvas_cost[name[len("canvas-"):]] = helper_cost(samples)
        elif name.startswith("idle-"):
            path = name[len("idle-"):]
            if path in idle:
                cost = helper_cost(samples)
                idle[path].append(cost)
                # Not running only if it was seen (a header) and then went;
                # never found ("not found", no header) is no data.
                seen = any(s.get("kind") == "header" for s in samples)
                ends = [s for s in samples if s.get("kind") == "end"]
                if cost is None and seen and ends and ends[-1].get("reason") == "gone":
                    idle_gone[path] = True
        else:
            path = name.split("-", 1)[0]
            if path in working:
                cost = helper_cost(samples)
                working[path].append(cost)
                task = name.split("-", 1)[1].rsplit("-", 1)[0] if "-" in name else ""
                by_task.setdefault((path, task), []).append(cost)
    try:
        with open(os.path.join(out, "meta.json")) as f:
            meta = json.load(f)
    except (OSError, ValueError):
        meta = {}
    return {"steps": steps, "fixed": fixed, "runs": runs, "meta": meta,
            "working": {p: pool_cost(v) for p, v in working.items()},
            "working_by_task": {k: pool_cost(v) for k, v in by_task.items()},
            "idle": {p: pool_cost(v) for p, v in idle.items()},
            "idle_gone": idle_gone,
            "stage3": load_jsonl(os.path.join(out, "stage3.jsonl")),
            "stage6": load_jsonl(os.path.join(out, "stage6.jsonl")),
            "canvas_cost": canvas_cost}


# ---------------------------------------------------------------- numbers


def mean(xs):
    xs = list(xs)
    return sum(xs) / len(xs) if xs else None


def path_numbers(d, path):
    steps = {k: v for k, v in d["steps"].items() if k[0] == path}
    runs = [r for r in d["runs"] if r.get("path") == path]
    n = {"steps": len(steps), "runs": len(runs),
         "ok": sum(1 for r in runs if r.get("success"))}
    billed = [s["prompt_tokens"] for s in steps.values() if s["prompt_tokens"] is not None]
    n["billed"], n["billed_n"] = mean(billed), len(billed)
    screen = []
    for (p, task, run, _), s in steps.items():
        f = d["fixed"].get((p, task, run))
        if s["prompt_tokens"] is not None and f is not None:
            screen.append(max(0, s["prompt_tokens"] - f))
    n["screen"], n["screen_n"] = mean(screen), len(screen)
    # Per finished task, by task: the mean over its successful runs whose
    # every step said its tokens. stage1_rows pairs the tasks.
    per_billed, per_screen = {}, {}
    for r in runs:
        if not r.get("success"):
            continue
        task = r.get("task")
        mine = [s for (p, t, run, _), s in steps.items() if t == task and run == r.get("run")]
        if not mine or any(s["prompt_tokens"] is None for s in mine):
            continue
        per_billed.setdefault(task, []).append(sum(s["prompt_tokens"] for s in mine))
        f = d["fixed"].get((path, task, r.get("run")))
        if f is not None:
            per_screen.setdefault(task, []).append(sum(max(0, s["prompt_tokens"] - f) for s in mine))
    n["task_billed"] = {t: mean(v) for t, v in per_billed.items()}
    n["task_screen"] = {t: mean(v) for t, v in per_screen.items()}
    for p in PARTS + SETTLE:
        n[p] = mean(s[p] for s in steps.values())
    n["step_ms"] = mean(sum(s[p] for p in PARTS) for s in steps.values())
    n["per_min"] = 60000.0 / n["step_ms"] if n["step_ms"] else None
    n["bytes"] = mean(s["screen_bytes"] for s in steps.values())
    kinds = {"point": 0, "shortcut": 0, "picture": 0, "guessed_point": 0}
    fell = 0
    for s in steps.values():
        if s["fallback"] in kinds:
            kinds[s["fallback"]] += 1
        if s["fallback"] is not None or s["picture"]:
            fell += 1
    n["fallbacks"] = kinds
    n["pictures"] = sum(1 for s in steps.values() if s["picture"])
    n["fallback_rate"] = fell / len(steps) if steps else None
    n["working"] = d["working"].get(path)
    n["idle"] = d["idle"].get(path)
    n["idle_gone"] = d["idle_gone"].get(path, False)
    return n


def paired(a, b):
    """The per-task means of the tasks both dicts have, averaged on each
    side, and how many tasks that is.

    >>> paired({"x": 10, "y": 100}, {"x": 2, "z": 1})
    (10.0, 2.0, 1)
    >>> paired({"x": 10}, {})
    (None, None, 0)
    """
    both = sorted(set(a) & set(b))
    if not both:
        return None, None, 0
    return (sum(a[t] for t in both) / len(both), sum(b[t] for t in both) / len(both), len(both))


def fmt_int(x):
    return "—" if x is None else f"{round(x):,}"


def fmt_num(x, places=1):
    return "—" if x is None else f"{x:,.{places}f}"


def ratio(a, b):
    """a over b, or None when either is missing or b is 0."""
    if a is None or b is None or b == 0:
        return None
    return a / b


def fewer(shot, pap, want):
    """The gain cell and result for 'want times fewer'."""
    g = ratio(shot, pap)
    if g is None:
        return "—", "no data"
    return f"{g:.1f} times fewer", "pass" if g >= want else "miss"


def cost_cell(c, gone=False):
    if not c:
        return "not running" if gone else "—"
    return (f"CPU {c['cpu_pct']:.2f}% of one core, {c['rss_mb']:.1f} MB (peak {c['rss_max_mb']:.1f}), "
            f"{c['wakeups']:.2f} wakeups/s over {c['secs']:.0f} s")


def stage1_rows(d):
    s, p = path_numbers(d, "screenshot"), path_numbers(d, "pap")
    scripted = d["meta"].get("model") == "script"
    rows = []

    def measured(res):
        """A scripted run's pass or miss measures nothing."""
        return SCRIPTED if scripted and res in ("pass", "miss") else res

    def per_step(n, key):
        """The mean, and how many steps said their tokens when not all did."""
        have, of = n[key + "_n"], n["steps"]
        if not of:
            return "—"
        cell = fmt_int(n[key])
        return cell if have == of else f"{cell} ({have} of {of} steps had tokens)"

    def tokens(label, key):
        gain, res = fewer(s[key], p[key], TOKEN_GAIN)
        rows.append((label, per_step(s, key), per_step(p, key), gain,
                     f"At least {TOKEN_GAIN:g} times fewer", measured(res)))

    def per_task(label, key):
        a, b, both = paired(s[key], p[key])
        gain, res = fewer(a, b, TOKEN_GAIN)
        of = f" ({both} task{'s' if both != 1 else ''} finished on both paths)" if both else ""
        rows.append((label, fmt_int(a) + of, fmt_int(b) + of, gain,
                     f"At least {TOKEN_GAIN:g} times fewer", measured(res)))

    tokens("Tokens per step (billed)", "billed")
    tokens("Tokens per step (screen)", "screen")
    per_task("Tokens per finished task (billed)", "task_billed")
    per_task("Tokens per finished task (screen)", "task_screen")

    def speed(n):
        if n["per_min"] is None:
            return "—"
        settle = f"settle {n['settle_ms']:.0f}"
        if n["settle_reads"]:
            settle += (f" (of it {n['settle_reads']:.1f} reads taking {n['settle_read_ms']:.0f} ms,"
                       f" {n['settle_changes']:.1f} changes)")
        return (f"{n['per_min']:.1f} (read {n['read_ms']:.0f} + build {n['redact_ms']:.0f} + "
                f"model {n['model_ms']:.0f} + action {n['act_ms']:.0f} + {settle} ms)")

    g = ratio(p["per_min"], s["per_min"])
    rows.append(("Steps per minute", speed(s), speed(p), "—" if g is None else f"{g:.1f} times",
                 f"At least {SPEED_GAIN:g} times the screenshot loop",
                 "no data" if g is None else measured("pass" if g >= SPEED_GAIN else "miss")))

    def rate(n):
        if not n["runs"]:
            return "—"
        return f"{n['ok']}/{n['runs']} ({100.0 * n['ok'] / n['runs']:.0f}%)"

    if s["runs"] and p["runs"]:
        rs, rp = s["ok"] / s["runs"], p["ok"] / p["runs"]
        res = measured("pass" if rp >= rs else "miss")
        gain = f"{100.0 * (rp - rs):+.0f} points"
    else:
        res, gain = "no data", "—"
    rows.append(("Task success rate", rate(s), rate(p), gain, "Not below the screenshot baseline", res))

    def fallbacks(n, path):
        if n["fallback_rate"] is None:
            return "—"
        if path == "screenshot":
            return f"{100.0 * n['fallback_rate']:.0f}% (every step is a picture)"
        k = n["fallbacks"]
        return (f"{100.0 * n['fallback_rate']:.0f}% (pictures {n['pictures']}, point {k['point']}, "
                f"shortcut {k['shortcut']}, on the picture {k['picture']}, guessed {k['guessed_point']})")

    if p["fallback_rate"] is None:
        res = "no data"
    else:
        res = "pass" if p["fallbacks"]["guessed_point"] == 0 else "miss"
    rows.append(("Fallback rate", fallbacks(s, "screenshot"), fallbacks(p, "pap"), "—",
                 "Zero guessed points when the target has a node", res))

    gain, _ = fewer(s["bytes"], p["bytes"], 0)
    rows.append(("Bytes per step", fmt_int(s["bytes"]), fmt_int(p["bytes"]), gain, "Report only",
                 "report only" if s["bytes"] is not None or p["bytes"] is not None else "no data"))

    rows.append(("Laptop cost (working)", cost_cell(s["working"]), cost_cell(p["working"]), "—",
                 "Report only", "report only" if s["working"] or p["working"] else "no data"))

    # Per path: a cost, not running (seen, then gone), or no data.
    known = [n for n in (s, p) if n["idle"] or n["idle_gone"]]
    if not known:
        res = "no data"
    else:
        quiet = all(n["idle"] is None or (n["idle"]["cpu_pct"] <= IDLE_CPU_PCT_MAX
                                          and n["idle"]["wakeups"] <= IDLE_WAKEUPS_MAX)
                    for n in known)
        res = "pass" if quiet else "miss"
    rows.append(("Laptop cost (idle)", cost_cell(s["idle"], s["idle_gone"]),
                 cost_cell(p["idle"], p["idle_gone"]), "—",
                 f"Idle unless something changes (CPU at most {IDLE_CPU_PCT_MAX:g}% of one core, "
                 f"at most {IDLE_WAKEUPS_MAX:g} wakeup/s)", res))
    return rows


def pct(xs, q):
    """The q-th percentile by nearest rank, or None.

    >>> pct([5, 1, 3], 50), pct([1, 2, 3, 4], 50), pct([], 50)
    (3, 2, None)
    """
    xs = sorted(xs)
    if not xs:
        return None
    rank = -(-q * len(xs) // 100)  # ceil(q n / 100)
    return xs[max(1, rank) - 1]


def wait_numbers(d):
    """The PAP path's settles (steps that waited), in three groups: an app's
    stamped idle frame came during the wait (`inside`, idle_stable_ms set),
    after the step's action began but before the wait (`before`), or not at
    all, so the helper looked again (`looked`)."""
    inside, before, looked = [], [], []
    for (path, _, _, _), s in d["steps"].items():
        if path != "pap" or not s["settle_reads"]:
            continue
        if s["idle_wake_ms"] is None:
            looked.append(s)
        elif s["idle_stable_ms"] is not None:
            inside.append(s)
        else:
            before.append(s)
    return {"inside": inside, "before": before, "looked": looked}


def spread(xs):
    """p50 and p95 of xs in whole ms; under 20 values, p50 and the largest
    (the p95 of so few is only the largest).

    >>> spread([5, 1, 3])
    'p50 3 / max 5 ms'
    """
    if len(xs) >= 20:
        return f"p50 {fmt_int(pct(xs, 50))} / p95 {fmt_int(pct(xs, 95))} ms"
    return f"p50 {fmt_int(pct(xs, 50))} / max {fmt_int(max(xs) if xs else None)} ms"


def wait_row(d, target):
    """Wait-for latency (stage 4): from an app's idle frame to agentd waking,
    for frames that came during the wait (the wait-for latency itself) and
    before it (the act's tail plus the whole wait), with the settles where
    the helper looked again beside them. The groups may be different apps,
    so no ratio is drawn between them."""
    w = wait_numbers(d)
    col = lambda group, key: [s[key] for s in group]
    cells = []
    if w["inside"]:
        g = w["inside"]
        cells.append(f"idle frame in the wait ({len(g)}): idle to awake {spread(col(g, 'idle_wake_ms'))}, "
                     f"idle to stable {spread(col(g, 'idle_stable_ms'))}, settle {spread(col(g, 'settle_ms'))}")
    if w["before"]:
        g = w["before"]
        cells.append(f"idle frame before the wait ({len(g)}): idle to awake {spread(col(g, 'idle_wake_ms'))}, "
                     f"settle {spread(col(g, 'settle_ms'))}")
    if w["looked"]:
        g = w["looked"]
        cells.append(f"no idle frame, the helper looked again ({len(g)}): settle {spread(col(g, 'settle_ms'))}")
    told = w["inside"] or w["before"]
    pap = "; ".join(cells) if cells else "—"
    if cells and not told:
        pap = "no stamped idle frame; " + pap
    return ("Wait-for latency", "— (no settle)", pap, "—", target, "report only" if told else "no data")


# Rows of later stages this harness measures, by label.
MEASURED = {"Wait-for latency": wait_row, **stages.ROWS}


def rows_for(d, stages):
    out = []
    if 1 in stages:
        out += stage1_rows(d)
    elif 2 in stages or 3 in stages:
        # Fallback rate is stages 1 and 2; laptop cost 1 and 3.
        keep = set()
        if 2 in stages:
            keep.add("Fallback rate")
        if 3 in stages:
            keep |= {"Laptop cost (working)", "Laptop cost (idle)"}
        out += [r for r in stage1_rows(d) if r[0] in keep]
    for label, row_stages, target, task in LATER_ROWS:
        if not set(row_stages) & set(stages):
            continue
        if label in MEASURED:
            out.append(MEASURED[label](d, target))
        else:
            out.append((label, PLACEHOLDER, PLACEHOLDER, PLACEHOLDER, target,
                        placeholder_result(task)))
    return out


def render(d, stages):
    m = d["meta"]
    lines = []
    what = ", ".join(f"stage {s}" for s in sorted(stages))
    lines.append(
        f"PAP benchmark, {what}: model {m.get('model', '?')}, {m.get('runs', '?')} run(s) per task and path, "
        f"{len(d['runs'])} run(s) in all, {m.get('date', 'date unknown')}"
        + (f", {m['machine']}" if m.get("machine") else "") + ".")
    lines.append("")
    lines.append("| Benchmark | Screenshot loop | PAP loop | Gain | Target | Result |")
    lines.append("|---|---|---|---|---|---|")
    for r in rows_for(d, stages):
        lines.append("| " + " | ".join(str(c).replace("|", "/") for c in r) + " |")
    return "\n".join(lines)


# ---------------------------------------------------------------- per task


def p95(xs):
    """The 95th percentile by nearest rank, or None.

    >>> p95([1, 2, 3, 4, 100])
    100
    >>> p95(list(range(1, 101)))
    95
    >>> p95([]) is None
    True
    """
    xs = sorted(xs)
    if not xs:
        return None
    rank = -(-95 * len(xs) // 100)  # ceil(0.95 n)
    return xs[max(1, rank) - 1]


def task_order(d):
    """Task ids in the order runs.jsonl first names them, then any that
    only steps.jsonl names."""
    order = []
    for r in d["runs"]:
        if r.get("task") not in order:
            order.append(r.get("task"))
    for (_, task, _, _) in d["steps"]:
        if task not in order:
            order.append(task)
    return order


def per_task_rows(d):
    """One row per task and path: (task, path, cells...), see PER_TASK_HEAD."""
    rows = []
    for task in task_order(d):
        for path in PATHS:
            steps = [s for (p, t, _, _), s in d["steps"].items() if p == path and t == task]
            runs = [r for r in d["runs"] if r.get("path") == path and r.get("task") == task]
            if not steps and not runs:
                continue
            ok = sum(1 for r in runs if r.get("success"))
            phases = {}
            for r in runs:
                phases[r.get("phase", "?")] = phases.get(r.get("phase", "?"), 0) + 1
            ends = ", ".join(f"{k} {v}" for k, v in sorted(phases.items())) or "—"
            ms = lambda key: [s[key] for s in steps]
            step_ms = [sum(s[p] for p in PARTS) for s in steps]
            pics = sum(1 for s in steps if s["picture"])
            kinds = {}
            for s in steps:
                if s["fallback"]:
                    kinds[s["fallback"]] = kinds.get(s["fallback"], 0) + 1
            settle = fmt_num(mean(ms("settle_ms")), 0)
            if steps and mean(ms("settle_reads")):
                settle += f" ({mean(ms('settle_reads')):.1f} reads)"
            rows.append((
                task, path,
                f"{ok}/{len(runs)}" if runs else "—",
                ends,
                fmt_num(len(steps) / len(runs)) if runs else "—",
                fmt_num(mean(step_ms) / 1000.0 if steps else None, 2),
                f"{fmt_int(mean(ms('read_ms')))} / {fmt_int(p95(ms('read_ms')))}",
                fmt_num(mean(ms("redact_ms")), 1),
                f"{fmt_int(mean(ms('act_ms')))} / {fmt_int(p95(ms('act_ms')))}",
                settle,
                fmt_int(mean(ms("screen_bytes"))),
                f"{pics}/{len(steps)}",
                ", ".join(f"{k} {v}" for k, v in sorted(kinds.items())) or "—",
                helper_cell(d.get("working_by_task", {}).get((path, task))),
            ))
    return rows


PER_TASK_HEAD = ("Task", "Path", "Success", "End phases", "Steps/run", "s/step",
                 "Read ms (mean / p95)", "Build ms", "Act ms (mean / p95)", "Settle ms",
                 "Bytes/step", "Picture steps", "Fallbacks", "Helper (CPU of one core, wakeups/s)")


def helper_cell(c):
    """The helper's cost while a task ran, or a dash."""
    if not c:
        return "—"
    return f"{c['cpu_pct']:.1f}%, {c['wakeups']:.0f}/s"


def render_per_task(d):
    m = d["meta"]
    lines = [f"PAP benchmark per task: model {m.get('model', '?')}, "
             f"{m.get('runs', '?')} run(s) per task and path, {m.get('date', 'date unknown')}. "
             "Means over each task's steps; a step is read + build + model + action + settle.",
             "",
             "| " + " | ".join(PER_TASK_HEAD) + " |",
             "|" + "---|" * len(PER_TASK_HEAD)]
    for r in per_task_rows(d):
        lines.append("| " + " | ".join(str(c).replace("|", "/") for c in r) + " |")
    return "\n".join(lines)


# ---------------------------------------------------------------- self-test


def write_jsonl(path, rows):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")


def step_line(path, run, n, tokens, parts, sbytes, picture=False, fallback=None, task="t"):
    l = {"path": path, "task": task, "run": run, "step": n, "prompt_tokens": tokens,
         "screen_bytes": sbytes, "picture": picture, "fallback": fallback}
    l.update(dict(zip(PARTS, parts)))
    return l


def self_test():
    failed, _ = doctest.testmod(verbose=False)
    failed += doctest.testmod(stages, verbose=False)[0]
    if failed:
        raise SystemExit(f"report.py self-test: {failed} doctest(s) failed")
    d = tempfile.mkdtemp(prefix="pap-report-")
    shot_parts = (500, 50, 4000, 450, 0)  # 5,000 ms: 12 steps a minute
    lines = []
    for run in (1, 2):
        lines.append(step_line("screenshot", run, 0, 1000, (0, 0, 300, 0, 0), 0))
        for n in (1, 2):
            lines.append(step_line("screenshot", run, n, 2500, shot_parts, 1_000_000, picture=True))
    pap_parts = (1, 3, 650, 5, 241)  # 900 ms
    lines += [
        step_line("pap", 1, 0, 900, (0, 0, 200, 0, 0), 0),
        step_line("pap", 1, 1, 1000, pap_parts, 500),
        step_line("pap", 1, 2, 1000, pap_parts, 500, fallback="point"),
        step_line("pap", 2, 0, 900, (0, 0, 200, 0, 0), 0),
        # Step 1 asked first: its yes's action is a second line (800 + 100 ms).
        step_line("pap", 2, 1, 1100, (1, 3, 650, 5, 141), 300_500, picture=True, fallback="guessed_point"),
        step_line("pap", 2, 1, None, (0, 0, 0, 50, 50), 0),
        step_line("pap", 2, 2, 900, pap_parts, 500),
    ]
    write_jsonl(os.path.join(d, "steps.jsonl"), lines)
    write_jsonl(os.path.join(d, "runs.jsonl"), [
        {"task": "t", "path": "screenshot", "run": 1, "phase": "Done", "success": True},
        {"task": "t", "path": "screenshot", "run": 2, "phase": "Done", "success": True},
        {"task": "t", "path": "pap", "run": 1, "phase": "Done", "success": True},
        {"task": "t", "path": "pap", "run": 2, "phase": "GaveUp", "success": False},
    ])
    write_jsonl(os.path.join(d, "helper", "screenshot-t-1.jsonl"), [
        {"kind": "header", "clk_tck": 100, "hz": 10, "pid": 1},
        {"t": 0, "ticks": 0, "rss_kb": 10240, "ctxsw": 0},
        {"t": 1, "ticks": 5, "rss_kb": 20480, "ctxsw": 50},
        {"t": 2, "ticks": 10, "rss_kb": 20480, "ctxsw": 100},
        {"t": 3, "ticks": 10, "rss_kb": 20480, "ctxsw": 90},
        {"kind": "end", "reason": "stopped"},
    ])
    write_jsonl(os.path.join(d, "helper", "idle-pap.jsonl"), [
        {"kind": "header", "clk_tck": 100},
        {"t": 0, "ticks": 0, "rss_kb": 4096, "ctxsw": 0},
        {"t": 10, "ticks": 1, "rss_kb": 4096, "ctxsw": 5},
        {"kind": "end", "reason": "time"},
    ])
    with open(os.path.join(d, "meta.json"), "w") as f:
        json.dump({"model": "cloud", "runs": 2, "date": "2026-12-16"}, f)

    data = load(d)
    s, p = path_numbers(data, "screenshot"), path_numbers(data, "pap")
    want = {
        ("screenshot", "billed"): 2500, ("screenshot", "screen"): 1500,
        ("pap", "billed"): 1000, ("pap", "screen"): 100,
        ("screenshot", "step_ms"): 5000, ("pap", "step_ms"): 900,
        ("screenshot", "bytes"): 1_000_000, ("pap", "bytes"): 75_500,
        ("pap", "act_ms"): 17.5, ("pap", "settle_ms"): 228.5,
    }
    for (path, key), v in want.items():
        got = (s if path == "screenshot" else p)[key]
        assert got is not None and abs(got - v) < 1e-6, f"{path} {key}: {got}, want {v}"
    assert (s["task_billed"], s["task_screen"]) == ({"t": 5000}, {"t": 3000}), s
    assert (p["task_billed"], p["task_screen"]) == ({"t": 2000}, {"t": 200}), p
    assert abs(s["per_min"] - 12.0) < 1e-9 and abs(p["per_min"] - 60000 / 900) < 1e-9
    assert (p["steps"], p["fallbacks"]["guessed_point"], p["pictures"]) == (4, 1, 1), p
    assert abs(p["fallback_rate"] - 0.5) < 1e-9, p["fallback_rate"]
    assert abs(s["fallback_rate"] - 1.0) < 1e-9
    c = s["working"]
    assert (round(c["cpu_pct"], 2), round(c["wakeups"], 2), c["rss_max_mb"]) == (3.33, 33.33, 20.0), c
    assert p["idle"] == {"cpu_pct": 0.1, "wakeups": 0.5, "rss_mb": 4.0, "rss_max_mb": 4.0, "secs": 10.0}

    rows = {r[0]: r for r in rows_for(data, {1})}
    assert tuple(rows) == STAGE1_ROWS, tuple(rows)
    results = {k: r[5] for k, r in rows.items()}
    assert results == {
        "Tokens per step (billed)": "miss",          # 2.5 times
        "Tokens per step (screen)": "pass",          # 15 times
        "Tokens per finished task (billed)": "miss",  # 2.5 times
        "Tokens per finished task (screen)": "pass",  # 15 times
        "Steps per minute": "pass",                  # 5.6 times
        "Task success rate": "miss",                 # 50% against 100%
        "Fallback rate": "miss",                     # one guessed point
        "Bytes per step": "report only",
        "Laptop cost (working)": "report only",
        "Laptop cost (idle)": "pass",                # 0.1% and 0.5 wakeups/s
    }, results
    assert rows["Tokens per step (screen)"][3] == "15.0 times fewer"
    assert rows["Steps per minute"][3] == "5.6 times"
    assert rows["Task success rate"][1:4] == ("2/2 (100%)", "1/2 (50%)", "-50 points")
    assert "guessed 1" in rows["Fallback rate"][2]
    assert rows["Tokens per finished task (billed)"][1] == "5,000 (1 task finished on both paths)"
    assert "% of one core" in rows["Laptop cost (working)"][1]
    assert "of it" not in rows["Steps per minute"][1]

    # The settle's own reads show inside its time.
    data_s = load(d)
    for (path, _, _, _), st in data_s["steps"].items():
        if path == "pap":
            st.update(settle_reads=4.0, settle_read_ms=120.0, settle_changes=1.0)
    speed = {r[0]: r for r in stage1_rows(data_s)}["Steps per minute"][2]
    assert "settle 228 (of it 4.0 reads taking 120 ms, 1.0 changes) ms" in speed, speed

    # Paths that finished different tasks: only the tasks both finished
    # count, so a long task one path failed doesn't flatter the other.
    data2 = load(d)
    for n in (1, 2, 3):
        data2["steps"][("screenshot", "long", 1, n)] = data2["steps"][("screenshot", "t", 1, 1)] | {
            "prompt_tokens": 9000}
        data2["steps"][("pap", "long", 1, n)] = data2["steps"][("pap", "t", 1, 1)] | {
            "prompt_tokens": 100}
    data2["runs"] += [{"task": "long", "path": "screenshot", "run": 1, "success": True},
                      {"task": "long", "path": "pap", "run": 1, "success": False}]
    row = {r[0]: r for r in stage1_rows(data2)}["Tokens per finished task (billed)"]
    assert row[1:4] == ("5,000 (1 task finished on both paths)",
                        "2,000 (1 task finished on both paths)", "2.5 times fewer"), row
    data2["runs"][-1]["success"] = True
    row = {r[0]: r for r in stage1_rows(data2)}["Tokens per finished task (billed)"]
    # t: 5,000 and 2,000; long: 27,000 and 300.
    assert row[1:3] == ("16,000 (2 tasks finished on both paths)",
                        "1,150 (2 tasks finished on both paths)"), row
    for r in data2["runs"]:
        if r["task"] == "t":
            r["success"] = r["path"] == "screenshot"
    data2["runs"][-1]["success"] = False
    row = {r[0]: r for r in stage1_rows(data2)}["Tokens per finished task (billed)"]
    assert row[1:4] == ("—", "—", "—") and row[5] == "no data", row

    # A step that didn't say its tokens: the mean of those that did, and how many.
    data3 = load(d)
    data3["steps"][("pap", "t", 1, 1)]["prompt_tokens"] = None
    row = {r[0]: r for r in stage1_rows(data3)}["Tokens per step (billed)"]
    assert row[2] == "1,000 (3 of 4 steps had tokens)", row

    # A scripted run measures no model: no pass or miss on speed, success or tokens.
    data4 = load(d)
    data4["meta"]["model"] = "script"
    res = {r[0]: r[5] for r in stage1_rows(data4)}
    for k in STAGE1_ROWS[:6]:
        assert res[k] == SCRIPTED, (k, res[k])
    assert res["Fallback rate"] == "miss" and res["Laptop cost (idle)"] == "pass", res

    # A busy idle helper misses; a scripted run (no tokens) has no token data.
    data["idle"]["pap"] = {"cpu_pct": 0.2, "wakeups": 10.0, "rss_mb": 4, "rss_max_mb": 4, "secs": 60}
    assert {r[0]: r[5] for r in stage1_rows(data)}["Laptop cost (idle)"] == "miss"
    for st in data["steps"].values():
        st["prompt_tokens"] = None
    res = {r[0]: r[5] for r in stage1_rows(data)}
    assert all(res[k] == "no data" for k in STAGE1_ROWS[:4]), res
    assert res["Steps per minute"] == "pass"

    # Other stages: only their rows; rows not measured here are placeholders,
    # every cell, and the result names the task that will measure them.
    assert [r[0] for r in rows_for(data, {2})] == ["Fallback rate"]
    later = {r[0]: r for r in rows_for(data, {3})}
    assert "Laptop cost (idle)" in later
    # Stage 3 (Task 27): protocol overhead from the PAP steps (read, build
    # and action, no model and no settle); the rest from stage3.jsonl.
    # Without stage3.jsonl those rows say no data, never placeholder.
    assert later["Protocol overhead"][5] in ("pass", "miss"), later["Protocol overhead"]
    for label in ("Snapshot time", "Ring overflow and resync", "Invoke round trip"):
        assert later[label][5] == "no data", later[label]
    assert not any("placeholder" in str(c) for r in later.values() for c in r), later
    write_jsonl(os.path.join(d, "stage3.jsonl"), [
        {"bench": "snapshot", "app": "target", "rows": 40, "i": 1, "ms": 2.0, "nodes": 52},
        {"bench": "snapshot", "app": "target", "rows": 40, "i": 2, "ms": 4.0, "nodes": 52},
        {"bench": "snapshot", "app": "notes", "notes": 50, "i": 1, "ms": 30.0, "nodes": 400},
        {"bench": "snapshot", "app": "target", "rows": 5000, "i": 1, "ms": None, "lost": True},
        {"bench": "invoke", "app": "target", "rows": 40, "i": 1, "ms": 3.0, "status": "done"},
        {"bench": "invoke", "app": "target", "rows": 40, "i": 2, "ms": 5.0, "status": "done"},
        {"bench": "invoke", "app": "target", "rows": 40, "i": 3, "ms": 400.0, "status": "done"},
        {"bench": "invoke", "app": "target", "rows": 40, "i": 4, "ms": None, "refused": 2},
        {"bench": "invoke", "app": "target", "rows": 40, "i": 5, "ms": None, "refused": 0},
        {"bench": "flood", "ring": 131072, "per_turn": 4, "try": 1, "bytes": 4194304, "ms": 2000.0,
         "finished": True, "resyncs": 2, "snapshots": 2},
        {"bench": "flood", "ring": 262144, "per_turn": 4, "try": 1, "bytes": 4194304, "ms": 2000.0,
         "finished": True, "resyncs": 0, "snapshots": 0},
        {"bench": "flood", "ring": 262144, "per_turn": 16, "try": 1, "bytes": 4194304, "ms": 500.0,
         "finished": True, "resyncs": 3, "snapshots": 3},
        {"bench": "error", "what": "snapshot-apps", "why": "no app build"}])
    st3 = {r[0]: r for r in rows_for(load(d), {3})}
    snap = st3["Snapshot time"]
    assert "target, 40 rows (52 nodes): p50 2.0 / max 4.0 ms (2)" in snap[2], snap
    assert "Notes, 50 notes (400 nodes): p50 30 / max 30 ms (1)" in snap[2], snap
    assert "target, 5,000 rows: 1 lost" in snap[2], snap
    assert snap[5] == "report only", snap
    inv = st3["Invoke round trip"]
    assert "target, 40 rows: p50 5.0 / p95 400 / p99 400 ms (3)" in inv[2], inv
    # A press over the compositor's 64 a second is the bench's pace, not a
    # slow answer: it is named apart from a refusal for another reason.
    assert "1 over the compositor's 64 invokes a second" in inv[2], inv
    assert "1 refused (reason 0)" in inv[2] and "not done" not in inv[2], inv
    # The timeout stays at least 4 times the p99: 4 x 400 ms is under 2 s.
    assert inv[5] == "keep 2 s (4 x p99 = 1,600 ms)", inv
    ring = st3["Ring overflow and resync"]
    assert "128 KiB: medium 2" in ring[2] and "256 KiB: medium 0, heavy 3" in ring[2], ring
    assert ring[5] == "smallest ring with no resync in the medium flood: 256 KiB (the default)", ring
    assert any("no app build" in str(c) for c in st3["Snapshot time"]), st3["Snapshot time"]
    over = st3["Protocol overhead"]
    assert over[1] == "not applicable" and over[2].startswith("p50 "), over

    # Stage 6 (Task 37): the canvas's cost at the cap, from stage6.jsonl and
    # the helper's samples while it was asked.
    assert {r[0]: r for r in rows_for(load(d), {6})}["Damage-tile capture"][5] == "no data"
    write_jsonl(os.path.join(d, "stage6.jsonl"), [
        {"bench": "canvas", "case": "anim-100", "percent": 100, "asked": True, "secs": 10.0,
         "asks": 50, "pictures": 50, "errors": 0, "copies": 50, "tiles": [510] * 50,
         "helper": "helper/canvas-anim-100.jsonl"},
        {"bench": "canvas", "case": "still", "percent": 0, "asked": True, "secs": 10.0,
         "asks": 33, "pictures": 33, "errors": 0, "copies": 0, "tiles": [],
         "helper": "helper/canvas-still.jsonl"}])
    write_jsonl(os.path.join(d, "helper", "canvas-anim-100.jsonl"), [
        {"kind": "header", "clk_tck": 100}, {"t": 0, "ticks": 0, "rss_kb": 1024, "ctxsw": 0},
        {"t": 10, "ticks": 150, "rss_kb": 1024, "ctxsw": 100}])
    write_jsonl(os.path.join(d, "helper", "canvas-still.jsonl"), [
        {"kind": "header", "clk_tck": 100}, {"t": 0, "ticks": 0, "rss_kb": 1024, "ctxsw": 0},
        {"t": 10, "ticks": 2, "rss_kb": 1024, "ctxsw": 10}])
    d6 = load(d)
    # The canvas samples are not a path's working cost.
    assert d6["working"] == data["working"], d6["working"]
    cap = {r[0]: r for r in rows_for(d6, {6})}["Damage-tile capture"]
    assert "all of it moving, asked back to back: 15.0% of one core, 10 wakeups/s, 5.0 pictures/s" in cap[2], cap
    assert "still, asked back to back: 0.2% of one core" in cap[2], cap
    assert "510 tiles a copy" in cap[2], cap
    # Task 37's line: canvas_fps changes only over 10% of one core at the cap.
    assert cap[5] == "over 10% of one core at the cap (15.0%): estimate, not the laptop", cap

    # Stage 4 (Task 30): wait-for latency. A step's idle times may come on
    # either of its lines (a yes's action is the second).
    steps5, _ = merge_steps([
        {"path": "pap", "task": "t", "run": 1, "step": 1, "idle_wake_ms": None},
        {"path": "pap", "task": "t", "run": 1, "step": 1, "idle_wake_ms": 12.5, "idle_stable_ms": 3}])
    got = steps5[("pap", "t", 1, 1)]
    assert (got["idle_wake_ms"], got["idle_stable_ms"]) == (12.5, 3.0), got
    # No stamped idle frame: no data.
    data5 = load(d)
    rows5 = {r[0]: r for r in rows_for(data5, {4})}
    assert tuple(rows5) == STAGE4_ROWS, tuple(rows5)
    assert rows5["Wait-for latency"][5] == "no data", rows5
    # Three settles an app's idle frame ended (two of the frames came during
    # the wait, one before it began), one where the helper looked again.
    pap_keys = sorted(k for k in data5["steps"] if k[0] == "pap")
    for k in pap_keys:
        data5["steps"][k]["settle_reads"] = 1.0
    for k, wake, stable, settle in zip(pap_keys, (170.0, 180.0, 400.0), (10.0, None, 30.0),
                                       (160.0, 175.0, 390.0)):
        data5["steps"][k].update(idle_wake_ms=wake, idle_stable_ms=stable, settle_ms=settle)
    data5["steps"][pap_keys[3]]["settle_ms"] = 350.0
    row = rows_for(data5, {4})[0]
    assert row[2] == ("idle frame in the wait (2): idle to awake p50 170 / max 400 ms, "
                      "idle to stable p50 10 / max 30 ms, settle p50 160 / max 390 ms; "
                      "idle frame before the wait (1): idle to awake p50 180 / max 180 ms, "
                      "settle p50 175 / max 175 ms; "
                      "no idle frame, the helper looked again (1): settle p50 350 / max 350 ms"), row
    # The groups may be different apps: no ratio between them.
    assert row[3] == "—", row
    assert row[4] == "Report against the look-again loop" and row[5] == "report only", row
    # From 20 values on, the spread is a p95; below that, the largest.
    assert spread(list(range(1, 21))) == "p50 10 / p95 19 ms", spread(list(range(1, 21)))
    assert spread([1, 2, 3]) == "p50 2 / max 3 ms"
    # The screenshot path never counts, nor a step that didn't wait.
    data5["steps"][("screenshot", "t", 1, 1)].update(settle_reads=1.0, idle_wake_ms=1.0)
    data5["steps"][pap_keys[3]]["settle_reads"] = 0.0
    row = rows_for(data5, {4})[0]
    assert "(1): settle p50 350" not in row[2] and "in the wait (2)" in row[2], row
    assert "| Wait-for latency |" in render(data5, {4})

    text = render(load(d), {1})
    for label in STAGE1_ROWS:
        assert f"| {label} |" in text, label
    assert text.count("\n| ") == len(STAGE1_ROWS) + 1  # the header and one line a row
    # An empty folder still prints every row, each with no data.
    empty = tempfile.mkdtemp(prefix="pap-report-empty-")
    text = render(load(empty), {1})
    for label in STAGE1_ROWS:
        assert f"| {label} |" in text, label
    res = {r[0]: r[5] for r in stage1_rows(load(empty))}
    assert set(res.values()) == {"no data"}, res

    # A helper the sampler never found is no data, never "not running".
    lost = tempfile.mkdtemp(prefix="pap-report-lost-")
    write_jsonl(os.path.join(lost, "helper", "idle-pap.jsonl"), [
        {"kind": "end", "t": 15, "reason": "not found"}])
    row = {r[0]: r for r in stage1_rows(load(lost))}["Laptop cost (idle)"]
    assert row[2] == "—" and row[5] == "no data", row
    # Seen, then gone before two samples: not running, which is idle.
    write_jsonl(os.path.join(lost, "helper", "idle-screenshot.jsonl"), [
        {"kind": "header", "clk_tck": 100}, {"t": 0, "ticks": 0, "rss_kb": 1, "ctxsw": 0},
        {"kind": "end", "reason": "gone"}])
    row = {r[0]: r for r in stage1_rows(load(lost))}["Laptop cost (idle)"]
    assert row[1:3] == ("not running", "—") and row[5] == "pass", row

    # The per-task view: one row per task and path.
    rows = per_task_rows(load(d))
    assert [(r[0], r[1]) for r in rows] == [("t", "screenshot"), ("t", "pap")], rows
    shot, pap = rows
    assert shot[2:6] == ("2/2", "Done 2", "2.0", "5.00"), shot
    assert shot[11] == "4/4" and shot[12] == "—", shot
    assert pap[2:5] == ("1/2", "Done 1, GaveUp 1", "2.0"), pap
    assert pap[11] == "1/4", pap
    assert pap[12] == "guessed_point 1, point 1", pap
    assert pap[6] == "1 / 1" and pap[10] == "75,500", pap
    # The helper's cost while each task ran (its sample files).
    assert shot[13] == "3.3%, 33/s", shot
    assert pap[13] == "—", pap
    text = render_per_task(load(d))
    assert text.count("\n| t |") == 2, text
    assert "| Task | Path | Success |" in text
    print("report.py self-test OK")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("out", nargs="?")
    ap.add_argument("--stage", action="append", default=[],
                    help="a stage whose rows to print (repeat, or 1,2); default 1")
    ap.add_argument("--per-task", action="store_true",
                    help="print the per-task table instead")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        self_test()
        return
    if not a.out:
        ap.error("give run_bench.sh's output folder, or --self-test")
    stages = set()
    for s in a.stage or ["1"]:
        for part in str(s).split(","):
            if not part.strip().isdigit():
                ap.error(f"--stage: {part!r} is not a stage number")
            stages.add(int(part))
    if not os.path.isdir(a.out):
        ap.error(f"{a.out}: no such folder")
    if a.per_task:
        print(render_per_task(load(a.out)))
        return
    print(render(load(a.out), stages))


if __name__ == "__main__":
    sys.exit(main())
