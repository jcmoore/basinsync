#!/bin/bash
# The other measurements, one by one. Run with nothing else running.
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
size=$1; shift
for b in "$@"; do
  s=$(date +%s)
  ./spike-timed $b data/$size > results/$b-$size.jsonl 2> logs/$b-$size.log || echo "FAILED $b"
  echo "$b $size $(( $(date +%s) - s )) s"; tail -n 3 logs/$b-$size.log
done
