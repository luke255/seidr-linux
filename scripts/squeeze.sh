#!/usr/bin/env bash
# The engine's tests on a computer that's far too slow: scripts/squeeze.sh [ROUNDS] [FILTER…]
# They wait for real timers and sockets, so one that's only right on a quick computer fails on GitHub's, now and then. Here each
# half of a core gets a share of them, six at a time, in another order each round. It's all of them, once a round. What
# fails goes to target/squeeze.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -e /.flatpak-info ]] || exec tools/sdk.sh scripts/squeeze.sh "$@"
rounds=${1:-1}
[[ $rounds =~ ^[1-9][0-9]*$ ]] || { echo "squeeze: how many rounds? Not $rounds" >&2; exit 2; }
shift || true

out=$PWD/target/squeeze
rm -rf "$out"
mkdir -p "$out"
mapfile -t bins < <(cargo test --quiet --locked --package seidr-engine --lib --test sound --no-run --message-format=json \
    | grep -oP '"executable":"\K[^"]+' | sort -u)
((${#bins[@]} == 2)) || { echo "squeeze: expected two test programs, found ${#bins[@]}" >&2; exit 1; }
# One CPU of each core that may be used here.
cpus=()
for cpu in $(python3 -c 'import os; print(*sorted(os.sched_getaffinity(0)))'); do
    of=/sys/devices/system/cpu/cpu$cpu/topology/thread_siblings_list
    [[ ! -r $of || $(sed 's/[,-].*//' "$of") == "$cpu" ]] && cpus+=("$cpu")
done
n=${#cpus[@]}

share() { # round, share, cpu
    local bin i=0 failed=0 names
    for bin in "${bins[@]}"; do
        mapfile -t names < <(awk -v n="$n" -v s="$2" 'NR % n == s' "$out/list-$1-$i")
        i=$((i + 1))
        ((${#names[@]})) || continue
        (cd crates/engine && nice taskset -c "$3" "$bin" --test-threads=6 --exact "${names[@]}") || failed=1
    done
    return $failed
}

all=0
for round in $(seq "$rounds"); do
    i=0 count=0
    for bin in "${bins[@]}"; do
        (cd crates/engine && "$bin" --list --format=terse "${@}") | sed -n 's/: test$//p' | shuf > "$out/list-$round-$i"
        count=$((count + $(wc -l < "$out/list-$round-$i")))
        i=$((i + 1))
    done
    ((count)) || { echo "squeeze: there's no such test" >&2; exit 2; }
    started=$SECONDS pids=()
    for s in $(seq 0 $((n - 1))); do
        share "$round" "$s" "${cpus[$s]}" > "$out/$round-$s.log" 2>&1 &
        pids+=($!)
    done
    bad=0
    for pid in "${pids[@]}"; do wait "$pid" || bad=1; done
    ran=$(cat "$out/$round"-*.log | sed -n 's/^test result.* \([0-9]*\) passed; \([0-9]*\) failed; \([0-9]*\) ignored.*/\1 \2 \3/p' \
        | awk '{ n += $1 + $2 + $3 } END { print n + 0 }')
    if ((ran != count)); then
        echo "squeeze: only $ran of $count tests came to an end" >&2
        bad=1
    fi
    echo "squeeze: round $round, $ran tests on $n half cores, $((SECONDS - started)) s$( ((bad)) && echo ', FAILED')" >&2
    if ((bad)); then
        all=1
        grep -h -A3 'panicked at' "$out/$round"-*.log >&2 || true
    fi
done
((all == 0)) || echo "squeeze: a test that fails here can fail on GitHub. The whole of it: $out" >&2
exit $all
