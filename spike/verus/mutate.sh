#!/bin/bash
# Break the code in one way at a time. The proof of each must fail.
V=~/basinsync-spike/dl/verus/x/verus-x86-linux/verus
M=~/basinsync-spike/verus/broken; rm -rf $M; mkdir -p $M
one() { # name, file, old, new
  mkdir $M/$1; cp ~/basinsync-spike/verus/*.rs $M/$1/; cd $M/$1
  python3 -I - "$2" "$3" "$4" <<'P' || exit 1
import sys
f,a,b=sys.argv[1:]; s=open(f).read(); assert s.count(a)>=1,("absent",a); open(f,"w").write(s.replace(a,b,1))
P
  r=$($V --crate-type=lib lib.rs --triggers-mode silent --num-threads 2 --rlimit 5 2>&1 | grep 'verification results' || echo "does not compile")
  echo "$1: $r"
}
one route-left tree.rs "Ordering::Less => hi = mid," "Ordering::Less => lo = mid," &
one second-before tree.rs "cs.insert(i + 1, second);" "cs.insert(i, second);" &
one wrong-middle tree.rs "let mid = right.entries[0].0.clone();" "let mid = right.entries[right.entries.len() - 1].0.clone();" &
one scan-one-child tree.rs "                j += 1;
            }" "                j = cs.len();
            }" &
one compare-backward page.rs "if a[i] < b[i] {
            return Ordering::Less;" "if a[i] < b[i] {
            return Ordering::Greater;" &
one delete-next page.rs "self.entries.remove(i);" "if i + 1 < self.entries.len() { self.entries.remove(i + 1); } else { self.entries.remove(i); }" &
wait
