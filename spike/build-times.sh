#!/bin/bash -l
# Clean release builds of each engine alone. Run with nothing else running.
cd ~/basinsync-spike/build-times
for r in 1 2 3; do for d in redb-only turso-only; do
  rm -rf $d/target; s=$(date +%s.%N)
  (cd $d && cargo build --release --offline -j 13 > ../../logs/build-$d-$r.log 2>&1) || echo "FAILED $d"
  echo "{\"what\":\"$d\",\"round\":$r,\"s\":$(echo "$(date +%s.%N) - $s" | bc),\"crates\":$(grep -c Compiling ../logs/build-$d-$r.log),\"target_bytes\":$(du -sb $d/target | cut -f1)}"
done; done | tee ../results/build-times.jsonl
rm -rf */target
