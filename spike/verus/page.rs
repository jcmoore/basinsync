//! A sorted page of entries: lookup, insert, delete, split. It runs, and is proven to be a map.
use crate::replay::*;
use std::cmp::Ordering;
use vstd::prelude::*;

verus! {

/// The order of keys: byte by byte, and a prefix is first. As `memcmp` and SQLite's BINARY.
pub open spec fn lt(a: Bytes, b: Bytes) -> bool
    decreases a.len(),
{
    if b.len() == 0 {
        false
    } else if a.len() == 0 {
        true
    } else if a[0] != b[0] {
        a[0] < b[0]
    } else {
        lt(a.skip(1), b.skip(1))
    }
}

pub proof fn lt_irreflexive(a: Bytes)
    ensures
        !lt(a, a),
    decreases a.len(),
{
    if a.len() > 0 {
        lt_irreflexive(a.skip(1));
    }
}

pub proof fn lt_transitive(a: Bytes, b: Bytes, c: Bytes)
    requires
        lt(a, b),
        lt(b, c),
    ensures
        lt(a, c),
    decreases a.len(),
{
    if a.len() > 0 && a[0] == b[0] && b[0] == c[0] {
        lt_transitive(a.skip(1), b.skip(1), c.skip(1));
    }
}

pub fn compare(a: &[u8], b: &[u8]) -> (r: Ordering)
    ensures
        match r {
            Ordering::Less => lt(a@, b@),
            Ordering::Equal => a@ == b@,
            Ordering::Greater => lt(b@, a@),
        },
{
    let mut i: usize = 0;
    proof {
        assert(a@.skip(0) =~= a@);
        assert(b@.skip(0) =~= b@);
    }
    while i < a.len() && i < b.len()
        invariant
            i <= a.len(),
            i <= b.len(),
            a@.take(i as int) == b@.take(i as int),
            lt(a@, b@) == lt(a@.skip(i as int), b@.skip(i as int)),
            lt(b@, a@) == lt(b@.skip(i as int), a@.skip(i as int)),
        decreases a.len() - i,
    {
        if a[i] < b[i] {
            return Ordering::Less;
        }
        if a[i] > b[i] {
            return Ordering::Greater;
        }
        proof {
            assert(a@.skip(i as int).skip(1) =~= a@.skip(i + 1));
            assert(b@.skip(i as int).skip(1) =~= b@.skip(i + 1));
            assert(a@.take(i + 1) =~= a@.take(i as int).push(a@[i as int]));
            assert(b@.take(i + 1) =~= b@.take(i as int).push(b@[i as int]));
        }
        i += 1;
    }
    if a.len() < b.len() {
        Ordering::Less
    } else if a.len() > b.len() {
        Ordering::Greater
    } else {
        proof {
            assert(a@ =~= a@.take(i as int));
            assert(b@ =~= b@.take(i as int));
        }
        Ordering::Equal
    }
}

pub type Entry = (Vec<u8>, Vec<u8>);

pub type Pairs = Seq<(Bytes, Bytes)>;

pub open spec fn pairs(v: Seq<Entry>) -> Pairs {
    Seq::new(v.len(), |i: int| (v[i].0@, v[i].1@))
}

pub open spec fn sorted(es: Pairs) -> bool {
    forall|i: int, j: int| 0 <= i < j < es.len() ==> lt(#[trigger] es[i].0, #[trigger] es[j].0)
}

/// The map that entries are.
pub open spec fn map_of(es: Pairs) -> Map<Bytes, Bytes>
    decreases es.len(),
{
    if es.len() == 0 {
        Map::empty()
    } else {
        map_of(es.drop_last()).insert(es.last().0, es.last().1)
    }
}

pub open spec fn has(es: Pairs, k: Bytes) -> bool {
    exists|i: int| 0 <= i < es.len() && #[trigger] es[i].0 == k
}

/// Its keys are those of the entries, and each has its entry's value.
pub proof fn map_of_sorted(es: Pairs)
    requires
        sorted(es),
    ensures
        forall|k: Bytes| #[trigger] map_of(es).dom().contains(k) <==> has(es, k),
        forall|i: int| 0 <= i < es.len() ==> map_of(es)[#[trigger] es[i].0] == es[i].1,
    decreases es.len(),
{
    if es.len() > 0 {
        let rest = es.drop_last();
        map_of_sorted(rest);
        assert forall|k: Bytes| #[trigger] map_of(es).dom().contains(k) <==> has(es, k) by {
            if has(rest, k) {
                let i = choose|i: int| 0 <= i < rest.len() && #[trigger] rest[i].0 == k;
                assert(es[i].0 == k);
            }
            if has(es, k) && k != es.last().0 {
                let i = choose|i: int| 0 <= i < es.len() && #[trigger] es[i].0 == k;
                assert(rest[i].0 == k);
            }
            let last = es.len() - 1;
            assert(es[last].0 == es.last().0);
            if k == es.last().0 {
                assert(has(es, k));
            }
            if map_of(es).dom().contains(k) && k != es.last().0 {
                assert(map_of(rest).dom().contains(k));
                assert(has(rest, k));
            }
        }
        assert forall|i: int| 0 <= i < es.len() implies map_of(es)[#[trigger] es[i].0] == es[i].1 by {
            if i < rest.len() {
                assert(rest[i] == es[i]);
                assert(lt(es[i].0, es[es.len() - 1].0));
                lt_irreflexive(es[i].0);
            }
        }
    }
}

/// Two maps are the same if they have the same keys and values.
proof fn same_map(a: Map<Bytes, Bytes>, b: Map<Bytes, Bytes>)
    requires
        forall|k: Bytes| #[trigger] a.dom().contains(k) <==> b.dom().contains(k),
        forall|k: Bytes| #[trigger] a.dom().contains(k) ==> a[k] == b[k],
    ensures
        a == b,
{
    assert(a =~= b);
}

/// Where a key is, or would be.
pub open spec fn place(es: Pairs, k: Bytes, i: int) -> bool {
    &&& 0 <= i <= es.len()
    &&& forall|j: int| 0 <= j < i ==> lt(#[trigger] es[j].0, k)
    &&& forall|j: int| i <= j < es.len() ==> lt(k, #[trigger] es[j].0)
}

pub proof fn insert_is_insert(es: Pairs, k: Bytes, v: Bytes, i: int)
    requires
        sorted(es),
        place(es, k, i),
    ensures
        sorted(es.insert(i, (k, v))),
        map_of(es.insert(i, (k, v))) == map_of(es).insert(k, v),
        !map_of(es).dom().contains(k),
{
    let new = es.insert(i, (k, v));
    assert forall|a: int, b: int| 0 <= a < b < new.len() implies lt(#[trigger] new[a].0, #[trigger] new[b].0) by {
        let x = if a < i { a } else { a - 1 };
        let y = if b < i { b } else { b - 1 };
        if a != i {
            assert(new[a] == es[x]);
        }
        if b != i {
            assert(new[b] == es[y]);
        }
    }
    map_of_sorted(es);
    map_of_sorted(new);
    let m = map_of(es).insert(k, v);
    assert(new[i].0 == k);
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) <==> m.dom().contains(q) by {
        if has(es, q) {
            let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == q;
            assert(new[if j < i { j } else { j + 1 }].0 == q);
        }
        if has(new, q) && q != k {
            let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
            assert(es[if j < i { j } else { j - 1 }].0 == q);
        }
    }
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) implies map_of(new)[q] == m[q] by {
        let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
        if j != i {
            let o = if j < i { j } else { j - 1 };
            assert(new[j] == es[o]);
            lt_irreflexive(k);
        }
    }
    same_map(map_of(new), m);
    if has(es, k) {
        let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == k;
        lt_irreflexive(k);
    }
}

pub proof fn update_is_insert(es: Pairs, v: Bytes, i: int)
    requires
        sorted(es),
        0 <= i < es.len(),
    ensures
        sorted(es.update(i, (es[i].0, v))),
        map_of(es.update(i, (es[i].0, v))) == map_of(es).insert(es[i].0, v),
{
    let k = es[i].0;
    let new = es.update(i, (k, v));
    assert forall|a: int, b: int| 0 <= a < b < new.len() implies lt(#[trigger] new[a].0, #[trigger] new[b].0) by {
        assert(new[a].0 == es[a].0 && new[b].0 == es[b].0);
    }
    map_of_sorted(es);
    map_of_sorted(new);
    let m = map_of(es).insert(k, v);
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) <==> m.dom().contains(q) by {
        if has(es, q) {
            let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == q;
            assert(new[j].0 == q);
        }
        if has(new, q) {
            let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
            assert(es[j].0 == q);
        }
        assert(new[i].0 == k);
    }
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) implies map_of(new)[q] == m[q] by {
        let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
        if j != i {
            assert(new[j] == es[j]);
            lt_irreflexive(q);
            assert(j < i ==> lt(es[j].0, es[i].0));
            assert(i < j ==> lt(es[i].0, es[j].0));
        }
    }
    same_map(map_of(new), m);
}

