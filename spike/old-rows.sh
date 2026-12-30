#!/bin/bash
# Timings of old rows and digests, in turns. Run with nothing else running.
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
[ target/release/examples/spike -nt spike-timed ] && cp target/release/examples/spike spike-timed
for r in "$@"; do
  for e in turso-sql turso-sql-old redb-single redb-old redb-packed; do
    s=$(date +%s.%N)
    case $e in redb-old|redb-packed) c="zset-follow data/medium $e";; *) c="replay data/medium $e";; esac
    ./spike-timed $c > results/old-$e-$r.jsonl 2> logs/old-$e-$r.log || echo "FAILED $e"
    echo "$e $r: $(echo "$(date +%s.%N) - $s" | bc) s"
  done
  s=$(date +%s); ./spike-timed zset-digests data/medium > results/digests-$r.jsonl 2> logs/digests-$r.log || echo FAILED digests; echo "digests $r: $(( $(date +%s)-s )) s"
  s=$(date +%s); mkdir -p data/leader-$r; ./spike-timed record data/leader-$r 8192 > logs/leader-$r.log 2>&1 || echo FAILED record; echo "leader $r: $(( $(date +%s)-s )) s"; tail -1 logs/leader-$r.log
done
uptime
