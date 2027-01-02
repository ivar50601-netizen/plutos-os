#!/usr/bin/env python3
"""One table for the small-model benches (plutos-os issue 99).

    summary.py OUT [OUT ...]

Each OUT is a folder `run_bench.sh --model local` wrote: meta.json (which
model), runs.jsonl, steps.jsonl and calls/<task>-<run>.jsonl (each call to
the model's server, as offline/record_proxy.py writes it down). It prints,
per model and then per model and task: runs finished out of tried, how the
runs ended, steps a run, seconds a step and its model call, prompt tokens a
step, and what the model's answers were (a tool call, words only, or a
server error). Numbers only, from those files; nothing is judged here that
run_bench.sh didn't judge.
"""

import glob
import json
import os
import statistics as st
import sys


def lines(path):
    try:
        with open(path) as f:
            return [json.loads(l) for l in f if l.strip()]
    except (OSError, ValueError):
        return []


def steps_of(steps):
    """Model steps (step > 0), with a yes's action line added to its step."""
    by = {}
    for s in steps:
        if s.get("step", 0) <= 0:
            continue
        k = (s.get("task"), s.get("run"), s["step"])
        if k in by:
            for p in ("read_ms", "redact_ms", "model_ms", "act_ms", "settle_ms"):
                by[k][p] = (by[k].get(p) or 0) + (s.get(p) or 0)
        else:
            by[k] = dict(s)
    return list(by.values())


def answer_kind(call):
    if call.get("status") != 200:
        return "server error"
    a = call.get("answer") or {}
    calls = a.get("tool_calls") or []
    if not calls:
        return "words, no tool"
    offered = set(call.get("tools") or [])
    names = [(c.get("function") or {}).get("name") for c in calls]
    if any(n not in offered for n in names):
        return "a tool not offered"
    for c in calls:
        try:
            json.loads((c.get("function") or {}).get("arguments") or "{}")
        except ValueError:
            return "arguments not JSON"
    return "tool call"


def fmt(v, d=1):
    return "—" if v is None else f"{v:,.{d}f}"


def row(label, runs, steps, calls):
    ok = sum(1 for r in runs if r.get("success"))
    ends = {}
    for r in runs:
        ends[r.get("phase")] = ends.get(r.get("phase"), 0) + 1
    ms = [sum(s.get(p) or 0 for p in ("read_ms", "redact_ms", "model_ms", "act_ms", "settle_ms")) for s in steps]
    model = [s.get("model_ms") or 0 for s in steps]
    toks = [s["prompt_tokens"] for s in steps if s.get("prompt_tokens")]
    kinds = {}
    for c in calls:
        k = answer_kind(c)
        kinds[k] = kinds.get(k, 0) + 1
    return "| {} | {}/{} | {} | {} | {} | {} | {} | {} |".format(
        label, ok, len(runs),
        ", ".join(f"{k} {v}" for k, v in sorted(ends.items())),
        fmt(len(steps) / len(runs)) if runs else "—",
        fmt(st.mean(ms) / 1000) if ms else "—",
        fmt(st.mean(model) / 1000) if model else "—",
        fmt(st.mean(toks), 0) if toks else "—",
        ", ".join(f"{k} {v}" for k, v in sorted(kinds.items())) or "—")


HEAD = ("| {} | Finished | Ended | Steps a run | Seconds a step | Model call (s) | Prompt tokens a step | Answers |\n"
        "|---|---|---|---|---|---|---|---|")


def main():
    outs = sys.argv[1:]
    if not outs:
        sys.exit(__doc__)
    data = []
    for out in outs:
        meta = {}
        try:
            meta = json.load(open(os.path.join(out, "meta.json")))
        except (OSError, ValueError):
            pass
        runs = [r for r in lines(os.path.join(out, "runs.jsonl")) if r.get("path") == "pap"]
        steps = steps_of([s for s in lines(os.path.join(out, "steps.jsonl")) if s.get("path") == "pap"])
        calls = {}
        for f in sorted(glob.glob(os.path.join(out, "calls", "*.jsonl"))):
            calls[os.path.basename(f)[:-6]] = lines(f)
        data.append((meta.get("local_model", os.path.basename(out)), meta, runs, steps, calls))
    print(HEAD.format("Model"))
    for name, _, runs, steps, calls in data:
        print(row(name, runs, steps, [c for cs in calls.values() for c in cs]))
    print()
    print(HEAD.format("Model, task"))
    for name, _, runs, steps, calls in data:
        for task in dict.fromkeys(r["task"] for r in runs):
            rs = [r for r in runs if r["task"] == task]
            ss = [s for s in steps if s.get("task") == task]
            cs = [c for k, v in calls.items() if k.rsplit("-", 1)[0] == task for c in v]
            print(row(f"{name}, {task}", rs, ss, cs))
    print()
    for name, meta, *_ in data:
        print(f"- {name}: {meta.get('date', '?')}, {meta.get('machine', '?')}, "
              f"llama-server on {meta.get('local_threads', '?')} threads, context {meta.get('local_ctx', '?')}")


if __name__ == "__main__":
    main()
