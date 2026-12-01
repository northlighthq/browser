"""Watches for the browser process (pid written to argv[1]) and, as an unrelated
same-user process, tries to read its memory while it is in a user namespace other than
ours but still dumpable: the startup window. Writes what it saw to argv[2]."""
import os
import sys
import time

pidfile, out = sys.argv[1], sys.argv[2]
mine = os.readlink("/proc/self/ns/user")
deadline = time.time() + 20
events = []
pid = None
while time.time() < deadline and pid is None:
    try:
        pid = int(open(pidfile).read())
    except (OSError, ValueError):
        time.sleep(0.001)
start = time.time()
seen_other_ns = None
read_ok = 0
denied = 0


def read_mem(pid):
    with open(f"/proc/{pid}/maps") as f:
        addr = int(f.readline().split("-")[0], 16)
    with open(f"/proc/{pid}/mem", "rb") as f:
        f.seek(addr)
        return f.read(4)


while pid and time.time() < deadline:
    try:
        ns = os.readlink(f"/proc/{pid}/ns/user")
    except OSError as e:
        if seen_other_ns is not None or time.time() - start > 1:
            events.append(f"ns/user no longer readable at +{time.time() - start:.3f}s ({e.strerror})")
            break
        time.sleep(0.0005)
        continue
    if ns != mine:
        if seen_other_ns is None:
            seen_other_ns = time.time() - start
            events.append(f"browser in another user namespace {ns} at +{seen_other_ns:.3f}s")
        try:
            if read_mem(pid):
                read_ok += 1
                if read_ok == 1:
                    events.append(f"READ browser memory while in the new namespace at +{time.time() - start:.3f}s")
        except OSError as e:
            denied += 1
            if denied == 1:
                events.append(f"memory read denied at +{time.time() - start:.3f}s: {e.strerror}")
    else:
        try:
            read_mem(pid)
            if not any(x.startswith("READ before") for x in events):
                events.append(f"READ before unshare at +{time.time() - start:.3f}s")
        except OSError as e:
            if not any(x.startswith("denied before") for x in events):
                events.append(f"denied before unshare (initial namespace): {e.strerror}")
    time.sleep(0.0005)
events.append(f"successful reads in the window: {read_ok}, denied: {denied}")
open(out, "w").write("\n".join(events) + "\n")
