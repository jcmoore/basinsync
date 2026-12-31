#!/bin/bash
# redb 5.0.1 with `set_page_size` for everyone, beside the repository, where Cargo.toml looks for it.
set -e; cd "$(dirname "$0")/../../.."; mkdir redb-16k
curl -fsSL https://static.crates.io/crates/redb/redb-5.0.1.crate | tar xz --strip-components=1 -C redb-16k
python3 -I - <<'P'
import re
p = "redb-16k/src/db.rs"; s = open(p).read()
s, n = re.subn(r"    #\[cfg\(any\(fuzzing, test\)\)\]\n(    pub fn set_page_size)", r"\1", s)
assert n == 1; open(p, "w").write(s)
P
