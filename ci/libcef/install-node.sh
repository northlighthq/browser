#!/usr/bin/env bash
# Installs or updates the libcef build service on the build node, as root, from a copy
# of ci/libcef (docs/libcef-builds.md): a Jenkins controller and one build agent, each
# a container with resource limits, on a network of their own. Run from the directory
# holding this script. Changes nothing else on the host: no sysctl, no I/O scheduler,
# no firewall, no other container.
set -euo pipefail
cd "$(dirname "$0")"

root=/services/jenkins
disk=/dev/sda          # the SATA disk holding /services and the Chromium checkout
jenkins_image="${JENKINS_IMAGE:?set JENKINS_IMAGE to jenkins/jenkins@sha256:...}"
# The agent's build user (Dockerfile.agent), which owns the Chromium checkout. Not the
# controller's 1000; pick a uid no account on the node uses.
build_uid=2000

install -d -m 0755 "$root"
install -d -m 0755 -o 1000 -g 1000 "$root/home"
install -d -m 0750 -o root -g 1000 "$root/secrets"
# Readable by the agent's build user, through which sshd reads authorized_keys; the
# host key itself stays 0600 (ssh-keygen's mode).
install -d -m 0755 "$root/agent-ssh"
# The checkout belongs to the build user. Files that builds made as root before it
# existed are handed over once: the walk runs only while the top directory is not the
# user's yet, outside the agent's disk limits, and `-depth` changes that directory
# last, so an interrupted run is finished by the next.
install -d -m 0755 /services/browser-build
if [ "$(stat -c %u:%g /services/browser-build)" != "$build_uid:$build_uid" ]; then
  find /services/browser-build -xdev -depth \( \! -uid "$build_uid" -o \! -gid "$build_uid" \) \
    -exec chown -h "$build_uid:$build_uid" {} +
fi

# Secrets are made here once and never leave the node.
(
  umask 077
  if [ ! -f "$root/secrets/admin-password" ]; then
    head -c 24 /dev/urandom | base64 | tr -d '\n=+/' > "$root/secrets/admin-password"
  fi
  if [ ! -f "$root/secrets/agent-ssh-key" ]; then
    ssh-keygen -q -t ed25519 -N '' -C jenkins-controller -f "$root/secrets/agent-ssh-key"
  fi
  if [ ! -f "$root/agent-ssh/ssh_host_ed25519_key" ]; then
    ssh-keygen -q -t ed25519 -N '' -C browser-ci-agent -f "$root/agent-ssh/ssh_host_ed25519_key"
  fi
  cp "$root/secrets/agent-ssh-key.pub" "$root/agent-ssh/authorized_keys"
  chmod 0644 "$root/agent-ssh/authorized_keys"
  # Jenkins reads the key as base64 up to the end of the file: no newline.
  cut -d" " -f1,2 "$root/agent-ssh/ssh_host_ed25519_key.pub" | tr -d "\n" > "$root/secrets/agent-host-key.pub"
)
# The controller runs as uid 1000 and reads only these.
for f in admin-password agent-ssh-key agent-host-key.pub; do
  chown root:1000 "$root/secrets/$f"
  chmod 0440 "$root/secrets/$f"
done

docker network inspect browser-ci >/dev/null 2>&1 || docker network create browser-ci >/dev/null
docker build -q -t browser-ci-agent --build-arg "BUILD_UID=$build_uid" -f Dockerfile.agent . >/dev/null
docker build -q -t browser-ci-controller --build-arg "JENKINS_IMAGE=$jenkins_image" -f Dockerfile.controller . >/dev/null

docker rm -f browser-ci-agent browser-ci-controller >/dev/null 2>&1 || true
# The agent: half the CPUs, 24 GB without swap, and absolute I/O limits on the SATA
# disk (its scheduler is mq-deadline, which ignores I/O weights), so the services on
# the same disk keep their share. sshd needs SETUID, SETGID and SYS_CHROOT for its
# privilege separation; nothing else is granted.
docker run -d --name browser-ci-agent --hostname browser-ci-agent --network browser-ci \
  --restart unless-stopped \
  --cpus 8 --memory 24g --memory-swap 24g --pids-limit 8192 \
  --device-read-bps "$disk:120mb" --device-write-bps "$disk:80mb" \
  --device-read-iops "$disk:150" --device-write-iops "$disk:100" \
  --cap-drop ALL --cap-add SETUID --cap-add SETGID --cap-add SYS_CHROOT \
  --security-opt no-new-privileges \
  -v /services/browser-build:/build \
  -v "$root/agent-ssh:/etc/ssh/ci:ro" \
  browser-ci-agent >/dev/null
# The controller: reachable only from the node itself (ssh -L to use it).
docker run -d --name browser-ci-controller --network browser-ci --restart unless-stopped \
  --cpus 1 --memory 2g --memory-swap 2g --pids-limit 1024 \
  --cap-drop ALL --security-opt no-new-privileges \
  -p 127.0.0.1:18480:8080 \
  -v "$root/home:/var/jenkins_home" \
  -v "$root/secrets:/run/secrets:ro" \
  browser-ci-controller >/dev/null
echo "installed: controller on 127.0.0.1:18480, agent browser-ci-agent"
