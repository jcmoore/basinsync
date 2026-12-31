#!/bin/bash
# How soon a server answers at the head: from an image that shares pages (0), or a whole one and what changed in so many events since.
cd /home/ubermorph/git/basinsync/.local/carve/.local/spike; . ./env.sh
for c in ${1:-1 8}; do for page in ${PAGES:-16384 4096}; do for since in ${SINCE:-0 100 600 1300}; do for tail in ${TAILS:-10 100}; do
  [ $page = 4096 ] && [ $tail = 10 ] && continue
  COPIES=$c SPIKE_PAGE=$page timeout 600 ./spike-pages head data/medium $since $tail 25/20,10/200 3 > out/head-$c-$page-$since-$tail.jsonl 2> out/head-$c-$page-$since-$tail.err; echo $c $page $since $tail $?
done; done; done; done
