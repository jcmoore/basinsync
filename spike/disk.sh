#!/bin/bash
# One engine on a database much larger than its cache. Usage: disk.sh <kind> <copies> <cache bytes> <out>
cd ~/basinsync-spike; export BASINSYNC_SCRATCH_DIR=$PWD/scratch SPIKE_CACHE=$3
timeout 280 ./spike-timed disk data/medium $1 $2 >> $4 2> logs/disk-$1.err; echo "$1 exit $?"; tail -3 logs/disk-$1.err
