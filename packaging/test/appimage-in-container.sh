#!/bin/sh
# Runs inside the test container (packaging/test/appimage.sh): /packaging is packaging/
# of the repository, /fixtures the signed test releases (`cargo run -p updater
# --example test_releases`), $DISTRO the distribution.
set -eu
. /packaging/name.env
failures=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }
step() { echo; echo "=== $*"; }
dir="/opt/$NAME"

step "runtime libraries, Xvfb and fonts on $DISTRO (an AppImage relies on the system's)"
case "$DISTRO" in
  debian|ubuntu)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends xvfb curl ca-certificates python3 \
      fontconfig fonts-dejavu-core libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 \
      libatspi2.0-0t64 libcairo2 libcups2t64 libdbus-1-3 libdrm2 libexpat1 libgbm1 \
      libglib2.0-0t64 libnspr4 libnss3 libpango-1.0-0 libudev1 libx11-6 libxcb1 \
      libxcomposite1 libxdamage1 libxext6 libxfixes3 libxkbcommon0 libxrandr2 \
      libtss2-esys-3.0.2-0t64 libtss2-tctildr0t64 libtss2-mu-4.0.1-0t64 >/dev/null
    ;;
  fedora)
    dnf install -y -q xorg-x11-server-Xvfb curl python3 fontconfig dejavu-sans-fonts \
      alsa-lib at-spi2-atk at-spi2-core cairo cups-libs dbus-libs expat glib2 libX11 \
      libxcb libXcomposite libXdamage libXext libXfixes libxkbcommon libXrandr libdrm \
      mesa-libgbm nspr nss pango systemd-libs tpm2-tss >/dev/null
    ;;
  arch)
    # The AUR package's dependencies, the same libraries the AppImage needs.
    pacman -Syu --noconfirm -q xorg-server-xvfb curl python fontconfig ttf-dejavu \
      $(sed -n 's/^\tdepends = //p' /packaging/aur/northlight-browser-bin/.SRCINFO) >/dev/null
    ;;
  *) echo "error: unknown DISTRO '$DISTRO'" >&2; exit 2 ;;
esac

useradd -m tester
install -o tester -m 0755 /fixtures/old.AppImage /home/tester/old.AppImage
mkdir -p /tmp/www
echo '<!doctype html><title>appimage-first</title><p>first' > /tmp/www/first.html
echo '<!doctype html><title>appimage-after-update</title><p>after the update' > /tmp/www/after.html
chmod -R a+rX /tmp/www

step "a copy run without installing, where user namespaces are unavailable"
# No FUSE in a container: the runtime extracts the image and runs it from there.
run_appimage() {
  runuser -u tester -- env -u LD_LIBRARY_PATH APPIMAGE_EXTRACT_AND_RUN=1 HOME=/home/tester \
    /home/tester/old.AppImage "$@"
}
status=0
run_appimage --portable >/tmp/portable.log 2>&1 || status=$?
if [ "$status" -ne 0 ] && grep -q "never runs without its sandbox" /tmp/portable.log &&
  ! grep -qi "no usable sandbox" /tmp/portable.log; then
  pass "--portable is refused with the reason, before Chromium starts (status $status)"
else
  fail "--portable: status $status"
fi
sed 's/^/  /' /tmp/portable.log | head -n 8
status=0
run_appimage >/tmp/unsandboxed.log 2>&1 || status=$?
# There is no polkit in the container: the copy says it has to be installed and that
# pkexec could not run, and starts nothing.
if [ "$status" -ne 0 ] && grep -q "has to be installed" /tmp/unsandboxed.log &&
  grep -q "error: cannot install" /tmp/unsandboxed.log &&
  ! grep -qi "no usable sandbox" /tmp/unsandboxed.log; then
  pass "without --portable it asks to be installed through pkexec (status $status)"
else
  fail "without --portable: status $status"
fi
sed 's/^/  /' /tmp/unsandboxed.log | head -n 8

step "release host and test source"
mkdir -p /tmp/srv
cp -a /fixtures/srv/. /tmp/srv/
ln -s noop /tmp/srv/current
# Release files come from another address, through two redirects, as from GitHub.
python3 /packaging/test/release-server.py /tmp/srv 8000 >/tmp/http.log 2>&1 &
server=$!
install -d -m 0755 "/etc/$NAME"
printf 'root = %s\nurl = %s\nfiles = %s\n' "$(cat /fixtures/root.hex)" \
  http://127.0.0.1:8000/current/releases.json \
  'http://127.0.0.1:8000/download/v{version}/{file}' >"/etc/$NAME/test-source"
