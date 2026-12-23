#!/bin/bash
# Local stage (masks + retouching) per slider step with `graineo-dev masks-bench`, on a photo you pass in.
# usage: GRAINEO_DEV=/path/to/graineo-dev ./bench_all.sh <photo.jpg> <tag> [runs=3]
# Output: $OUT/<tag>.tsv (default OUT=./res); summary: python3 -I agg.py $OUT/<tag>.tsv
# Run when the machine is quiet (uptime); every block notes the load average. Compare two builds by running it twice
# (tags before/after) with the two graineo-dev binaries.
set -u
DEV=${GRAINEO_DEV:?set GRAINEO_DEV}; PHOTO=${1:?photo}; TAG=${2:?tag}; RUNS=${3:-3}
OUT=${OUT:-./res}; mkdir -p "$OUT"
export GRAINEO_DATA_DIR=${GRAINEO_DATA_DIR:-$(mktemp -d)}
F="$OUT/$TAG.tsv"; : > "$F"
note() { echo "## $* load=$(uptime | sed 's/.*load averages: //')" >> "$F"; }
run() { # <env assignment> args...
  local lab=$1; shift
  for r in $(seq 1 "$RUNS"); do
    extra=(); [ "$lab" = "X=card" ] && extra=(--card)
    env "$lab" "$DEV" masks-bench "$PHOTO" "$@" ${extra[@]+"${extra[@]}"} 2>/dev/null | grep '^masks-bench' | sed "s/^masks-bench/run$r\t$lab/" >> "$F"
  done
}
for exec in "X=default" "GRAINEO_GPU=0" "GRAINEO_MASKS_GPU=1" "X=card"; do
  note "preview 2048 $exec"
  run "$exec" --long 2048 --masks 1,5,15 --scenario mask,global,same,paint --reps 7
  run "$exec" --long 2048 --masks 1,5,15 --scenario mask,global,same --reps 7 --clarity
  note "100% crop 2400x1500 of 6000 $exec"
  run "$exec" --long 6000 --crop 2400x1500 --masks 1,5,15 --scenario mask,global,same,paint --reps 5
  run "$exec" --long 6000 --crop 2400x1500 --masks 5,15 --scenario mask,same --reps 5 --clarity
done
SAVE=$RUNS; RUNS=1
for exec in "X=default" "GRAINEO_GPU=0" "GRAINEO_MASKS_GPU=1"; do
  note "24MP whole $exec"
  run "$exec" --long 6000 --masks 5,15 --scenario mask,same --reps 3
  run "$exec" --long 6000 --masks 15 --scenario mask --reps 3 --clarity
done
RUNS=$SAVE
note "retouch preview (heal spots)"
run X=default --long 2048 --masks 0 --spots 1,10,50 --scenario global,same --reps 5
note "retouch 24MP"
RUNS=1
run X=default --long 6000 --masks 0 --spots 1,10,50 --scenario global,same --reps 3
note "retouch + 15 masks preview"
RUNS=$SAVE
run X=default --long 2048 --masks 15 --spots 10 --scenario mask,global,same --reps 5
note done
