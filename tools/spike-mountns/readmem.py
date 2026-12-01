"""Tries, as an ordinary process of the user, to reach another process: its memory
(/proc/<pid>/mem, ptrace attach mode), its root (/proc/<pid>/root), its namespace
files, and optionally a path through its root. Prints one line per attempt.

Usage: python3 -I readmem.py <pid> [absolute path to list through /proc/<pid>/root]"""
import os
import sys

pid = int(sys.argv[1])
extra = sys.argv[2] if len(sys.argv) > 2 else None


def first_readable(pid):
    with open(f"/proc/{pid}/maps") as f:
        for line in f:
            a, perms = line.split()[:2]
            if perms.startswith("r"):
                return int(a.split("-")[0], 16)


for what in ["mem", "root", "ns/user", "ns/mnt"] + ([f"root{extra}"] if extra else []):
    try:
        if what == "mem":
            addr = first_readable(pid)
            with open(f"/proc/{pid}/mem", "rb") as f:
                f.seek(addr)
                d = f.read(4)
            print(what, "READ", d)
        elif what == "root":
            print(what, "LIST", sorted(os.listdir(f"/proc/{pid}/root"))[:4])
        elif what.startswith("root/"):
            print(what, "LIST", sorted(os.listdir(f"/proc/{pid}/{what}"))[:6])
        else:
            fd = os.open(f"/proc/{pid}/{what}", os.O_RDONLY)
            os.close(fd)
            print(what, "OPEN ok")
    except Exception as e:
        print(what, "DENIED", type(e).__name__, getattr(e, "errno", ""))
