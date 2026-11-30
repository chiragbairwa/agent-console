#!/usr/bin/env bash
# Measure memory and CPU of processes, for the phase gates of the native app.
# Usage: native/scripts/measure.sh <pid> [<pid>...]
# Prints one line for each pid: PSS in MB (from /proc/<pid>/smaps_rollup) and
# the mean CPU % of 3 top samples at 2 s. Then prints a total line.
set -euo pipefail
[ $# -ge 1 ] || { echo "usage: $0 <pid> [<pid>...]" >&2; exit 2; }

pss_mb() { awk '/^Pss:/ { printf "%.1f", $2 / 1024 }' "/proc/$1/smaps_rollup" 2>/dev/null || echo 0; }

declare -A cpu
for p in "$@"; do cpu[$p]=0; done
pids=$(IFS=,; echo "$*")
# Sample 1 of top is the CPU since the process start, so take 4 and skip the first.
while read -r sample pid pct; do
  [ "$sample" -gt 1 ] && cpu[$pid]=$(awk -v a="${cpu[$pid]}" -v b="$pct" 'BEGIN { print a + b }')
done < <(top -b -n 4 -d 2 -p "$pids" | awk '/^ *PID/ { n++ } n && $1 ~ /^[0-9]+$/ { print n, $1, $9 }')

tp=0; tc=0
printf '%-8s %10s %8s  %s\n' PID PSS_MB CPU% COMMAND
for p in "$@"; do
  m=$(pss_mb "$p"); c=$(awk -v a="${cpu[$p]}" 'BEGIN { printf "%.1f", a / 3 }')
  printf '%-8s %10s %8s  %s\n' "$p" "$m" "$c" "$(ps -o comm= -p "$p" 2>/dev/null || echo '?')"
  tp=$(awk -v a="$tp" -v b="$m" 'BEGIN { print a + b }'); tc=$(awk -v a="$tc" -v b="$c" 'BEGIN { print a + b }')
done
printf '%-8s %10.1f %8.1f\n' TOTAL "$tp" "$tc"
