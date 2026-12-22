#!/bin/sh
# Memory soak (plan R8.4): the live benchmark, always muted, with its resident memory and CPU time
# sampled from outside. Writes CSV, then the benchmark's own report.
#
#   desktop/scripts/soak.sh [seconds] [sample interval] [buffer frames]
#
# Build first: cargo build --release -p synth-app
set -eu
seconds=${1:-1800}
interval=${2:-60}
buffer=${3:-256}
bin="$(cd "$(dirname "$0")/.." && pwd)/target/release/synth-lab"
[ -x "$bin" ] || { echo "no $bin: cargo build --release -p synth-app" >&2; exit 1; }

"$bin" --bench "$seconds" --buffer "$buffer" --mute &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' INT TERM EXIT

# ps's %cpu reads 0 for the audio thread, so CPU is the running total of its time.
echo "elapsed_s,rss_kib,cpu_time"
started=$(date +%s)
while kill -0 "$pid" 2>/dev/null; do
    sample=$(ps -o rss=,time= -p "$pid" | awk '{ print $1 "," $2 }')
    if [ -n "$sample" ]; then
        echo "$(($(date +%s) - started)),$sample"
    fi
    sleep "$interval"
done
wait "$pid"
