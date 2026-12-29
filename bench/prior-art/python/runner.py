# SPDX-License-Identifier: Apache-2.0
"""Python's `json_repair` as one runner in the `baseline.ts` matrix.

Reads `{"cases": {case: document}, "wants": {case: value}}` on stdin — the same documents and the
same expected values every runner is judged by — and prints the `Emitted` wire format. The
denominator is the standard library's `json.loads` on the clean case, measured in this process.

A rate is printed only when the parsed value equals the expected one under a STRICT comparison:
Python's `==` treats `True == 1` and `1 == 1.0`, which would let a wrong answer pass.

The estimator transliterates `bench/estimator.ts`; MEASUREMENT.md owns the reasons.
"""

import json
import sys
import time
from importlib.metadata import version

import json_repair


# The first place `got` differs from `want`, spelled as same-value.ts `seenDifference` spells
# it, so a Python cell's hover answers "differs how?" in the same words as a JS cell's.
def difference(want, got, path="$"):
    if type(want) is not type(got):
        return f"{path}: source {preview(want)}, got {preview(got)}"
    if isinstance(want, list):
        for i in range(max(len(want), len(got))):
            if i >= len(got):
                return f"{path}[{i}]: source {preview(want[i])}, got nothing"
            if i >= len(want):
                return f"{path}[{i}]: source nothing, got {preview(got[i])}"
            found = difference(want[i], got[i], f"{path}[{i}]")
            if found:
                return found
        return None
    if isinstance(want, dict):
        for k in want:
            if k not in got:
                return f"{path}.{k}: source {preview(want[k])}, got nothing"
            found = difference(want[k], got[k], f"{path}.{k}")
            if found:
                return found
        for k in got:
            if k not in want:
                return f"{path}.{k}: source nothing, got {preview(got[k])}"
        return None
    return None if want == got else f"{path}: source {preview(want)}, got {preview(got)}"


def preview(value):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= 40 else text[:39] + "…"


def estimate_ns(fn):
    min_batch_ms, patience, max_batches, budget_ms = 0.5, 25, 200, 200.0
    now = lambda: time.perf_counter_ns() / 1e6
    k = 1
    while True:
        t0 = now()
        for _ in range(k):
            fn()
        ms = now() - t0
        if ms >= min_batch_ms:
            break
        # A zero reading is under one clock step: double rather than aim from an invented reading.
        k = k * 2 if ms == 0 else max(k * 2, int(k * min_batch_ms / max(ms, 0.01)) + 1)
    start = now()
    warm_until = start + budget_ms / 2
    i = 0
    while i < max(k, 100) and now() < warm_until:
        fn()
        i += 1
    deadline = start + budget_ms
    best, unbeaten = float("inf"), 0
    for _ in range(max_batches):
        t0 = now()
        for _ in range(k):
            fn()
        ms = now() - t0
        if ms < best:
            best, unbeaten = ms, 0
        else:
            unbeaten += 1
            if unbeaten >= patience:
                break
        if now() > deadline:
            break
    return best * 1e6 / k


def main():
    received = json.load(sys.stdin)
    cases, wants = received["cases"], received["wants"]
    # Each recorded reader's owed documents (`inspection-scope.ts` `owedBy`): the record, not this
    # file, decides what is timed. A reader with no record runs everything, so the audit reports it.
    owed = received["owed"]
    subjects = {"json": json.loads, "json_repair": json_repair.loads}
    rates = {}
    for name, fn in subjects.items():
        cells = {}
        for case, text in cases.items():
            if name in owed and case not in owed[name]:
                continue
            try:
                got = fn(text)
            except Exception as error:
                line = f"{type(error).__name__}: {error}".split("\n", 1)[0][:120]
                cells[case] = {"verdict": "call failed", "seen": line}
                print(f"{name} {case}: {type(error).__name__}", file=sys.stderr)
                continue
            seen = difference(wants[case], got)
            if seen:
                cells[case] = {"verdict": "answer differs", "seen": seen}
                print(f"{name} {case}: value differs from oracle; no rate", file=sys.stderr)
                continue
            size = len(text.encode("utf-8")) / 1024 / 1024
            cells[case] = size / (estimate_ns(lambda: fn(text)) / 1e9)
        rates[name] = cells
    v = sys.version_info
    runtime = f"python {v.major}.{v.minor} json_repair {version('json_repair')}"
    print(json.dumps({"runtime": runtime, "rates": rates}))


main()
