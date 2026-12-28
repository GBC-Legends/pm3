#!/bin/sh
# `systemctl stop` of a real service gives each process its own kill-timeout-ms:
# a process that needs 35 s to save its state gets them, although the unit says
# TimeoutStopSec=30, because the daemon asks systemd for more time.
# Needs root, a running systemd and a bundle directory with pm3 and pm3-daemon.
# Creates and removes the account pm3stoptest.
set -eu
[ "$(id -u)" = 0 ] || { echo 'run as root' >&2; exit 1; }
[ "$#" -eq 1 ] || { echo "usage: $0 BUNDLE_DIR" >&2; exit 1; }
REPO=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
BUNDLE=$(CDPATH= cd -- "$1" && pwd)
ACCOUNT=pm3stoptest
UNIT=pm3-$ACCOUNT.service
HOME_DIR=/home/$ACCOUNT
fail() { echo "FAIL: $*" >&2; journalctl -u "$UNIT" --no-pager -n 40 >&2 || true; exit 1; }
cleanup() {
    sh "$REPO/install.sh" --yes --user "$ACCOUNT" --uninstall >/dev/null 2>&1 || true
    pkill -KILL -u "$ACCOUNT" 2>/dev/null || true
    userdel -r "$ACCOUNT" 2>/dev/null || true
}
trap cleanup EXIT
cleanup
useradd -m -d "$HOME_DIR" -s /bin/sh "$ACCOUNT"
as() { (cd "$HOME_DIR" && runuser -u "$ACCOUNT" -- env HOME="$HOME_DIR" "$@"); }

sh "$REPO/install.sh" --yes --user "$ACCOUNT" --from-dir "$BUNDLE" >/dev/null
grep -q '^NotifyAccess=main$' "/etc/systemd/system/$UNIT" || fail 'NotifyAccess=main is missing'
grep -q '^TimeoutStopSec=30$' "/etc/systemd/system/$UNIT" || fail 'expected TimeoutStopSec=30'

cat > "$HOME_DIR/saver.py" <<'PY'
import pathlib, signal, sys, time
home = pathlib.Path.home()
def save(*_):
    time.sleep(35)
    (home/'saved').write_text('state saved')
    sys.exit(0)
signal.signal(signal.SIGTERM, save)
(home/'ready').write_text('1')
while True: time.sleep(1)
PY
chown "$ACCOUNT:" "$HOME_DIR/saver.py"
as pm3 start python3 --name saver --kill-timeout 40s -- -u "$HOME_DIR/saver.py" >/dev/null
as pm3 save >/dev/null
for _ in $(seq 50); do [ -f "$HOME_DIR/ready" ] && break; sleep .1; done
[ -f "$HOME_DIR/ready" ] || fail 'saver did not start'

since=$(date '+%Y-%m-%d %H:%M:%S')
started=$(date +%s)
systemctl stop "$UNIT"
elapsed=$(( $(date +%s) - started ))
[ -f "$HOME_DIR/saved" ] || fail "the process could not save its state (stop took ${elapsed}s)"
[ "$elapsed" -ge 34 ] || fail "stop took only ${elapsed}s"
[ "$elapsed" -le 45 ] || fail "stop took ${elapsed}s"
journal=$(journalctl -u "$UNIT" --since "$since" --no-pager)
if printf '%s\n' "$journal" | grep -Eq 'timed out|SIGKILL|Killing process'; then
    fail "systemd killed something: $(printf '%s\n' "$journal" | grep -E 'timed out|SIGKILL|Killing')"
fi
systemctl show "$UNIT" -p Result | grep -q '^Result=success$' || fail "$(systemctl show "$UNIT" -p Result)"

# Started again, the saved process comes back.
rm -f "$HOME_DIR/ready"
systemctl start "$UNIT"
for _ in $(seq 100); do [ -f "$HOME_DIR/ready" ] && break; sleep .1; done
[ -f "$HOME_DIR/ready" ] || fail 'saver did not come back after start'
echo "ok: systemctl stop waited ${elapsed}s for the process to save its state, no SIGKILL"
