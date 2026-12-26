"""The PAP benchmark's rows for stages 3 and 6 (plan Tasks 27 and 37), apart
from report.py so later stages can add theirs beside them.

Each row function takes report.py's loaded folder (`d`) and the spec's
target, and gives one table row: (label, screenshot loop, PAP loop, gain,
target, result). `ROWS` maps each label to its function; report.py looks
rows up there. What a row reads:

- d["steps"]: agentd's merged step lines (protocol overhead);
- d["stage3"]: stage3.sh's lines (snapshot, invoke, flood, error);
- d["stage6"]: stage6.sh's lines (canvas, error), and d["canvas_cost"]:
  the helper's cost while each case ran, by case (report.helper_cost).

A row with nothing to go on says "no data"; it is never a placeholder.
"""

# Task 27's rule: the invoke timeout stays at least 4 times the p99.
INVOKE_TIMEOUT_MS = 2000.0
INVOKE_MARGIN = 4
# plutos-agent-v1's invoke_refused reason for a scene's 65th invoke in one
# second; the bench presses back to back, so it meets this cap.
RATE_LIMITED = 2
OVERHEAD_TARGET_MS = 10.0
DEFAULT_RING = 262144
# Task 37's line: canvas_fps changes only when the helper takes more than
# this share of one core at the cap.
CANVAS_CPU_MAX_PCT = 10.0
PACE = {1: "light", 4: "medium", 16: "heavy"}
CASES = {
    "still": "still, asked back to back",
    "anim-50": "half of it moving, asked back to back",
    "anim-100": "all of it moving, asked back to back",
    "idle-100": "all of it moving, not asked",
}


