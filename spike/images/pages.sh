#!/bin/bash
# What a backup uploads if it shares pages: every 10 and every 100 events, for each engine.
cd /home/ubermorph/git/basinsync/.local/carve/.local/spike; . ./env.sh
printf '%s\n' "100 redb" "100 redb-once" "100 sqlite" "100 turso-cow" "10 redb" "10 redb-once" "10 sqlite" "10 turso-cow" | nice -n 19 xargs -P3 -I{} sh -c 'set -- {}; ./spike-pages page-sizes data/medium $1 $2 > out/pages-$2-$1.jsonl 2> out/pages-$2-$1.err; echo {} $?'
