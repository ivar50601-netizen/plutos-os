#!/usr/bin/env python3
"""shard.py K N: the cc-tests and SP1 session tests shard K of N runs, one
"cc NAME" or "session NAME" a line.
shard.py --check: exits 1 and names every t_*.sh that times.txt has no line
for, and every line of times.txt for a test that no longer exists."""
import pathlib
import sys

DEFAULT_SECONDS = 60

here = pathlib.Path(__file__).resolve().parent
times = {}
for line in (here / "times.txt").read_text().splitlines():
    if line.strip() and not line.startswith("#"):
        kind, name, seconds = line.split()
        times[kind, name] = int(seconds)

tests = [("cc", p.stem[2:]) for p in here.glob("t_*.sh") if p.stem != "t_sp1_on_pikko_labwc"]
tests += [("session", p.stem[2:]) for p in (here.parent / "session-tests").glob("t_*.sh")]

if sys.argv[1:] == ["--check"]:
    missing = sorted(set(tests) - set(times))
    stale = sorted(set(times) - set(tests))
    for kind, name in missing:
        print(f"shard.py: no line in times.txt for {kind} {name}")
    for kind, name in stale:
        print(f"shard.py: times.txt has a line for {kind} {name}, which no longer exists")
    sys.exit(1 if missing or stale else 0)

try:
    k, n = int(sys.argv[1]), int(sys.argv[2])
except (IndexError, ValueError):
    sys.exit("usage: shard.py K N | shard.py --check")
if not 1 <= k <= n:
    sys.exit(f"shard.py: shard {k} of {n} does not exist")

tests.sort(key=lambda t: (-times.get(t, DEFAULT_SECONDS), t))

load = [0] * n
for test in tests:
    i = load.index(min(load))
    load[i] += times.get(test, DEFAULT_SECONDS)
    if i == k - 1:
        print(*test)
