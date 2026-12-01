"""Unshares a user and mount namespace after exec (identity uid/gid map, setgroups
deny), makes all mounts private, mounts a tmpfs over argv[2], writes a file into it,
makes itself non-dumpable (unless a third argument is given) and sleeps 30 s. Mirrors
what the browser process does with --spike-private-mount.

Usage: python3 -I late_unshare.py <pid file> <mountpoint> [dumpable]"""
import ctypes
import os
import sys
import time

libc = ctypes.CDLL(None, use_errno=True)
CLONE_NEWUSER = 0x10000000
CLONE_NEWNS = 0x00020000
MS_REC = 16384
MS_PRIVATE = 1 << 18

pidfile, target = sys.argv[1], sys.argv[2]
os.makedirs(target, exist_ok=True)
uid, gid = os.getuid(), os.getgid()
if libc.unshare(CLONE_NEWUSER | CLONE_NEWNS) != 0:
    raise OSError(ctypes.get_errno(), "unshare")
open("/proc/self/setgroups", "w").write("deny")
open("/proc/self/uid_map", "w").write(f"{uid} {uid} 1")
open("/proc/self/gid_map", "w").write(f"{gid} {gid} 1")
if libc.mount(b"none", b"/", None, MS_REC | MS_PRIVATE, None) != 0:
    raise OSError(ctypes.get_errno(), "make-rprivate")
if libc.mount(b"tmpfs", target.encode(), b"tmpfs", 0, b"mode=0700,size=16m") != 0:
    raise OSError(ctypes.get_errno(), "mount tmpfs")
open(os.path.join(target, "SECRET-in-tmpfs"), "w").write("secret")
if len(sys.argv) < 4:
    libc.prctl(4, 0, 0, 0, 0)
open(pidfile, "w").write(str(os.getpid()))
time.sleep(30)