def pct(xs, q):
    """The q-th percentile by nearest rank, or None.

    >>> pct([5, 1, 3], 50), pct([1, 2, 3, 4], 99), pct([], 50)
    (3, 4, None)
    """
    xs = sorted(xs)
    if not xs:
        return None
    rank = -(-q * len(xs) // 100)
    return xs[max(1, rank) - 1]


def ms(x):
    """Whole ms with thousands commas, under 10 to a tenth.

    >>> ms(2.04), ms(12.6), ms(1600.0), ms(None)
    ('2.0', '13', '1,600', '—')
    """
    if x is None:
        return "—"
    return f"{x:.1f}" if x < 10 else f"{x:,.0f}"


def spread(xs):
    """p50 and p95 (from 20 values; the largest below that).

    >>> spread([2.0, 4.0])
    'p50 2.0 / max 4.0 ms'
    """
    if len(xs) >= 20:
        return f"p50 {ms(pct(xs, 50))} / p95 {ms(pct(xs, 95))} ms"
    return f"p50 {ms(pct(xs, 50))} / max {ms(max(xs))} ms"


def errors(lines, prefix):
    """The error lines of one kind of measurement, said in a few words."""
    out = []
    for e in lines:
        if e.get("bench") == "error" and str(e.get("what", e.get("case", ""))).startswith(prefix):
            out.append(f"{e.get('what', e.get('case'))} failed: {e.get('why', '?')}")
    return out


# ---------------------------------------------------------------- stage 3


def overhead_row(d, target):
    """Protocol overhead: a PAP step's read, build and action, without the
    model call and the settle (StepTiming minus model_ms and settle_ms)."""
    steps = [s for k, s in d["steps"].items() if k[0] == "pap" and k[3] > 0]
    if not steps:
        return ("Protocol overhead", "not applicable", "—", "—", target, "no data")
    total = [s["read_ms"] + s["redact_ms"] + s["act_ms"] for s in steps]
    text = [s["read_ms"] + s["redact_ms"] + s["act_ms"] for s in steps if not s.get("picture")]
    med = lambda key: ms(pct([s[key] for s in steps], 50))
    cell = (f"{spread(total)} over {len(total)} steps (medians: read {med('read_ms')}, "
            f"build {med('redact_ms')}, action {med('act_ms')} ms)")
    if len(text) != len(total):
        cell += f"; without the {len(total) - len(text)} picture steps {spread(text)}"
    res = "pass" if pct(total, 50) < OVERHEAD_TARGET_MS else "miss"
    return ("Protocol overhead", "not applicable", cell, "—", target, res)


def app_label(m):
    """
    >>> app_label({"app": "target", "rows": 5000}), app_label({"app": "notes", "notes": 50})
    ('target, 5,000 rows', 'Notes, 50 notes')
    """
    app = m.get("app", "?")
    if app == "target":
        return f"target, {m.get('rows', 40):,} rows"
    name = app[:1].upper() + app[1:]
    return f"{name}, {m['notes']} notes" if "notes" in m else name


def groups(lines, kind):
    out = {}
    for m in lines:
        if m.get("bench") == kind:
            out.setdefault(app_label(m), []).append(m)
    return out


def snapshot_row(d, target):
    lines = d.get("stage3", [])
    cells = []
    for label, ms_lines in groups(lines, "snapshot").items():
        got = [m["ms"] for m in ms_lines if m.get("ms") is not None]
        lost = len(ms_lines) - len(got)
        if got:
            nodes = max(m.get("nodes", 0) for m in ms_lines if m.get("ms") is not None)
            cell = f"{label} ({nodes:,} nodes): {spread(got)} ({len(got)})"
            if lost:
                cell += f", {lost} lost"
        else:
            cell = f"{label}: {lost} lost"
        cells.append(cell)
    told = bool(cells)
    cells += errors(lines, "snapshot")
    return ("Snapshot time", "not applicable", "; ".join(cells) or "—", "—", target,
            "report only" if told else "no data")


def invoke_row(d, target):
    lines = d.get("stage3", [])
    cells, worst = [], None
    for label, ms_lines in groups(lines, "invoke").items():
        got = [m["ms"] for m in ms_lines if m.get("ms") is not None]
        refused = [m["refused"] for m in ms_lines if m.get("refused") is not None]
        capped = sum(1 for r in refused if r == RATE_LIMITED)
        others = sorted({r for r in refused if r != RATE_LIMITED})
        bad = (len(ms_lines) - len(got) - len(refused)
               + sum(1 for m in ms_lines if m.get("status") not in (None, "done")))
        if not got:
            cells.append(f"{label}: no answer ({len(ms_lines)})")
            continue
        p99 = pct(got, 99)
        worst = p99 if worst is None else max(worst, p99)
        cell = (f"{label}: p50 {ms(pct(got, 50))} / p95 {ms(pct(got, 95))} / "
                f"p99 {ms(p99)} ms ({len(got)})")
        if capped:
            cell += f", {capped} over the compositor's 64 invokes a second"
        if others:
            n = len(refused) - capped
            cell += f", {n} refused (reason {', '.join(str(r) for r in others)})"
        if bad:
            cell += f", {bad} not done"
        cells.append(cell)
    cells += errors(lines, "invoke")
    if worst is None:
        res = "no data"
    elif INVOKE_MARGIN * worst < INVOKE_TIMEOUT_MS:
        res = f"keep 2 s ({INVOKE_MARGIN} x p99 = {ms(INVOKE_MARGIN * worst)} ms)"
    else:
        res = f"miss: {INVOKE_MARGIN} x p99 = {ms(INVOKE_MARGIN * worst)} ms, not under the 2 s timeout"
    return ("Invoke round trip", "not applicable", "; ".join(cells) or "—", "—", target, res)


def ring_row(d, target):
    lines = d.get("stage3", [])
    floods = [m for m in lines if m.get("bench") == "flood" and "resyncs" in m]
    by_ring = {}
    for m in floods:
        by_ring.setdefault(m.get("ring", 0), {}).setdefault(m.get("per_turn", 16), []).append(m)
    cells, rates = [], []
    for ring in sorted(by_ring):
        parts = []
        for pace in sorted(by_ring[ring]):
            fl = by_ring[ring][pace]
            name = PACE.get(pace, f"{pace} a turn")
            part = f"{name} {sum(m['resyncs'] for m in fl)}"
            unfinished = sum(1 for m in fl if not m.get("finished"))
            if unfinished:
                part += f" ({unfinished} unfinished)"
            parts.append(part)
            if ring == DEFAULT_RING:
                secs = sum(m["ms"] for m in fl) / 1000.0
                mb = sum(m["bytes"] for m in fl) / 1e6
                if secs > 0:
                    rates.append(f"{name} {mb / secs:.1f} MB/s")
        cells.append(f"{ring // 1024} KiB: " + ", ".join(parts))
    if not cells:
        return ("Ring overflow and resync", "not applicable",
                "; ".join(errors(lines, "flood")) or "—", "—", target, "no data")
    n = max(len(v) for r in by_ring.values() for v in r.values())
    cell = "resyncs, " + "; ".join(cells) + f" (each the sum of {n} flood(s) of 4 MiB)"
    if rates:
        cell += "; at 256 KiB the floods ran at " + ", ".join(rates)
    cell = "; ".join([cell] + errors(lines, "flood"))
    clean = [r for r in sorted(by_ring)
             if 4 in by_ring[r] and all(m["resyncs"] == 0 and m.get("finished") for m in by_ring[r][4])]
    if not any(4 in v for v in by_ring.values()):
        res = "no medium flood"
    elif not clean:
        res = "every ring resynced in the medium flood"
    else:
        best = clean[0]
        res = (f"smallest ring with no resync in the medium flood: {best // 1024} KiB "
               + ("(the default)" if best == DEFAULT_RING else f"(the default is {DEFAULT_RING // 1024} KiB)"))
    return ("Ring overflow and resync", "not applicable", cell, "—", target, res)


# ---------------------------------------------------------------- stage 6


def canvas_row(d, target):
    lines = d.get("stage6", [])
    costs = d.get("canvas_cost", {})
    cells, at_cap = [], []
    for m in lines:
        if m.get("bench") != "canvas":
            continue
        case = m.get("case", "?")
        c = costs.get(case)
        desc = CASES.get(case, case)
        if c is None:
            cells.append(f"{desc}: no helper samples")
            continue
        cell = f"{desc}: {c['cpu_pct']:.1f}% of one core, {c['wakeups']:.0f} wakeups/s"
        secs = m.get("secs") or 0
        if m.get("asked") and secs:
            cell += f", {m.get('pictures', 0) / secs:.1f} pictures/s"
            if m.get("errors"):
                cell += f" ({m['errors']} refused)"
        tiles = m.get("tiles") or []
        if tiles:
            cell += f", {sum(tiles) / len(tiles):.0f} tiles a copy"
        cells.append(cell)
        if m.get("asked") and m.get("percent", 0) > 0:
            at_cap.append(c["cpu_pct"])
    cells += errors(lines, "")
    if not at_cap:
        return ("Damage-tile capture", "not applicable", "; ".join(cells) or "—", "—", target, "no data")
    worst = max(at_cap)
    side = "over" if worst > CANVAS_CPU_MAX_PCT else "under"
    res = f"{side} {CANVAS_CPU_MAX_PCT:.0f}% of one core at the cap ({worst:.1f}%): estimate, not the laptop"
    return ("Damage-tile capture", "not applicable", "; ".join(cells), "—", target, res)


ROWS = {
    "Protocol overhead": overhead_row,
    "Snapshot time": snapshot_row,
    "Ring overflow and resync": ring_row,
    "Invoke round trip": invoke_row,
    "Damage-tile capture": canvas_row,
}