pub proof fn remove_is_remove(es: Pairs, i: int)
    requires
        sorted(es),
        0 <= i < es.len(),
    ensures
        sorted(es.remove(i)),
        map_of(es.remove(i)) == map_of(es).remove(es[i].0),
{
    let k = es[i].0;
    let new = es.remove(i);
    assert forall|a: int, b: int| 0 <= a < b < new.len() implies lt(#[trigger] new[a].0, #[trigger] new[b].0) by {
        assert(new[a] == es[if a < i { a } else { a + 1 }]);
        assert(new[b] == es[if b < i { b } else { b + 1 }]);
    }
    map_of_sorted(es);
    map_of_sorted(new);
    let m = map_of(es).remove(k);
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) <==> m.dom().contains(q) by {
        if has(new, q) {
            let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
            let o = if j < i { j } else { j + 1 };
            assert(es[o].0 == q);
            lt_irreflexive(q);
            assert(o < i ==> lt(es[o].0, es[i].0));
            assert(i < o ==> lt(es[i].0, es[o].0));
        }
        if has(es, q) && q != k {
            let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == q;
            assert(new[if j < i { j } else { j - 1 }].0 == q);
        }
    }
    assert forall|q: Bytes| #[trigger] map_of(new).dom().contains(q) implies map_of(new)[q] == m[q] by {
        let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == q;
        assert(new[j] == es[if j < i { j } else { j + 1 }]);
    }
    same_map(map_of(new), m);
}

