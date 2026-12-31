#!/bin/bash
# rounds.sh <test program of sl-game> <out folder> <paths.bin>: plays the 23 rounds that show whether two versions of the server behave the
# same, and writes a line for every frame of each. The program comes from `cargo test --release -p sl-game --no-run`.
set -eu
PROGRAM=$(realpath "$1"); mkdir -p "$2"; OUT=$(realpath "$2"); PATHS=$(realpath "$3")
HERE=$(cd "$(dirname "$0")" && pwd)
export PATHS LITERAL=1 PREPARE=1 PYTHONDONTWRITEBYTECODE=1
play() { "$PROGRAM" "$1" --ignored > "$OUT/log.txt" 2>&1 || { tail "$OUT/log.txt"; exit 1; }; }
for seed in $(seq 0 20); do
    [ "$seed" = 0 ] && rounds=300 || rounds=600
    SEED=$seed ROUNDS=$rounds TRACE=$OUT/garbage-$seed play golden_hostile
done
python3 "$HERE/script.py" 40 30 4000 0 > "$OUT/script.txt"
SEED=1 CLIENTS=40 FRAMES=4000 SCRIPT=$OUT/script.txt TRACE=$OUT/round-40 play golden_round
python3 "$HERE/script.py" 100 0 2400 1 > "$OUT/script.txt"
SEED=1 CLIENTS=100 FRAMES=2400 SCRIPT=$OUT/script.txt TRACE=$OUT/round-100 play golden_round
rm "$OUT/script.txt" "$OUT/log.txt"
cat "$OUT"/* | awk '{ bytes += $3 } END { print NR, "frames,", bytes, "bytes of messages" }'
