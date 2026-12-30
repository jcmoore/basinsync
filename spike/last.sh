#!/bin/bash
# What was left to time. Run with nothing else running.
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch
./bench.sh medium same reads
for r in 2 3; do ./spike-timed replay data/medium own > results/replay-medium-own-$r.jsonl; done
./replay-times.sh small 3 turso turso-sql redb-single own
for r in 1 2 3; do mkdir -p data/again; ./spike-timed record data/again 256 > /dev/null 2> logs/again-small-$r.log; tail -n 1 logs/again-small-$r.log; mv data/again/events.jsonl results/record-small-$r.jsonl; rm -r data/again; done
for r in 1 2; do mkdir -p data/again; ./spike-timed record data/again 8192 > /dev/null 2> logs/again-medium-$r.log; tail -n 1 logs/again-medium-$r.log; mv data/again/events.jsonl results/record-medium-$r.jsonl; rm -r data/again; done
echo finished
