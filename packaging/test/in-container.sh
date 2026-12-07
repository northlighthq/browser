#!/bin/sh
# Runs inside the test container (packaging/test/run.sh): /packaging is packaging/ of
# the repository, /out stage.sh's output, $DISTRO the distribution.
set -eu
. /out/version.env
. /packaging/name.env
failures=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }
step() { echo; echo "=== $*"; }

step "install $NAME $VERSION on $DISTRO"
case "$DISTRO" in
  debian|ubuntu)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends xvfb curl ca-certificates python3 >/dev/null
    # With recommended packages, as a user's apt would install it.
    apt-get install -y -qq "/out/${NAME}_${DEB_VERSION}_amd64.deb" >/dev/null
    owned() { dpkg -L "$NAME"; }
    remove() { apt-get purge -y -qq "$NAME" >/dev/null; }
    replaced() { dpkg-query -W -f='${Conflicts}\n${Replaces}\n' "$NAME"; }
    ;;
  fedora)
    dnf install -y -q xorg-x11-server-Xvfb curl python3 >/dev/null
    dnf install -y -q /out/"$NAME"-*.x86_64.rpm >/dev/null
    owned() { rpm -ql "$NAME"; }
    remove() { dnf remove -y -q "$NAME" >/dev/null; }
    replaced() { rpm -q --obsoletes "$NAME"; }
    ;;
  arch)
    pacman -Syu --noconfirm -q xorg-server-xvfb curl python fakeroot binutils >/dev/null
    # The AUR package as a user builds it: makepkg as a non-root user, with the source
    # pointed at the local tarball instead of the release download.
    useradd -m builder
    mkdir /home/builder/pkg
    cp /packaging/aur/nyzuri-browser-bin/PKGBUILD "/out/$TARBALL" /home/builder/pkg/
    sed -i "s|^source=.*|source=(\"$TARBALL\")|" /home/builder/pkg/PKGBUILD
    chown -R builder /home/builder/pkg
    # What `makepkg -s` would install through sudo: the dependencies .SRCINFO lists.
    pacman -S --needed --noconfirm -q --asdeps \
      $(sed -n 's/^\tdepends = //p' /packaging/aur/nyzuri-browser-bin/.SRCINFO) >/dev/null
    if ! runuser -u builder -- sh -c 'cd /home/builder/pkg && makepkg --nocolor' >/tmp/makepkg.log 2>&1; then
      tail -n 30 /tmp/makepkg.log
      echo "error: makepkg failed" >&2
      exit 1
    fi
    tail -n 3 /tmp/makepkg.log
    pacman -U --noconfirm /home/builder/pkg/"$NAME"-bin-*.pkg.tar.zst >/dev/null
    owned() { pacman -Qlq "$NAME-bin"; }
    remove() { pacman -Rns --noconfirm "$NAME-bin" >/dev/null; }
    replaced() { pacman -Qi "$NAME-bin" | sed -n 's/^\(Conflicts With\|Replaces\) *: //p'; }
    ;;
  *) echo "error: unknown DISTRO '$DISTRO'" >&2; exit 2 ;;
esac
owned | sort > /tmp/owned
# The package under the browser's earlier working name gives way to this one.
if replaced | tr ' ,' '\n\n' | sed 's/[<>=].*//' | grep -qx "$REPLACES"; then
  pass "$NAME replaces $REPLACES"
else
  fail "$NAME does not replace $REPLACES: $(replaced | tr '\n' ' ')"
fi

dir="/opt/$NAME"
step "installed files"
if [ "$(stat -c '%U:%G %a' "$dir/chrome-sandbox")" = "root:root 4755" ]; then
  pass "chrome-sandbox is root:root 4755"
else
  fail "chrome-sandbox is $(stat -c '%U:%G %a' "$dir/chrome-sandbox")"
fi
# The fixed modes stage.sh gives the tree (its list of executables), with
# chrome-sandbox setuid; no symlinks inside the install directory.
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
others=$(find "$dir" /usr/bin/"$NAME" "/usr/share/applications/$APP_ID.desktop" ! -user root -o ! -group root | head -n5)
[ -z "$others" ] && pass "every file is owned by root" || fail "not owned by root: $others"
if (cd / && sha256sum -c --quiet "$dir/MANIFEST.sha256"); then
  pass "every file matches MANIFEST.sha256"
