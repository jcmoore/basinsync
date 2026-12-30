#!/bin/bash
# Replay each recorded Timeline with each engine, in turns. Run with nothing else running.
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
size=$1; rounds=$2; shift 2
for r in $(seq $rounds); do for e in "$@"; do
  s=$(date +%s.%N)
  ./spike-timed replay data/$size $e > results/replay-$size-$e-$r.jsonl 2> logs/replay-$size-$e-$r.log || echo "FAILED $e"
  echo "$size $e round $r: $(echo "$(date +%s.%N) - $s" | bc) s"
done; done
