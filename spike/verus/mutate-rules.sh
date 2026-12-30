#!/bin/bash
# Break each proven rule in one way at a time. The proof of each must fail, and it must be for that.
V=~/basinsync-spike/dl/verus/x/verus-x86-linux/verus
M=~/basinsync-spike/verus/broken-rules-$(date +%s%N); mkdir -p $M
one() { # name, module, old, new
  mkdir $M/$1; cp ~/basinsync-spike/verus/*.rs $M/$1/; cd $M/$1
  python3 -I - "$2.rs" "$3" "$4" <<'P' || { echo "$1: absent"; exit 1; }
import sys
f,a,b=sys.argv[1:]; s=open(f).read(); assert s.count(a)==1,("times",s.count(a),a); open(f,"w").write(s.replace(a,b,1))
P
  $V --crate-type=lib lib.rs --triggers-mode silent --num-threads 2 --verify-module $2 > out 2>&1
  echo "$1: $(grep 'verification results' out || echo 'does not compile'); $(grep -A1 '^error' out | grep -v 'aborting' | head -2 | tr -s ' \n' ' ')"
}
few() { for a in "$@"; do eval "one ${C[$a]}" & done; wait; }
declare -A C
C[1]='floor-too leases "    let end = window_of(flow, floor);" "    let mut end = window_of(flow, floor);
    end.push(0);"'
C[2]='last-lease leases "        over.push(0);" ""'
C[3]='nested-band leases "        if less(start.as_slice(), over.as_slice()) {" "        if true {"'
C[4]='unsorted leases "let bands = sort(bands);" ""'
C[5]='over-limit leases "limit - found.len())?" "limit)?"'
C[6]='missing-child ready "                None => false,
            };
            if !done" "                None => true,
            };
            if !done"'
C[7]='first-page ready "        if edges.len() < PAGE {" "        if edges.len() <= PAGE {"'
C[8]='skip-one ready "        from.push(0);" "        from.push(1);"'
C[9]='freed-too ready " && same(&cs[FREED], empty.as_slice())" ""'
C[10]='wrong-column ready "    if !is_ready(store, id, col)? {" "    if !is_ready(store, id, MARKED)? {"'
C[11]='same-verifier auth "                            if same_bytes(w.as_slice(), v.as_slice()) {" "                            if false {"'
C[12]='old-verifier auth "            also(out, Change::Delete(old), Ghost(s));" ""'
C[13]='grant-index auth "        also(out, Change::Delete(user_at(g)), Ghost(s));" ""'
C[14]='refused-half auth "    if !accepts(store, r)? {" "    if !accepts(store, r)? {
        let mut some: Vec<Change> = Vec::new();
        some.push(Change::Delete(Vec::new()));
        store.apply(some)?;"'
C[15]='orphan-grant auth "|| !is_bare(store, id, deletes)? {" "{"'
C[16]='deleted-key auth "                r.keys[n].row.is_some()" "                true"'
few 1 2 3 4 5 6; few 7 8 9 10 11 12; few 13 14 15 16