else
  fail "files differ from MANIFEST.sha256"
fi
missing=$(for f in $(find "$dir" -maxdepth 1 -type f); do
  head -c4 "$f" | grep -q ELF || continue
  ldd "$f" | grep 'not found' | sed "s|^|$f: |"
done)
[ -z "$missing" ] && pass "every executable and library finds its libraries" || fail "missing libraries: $missing"
[ "$(readlink -f "/usr/bin/$NAME")" = "$dir/$NAME" ] && pass "/usr/bin/$NAME points into $dir" ||
  fail "/usr/bin/$NAME points to $(readlink -f "/usr/bin/$NAME")"

# Pages need fonts: Chromium reads the system's fontconfig configuration.
if [ -f /etc/fonts/fonts.conf ] && [ -n "$(find /usr/share/fonts -type f \( -name '*.ttf' -o -name '*.otf' \) | head -n1)" ]; then
  pass "a fontconfig configuration and fonts are installed"
else
  fail "no fontconfig configuration or no fonts (/etc/fonts/fonts.conf, /usr/share/fonts)"
fi

step "start under Xvfb on a throwaway profile, as a user, with the setuid sandbox"
useradd -m tester
mkdir -p /tmp/www
echo '<!doctype html><title>packaged-file-url</title><p>file URL' > /tmp/www/page.html
echo '<!doctype html><title>packaged-bare-path</title><p>bare path' > /tmp/www/path.html
chmod -R a+rX /tmp/www
Xvfb :5 -screen 0 1280x800x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
xvfb=$!
sleep 2

# Starts the browser on a new throwaway profile with DevTools on port 9222 and waits
# until a page with title $2 is listed; sets $browser to the browser process's PID. A
# local page ($4, its path) is a link from another program, which the browser asks
# about first: the question is answered Open, as the user would.
launch() {
  profile=$(runuser -u tester -- mktemp -d /tmp/profile-XXXX)
  runuser -u tester -- env -u LD_LIBRARY_PATH DISPLAY=:5 "/usr/bin/$NAME" \
    --user-data-dir="$profile" --ozone-platform=x11 --remote-debugging-port=9222 \
    "$1" >"/tmp/browser-$3.log" 2>&1 &
  if [ -n "${4:-}" ]; then
    python3 /packaging/test/answer-link.py 9222 "$4" >"/tmp/answer-$3.log" 2>&1 &
  fi
  browser=""
  i=0
  while [ $i -lt 60 ]; do
    i=$((i + 1))
    sleep 1
    if curl -s http://127.0.0.1:9222/json/list | grep -q "\"title\": *\"$2\""; then
      browser=$(pids_of "$dir/$NAME" | while read -r p; do
        tr '\0' ' ' <"/proc/$p/cmdline" | grep -q -- '--type=' || echo "$p"; done | head -n1)
      return 0
    fi
  done
  return 1
}
# PIDs of the processes running executable $1.
pids_of() {
  for p in /proc/[0-9]*; do
    [ "$(readlink "$p/exe" 2>/dev/null)" = "$1" ] && echo "${p#/proc/}"
  done
  return 0
}
stop() {
  [ -n "$browser" ] && kill "$browser" 2>/dev/null
  i=0
  while [ -n "$(pids_of "$dir/$NAME")" ] && [ $i -lt 20 ]; do sleep 0.5; i=$((i + 1)); done
  for p in $(pids_of "$dir/$NAME"); do kill -9 "$p" 2>/dev/null; done
  return 0
}

