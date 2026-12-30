#!/bin/bash
# Check every proof, and time it.
cd ~/basinsync-spike/verus && ~/basinsync-spike/dl/verus/x/verus-x86-linux/verus --crate-type=lib lib.rs --triggers-mode silent --time "$@"