chmod 0644 "/etc/$NAME/test-source"
i=0
until curl -fs http://127.0.0.1:8000/current/releases.json >/dev/null || [ $i -ge 20 ]; do
  sleep 0.5
  i=$((i + 1))
done

step "install: the AppImage's own updater, as root, with the AppImage on standard input"
# What `pkexec` runs after the browser copied the updater out of its AppImage.
mkdir -m 0700 /tmp/extract
(cd /tmp/extract && /home/tester/old.AppImage --appimage-extract "opt/$NAME/updater" >/dev/null)
install -d -m 0700 /tmp/root-step
install -m 0755 "/tmp/extract/squashfs-root/opt/$NAME/updater" /tmp/root-step/updater
if /tmp/root-step/updater install silent </home/tester/old.AppImage >/tmp/install.log 2>&1; then
  pass "installed: $(tail -n1 /tmp/install.log)"
else
  fail "the install failed"
  cat /tmp/install.log
fi

step "installed files"
check_tree() {
  if [ "$(stat -c '%U:%G %a' "$dir/chrome-sandbox")" = "root:root 4755" ]; then
    pass "chrome-sandbox is root:root 4755"
  else
    fail "chrome-sandbox is $(stat -c '%U:%G %a' "$dir/chrome-sandbox")"
  fi
  bad=$(find "$dir" | while read -r f; do
    case "${f#"$dir"/}" in
      chrome-sandbox) want=4755 ;;
      "$NAME"|plugin-host|plugin-host-js|sealer|updater|libcef.so|libvk_swiftshader.so|libvulkan.so.1) want=755 ;;
      *) if [ -d "$f" ]; then want=755; else want=644; fi ;;
    esac
    if [ -L "$f" ]; then echo "$f is a symlink"; continue; fi
    have=$(stat -c %a "$f")
    [ "$have" = "$want" ] || echo "$f has mode $have, not $want"
  done)
  [ -z "$bad" ] && pass "every mode in $dir is the fixed one" || fail "modes: $bad"
  others=$(find "$dir" "/usr/bin/$NAME" "/usr/share/applications/$NAME.desktop" \
    "/usr/share/metainfo/$APP_ID.metainfo.xml" "/etc/$NAME" "/var/lib/$NAME" \
    ! -user root -o ! -group root | head -n5)
  [ -z "$others" ] && pass "every file is owned by root" || fail "not owned by root: $others"
  if (cd / && sha256sum -c --quiet "$dir/MANIFEST.sha256"); then
    pass "every file matches MANIFEST.sha256"
  else
    fail "files differ from MANIFEST.sha256"
  fi
  [ "$(readlink "/usr/bin/$NAME")" = "$dir/$NAME" ] && pass "/usr/bin/$NAME points into $dir" ||
    fail "/usr/bin/$NAME points to $(readlink "/usr/bin/$NAME")"
  version=$(sed -n 's/.*"base_version": *"\([^"]*\)".*/\1/p' "$dir/build-info.json")
  state=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "/var/lib/$NAME/state.json")
  [ "$version" = "$1" ] && [ "$state" = "$1" ] && pass "the tree and the state say $1" ||
    fail "the tree says $version and the state $state, not $1"
}
check_tree 0.0.1
missing=$(for f in $(find "$dir" -maxdepth 1 -type f); do
  head -c4 "$f" | grep -q ELF || continue
  ldd "$f" | grep 'not found' | sed "s|^|$f: |"
done)
[ -z "$missing" ] && pass "every executable and library finds its libraries" || fail "missing libraries: $missing"
policy="/usr/share/polkit-1/actions/org.northlight-browser.updater.policy"
for f in "$policy" "/etc/systemd/system/$NAME-update.service" "/etc/systemd/system/$NAME-update.timer" \
  "/etc/systemd/system/timers.target.wants/$NAME-update.timer" "/etc/$NAME/update.conf" \
  "/var/lib/$NAME/state.json"; do
  [ -e "$f" ] && pass "$f exists" || fail "$f is missing"
done
grep -q "<allow_active>auth_admin</allow_active>" "$policy" &&
  grep -q "org.freedesktop.policykit.exec.path\">$dir/updater<" "$policy" &&
  ! grep -q "auth_admin_keep" "$policy" &&
  pass "the policy asks for the administrator's password every time, for $dir/updater only" ||
  fail "the policy is not the fixed one"
grep -qx 'mode = silent' "/etc/$NAME/update.conf" && pass "the mode is silent" ||
  fail "update.conf: $(cat "/etc/$NAME/update.conf")"
[ "$(stat -c %a "/var/lib/$NAME")" = 755 ] && [ "$(stat -c %a "/var/lib/$NAME/state.json")" = 644 ] &&
  pass "the state is readable by users and writable by root only" ||
  fail "state modes: $(stat -c '%n %a' "/var/lib/$NAME" "/var/lib/$NAME/state.json")"