if launch "file:///tmp/www/page.html" "packaged-file-url" file /tmp/www/page.html; then
  pass "a file:// URL given on the command line loads once its question is answered (pid $browser)"
  renderer=$(pids_of "$dir/$NAME" | while read -r p; do
    tr '\0' ' ' <"/proc/$p/cmdline" | grep -q -- '--type=renderer' && echo "$p"; done | head -n1)
  helper=$(pids_of "$dir/chrome-sandbox" | head -n1)
  if [ -n "$helper" ]; then
    pass "chrome-sandbox runs (pid $helper)"
  else
    fail "no chrome-sandbox process"
  fi
  if [ -n "$renderer" ]; then
    ns() { readlink "/proc/$1/ns/$2"; }
    echo "browser  $browser: user $(ns "$browser" user) pid $(ns "$browser" pid) net $(ns "$browser" net)"
    echo "renderer $renderer: user $(ns "$renderer" user) pid $(ns "$renderer" pid) net $(ns "$renderer" net)"
    grep -E '^(NoNewPrivs|Seccomp|Seccomp_filters|Uid):' "/proc/$renderer/status" | sed 's/^/renderer /'
    grep -E '^(Seccomp_filters):' "/proc/$browser/status" | sed 's/^/browser  /'
    # The setuid sandbox gives renderers new PID and network namespaces but keeps the
    # browser's user namespace; the namespace sandbox would create a user namespace.
    if [ "$(ns "$renderer" user)" = "$(ns "$browser" user)" ] &&
      [ "$(ns "$renderer" pid)" != "$(ns "$browser" pid)" ] &&
      [ "$(ns "$renderer" net)" != "$(ns "$browser" net)" ]; then
      pass "the renderer is in the setuid sandbox's PID and network namespaces, in the browser's user namespace"
    else
      fail "the renderer's namespaces are not the setuid sandbox's"
    fi
    nnp=$(sed -n 's/^NoNewPrivs:[[:space:]]*//p' "/proc/$renderer/status")
    rf=$(sed -n 's/^Seccomp_filters:[[:space:]]*//p' "/proc/$renderer/status")
    bf=$(sed -n 's/^Seccomp_filters:[[:space:]]*//p' "/proc/$browser/status")
    if [ "$nnp" = 1 ] && [ "${rf:-0}" -gt "${bf:-0}" ]; then
      pass "the renderer has no_new_privs and Chromium's seccomp filter on top of the container's"
    else
      fail "renderer NoNewPrivs=$nnp seccomp filters $rf (browser $bf)"
    fi
  else
    fail "no renderer process"
  fi
  grep -i 'sandbox' /tmp/browser-file.log | head -n 5 || true
else
  fail "the file:// page did not load within 60 s"
  tail -n 30 /tmp/browser-file.log
  cat /tmp/answer-file.log
fi
stop

# Desktop launchers (GLib, KIO) pass %u as a URL; a path, as typed in a terminal, is
# refused as a link from another program (only file:// URLs of HTML files are asked
# about). Reported, not counted as a failure of the package.
if launch "/tmp/www/path.html" "packaged-bare-path" path; then
  echo "INFO: a bare file path given on the command line loads"
else
  echo "INFO: a bare file path given on the command line does not load (refused as a link from another program)"
fi
stop
kill "$xvfb" 2>/dev/null || true

step "uninstall"
remove
left=$(while read -r f; do
  if [ -e "$f" ] || [ -L "$f" ]; then
    case "$f" in "$dir"*|*"$NAME"*|*"$APP_ID"*) echo "$f" ;; esac
  fi
done </tmp/owned)
[ -z "$left" ] && pass "no file of the package is left" || fail "left behind: $left"
# /opt itself goes when the package created it.
found=$(for d in /opt /usr; do [ -d "$d" ] && find "$d" \( -name "*$NAME*" -o -name "*$APP_ID*" \) -print; done; true)
[ -z "$found" ] && pass "nothing named $NAME or $APP_ID in /opt or /usr" || fail "still present: $found"
cached=$(grep -rl "$NAME" /usr/share/applications /usr/share/mime 2>/dev/null || true)
[ -z "$cached" ] && pass "no desktop or MIME cache names it" || fail "caches still name it: $cached"

echo
if [ "$failures" -eq 0 ]; then
  echo "RESULT: $DISTRO passed"
else
  echo "RESULT: $DISTRO failed ($failures checks)"
  exit 1
fi