pub struct Page {
    pub entries: Vec<Entry>,
}

pub enum Change {
    Put(Vec<u8>, Vec<u8>),
    Delete(Vec<u8>),
}

pub open spec fn edit(c: Change) -> Edit {
    match c {
        Change::Put(k, v) => Edit::Put(k@, v@),
        Change::Delete(k) => Edit::Delete(k@),
    }
}

pub open spec fn edits(cs: Seq<Change>) -> Seq<Edit> {
    Seq::new(cs.len(), |i: int| edit(cs[i]))
}

impl Page {
    pub open spec fn pairs(&self) -> Pairs {
        pairs(self.entries@)
    }

    pub open spec fn ok(&self) -> bool {
        sorted(self.pairs())
    }

    pub open spec fn map(&self) -> Map<Bytes, Bytes> {
        map_of(self.pairs())
    }

    pub fn new() -> (p: Self)
        ensures
            p.ok(),
            p.map() == Map::<Bytes, Bytes>::empty(),
    {
        Page { entries: Vec::new() }
    }

    /// Binary search: the entry of this key, or else where it would be.
    pub fn search(&self, k: &[u8]) -> (r: Result<usize, usize>)
        requires
            self.ok(),
        ensures
            match r {
                Ok(i) => i < self.entries.len() && self.pairs()[i as int].0 == k@,
                Err(i) => place(self.pairs(), k@, i as int),
            },
    {
        let ghost es = self.pairs();
        let (mut lo, mut hi) = (0usize, self.entries.len());
        while lo < hi
            invariant
                es == self.pairs(),
                sorted(es),
                lo <= hi <= self.entries.len(),
                forall|j: int| 0 <= j < lo ==> lt(#[trigger] es[j].0, k@),
                forall|j: int| hi <= j < es.len() ==> lt(k@, #[trigger] es[j].0),
            decreases hi - lo,
        {
            let mid = lo + (hi - lo) / 2;
            let ghost m = mid as int;
            assert(es[m].0 == self.entries@[m].0@);
            match compare(self.entries[mid].0.as_slice(), k) {
                Ordering::Equal => return Ok(mid),
                Ordering::Less => {
                    proof {
                        assert forall|j: int| 0 <= j < m + 1 implies lt(#[trigger] es[j].0, k@) by {
                            if j < m {
                                lt_transitive(es[j].0, es[m].0, k@);
                            }
                        }
                    }
                    lo = mid + 1;
                },
                Ordering::Greater => {
                    proof {
                        assert forall|j: int| m <= j < es.len() implies lt(k@, #[trigger] es[j].0) by {
                            if j > m {
                                lt_transitive(k@, es[m].0, es[j].0);
                            }
                        }
                    }
                    hi = mid;
                },
            }
        }
        Err(lo)
    }

    pub fn get(&self, k: &[u8]) -> (r: Option<&Vec<u8>>)
        requires
            self.ok(),
        ensures
            match r {
                Some(v) => self.map().dom().contains(k@) && self.map()[k@] == v@,
                None => !self.map().dom().contains(k@),
            },
    {
        proof {
            map_of_sorted(self.pairs());
        }
        match self.search(k) {
            Ok(i) => Some(&self.entries[i].1),
            Err(i) => {
                proof {
                    insert_is_insert(self.pairs(), k@, k@, i as int);
                }
                None
            },
        }
    }

    pub fn put(&mut self, k: Vec<u8>, v: Vec<u8>)
        requires
            old(self).ok(),
        ensures
            final(self).ok(),
            final(self).map() == old(self).map().insert(k@, v@),
    {
        let ghost es = self.pairs();
        let ghost (kk, vv) = (k@, v@);
        match self.search(k.as_slice()) {
            Ok(i) => {
                self.entries.set(i, (k, v));
                proof {
                    update_is_insert(es, vv, i as int);
                    assert(self.pairs() =~= es.update(i as int, (kk, vv)));
                }
            },
            Err(i) => {
                self.entries.insert(i, (k, v));
                proof {
                    insert_is_insert(es, kk, vv, i as int);
                    assert(self.pairs() =~= es.insert(i as int, (kk, vv)));
                }
            },
        }
    }

    pub fn delete(&mut self, k: &[u8])
        requires
            old(self).ok(),
        ensures
            final(self).ok(),
            final(self).map() == old(self).map().remove(k@),
    {
        let ghost es = self.pairs();
        match self.search(k) {
            Ok(i) => {
                self.entries.remove(i);
                proof {
                    remove_is_remove(es, i as int);
                    assert(self.pairs() =~= es.remove(i as int));
                }
            },
            Err(i) => {
                proof {
                    insert_is_insert(es, k@, k@, i as int);
                    assert(map_of(es).remove(k@) =~= map_of(es));
                }
            },
        }
    }

    /// Replay edits: what runs is what `replay` says.
    pub fn apply_all(&mut self, cs: Vec<Change>)
        requires
            old(self).ok(),
        ensures
            final(self).ok(),
            final(self).map() == replay(old(self).map(), edits(cs@)),
    {
        let ghost all = edits(cs@);
        let ghost start = self.map();
        let ghost mut done: int = 0;
        proof {
            assert(all.take(0) =~= Seq::empty());
        }
        for c in it: cs
            invariant
                self.ok(),
                all == edits(cs@),
                self.map() == replay(start, all.take(it.index@ as int)),
        {
            let ghost i = it.index@ as int;
            proof {
                assert(all.take(i + 1).drop_last() =~= all.take(i));
                assert(all.take(i + 1).last() == edit(c));
            }
            match c {
                Change::Put(k, v) => self.put(k, v),
                Change::Delete(k) => self.delete(k.as_slice()),
            }
        }
        proof {
            assert(all.take(all.len() as int) =~= all);
        }
    }
}

} // verus!
