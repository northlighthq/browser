"""Counts the system calls each traced host made after its seccomp filter was installed.

Usage: calls_after_filter.py <trace dir> [<calls.json>]
Prints, per call, how many traces used it and the total count, then per trace the set;
with a second argument, also writes them as JSON.
"""
import os
import re
import sys
from collections import Counter, defaultdict

LINE = re.compile(r"^(\d+)\s+(?:<\.\.\. )?([a-z_0-9]+)\(")
directory = sys.argv[1]
traces = Counter()
totals = Counter()
per_trace = {}
killed = []
for name in sorted(os.listdir(directory)):
    path = os.path.join(directory, name)
    after = False
    calls = Counter()
    with open(path, errors="replace") as f:
        for line in f:
            if "seccomp(SECCOMP_SET_MODE_FILTER" in line:
                after = True
                continue
            if not after:
                continue
            if "resumed>" in line:
                continue
            if "SIGSYS" in line or "killed by" in line:
                killed.append((name, line.strip()))
            m = LINE.match(line)
            if m:
                calls[m.group(2)] += 1
    per_trace[name] = calls
    for call, n in calls.items():
        traces[call] += 1
        totals[call] += n

print("call traces total")
for call, n in sorted(traces.items(), key=lambda kv: -kv[1]):
    print(f"{call} {n} {totals[call]}")
print()
print("killed:")
for name, line in killed:
    print(f"  {name}: {line}")
print()
for name, calls in per_trace.items():
    print(name, " ".join(sorted(calls)))

if len(sys.argv) > 2:
    import json

    def host_of(name):
        # "<host name>-<test pid>-<n>.trace"
        return name.rsplit("-", 2)[0]

    with open(sys.argv[2], "w") as f:
        json.dump(
            {
                "calls": {
                    call: {"traces": traces[call], "count": totals[call]}
                    for call in sorted(traces)
                },
                "killed": [line for _, line in killed],
                "traces": [
                    {"host": host_of(name), "calls": dict(sorted(calls.items()))}
                    for name, calls in per_trace.items()
                ],
            },
            f,
            indent=1,
        )
        f.write("\n")
