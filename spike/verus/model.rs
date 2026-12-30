//! A store in memory, only to show that something can do what `Store` says. Nothing else uses it.
use crate::page::*;
use crate::replay::*;
use crate::store::*;
use vstd::prelude::*;

verus! {

pub struct Model {
    page: Page,
}

fn is_within(k: &[u8], from: &[u8], to: &[u8]) -> (r: bool)
    ensures
        r == within(k@, from@, to@),
{
    proof {
        lt_total(from@, k@);
        lt_irreflexive(k@);
        if lt(k@, from@) {
            lt_asymmetric(k@, from@);
        }
    }
    !less(k, from) && less(k, to)
}

/// The `j`th of `n`, from either end.
pub open spec fn nth(n: int, j: int, back: bool) -> int {
    if back {
        n - 1 - j
    } else {
        j
    }
}

pub open spec fn apart(back: bool, a: Bytes, b: Bytes) -> bool {
    if back {
        lt(b, a)
    } else {
        lt(a, b)
    }
}

impl Model {
    #[verifier::type_invariant]
    pub closed spec fn ok(&self) -> bool {
        self.page.ok()
    }

    pub closed spec fn map(&self) -> State {
        self.page.map()
    }

    pub fn new() -> (r: Self)
        ensures
            r@ == Map::<Bytes, Bytes>::empty(),
    {
        Model { page: Page::new() }
    }

    /// Entries of a range, from the first or from the last.
    fn some(&self, from: &[u8], to: &[u8], limit: usize, back: bool) -> (r: Vec<Entry>)
        ensures
            !back ==> firsts(self@, from@, to@, limit as nat, pairs(r@)),
            back ==> lasts(self@, from@, to@, limit as nat, pairs(r@)),
    {
        proof {
            use_type_invariant(self);
            map_of_sorted(self.page.pairs());
        }
        let ghost es = self.page.pairs();
        let n = self.page.entries.len();
        let mut out: Vec<Entry> = Vec::new();
        let mut i: usize = 0;
        while i < n && out.len() < limit
            invariant
                es == self.page.pairs(),
                sorted(es),
                n == es.len(),
                i <= n,
                out.len() <= limit,
                self@ == map_of(es),
                forall|j: int| 0 <= j < n ==> self@.dom().contains(#[trigger] es[j].0) && self@[es[j].0] == es[j].1,
                entries_of(self@, from@, to@, pairs(out@)),
                forall|a: int, b: int| 0 <= a < b < out.len() ==> apart(back, (#[trigger] pairs(out@)[a]).0, (#[trigger] pairs(out@)[b]).0),
                forall|a: int, j: int| 0 <= a < out.len() && i <= j < n ==> apart(back, (#[trigger] pairs(out@)[a]).0, (#[trigger] es[nth(n as int, j, back)]).0),
                forall|j: int| 0 <= j < i ==> within(#[trigger] es[nth(n as int, j, back)].0, from@, to@) ==> has(pairs(out@), es[nth(n as int, j, back)].0),
            decreases n - i,
        {
            let at = if back { n - 1 - i } else { i };
            let ghost was = pairs(out@);
            let ghost e = es[at as int];
            assert(e.0 == self.page.entries@[at as int].0@ && e.1 == self.page.entries@[at as int].1@);
            if is_within(self.page.entries[at].0.as_slice(), from, to) {
                out.push((copy(self.page.entries[at].0.as_slice()), copy(self.page.entries[at].1.as_slice())));
                proof {
                    let now = pairs(out@);
                    assert(now =~= was.push(e));
                    assert forall|a: int| 0 <= a < now.len() implies within((#[trigger] now[a]).0, from@, to@) && self@.dom().contains(now[a].0) && self@[now[a].0] == now[a].1 by {
                        if a < was.len() {
                            assert(now[a] == was[a]);
                        }
                    }
                    assert forall|a: int, b: int| 0 <= a < b < now.len() implies apart(back, (#[trigger] now[a]).0, (#[trigger] now[b]).0) by {
                        assert(now[a] == was[a]);
                        if b < was.len() {
                            assert(now[b] == was[b]);
                        } else {
                            assert(es[nth(n as int, i as int, back)] == e);
                        }
                    }
                    assert forall|a: int, j: int| 0 <= a < now.len() && i < j < n implies apart(back, (#[trigger] now[a]).0, (#[trigger] es[nth(n as int, j, back)]).0) by {
                        if a < was.len() {
                            assert(now[a] == was[a]);
                        } else {
                            assert(now[a] == e);
                        }
                    }
                }
            }
            proof {
                let now = pairs(out@);
                assert forall|j: int| 0 <= j <= i && within(#[trigger] es[nth(n as int, j, back)].0, from@, to@) implies has(now, es[nth(n as int, j, back)].0) by {
                    if j < i {
                        let k = es[nth(n as int, j, back)].0;
                        assert(has(was, k));
                        let a = choose|a: int| 0 <= a < was.len() && #[trigger] was[a].0 == k;
                        assert(now[a].0 == k);
                    } else {
                        assert(now[was.len() as int].0 == e.0);
                    }
                }
            }
            i += 1;
        }
        proof {
            let got = pairs(out@);
            assert forall|k: Bytes| #[trigger] self@.dom().contains(k) && within(k, from@, to@) && !(has(got, k)) implies got.len() == limit && (!back ==> past(got, k)) && (back ==> before(got, k)) by {
                let j = choose|j: int| 0 <= j < n && #[trigger] es[j].0 == k;
                let at = if back { n - 1 - j } else { j };
                assert(es[nth(n as int, at, back)].0 == k);
                assert(at >= i);
                assert(forall|a: int| 0 <= a < got.len() ==> apart(back, (#[trigger] got[a]).0, es[nth(n as int, at, back)].0));
            }
        }
        out
    }
}

impl Store for Model {
    open spec fn view(&self) -> State {
        self.map()
    }

    fn get(&self, k: &[u8]) -> Result<Option<Vec<u8>>, Fault> {
        proof {
            use_type_invariant(self);
        }
        Ok(match self.page.get(k) {
            Some(v) => Some(copy(v.as_slice())),
            None => None,
        })
    }

    fn first(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>, Fault> {
        Ok(self.some(from, to, limit, false))
    }

    fn last(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>, Fault> {
        Ok(self.some(from, to, limit, true))
    }

    fn apply(&mut self, changes: Vec<Change>) -> Result<(), Fault> {
        proof {
            use_type_invariant(&*self);
        }
        let mut page = Page { entries: Vec::new() };
        let n = self.page.entries.len();
        let mut i: usize = 0;
        while i < n
            invariant
                i <= n,
                n == self.page.entries.len(),
                page.entries.len() == i,
                forall|j: int| 0 <= j < i ==> #[trigger] pairs(page.entries@)[j] == pairs(self.page.entries@)[j],
            decreases n - i,
        {
            let ghost was = pairs(page.entries@);
            page.entries.push((copy(self.page.entries[i].0.as_slice()), copy(self.page.entries[i].1.as_slice())));
            assert(pairs(page.entries@) =~= was.push(pairs(self.page.entries@)[i as int]));
            i += 1;
        }
        assert(page.pairs() =~= self.page.pairs());
        page.apply_all(changes);
        *self = Model { page };
        Ok(())
    }
}

} // verus!
