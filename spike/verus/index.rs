//! Events have rows but no index entries. Replay derives those from the row that was there and
//! the new one. This is a model of `kv::apply`, and is proof only.
use crate::replay::*;
use vstd::prelude::*;

verus! {

/// The entry that an index has for a row. Real ones end in the row's key, so no two rows share one.
pub type Entry = spec_fn(Bytes, Bytes) -> Bytes;

pub open spec fn distinct(entry: Entry) -> bool {
    forall|k: Bytes, v: Bytes, l: Bytes, w: Bytes| #[trigger] entry(k, v) == #[trigger] entry(l, w) ==> k == l
}

pub open spec fn indexed(rows: Map<Bytes, Bytes>, entry: Entry, e: Bytes) -> bool {
    exists|k: Bytes| #[trigger] rows.dom().contains(k) && entry(k, rows[k]) == e
}

/// The index has an entry for each row, and nothing else.
pub open spec fn exact(rows: Map<Bytes, Bytes>, entry: Entry, index: Set<Bytes>) -> bool {
    forall|e: Bytes| #[trigger] index.contains(e) <==> indexed(rows, entry, e)
}

pub open spec fn maintain(rows: Map<Bytes, Bytes>, entry: Entry, index: Set<Bytes>, e: Edit) -> Set<Bytes> {
    let k = key(e);
    let index = if rows.dom().contains(k) {
        index.remove(entry(k, rows[k]))
    } else {
        index
    };
    match e {
        Edit::Put(k, v) => index.insert(entry(k, v)),
        Edit::Delete(_) => index,
    }
}

pub proof fn maintained(rows: Map<Bytes, Bytes>, entry: Entry, index: Set<Bytes>, e: Edit)
    requires
        distinct(entry),
        exact(rows, entry, index),
    ensures
        exact(apply(rows, e), entry, maintain(rows, entry, index, e)),
{
    let (after, now) = (apply(rows, e), maintain(rows, entry, index, e));
    let k = key(e);
    assert forall|x: Bytes| #[trigger] now.contains(x) <==> indexed(after, entry, x) by {
        if now.contains(x) {
            if index.contains(x) {
                let l = choose|l: Bytes| #[trigger] rows.dom().contains(l) && entry(l, rows[l]) == x;
                if l != k {
                    assert(after.dom().contains(l) && after[l] == rows[l]);
                } else {
                    assert(after.dom().contains(k));
                }
            } else {
                assert(after.dom().contains(k));
            }
        }
        if indexed(after, entry, x) {
            let l = choose|l: Bytes| #[trigger] after.dom().contains(l) && entry(l, after[l]) == x;
            if l != k {
                assert(rows.dom().contains(l) && rows[l] == after[l]);
                assert(indexed(rows, entry, x));
            }
        }
    }
}

pub open spec fn maintain_all(rows: Map<Bytes, Bytes>, entry: Entry, index: Set<Bytes>, es: Seq<Edit>) -> Set<Bytes>
    decreases es.len(),
{
    if es.len() == 0 {
        index
    } else {
        let rest = es.drop_last();
        maintain(replay(rows, rest), entry, maintain_all(rows, entry, index, rest), es.last())
    }
}

/// So an index stays exact through any replay.
pub proof fn all_maintained(rows: Map<Bytes, Bytes>, entry: Entry, index: Set<Bytes>, es: Seq<Edit>)
    requires
        distinct(entry),
        exact(rows, entry, index),
    ensures
        exact(replay(rows, es), entry, maintain_all(rows, entry, index, es)),
    decreases es.len(),
{
    if es.len() > 0 {
        let rest = es.drop_last();
        all_maintained(rows, entry, index, rest);
        maintained(replay(rows, rest), entry, maintain_all(rows, entry, index, rest), es.last());
    }
}

} // verus!
