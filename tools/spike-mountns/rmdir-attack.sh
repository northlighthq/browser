#!/bin/bash
# Can a same-user process outside the namespace detach the private tmpfs by removing or
# renaming its mountpoint directory in the shared file system?
# Usage: rmdir-attack.sh <scratch dir>
set -u
T=$(dirname "$(readlink -f "$0")")
D=$1
for mode in rmdir rename; do
  M="$D/attack-$mode/root/container-5"
  rm -rf "$D/attack-$mode"; mkdir -p "$M"
  rm -f "$D/att.pid"
  # Dumpable variant (third argument) so this script can look inside afterwards.
  setsid -f python3 -I "$T/late_unshare.py" "$D/att.pid" "$M" dumpable
  sleep 1
  pid=$(cat "$D/att.pid")
  echo "== $mode: inside before: $(ls /proc/$pid/root$M); mounts at it: $(grep -c container-5 /proc/$pid/mountinfo)"
  if [ $mode = rmdir ]; then
    rmdir "$M" && echo "outside rmdir: succeeded"
  else
    mv "$M" "$D/attack-$mode/root/moved" && echo "outside rename: succeeded"
  fi
  mkdir "$M" && echo "outside mkdir: recreated a plain directory"
  echo "inside after: mounts at container-5: $(grep -c container-5 /proc/$pid/mountinfo); $(grep -o '[^ ]*moved[^ ]*' /proc/$pid/mountinfo)"
  # A write by a process of the namespace to the same path now lands where?
  nsenter -t "$pid" -U -m --preserve-credentials sh -c "echo leaked > $M/new-file" 2>&1
  echo "outside sees: $(ls "$M")"
  kill "$pid"
done
