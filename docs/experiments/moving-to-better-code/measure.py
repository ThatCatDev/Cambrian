#!/usr/bin/env python3
"""Runs crates/platform-host/examples/moving.rs in turn and prints medians.

    measure.py modes     the four ways, with 256 KiB of notes
    measure.py state     moving and replaying, by how much the app holds
    measure.py history   replaying, by how much the app has been told

One at a time and the ways in turn, so that what else the machine does falls
on all of them alike. Build first (README.md, "How to run it")."""
import json, os, statistics, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "../../..")
TOOL = os.path.join(ROOT, "target/release/examples/moving")
APP = os.path.join(HERE, "notes/target/wasm32-wasip2/release/notes.wasm")
RUNS = int(os.environ.get("RUNS", 3))


def run(mode, kib, presses, **env):
    out = subprocess.run([TOOL, mode, APP, str(kib), str(presses)], check=True,
                         capture_output=True, text=True, env={**os.environ, **env})
    return json.loads(out.stdout)


def table(cases, columns):
    runs = {name: [] for name in cases}
    for _ in range(RUNS):
        for name, (mode, kib, presses, env) in cases.items():
            runs[name].append(run(mode, kib, presses, **env))
    print("| | " + " | ".join(columns) + " |\n|" + " --- |" * (len(columns) + 1))
    for name, seen in runs.items():
        cells = []
        for column in columns:
            values = [r["marks"].get(column[1:], 0) if column[0] == "@" else r[column] for r in seen]
            cells.append(f"{statistics.median(values):g} ({min(values):g}–{max(values):g})")
        print(f"| {name} | " + " | ".join(cells) + " |")
    ends = {}
    for name, (_, kib, presses, _) in cases.items():
        ends.setdefault((kib, presses), set()).update(r["end"] for r in runs[name])
    print("Same end every way:", all(len(end) == 1 for end in ends.values()))


what = sys.argv[1]
if what == "modes":
    table({mode: (mode, 256, 3000, {}) for mode in ("stay", "replay", "move", "wait")},
          ["first", "@300", "@1000", "@3000", "changed", "away", "slow_ms", "fast_ms"])
elif what == "state":
    table({f"{mode}, {kib >> 10} MiB{', unprepared' * bool(env)}": (mode, kib, 1500, env)
           for kib in (1 << 10, 8 << 10, 64 << 10)
           for mode, env in (("move", {}), ("move", {"CAMBRIAN_MOVE_UNPREPARED": "1"}))},
          ["away", "changed", "total"])
elif what == "history":
    table({f"replay after {n} presses": ("replay", 256, n + 50, {"AFTER": str(n)})
           for n in (1500, 3000)}, ["at_press", "away"])