leftover=$(find /opt -maxdepth 1 -name ".$NAME-staging-*")
[ -z "$leftover" ] && pass "no staging directory is left" || fail "left: $leftover"

step "start the installed copy under Xvfb on a throwaway profile, with the setuid sandbox"
Xvfb :5 -screen 0 1280x800x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
xvfb=$!
sleep 2
pids_of() {
  for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in "$1"*) echo "${p#/proc/}" ;; esac
  done
  return 0
}
browser_pid() {
  for p in $(pids_of "$1"); do
    tr '\0' ' ' <"/proc/$p/cmdline" | grep -q -- '--type=' || { echo "$p"; return 0; }
  done
  return 0
}
# Waits until DevTools lists a page with title $1.
wait_title() {
  i=0
  while [ $i -lt 60 ]; do
    i=$((i + 1))
    sleep 1
    curl -s http://127.0.0.1:9222/json/list | grep -q "\"title\": *\"$1\"" && return 0
  done
  return 1
}
profile=$(runuser -u tester -- mktemp -d /tmp/profile-XXXX)
runuser -u tester -- env -u LD_LIBRARY_PATH DISPLAY=:5 "/usr/bin/$NAME" \
  --user-data-dir="$profile" --ozone-platform=x11 --remote-debugging-port=9222 \
  file:///tmp/www/first.html >/tmp/browser.log 2>&1 &
# A local page from the command line is asked about first; answered Open, as the user
# would (answer-link.py).
python3 /packaging/test/answer-link.py 9222 /tmp/www/first.html >/tmp/answer.log 2>&1 &
browser=""
if wait_title appimage-first; then
  browser=$(browser_pid "$dir/$NAME")
  pass "the installed copy loads a page (pid $browser)"
  [ -n "$(pids_of "$dir/chrome-sandbox")" ] && pass "chrome-sandbox runs" || fail "no chrome-sandbox process"
else
  fail "the page did not load within 60 s"
  tail -n 30 /tmp/browser.log
  cat /tmp/answer.log
fi

# A snapshot of what an update may change: the tree (names, owners, modes, contents),
# the command, the installed version and the files outside /opt.
snapshot() {
  {
    find "$dir" /usr/share/applications /usr/share/metainfo /usr/share/icons "/usr/bin/$NAME" \
      -path "*$NAME*" -printf '%p %u %g %m %s %l\n' 2>/dev/null | LC_ALL=C sort
    find "$dir" -type f -exec sha256sum {} + | LC_ALL=C sort
    sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "/var/lib/$NAME/state.json"
    cat "/etc/$NAME/update.conf"
  } | sha256sum
}
serve() { ln -sfn "$1" /tmp/srv/current; }
updater="$dir/updater"

step "refusals leave the installation unchanged"
before=$(snapshot)
status=0
"$updater" install silent </home/tester/old.AppImage >/tmp/again.log 2>&1 || status=$?
[ "$status" -ne 0 ] && [ "$(snapshot)" = "$before" ] &&
  pass "installing the installed version again is refused: $(grep error: /tmp/again.log | tail -n1)" ||
  fail "installing the same version again: status $status, changed: $([ "$(snapshot)" = "$before" ] && echo no || echo yes)"
serve noop
status=0
"$updater" update >/tmp/noop.log 2>&1 || status=$?
[ "$status" -eq 0 ] && [ "$(snapshot)" = "$before" ] &&
  pass "a manifest without a newer release changes nothing: $(tail -n1 /tmp/noop.log)" ||
  { fail "noop: status $status"; cat /tmp/noop.log; }
for case in tampered badsig expired lower moved; do
  serve "$case"
  status=0
  "$updater" update >"/tmp/$case.log" 2>&1 || status=$?
  if [ "$status" -ne 0 ] && [ "$(snapshot)" = "$before" ] && [ -n "$(browser_pid "$dir/$NAME")" ]; then
    pass "$case is refused and changes nothing: $(grep error: "/tmp/$case.log" | tail -n1)"
  else
    fail "$case: status $status, changed: $([ "$(snapshot)" = "$before" ] && echo no || echo yes)"
    cat "/tmp/$case.log"
  fi
done
grep -q "taken only from their own address" /tmp/moved.log &&
  ! grep -q "GET /good/" /tmp/http.log &&
  pass "a redirected manifest is refused without fetching its target" ||
  fail "a redirected manifest: $(grep error: /tmp/moved.log | tail -n1)"
leftover=$(find /opt -maxdepth 1 -name ".$NAME-staging-*")
[ -z "$leftover" ] && pass "no staging directory is left after the refusals" || fail "left: $leftover"

