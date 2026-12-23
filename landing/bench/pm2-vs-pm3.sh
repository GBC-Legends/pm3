#!/bin/sh
# Compare the overhead of PM3 and PM2 on one Linux machine.
#
# Needs: node, pm2, hyperfine, and the pm3 + pm3-daemon release binaries.
#   PM3_BIN_DIR=/path/to/dir/with/pm3/and/pm3-daemon sh bench/pm2-vs-pm3.sh > results.json
#
# The script kills any running PM2 and PM3 daemons of the current user, so run it
# on a test machine or account. Both managers supervise the same Node.js HTTP app.
set -eu

APPS=${APPS:-20}
RUNS=${RUNS:-30}
IDLE_SECS=${IDLE_SECS:-30}
PM3_BIN_DIR=${PM3_BIN_DIR:?set PM3_BIN_DIR to the folder with pm3 and pm3-daemon}
PM3="$PM3_BIN_DIR/pm3"
PM3D="$PM3_BIN_DIR/pm3-daemon"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

cat > "$WORK/app.js" <<'JS'
const http = require('node:http');
const port = Number(process.env.PORT || 0);
http.createServer((_, res) => res.end('ok\n')).listen(port);
JS

log() { printf '%s\n' "$*" >&2; }
now_ms() { date +%s%3N; }
rss_kb() { awk '/^VmRSS/ {print $2}' "/proc/$1/status"; }
cpu_ticks() { awk '{print $14 + $15}' "/proc/$1/stat"; }
sum_rss_kb() { t=0; for p in "$@"; do t=$((t + $(rss_kb "$p"))); done; echo "$t"; }
median() { sort -n | awk '{a[NR]=$1} END {print (NR % 2) ? a[(NR+1)/2] : (a[NR/2] + a[NR/2+1]) / 2}'; }

stop_all() {
	pm2 kill >/dev/null 2>&1 || true
	pkill -x pm3-daemon 2>/dev/null || true
	sleep 1
	rm -rf "$HOME/.pm2" "$HOME/.pm3"
}

pm3_daemon_pid() { pgrep -x pm3-daemon | head -n1; }
pm2_daemon_pid() { pgrep -f 'PM2 v.*God Daemon' | head -n1; }

# Wait until "$@" succeeds; print elapsed ms since $start.
wait_ready() {
	while ! "$@" >/dev/null 2>&1; do sleep 0.005; done
	echo $(($(now_ms) - start))
}

# ---------- cold start ----------
cold_pm3=""; cold_pm2=""
for _ in 1 2 3 4 5; do
	stop_all
	start=$(now_ms)
	(cd "$WORK" && nohup "$PM3D" >/dev/null 2>&1 &)
	cold_pm3="$cold_pm3 $(wait_ready "$PM3" ping)"
	stop_all
	start=$(now_ms)
	pm2 ping >/dev/null 2>&1
	cold_pm2="$cold_pm2 $(($(now_ms) - start))"
done
cold_pm3=$(echo $cold_pm3 | tr ' ' '\n' | median)
cold_pm2=$(echo $cold_pm2 | tr ' ' '\n' | median)
log "cold start: pm3 ${cold_pm3}ms pm2 ${cold_pm2}ms"

# ---------- idle daemons ----------
stop_all
(cd "$WORK" && nohup "$PM3D" >/dev/null 2>&1 &)
start=$(now_ms); wait_ready "$PM3" ping >/dev/null
pm2 ping >/dev/null 2>&1
sleep 5
idle_pm3=$(rss_kb "$(pm3_daemon_pid)")
idle_pm2=$(rss_kb "$(pm2_daemon_pid)")
log "idle RSS: pm3 ${idle_pm3}kB pm2 ${idle_pm2}kB"

# ---------- start N apps ----------
start=$(now_ms)
i=0; while [ $i -lt "$APPS" ]; do (cd "$WORK" && PORT=0 "$PM3" start app.js --name "a$i" >/dev/null); i=$((i + 1)); done
start_pm3=$(($(now_ms) - start))
start=$(now_ms)
i=0; while [ $i -lt "$APPS" ]; do (cd "$WORK" && pm2 start app.js --name "a$i" >/dev/null 2>&1); i=$((i + 1)); done
start_pm2=$(($(now_ms) - start))
log "start $APPS apps: pm3 ${start_pm3}ms pm2 ${start_pm2}ms"
sleep 5

