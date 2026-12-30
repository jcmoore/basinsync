#!/bin/bash
# The main figures with 4 MiB for each connection's cache. Usage: small-cache.sh <part: medium|large|default> <round>
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
out=results/cache.jsonl; part=$1; round=$2
run() { # copies, cache, kind, command...
  local start=$SECONDS; export SPIKE_CACHE=$1; shift
  echo "{\"run\":\"$part\",\"round\":$round,\"cache\":$SPIKE_CACHE,\"command\":\"$1 $3 ${4:-}\"}" >> $out
  timeout 250 ./spike-timed "$@" >> $out 2> logs/cache-$part-$1-$3.err || { echo "FAILED $*"; tail -3 logs/cache-$part-$1-$3.err; }
  echo "$part $round $1 $3 $((SECONDS-start))s"
}
kinds="redb redb-cow turso-wal turso-cow sqlite"
case $part in
medium) for k in $kinds; do run 4194304 disk data/medium $k 1; run 4194304 undo data/medium $k 834 20; done;;
large) for k in ${kinds/turso-cow /}; do run 4194304 disk data/medium $k 40; done;;
default) run 1073741824 disk data/medium redb 1; run 1073741824 disk data/medium redb 40; run 1073741824 undo data/medium redb 834 20;;
esac
