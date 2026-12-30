#!/bin/bash
# Timings without our file system, and of net changes, in turns. Run with nothing else running.
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
[ target/release/examples/spike -nt spike-timed ] && cp target/release/examples/spike spike-timed
go() { out=$1; shift; ./spike-timed "$@" > results/$out.jsonl 2> logs/$out.log || { echo "FAILED $out"; tail -1 logs/$out.log; }; }
for r in 1 2 3; do
  s=$(date +%s)
  for e in redb redb-cow turso-wal turso-mvcc turso-cow sqlite; do
    go undo-$e-$r undo data/medium $e 834 20
    go hold-$e-$r hold data/medium $e free 8
  done
  echo "undo and hold, round $r: $(( $(date +%s)-s )) s"; s=$(date +%s)
  for e in redb turso-wal turso-cow sqlite; do
    go net-$e-10-$r net data/medium $e 10 10 1
    go net-$e-100-$r net data/medium $e 100 8 1
    go net-$e-1000-$r net data/medium $e 1000 2 1
  done
  echo "net, round $r: $(( $(date +%s)-s )) s"; s=$(date +%s)
  for e in redb turso-wal sqlite; do for h in rows levels-10-4 levels-10-0 events; do go recover-$e-$h-$r recover data/medium $e $h; done; done
  go recover-image-$r recover data/medium turso-cow image
  echo "recover, round $r: $(( $(date +%s)-s )) s"
done
uptime
