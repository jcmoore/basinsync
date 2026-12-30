#!/bin/bash
# The proven rules over redb against the server's SQL, on generated data, and redb against the proven
# model of a store. Usage: rules.sh <cases of each> <first seed> <out>
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
pids=()
for what in contract leases ready auth; do for s in 0 1 2; do
  timeout 100 ./spike-timed rules data/small $what $1 $(($2 + s)) >> $3 2> logs/rules-$what-$s.err & pids+=($!)
done; done
bad=0; for p in ${pids[@]}; do wait $p || bad=$((bad + 1)); done
grep -h . logs/rules-*.err | head -${L:-12}; echo "failed: $bad"
