#!/bin/bash -l
# Build the spike, from this branch in repo/.
cd ~/basinsync-spike/repo
export CARGO_TARGET_DIR=~/basinsync-spike/target CARGO_PROFILE_RELEASE_INCREMENTAL=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=64
cargo build --release -j 13 --example spike