step "set-mode"
"$updater" set-mode notify >/tmp/mode.log 2>&1 && grep -qx 'mode = notify' "/etc/$NAME/update.conf" &&
  pass "set-mode notify" || { fail "set-mode notify"; cat /tmp/mode.log; }
serve good
"$updater" timer >/tmp/timer.log 2>&1 && grep -q 0.0.1 "/var/lib/$NAME/state.json" &&
  pass "the timer installs nothing in notify mode: $(tail -n1 /tmp/timer.log)" ||
  { fail "timer in notify mode"; cat /tmp/timer.log; }
"$updater" set-mode silent >/dev/null 2>&1

step "update to a newer signed release while the browser runs"
old_sandbox="$dir/chrome-sandbox"
status=0
"$updater" timer >/tmp/good.log 2>&1 || status=$?
if [ "$status" -eq 0 ] && grep -q "GET /download/v0.0.2/" /tmp/http.log &&
  grep -q "GET /assets/" /tmp/http.log; then
  pass "updated through the release files' redirects: $(tail -n1 /tmp/good.log)"
else
  fail "the update failed (status $status)"
  cat /tmp/good.log
fi
check_tree 0.0.2
grep -q '"newest"' "/var/lib/$NAME/state.json" && echo "  state: $(tr -d '\n' <"/var/lib/$NAME/state.json")"
if [ -n "$browser" ] && [ -d "/proc/$browser" ]; then
  exe=$(readlink "/proc/$browser/exe")
  case "$exe" in
    "/opt/.$NAME-staging-"*) pass "the running browser kept its old tree ($exe)" ;;
    *) fail "the running browser's executable is $exe" ;;
  esac
  kept="$(dirname "$exe")/chrome-sandbox"
  [ "$(stat -c %a "$kept")" = 755 ] && pass "the old tree's chrome-sandbox lost its setuid bit" ||
    fail "the old tree's chrome-sandbox has mode $(stat -c %a "$kept")"
  curl -s -X PUT "http://127.0.0.1:9222/json/new?file:///tmp/www/after.html" >/dev/null
  wait_title appimage-after-update && pass "a new tab of the running browser still loads" ||
    { fail "a new tab did not load after the update"; tail -n 20 /tmp/browser.log; }
else
  fail "the browser did not keep running through the update"
fi
kill "$browser" 2>/dev/null || true
i=0
while [ -n "$(pids_of "/opt/.$NAME-staging-")$(pids_of "$dir/")" ] && [ $i -lt 20 ]; do sleep 0.5; i=$((i + 1)); done
for p in $(pids_of "/opt/.$NAME-staging-") $(pids_of "$dir/"); do kill -9 "$p" 2>/dev/null || true; done

step "start the updated copy"
profile=$(runuser -u tester -- mktemp -d /tmp/profile-XXXX)
runuser -u tester -- env -u LD_LIBRARY_PATH DISPLAY=:5 "/usr/bin/$NAME" \
  --user-data-dir="$profile" --ozone-platform=x11 --remote-debugging-port=9222 \
  file:///tmp/www/first.html >/tmp/browser2.log 2>&1 &
python3 /packaging/test/answer-link.py 9222 /tmp/www/first.html >/tmp/answer2.log 2>&1 &
if wait_title appimage-first; then
  pass "the updated copy loads a page with chrome-sandbox $(stat -c '%U:%G %a' "$old_sandbox")"
else
  fail "the updated copy did not load the page"
  tail -n 30 /tmp/browser2.log
  cat /tmp/answer2.log
fi
browser=$(browser_pid "$dir/$NAME")
[ -n "$browser" ] && kill "$browser" 2>/dev/null
i=0
while [ -n "$(pids_of "$dir/")" ] && [ $i -lt 20 ]; do sleep 0.5; i=$((i + 1)); done
for p in $(pids_of "$dir/"); do kill -9 "$p" 2>/dev/null || true; done
kill "$xvfb" "$server" 2>/dev/null || true

step "uninstall"
if "$updater" uninstall >/tmp/uninstall.log 2>&1; then
  pass "uninstalled"
else
  fail "uninstall failed"
  cat /tmp/uninstall.log
fi
found=$(for d in /opt /usr /etc /var/lib; do
  find "$d" \( -name "*$NAME*" -o -name "*$APP_ID*" \) -print 2>/dev/null
done; true)
[ -z "$found" ] && pass "nothing named $NAME or $APP_ID in /opt, /usr, /etc or /var/lib" ||
  fail "still present: $found"

echo
if [ "$failures" -eq 0 ]; then
  echo "RESULT: $DISTRO passed"
else
  echo "RESULT: $DISTRO failed ($failures checks)"
  exit 1
fi
