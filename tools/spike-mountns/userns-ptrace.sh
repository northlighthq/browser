#!/bin/bash
# Same-user reachability of processes inside and outside a user namespace, with Yama.
# Targets are started with setsid -f so the reader is not their ancestor.
# Usage: userns-ptrace.sh <scratch dir>
set -u
T=$(dirname "$(readlink -f "$0")")
D=$1
mkdir -p "$D"
rm -f "$D"/*.pid
setsid -f sh -c "echo \$\$ > $D/plain.pid; exec sleep 30"
setsid -f unshare --user --map-current-user --mount sh -c "echo \$\$ > $D/ns.pid; exec sleep 30"
setsid -f unshare --user --map-current-user --mount python3 -I -c "import ctypes,os,time; open('$D/nsnd.pid','w').write(str(os.getpid())); ctypes.CDLL(None).prctl(4,0,0,0,0); time.sleep(30)"
setsid -f python3 -I -c "import ctypes,os,time; open('$D/nd.pid','w').write(str(os.getpid())); ctypes.CDLL(None).prctl(4,0,0,0,0); time.sleep(30)"
# Unshares after exec, mounts a tmpfs, then becomes non-dumpable: the browser process.
setsid -f python3 -I "$T/late_unshare.py" "$D/late.pid" "$D/late-target"
sleep 1.5
echo "ptrace_scope=$(cat /proc/sys/kernel/yama/ptrace_scope)"
for p in plain ns nd nsnd late; do
  pid=$(cat "$D/$p.pid")
  echo "== $p pid=$pid ppid=$(ps -o ppid= "$pid" | tr -d ' ') /proc/pid owner: $(stat -c %U /proc/"$pid"/status)"
  python3 -I "$T/readmem.py" "$pid" "$D/late-target"
done
for p in plain ns nd nsnd late; do kill "$(cat "$D/$p.pid")" 2>/dev/null; done
