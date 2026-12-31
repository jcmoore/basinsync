#!/bin/bash
# Recovery by each way, one at a time: $1 copies.
# BASINSYNC_SCRATCH_DIR should be on the disk to measure; ./spike-image is the release build of this package.
export COPIES=$1; L=25/20,10/200
for w in "rows 0" "entries 65536" "entries 16384" "redb-image 65536" "redb-image 16384" "redb-image 262144"; do
  ./spike-image image-recover data/medium $w $L 3 lazy >> out/recover-$1.jsonl 2>> out/recover.err || echo "failed $w" >> out/recover.err
done