# ---------- loaded daemons and apps ----------
d3=$(pm3_daemon_pid); d2=$(pm2_daemon_pid)
loaded_pm3=$(rss_kb "$d3")
loaded_pm2=$(rss_kb "$d2")
apps_pm3=$(sum_rss_kb $(pgrep -P "$d3"))
apps_pm2=$(sum_rss_kb $(pgrep -P "$d2"))
log "with $APPS apps: daemon pm3 ${loaded_pm3}kB pm2 ${loaded_pm2}kB; apps pm3 ${apps_pm3}kB pm2 ${apps_pm2}kB"

# ---------- daemon CPU while supervising ----------
t3=$(cpu_ticks "$d3"); t2=$(cpu_ticks "$d2")
sleep "$IDLE_SECS"
hz=$(getconf CLK_TCK)
cpu_pm3=$(awk -v a="$t3" -v b="$(cpu_ticks "$d3")" -v hz="$hz" -v s="$IDLE_SECS" 'BEGIN {printf "%.2f", (b - a) / hz / s * 100}')
cpu_pm2=$(awk -v a="$t2" -v b="$(cpu_ticks "$d2")" -v hz="$hz" -v s="$IDLE_SECS" 'BEGIN {printf "%.2f", (b - a) / hz / s * 100}')
log "daemon CPU over ${IDLE_SECS}s: pm3 ${cpu_pm3}% pm2 ${cpu_pm2}%"

# ---------- CLI latency ----------
hyperfine -N --warmup 3 --runs "$RUNS" --export-json "$WORK/list.json" "$PM3 list" "pm2 list" >&2
hyperfine -N --warmup 3 --runs "$RUNS" --export-json "$WORK/ping.json" "$PM3 ping" "pm2 ping" >&2
ms() { node -e "const r=require('$1').results[$2];console.log((r.median*1000).toFixed(1))"; }
list_pm3=$(ms "$WORK/list.json" 0); list_pm2=$(ms "$WORK/list.json" 1)
ping_pm3=$(ms "$WORK/ping.json" 0); ping_pm2=$(ms "$WORK/ping.json" 1)

# ---------- footprint ----------
size_pm3=$(du -cb "$PM3" "$PM3D" | tail -n1 | cut -f1)
size_pm2=$(du -sb "$(npm root -g)/pm2" | cut -f1)
size_node=$(du -b "$(command -v node)" | cut -f1)

stop_all

cat <<JSON
{
  "date": "$(date -u +%Y-%m-%d)",
  "apps": $APPS,
  "machine": {
    "kernel": "$(uname -r)",
    "cpu": "$(awk -F': ' '/model name/ {print $2; exit}' /proc/cpuinfo)",
    "cores": $(nproc),
    "memMiB": $(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo),
    "os": "$(. /etc/os-release && echo "$PRETTY_NAME")"
  },
  "versions": { "pm3": "$("$PM3D" --version | cut -d' ' -f2)", "pm2": "$(pm2 -v 2>/dev/null | tail -n1)", "node": "$(node -v)" },
  "coldStartMs": { "pm3": $cold_pm3, "pm2": $cold_pm2 },
  "idleDaemonKiB": { "pm3": $idle_pm3, "pm2": $idle_pm2 },
  "loadedDaemonKiB": { "pm3": $loaded_pm3, "pm2": $loaded_pm2 },
  "appsKiB": { "pm3": $apps_pm3, "pm2": $apps_pm2 },
  "startAppsMs": { "pm3": $start_pm3, "pm2": $start_pm2 },
  "daemonCpuPercent": { "pm3": $cpu_pm3, "pm2": $cpu_pm2 },
  "listMs": { "pm3": $list_pm3, "pm2": $list_pm2 },
  "pingMs": { "pm3": $ping_pm3, "pm2": $ping_pm2 },
  "installBytes": { "pm3": $size_pm3, "pm2": $size_pm2, "node": $size_node }
}
JSON
