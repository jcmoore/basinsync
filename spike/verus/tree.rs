//! A copy-on-write B+tree over pages that never change: put, delete, get, and the next entry.
//! It runs, and each version is proven to be the map that the edits say. The store of pages is
//! assumed: see `Pages`.
use crate::page::*;
use crate::replay::*;
use std::cmp::Ordering;
use std::sync::Arc;
use vstd::prelude::*;

verus! {

pub type Child = (Vec<u8>, u64);

pub type Children = Seq<(Bytes, u64)>;

pub enum Node {
    Leaf(Page),
    /// Each child, after the least key that it may have.
    Inner(Vec<Child>),
}

pub ghost enum Shape {
    Leaf(Pairs),
    Inner(Children),
}

pub open spec fn children(v: Seq<Child>) -> Children {
    Seq::new(v.len(), |i: int| (v[i].0@, v[i].1))
}

impl Node {
    pub open spec fn shape(&self) -> Shape {
        match self {
            Node::Leaf(p) => Shape::Leaf(p.pairs()),
            Node::Inner(cs) => Shape::Inner(children(cs@)),
        }
    }
}

impl Node {
    /// One to change.
    pub fn copy(&self) -> (node: Self)
        ensures
            node.shape() == self.shape(),
    {
        match self {
            Node::Leaf(page) => {
                let n = page.entries.len();
                let mut entries: Vec<Entry> = Vec::with_capacity(n);
                let mut i = 0;
                while i < n
                    invariant
                        n == page.entries.len(),
                        i <= n,
                        entries.len() == i,
                        forall|j: int| 0 <= j < i ==> (#[trigger] entries@[j]).0@ == page.entries@[j].0@ && entries@[j].1@ == page.entries@[j].1@,
                    decreases n - i,
                {
                    let (k, v) = (page.entries[i].0.clone(), page.entries[i].1.clone());
                    assert(k@ =~= page.entries@[i as int].0@);
                    assert(v@ =~= page.entries@[i as int].1@);
                    entries.push((k, v));
                    i += 1;
                }
                assert(pairs(entries@) =~= page.pairs());
                Node::Leaf(Page { entries })
            },
            Node::Inner(cs) => {
                let n = cs.len();
                let mut out: Vec<Child> = Vec::with_capacity(n);
                let mut i = 0;
                while i < n
                    invariant
                        n == cs.len(),
                        i <= n,
                        out.len() == i,
                        forall|j: int| 0 <= j < i ==> (#[trigger] out@[j]).0@ == cs@[j].0@ && out@[j].1 == cs@[j].1,
                    decreases n - i,
                {
                    let k = cs[i].0.clone();
                    assert(k@ =~= cs@[i as int].0@);
                    out.push((k, cs[i].1));
                    i += 1;
                }
                assert(children(out@) =~= children(cs@));
                Node::Inner(out)
            },
        }
    }
}

pub type Shapes = Map<u64, Shape>;

/// Where pages are. All that is assumed of it is here: a page that was added is what is read,
/// and adding one leaves the others.
pub trait Pages: Sized {
    spec fn view(&self) -> Shapes;

    fn look(&self, id: u64) -> (node: Arc<Node>)
        requires
            self@.dom().contains(id),
        ensures
            node.shape() == self@[id],
    ;

    fn add(&mut self, node: Node) -> (id: u64)
        ensures
            !old(self)@.dom().contains(id),
            final(self)@ == old(self)@.insert(id, node.shape()),
    ;

    /// Whether a node is too big for its page. Nothing is proven of what this says.
    fn full(node: &Node) -> bool;
}

pub open spec fn within(k: Bytes, lo: Bytes, hi: Option<Bytes>) -> bool {
    !lt(k, lo) && (hi matches Some(h) ==> lt(k, h))
}

pub open spec fn ordered(cs: Children) -> bool {
    forall|i: int, j: int| 0 <= i < j < cs.len() ==> lt(#[trigger] cs[i].0, #[trigger] cs[j].0)
}

/// The key that child `i` ends before. Closed, as it names child `i + 1`, whose bounds name the next.
#[verifier::opaque]
pub open spec fn end(cs: Children, i: int, hi: Option<Bytes>) -> Option<Bytes> {
    if i + 1 < cs.len() {
        Some(cs[i + 1].0)
    } else {
        hi
    }
}

pub proof fn end_is(cs: Children, i: int, hi: Option<Bytes>)
    ensures
        i + 1 < cs.len() ==> end(cs, i, hi) == Some(cs[i + 1].0),
        i + 1 >= cs.len() ==> end(cs, i, hi) == hi,
{
    reveal(end);
}

/// The child that a key is in.
pub open spec fn covers(cs: Children, i: int, k: Bytes) -> bool {
    &&& 0 <= i < cs.len()
    &&& (i > 0 ==> !lt(k, cs[i].0))
    &&& (i + 1 < cs.len() ==> lt(k, cs[i + 1].0))
}

pub open spec fn route(cs: Children, k: Bytes) -> int
    decreases cs.len(),
{
    if cs.len() <= 1 {
        0
    } else if lt(k, cs.last().0) {
        route(cs.drop_last(), k)
    } else {
        cs.len() - 1
    }
}

#[verifier::opaque]
pub open spec fn subtree(pages: Shapes, id: u64, h: nat, lo: Bytes, hi: Option<Bytes>) -> bool
    decreases h,
{
    pages.dom().contains(id) && match pages[id] {
        Shape::Leaf(es) => {
            &&& h == 0
            &&& sorted(es)
            &&& forall|i: int| 0 <= i < es.len() ==> within(#[trigger] es[i].0, lo, hi)
        },
        // This is `forest`, written out: a definition in two parts that each use the other
        // cannot be opened one step at a time.
        Shape::Inner(cs) => {
            &&& h > 0
            &&& cs.len() > 0
            &&& cs[0].0 == lo
            &&& ordered(cs)
            &&& forall|i: int| 0 <= i < cs.len() ==> within(#[trigger] cs[i].0, lo, hi)
            &&& forall|i: int| 0 <= i < cs.len() ==> subtree(pages, (#[trigger] cs[i]).1, (h - 1) as nat, cs[i].0, end(cs, i, hi))
        },
    }
}

/// Trees side by side, which divide the keys from `lo` to `hi`.
pub open spec fn forest(pages: Shapes, cs: Children, h: nat, lo: Bytes, hi: Option<Bytes>) -> bool {
    &&& cs.len() > 0
    &&& cs[0].0 == lo
    &&& ordered(cs)
    &&& forall|i: int| 0 <= i < cs.len() ==> within(#[trigger] cs[i].0, lo, hi)
    &&& forall|i: int| 0 <= i < cs.len() ==> subtree(pages, (#[trigger] cs[i]).1, h, cs[i].0, end(cs, i, hi))
}

/// What a tree has for a key.
#[verifier::opaque]
pub open spec fn find(pages: Shapes, id: u64, h: nat, k: Bytes) -> Option<Bytes>
    decreases h,
{
    match pages[id] {
        Shape::Leaf(es) => look(map_of(es), k),
        Shape::Inner(cs) => if h > 0 {
            find(pages, cs[route(cs, k)].1, (h - 1) as nat, k)
        } else {
            None
        },
    }
}

pub open spec fn find_in(pages: Shapes, cs: Children, h: nat, k: Bytes) -> Option<Bytes> {
    find(pages, cs[route(cs, k)].1, h, k)
}

/// Every page of `a` is in `b`.
pub open spec fn grown(a: Shapes, b: Shapes) -> bool {
    forall|id: u64| #[trigger] a.dom().contains(id) ==> b.dom().contains(id) && b[id] == a[id]
}

pub proof fn route_covers(cs: Children, k: Bytes)
    requires
        cs.len() > 0,
    ensures
        covers(cs, route(cs, k), k),
    decreases cs.len(),
{
    if cs.len() > 1 && lt(k, cs.last().0) {
        route_covers(cs.drop_last(), k);
    }
}

pub proof fn lt_total(a: Bytes, b: Bytes)
    ensures
        lt(a, b) || a == b || lt(b, a),
    decreases a.len(),
{
    if a.len() > 0 && b.len() > 0 && a[0] == b[0] {
        lt_total(a.skip(1), b.skip(1));
        if a.skip(1) == b.skip(1) {
            assert(a =~= seq![a[0]] + a.skip(1));
            assert(b =~= seq![b[0]] + b.skip(1));
        }
    } else if a.len() == 0 && b.len() == 0 {
        assert(a =~= b);
    }
}

/// `a <= b < c`, and so `a < c`.
pub proof fn le_lt(a: Bytes, b: Bytes, c: Bytes)
    requires
        !lt(b, a),
        lt(b, c),
    ensures
        lt(a, c),
{
    lt_total(a, b);
    if lt(a, b) {
        lt_transitive(a, b, c);
    }
}

pub proof fn covers_once(cs: Children, i: int, k: Bytes)
    requires
        ordered(cs),
        covers(cs, i, k),
    ensures
        route(cs, k) == i,
{
    route_covers(cs, k);
    let r = route(cs, k);
    if r < i {
        // k < cs[r + 1] <= cs[i] <= k
        if r + 1 < i {
            lt_transitive(k, cs[r + 1].0, cs[i].0);
        }
    } else if i < r {
        if i + 1 < r {
            lt_transitive(k, cs[i + 1].0, cs[r].0);
        }
    }
}

/// What a leaf is. These four alone open the definitions, as opening them everywhere is slow.
pub proof fn leaf_is(pages: Shapes, id: u64, es: Pairs, lo: Bytes, hi: Option<Bytes>)
    requires
        pages.dom().contains(id),
        pages[id] == Shape::Leaf(es),
        sorted(es),
        forall|i: int| 0 <= i < es.len() ==> within(#[trigger] es[i].0, lo, hi),
    ensures
        subtree(pages, id, 0, lo, hi),
        forall|k: Bytes| #[trigger] find(pages, id, 0, k) == look(map_of(es), k),
{
    reveal(subtree);
    reveal(find);
}

pub proof fn leaf_has(pages: Shapes, id: u64, es: Pairs, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        subtree(pages, id, h, lo, hi),
        pages[id] == Shape::Leaf(es),
    ensures
        h == 0,
        pages.dom().contains(id),
        sorted(es),
        forall|i: int| 0 <= i < es.len() ==> within(#[trigger] es[i].0, lo, hi),
        forall|k: Bytes| #[trigger] find(pages, id, h, k) == look(map_of(es), k),
{
    reveal(subtree);
    reveal(find);
}

pub proof fn inner_is(pages: Shapes, id: u64, cs: Children, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        pages.dom().contains(id),
        pages[id] == Shape::Inner(cs),
        forest(pages, cs, h, lo, hi),
    ensures
        subtree(pages, id, h + 1, lo, hi),
        forall|k: Bytes| #[trigger] find(pages, id, h + 1, k) == find_in(pages, cs, h, k),
{
    reveal(subtree);
    reveal(find);
}

pub proof fn inner_has(pages: Shapes, id: u64, cs: Children, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        subtree(pages, id, h, lo, hi),
        pages[id] == Shape::Inner(cs),
    ensures
        h > 0,
        pages.dom().contains(id),
        forest(pages, cs, (h - 1) as nat, lo, hi),
        forall|k: Bytes| #[trigger] find(pages, id, h, k) == find_in(pages, cs, (h - 1) as nat, k),
{
    reveal(subtree);
    reveal(find);
}

pub proof fn is_there(pages: Shapes, id: u64, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        subtree(pages, id, h, lo, hi),
    ensures
        pages.dom().contains(id),
{
    reveal(subtree);
}

/// Pages that are added change no tree.
pub proof fn kept(a: Shapes, b: Shapes, id: u64, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        grown(a, b),
        subtree(a, id, h, lo, hi),
    ensures
        subtree(b, id, h, lo, hi),
        forall|k: Bytes| #[trigger] find(b, id, h, k) == find(a, id, h, k),
    decreases h, 0nat,
{
    is_there(a, id, h, lo, hi);
    match a[id] {
        Shape::Leaf(es) => {
            leaf_has(a, id, es, h, lo, hi);
            leaf_is(b, id, es, lo, hi);
        },
        Shape::Inner(cs) => {
            let d = (h - 1) as nat;
            inner_has(a, id, cs, h, lo, hi);
            kept_forest(a, b, cs, d, lo, hi);
            inner_is(b, id, cs, d, lo, hi);
            assert forall|k: Bytes| #[trigger] find(b, id, h, k) == find(a, id, h, k) by {
                assert(find_in(b, cs, d, k) == find_in(a, cs, d, k));
            }
        },
    }
}

pub proof fn kept_forest(a: Shapes, b: Shapes, cs: Children, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        grown(a, b),
        forest(a, cs, h, lo, hi),
    ensures
        forest(b, cs, h, lo, hi),
        forall|k: Bytes| #[trigger] find_in(b, cs, h, k) == find_in(a, cs, h, k),
    decreases h, 1nat,
{
    assert forall|i: int| 0 <= i < cs.len() implies subtree(b, (#[trigger] cs[i]).1, h, cs[i].0, end(cs, i, hi)) by {
        kept(a, b, cs[i].1, h, cs[i].0, end(cs, i, hi));
    }
    assert forall|k: Bytes| #[trigger] find_in(b, cs, h, k) == find_in(a, cs, h, k) by {
        route_covers(cs, k);
        let i = route(cs, k);
        kept(a, b, cs[i].1, h, cs[i].0, end(cs, i, hi));
    }
}

/// `cs` with the trees `new` in place of child `i`.
pub open spec fn splice(cs: Children, i: int, new: Children) -> Children {
    cs.take(i) + new + cs.skip(i + 1)
}

/// Which each entry of a splice is, and that they are in order.
proof fn spliced_order(pages: Shapes, cs: Children, i: int, new: Children, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        forest(pages, cs, h, lo, hi),
        0 <= i < cs.len(),
        forest(pages, new, h, cs[i].0, end(cs, i, hi)),
    ensures
        ordered(splice(cs, i, new)),
        splice(cs, i, new)[0].0 == lo,
        forall|j: int| 0 <= j < cs.len() - 1 + new.len() ==> within(#[trigger] splice(cs, i, new)[j].0, lo, hi),
{
    let all = splice(cs, i, new);
    let (n, m) = (new.len() as int, cs.len() as int);
    let e = end(cs, i, hi);
    end_is(cs, i, hi);
    assert(all.len() == m - 1 + n);
    assert forall|j: int| 0 <= j < all.len() implies #[trigger] all[j] == (if j < i { cs[j] } else if j < i + n {
        new[j - i]
    } else { cs[j - n + 1] }) by {}
    assert forall|a: int, b: int| 0 <= a < b < all.len() implies lt(#[trigger] all[a].0, #[trigger] all[b].0) by {
        if a < i && i <= b && b < i + n {
            // cs[a] < cs[i] <= new[b - i]
            let (x, y, z) = (cs[a].0, cs[i].0, new[b - i].0);
            assert(lt(x, y));
            assert(within(z, y, e));
            lt_total(y, z);
            if lt(y, z) {
                lt_transitive(x, y, z);
            }
        } else if i <= a && a < i + n && i + n <= b {
            // new[a - i] < cs[i + 1] <= cs[b - n + 1]
            let (x, y, z) = (new[a - i].0, cs[i + 1].0, cs[b - n + 1].0);
            assert(within(x, cs[i].0, e));
            if i + 1 < b - n + 1 {
                lt_transitive(x, y, z);
            }
        }
    }
    assert forall|j: int| 0 <= j < all.len() implies within(#[trigger] all[j].0, lo, hi) by {
        if i <= j && j < i + n {
            let x = new[j - i].0;
            assert(within(x, cs[i].0, e));
            assert(within(cs[i].0, lo, hi));
            if lt(x, lo) {
                le_lt(cs[i].0, x, lo);
            }
            if i + 1 < m {
                assert(within(cs[i + 1].0, lo, hi));
                if let Some(h) = hi {
                    lt_transitive(x, cs[i + 1].0, h);
                }
            }
        }
    }
    assert(all[0].0 == lo);
    assert(all[0].0 == lo);
}

/// Putting trees that divide a child's keys in its place changes only what they have.
pub proof fn spliced(pages: Shapes, cs: Children, i: int, new: Children, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        forest(pages, cs, h, lo, hi),
        0 <= i < cs.len(),
        forest(pages, new, h, cs[i].0, end(cs, i, hi)),
    ensures
        forest(pages, splice(cs, i, new), h, lo, hi),
        forall|k: Bytes| #[trigger] find_in(pages, splice(cs, i, new), h, k) == if covers(cs, i, k) {
            find_in(pages, new, h, k)
        } else {
            find_in(pages, cs, h, k)
        },
{
    let all = splice(cs, i, new);
    let (n, m) = (new.len() as int, cs.len() as int);
    let e = end(cs, i, hi);
    end_is(cs, i, hi);
    assert(all.len() == m - 1 + n);
    assert forall|j: int| 0 <= j < all.len() implies #[trigger] all[j] == (if j < i { cs[j] } else if j < i + n {
        new[j - i]
    } else { cs[j - n + 1] }) by {}
    spliced_order(pages, cs, i, new, h, lo, hi);
    assert forall|j: int| 0 <= j < all.len() implies subtree(pages, (#[trigger] all[j]).1, h, all[j].0, end(all, j, hi)) by {
        end_is(all, j, hi);
        if j < i {
            end_is(cs, j, hi);
            assert(all[j] == cs[j]);
            assert(all[j + 1].0 == cs[j + 1].0);
            assert(subtree(pages, cs[j].1, h, cs[j].0, end(cs, j, hi)));
        } else if j < i + n {
            end_is(new, j - i, e);
            assert(all[j] == new[j - i]);
            assert(subtree(pages, new[j - i].1, h, new[j - i].0, end(new, j - i, e)));
        } else {
            let o = j - n + 1;
            end_is(cs, o, hi);
            assert(all[j] == cs[o]);
            assert(subtree(pages, cs[o].1, h, cs[o].0, end(cs, o, hi)));
        }
    }
    assert forall|k: Bytes| #[trigger] find_in(pages, all, h, k) == if covers(cs, i, k) {
        find_in(pages, new, h, k)
    } else {
        find_in(pages, cs, h, k)
    } by {
        route_covers(cs, k);
        route_covers(new, k);
        let (r, s) = (route(cs, k), route(new, k));
        let to = if r < i { r } else if r == i { i + s } else { r + n - 1 };
        if covers(cs, i, k) {
            covers_once(cs, i, k);
        }
        if r == i && s == 0 && i > 0 {
            assert(all[to].0 == cs[i].0);
        }
        if to + 1 < all.len() {
            assert(all[to + 1] == all[to + 1]);
        }
        assert(covers(all, to, k));
        covers_once(all, to, k);
    }
}

pub open spec fn single(lo: Bytes, a: u64) -> Children {
    seq![(lo, a)]
}

pub open spec fn double(lo: Bytes, a: u64, mid: Bytes, b: u64) -> Children {
    seq![(lo, a), (mid, b)]
}

/// Two nodes with a forest's trees between them have what it has.
pub proof fn halved(pages: Shapes, cs: Children, m: int, a: u64, b: u64, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        forest(pages, cs, h, lo, hi),
        0 < m < cs.len(),
        pages.dom().contains(a),
        pages.dom().contains(b),
        pages[a] == Shape::Inner(cs.take(m)),
        pages[b] == Shape::Inner(cs.skip(m)),
    ensures
        forest(pages, double(lo, a, cs[m].0, b), h + 1, lo, hi),
        forall|k: Bytes| #[trigger] find_in(pages, double(lo, a, cs[m].0, b), h + 1, k) == find_in(pages, cs, h, k),
{
    let (l, r) = (cs.take(m), cs.skip(m));
    let two = double(lo, a, cs[m].0, b);
    let mid = cs[m].0;
    assert forall|i: int| 0 <= i < l.len() implies within(#[trigger] l[i].0, lo, Some(mid)) by {
        assert(l[i] == cs[i]);
    }
    assert forall|i: int| 0 <= i < l.len() implies subtree(pages, (#[trigger] l[i]).1, h, l[i].0, end(l, i, Some(mid))) by {
        assert(l[i] == cs[i]);
        end_is(l, i, Some(mid));
        end_is(cs, i, hi);
        assert(end(l, i, Some(mid)) == end(cs, i, hi));
    }
    assert(forest(pages, l, h, lo, Some(mid)));
    assert forall|i: int| 0 <= i < r.len() implies within(#[trigger] r[i].0, mid, hi) by {
        assert(r[i] == cs[m + i]);
        if i > 0 {
            if lt(r[i].0, mid) {
                lt_transitive(mid, r[i].0, mid);
            }
        }
        lt_irreflexive(mid);
    }
    assert forall|i: int| 0 <= i < r.len() implies subtree(pages, (#[trigger] r[i]).1, h, r[i].0, end(r, i, hi)) by {
        assert(r[i] == cs[m + i]);
        end_is(r, i, hi);
        end_is(cs, m + i, hi);
        assert(end(r, i, hi) == end(cs, m + i, hi));
    }
    assert(forest(pages, r, h, mid, hi));
    assert(lt(cs[0].0, cs[m].0));
    lt_irreflexive(lo);
    assert(within(cs[0].0, lo, hi) && within(cs[m].0, lo, hi));
    inner_is(pages, a, l, h, lo, Some(mid));
    inner_is(pages, b, r, h, mid, hi);
    assert forall|i: int| 0 <= i < two.len() implies subtree(pages, (#[trigger] two[i]).1, h + 1, two[i].0, end(two, i, hi)) by {
        end_is(two, i, hi);
    }
    assert forall|k: Bytes| #[trigger] find_in(pages, two, h + 1, k) == find_in(pages, cs, h, k) by {
        route_covers(cs, k);
        let i = route(cs, k);
        if i < m {
            // k < cs[i + 1] <= cs[m]
            if i + 1 < m {
                lt_transitive(k, cs[i + 1].0, mid);
            }
            assert(covers(two, 0, k));
            covers_once(two, 0, k);
            if i + 1 < l.len() {
                assert(l[i + 1] == cs[i + 1]);
            }
            assert(covers(l, i, k));
            covers_once(l, i, k);
            assert(l[i] == cs[i]);
            assert(find(pages, a, h + 1, k) == find_in(pages, l, h, k));
        } else {
            // cs[m] <= cs[i] <= k
            if lt(k, mid) {
                if m < i {
                    lt_transitive(k, mid, cs[i].0);
                }
            }
            assert(covers(two, 1, k));
            covers_once(two, 1, k);
            assert(r[i - m] == cs[i]);
            if i + 1 < cs.len() {
                assert(r[i - m + 1] == cs[i + 1]);
            }
            assert(covers(r, i - m, k));
            covers_once(r, i - m, k);
            assert(find(pages, b, h + 1, k) == find_in(pages, r, h, k));
        }
    }
}

/// The same for the entries of a leaf.
pub proof fn halved_leaf(pages: Shapes, es: Pairs, m: int, a: u64, b: u64, lo: Bytes, hi: Option<Bytes>)
    requires
        sorted(es),
        forall|i: int| 0 <= i < es.len() ==> within(#[trigger] es[i].0, lo, hi),
        0 < m < es.len(),
        pages.dom().contains(a),
        pages.dom().contains(b),
        pages[a] == Shape::Leaf(es.take(m)),
        pages[b] == Shape::Leaf(es.skip(m)),
    ensures
        forest(pages, double(lo, a, es[m].0, b), 0, lo, hi),
        forall|k: Bytes| #[trigger] find_in(pages, double(lo, a, es[m].0, b), 0, k) == look(map_of(es), k),
{
    let (l, r) = (es.take(m), es.skip(m));
    let mid = es[m].0;
    let two = double(lo, a, mid, b);
    assert(sorted(l));
    assert(sorted(r)) by {
        assert forall|i: int, j: int| 0 <= i < j < r.len() implies lt(#[trigger] r[i].0, #[trigger] r[j].0) by {
            assert(lt(es[m + i].0, es[m + j].0));
        }
    }
    assert forall|i: int| 0 <= i < l.len() implies within(#[trigger] l[i].0, lo, Some(mid)) by {
        assert(l[i] == es[i]);
    }
    assert forall|i: int| 0 <= i < r.len() implies within(#[trigger] r[i].0, mid, hi) by {
        assert(r[i] == es[m + i]);
        lt_irreflexive(mid);
        if i > 0 && lt(r[i].0, mid) {
            lt_transitive(mid, r[i].0, mid);
        }
    }
    assert(lt(lo, mid)) by {
        assert(within(es[0].0, lo, hi));
        le_lt(lo, es[0].0, mid);
    }
    lt_irreflexive(lo);
    assert(within(mid, lo, hi));
    assert(within(lo, lo, hi)) by {
        if let Some(h) = hi {
            lt_transitive(lo, mid, h);
        }
    }
    leaf_is(pages, a, l, lo, Some(mid));
    leaf_is(pages, b, r, mid, hi);
    assert forall|i: int| 0 <= i < two.len() implies subtree(pages, (#[trigger] two[i]).1, 0, two[i].0, end(two, i, hi)) by {
        end_is(two, i, hi);
    }
    map_of_sorted(es);
    map_of_sorted(l);
    map_of_sorted(r);
    assert forall|k: Bytes| #[trigger] find_in(pages, two, 0, k) == look(map_of(es), k) by {
        let left = lt(k, mid);
        let at = if left { 0int } else { 1int };
        assert(covers(two, at, k));
        covers_once(two, at, k);
        let part = if left { l } else { r };
        let from = if left { 0int } else { m };
        if has(part, k) {
            let i = choose|i: int| 0 <= i < part.len() && #[trigger] part[i].0 == k;
            assert(es[from + i] == part[i]);
            assert(has(es, k));
        }
        if has(es, k) {
            let i = choose|i: int| 0 <= i < es.len() && #[trigger] es[i].0 == k;
            lt_irreflexive(mid);
            if left && i >= m {
                if i > m {
                    lt_transitive(k, mid, k);
                }
                lt_irreflexive(k);
            }
            if !left && i < m {
                assert(lt(es[i].0, mid));
            }
            assert(part[i - from] == es[i]);
            assert(has(part, k));
        }
    }
}

pub open spec fn one(e: Edit, q: Bytes, was: Option<Bytes>) -> Option<Bytes> {
    if q == key(e) {
        after(was, Some(e))
    } else {
        was
    }
}

pub proof fn apply_is_one(m: Map<Bytes, Bytes>, e: Edit, q: Bytes)
    ensures
        look(apply(m, e), q) == one(e, q, look(m, q)),
{
}

pub struct Split {
    pub first: u64,
    pub second: Option<Child>,
}

impl Split {
    pub open spec fn forest(&self, lo: Bytes) -> Children {
        match self.second {
            None => single(lo, self.first),
            Some((mid, b)) => double(lo, self.first, mid@, b),
        }
    }
}

/// A leaf's key range, and the edit's key, bound what is there after.
proof fn still_within(es: Pairs, e: Edit, new: Pairs, lo: Bytes, hi: Option<Bytes>)
    requires
        sorted(es),
        sorted(new),
        map_of(new) == apply(map_of(es), e),
        within(key(e), lo, hi),
        forall|i: int| 0 <= i < es.len() ==> within(#[trigger] es[i].0, lo, hi),
    ensures
        forall|i: int| 0 <= i < new.len() ==> within(#[trigger] new[i].0, lo, hi),
{
    map_of_sorted(es);
    map_of_sorted(new);
    assert forall|i: int| 0 <= i < new.len() implies within(#[trigger] new[i].0, lo, hi) by {
        let k = new[i].0;
        assert(has(new, k));
        assert(map_of(new).dom().contains(k));
        if k != key(e) {
            assert(map_of(es).dom().contains(k));
            assert(has(es, k));
        }
    }
}

proof fn alone(pages: Shapes, id: u64, h: nat, lo: Bytes, hi: Option<Bytes>)
    requires
        subtree(pages, id, h, lo, hi),
        within(lo, lo, hi),
    ensures
        forest(pages, single(lo, id), h, lo, hi),
        forall|k: Bytes| #[trigger] find_in(pages, single(lo, id), h, k) == find(pages, id, h, k),
{
    end_is(single(lo, id), 0, hi);
}

fn child_of(cs: &Vec<Child>, k: &[u8]) -> (i: usize)
    requires
        cs.len() > 0,
        ordered(children(cs@)),
    ensures
        i < cs.len(),
        covers(children(cs@), i as int, k@),
{
    let ghost all = children(cs@);
    let (mut lo, mut hi) = (0usize, cs.len());
    while hi - lo > 1
        invariant
            all == children(cs@),
            ordered(all),
            lo < hi <= cs.len(),
            lo > 0 ==> !lt(k@, all[lo as int].0),
            hi < cs.len() ==> lt(k@, all[hi as int].0),
        decreases hi - lo,
    {
        let mid = lo + (hi - lo) / 2;
        assert(all[mid as int].0 == cs@[mid as int].0@);
        match compare(k, cs[mid].0.as_slice()) {
            Ordering::Less => hi = mid,
            Ordering::Equal => {
                proof {
                    lt_irreflexive(k@);
                }
                lo = mid;
            },
            Ordering::Greater => {
                proof {
                    if lt(k@, all[mid as int].0) {
                        lt_transitive(k@, all[mid as int].0, k@);
                    }
                    lt_irreflexive(k@);
                }
                lo = mid;
            },
        }
    }
    lo
}

/// Write a leaf, as two if it is too big.
fn add_leaf<P: Pages>(pages: &mut P, mut page: Page, Ghost(lo): Ghost<Bytes>, Ghost(hi): Ghost<Option<Bytes>>) -> (r: Split)
    requires
        page.ok(),
        within(lo, lo, hi),
        forall|i: int| 0 <= i < page.pairs().len() ==> within(#[trigger] page.pairs()[i].0, lo, hi),
    ensures
        grown(old(pages)@, final(pages)@),
        forest(final(pages)@, r.forest(lo), 0, lo, hi),
        forall|k: Bytes| #[trigger] find_in(final(pages)@, r.forest(lo), 0, k) == look(page.map(), k),
{
    let ghost es = page.pairs();
    let node = Node::Leaf(page);
    let full = P::full(&node);
    let Node::Leaf(mut page) = node else { return unreached() };
    let n = page.entries.len();
    if !full || n < 2 {
        let first = pages.add(Node::Leaf(page));
        proof {
            leaf_is(pages@, first, es, lo, hi);
            alone(pages@, first, 0, lo, hi);
        }
        return Split { first, second: None };
    }
    let m = n / 2;
    let right = Page { entries: page.entries.split_off(m) };
    proof {
        assert(page.pairs() =~= es.take(m as int));
        assert(right.pairs() =~= es.skip(m as int));
    }
    let mid = right.entries[0].0.clone();
    let first = pages.add(Node::Leaf(page));
    let second = pages.add(Node::Leaf(right));
    proof {
        assert(mid@ =~= es[m as int].0);
        halved_leaf(pages@, es, m as int, first, second, lo, hi);
    }
    Split { first, second: Some((mid, second)) }
}

fn add_inner<P: Pages>(pages: &mut P, mut cs: Vec<Child>, Ghost(h): Ghost<nat>, Ghost(lo): Ghost<Bytes>, Ghost(hi): Ghost<Option<Bytes>>) -> (r: Split)
    requires
        forest(old(pages)@, children(cs@), h, lo, hi),
    ensures
        grown(old(pages)@, final(pages)@),
        forest(final(pages)@, r.forest(lo), h + 1, lo, hi),
        forall|k: Bytes| #[trigger] find_in(final(pages)@, r.forest(lo), h + 1, k) == find_in(old(pages)@, children(cs@), h, k),
{
    let ghost all = children(cs@);
    let ghost was = pages@;
    let node = Node::Inner(cs);
    let full = P::full(&node);
    let Node::Inner(mut cs) = node else { return unreached() };
    let n = cs.len();
    if !full || n < 2 {
        let first = pages.add(Node::Inner(cs));
        proof {
            kept_forest(was, pages@, all, h, lo, hi);
            assert(within(all[0].0, lo, hi));
            inner_is(pages@, first, all, h, lo, hi);
            alone(pages@, first, h + 1, lo, hi);
            assert forall|k: Bytes| #[trigger] find_in(pages@, single(lo, first), h + 1, k) == find_in(was, all, h, k) by {
                assert(find(pages@, first, h + 1, k) == find_in(pages@, all, h, k));
            }
        }
        return Split { first, second: None };
    }
    let m = n / 2;
    let right = cs.split_off(m);
    proof {
        assert(children(cs@) =~= all.take(m as int));
        assert(children(right@) =~= all.skip(m as int));
    }
    let mid = right[0].0.clone();
    let first = pages.add(Node::Inner(cs));
    let second = pages.add(Node::Inner(right));
    proof {
        assert(mid@ =~= all[m as int].0);
        kept_forest(was, pages@, all, h, lo, hi);
        halved(pages@, all, m as int, first, second, h, lo, hi);
        assert forall|k: Bytes| #[trigger] find_in(pages@, double(lo, first, mid@, second), h + 1, k) == find_in(was, all, h, k) by {
            assert(find_in(pages@, all, h, k) == find_in(was, all, h, k));
        }
    }
    Split { first, second: Some((mid, second)) }
}

fn unreached<T>() -> (t: T)
    requires
        false,
{
    loop
        invariant
            false,
        decreases 0int,
    {
    }
}

fn change<P: Pages>(pages: &mut P, id: u64, c: Change, Ghost(h): Ghost<nat>, Ghost(lo): Ghost<Bytes>, Ghost(hi): Ghost<Option<Bytes>>) -> (r: Split)
    requires
        subtree(old(pages)@, id, h, lo, hi),
        within(key(edit(c)), lo, hi),
        within(lo, lo, hi),
    ensures
        grown(old(pages)@, final(pages)@),
        forest(final(pages)@, r.forest(lo), h, lo, hi),
        forall|q: Bytes| #[trigger] find_in(final(pages)@, r.forest(lo), h, q) == one(edit(c), q, find(old(pages)@, id, h, q)),
    decreases h,
{
    let ghost was = pages@;
    let ghost e = edit(c);
    proof {
        is_there(was, id, h, lo, hi);
    }
    match pages.look(id).copy() {
        Node::Leaf(mut page) => {
            let ghost es = page.pairs();
            proof {
                leaf_has(was, id, es, h, lo, hi);
            }
            match c {
                Change::Put(k, v) => page.put(k, v),
                Change::Delete(k) => page.delete(k.as_slice()),
            }
            proof {
                still_within(es, e, page.pairs(), lo, hi);
                assert forall|q: Bytes| look(page.map(), q) == one(e, q, #[trigger] find(was, id, h, q)) by {
                    apply_is_one(map_of(es), e, q);
                }
            }
            add_leaf(pages, page, Ghost(lo), Ghost(hi))
        },
        Node::Inner(mut cs) => {
            let ghost all = children(cs@);
            let ghost d = (h - 1) as nat;
            proof {
                inner_has(was, id, all, h, lo, hi);
            }
            let i = match &c {
                Change::Put(k, _) => child_of(&cs, k.as_slice()),
                Change::Delete(k) => child_of(&cs, k.as_slice()),
            };
            let ghost n = i as int;
            let ghost e_hi = end(all, n, hi);
            proof {
                end_is(all, n, hi);
                assert(all[n].0 == cs@[n].0@);
                lt_irreflexive(all[n].0);
                if n + 1 < all.len() {
                    assert(lt(all[n].0, all[n + 1].0));
                }
                assert(within(all[n].0, lo, hi));
                if n == 0 {
                    assert(all[0].0 == lo);
                }
                assert(within(key(e), all[n].0, e_hi));
            }
            let child = cs[i].1;
            let split = change(pages, child, c, Ghost(d), Ghost(all[n].0), Ghost(e_hi));
            let ghost new = split.forest(all[n].0);
            let low = cs[i].0.clone();
            assert(low@ =~= all[n].0);
            cs.set(i, (low, split.first));
            if let Some(second) = split.second {
                cs.insert(i + 1, second);
            }
            proof {
                assert(children(cs@) =~= splice(all, n, new));
                kept_forest(was, pages@, all, d, lo, hi);
                spliced(pages@, all, n, new, d, lo, hi);
                assert forall|q: Bytes| #[trigger] find_in(pages@, children(cs@), d, q) == one(e, q, find(was, id, h, q)) by {
                    assert(find(was, id, h, q) == find_in(was, all, d, q));
                    assert(find_in(pages@, all, d, q) == find_in(was, all, d, q));
                    if covers(all, n, q) {
                        covers_once(all, n, q);
                        assert(find_in(pages@, new, d, q) == one(e, q, find(was, child, d, q)));
                    }
                }
            }
            add_inner(pages, cs, Ghost(d), Ghost(lo), Ghost(hi))
        },
    }
}

pub type Found = Option<(Vec<u8>, Vec<u8>)>;

/// `r` is the first entry from `k` on, of those that `has` tells of with keys from `lo` to `hi`.
pub open spec fn first_from(has: spec_fn(Bytes) -> Option<Bytes>, k: Bytes, lo: Bytes, hi: Option<Bytes>, r: Found) -> bool {
    match r {
        None => forall|q: Bytes| within(q, lo, hi) && !lt(q, k) ==> #[trigger] has(q) is None,
        Some((a, v)) => {
            &&& within(a@, lo, hi)
            &&& !lt(a@, k)
            &&& has(a@) == Some(v@)
            &&& forall|q: Bytes| within(q, lo, hi) && !lt(q, k) && lt(q, a@) ==> #[trigger] has(q) is None
        },
    }
}

proof fn leaf_first(es: Pairs, k: Bytes, lo: Bytes, hi: Option<Bytes>, i: int, r: Found)
    requires
        sorted(es),
        forall|j: int| 0 <= j < es.len() ==> within(#[trigger] es[j].0, lo, hi),
        0 <= i <= es.len(),
        forall|j: int| 0 <= j < i ==> lt(#[trigger] es[j].0, k),
        i < es.len() ==> !lt(es[i].0, k),
        match r {
            None => i == es.len(),
            Some((a, v)) => i < es.len() && a@ == es[i].0 && v@ == es[i].1,
        },
    ensures
        first_from(|q: Bytes| look(map_of(es), q), k, lo, hi, r),
{
    map_of_sorted(es);
    let has_ = |q: Bytes| look(map_of(es), q);
    if let Some((a, v)) = r {
        assert(has(es, a@));
        assert(within(es[i].0, lo, hi));
        assert(map_of(es)[es[i].0] == es[i].1);
    }
    assert forall|q: Bytes| within(q, lo, hi) && !lt(q, k) && (r matches Some((a, _)) ==> lt(q, a@)) implies #[trigger] has_(q) is None by {
        if has(es, q) {
            let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == q;
            if j >= i {
                lt_irreflexive(q);
                if j > i {
                    lt_transitive(q, es[i].0, q);
                }
            }
        }
    }
}

fn next_in<P: Pages>(pages: &P, id: u64, k: &[u8], Ghost(h): Ghost<nat>, Ghost(lo): Ghost<Bytes>, Ghost(hi): Ghost<Option<Bytes>>) -> (r: Found)
    requires
        subtree(pages@, id, h, lo, hi),
    ensures
        first_from(|q: Bytes| find(pages@, id, h, q), k@, lo, hi, r),
    decreases h,
{
    let ghost all_of = |q: Bytes| find(pages@, id, h, q);
    proof {
        is_there(pages@, id, h, lo, hi);
    }
    match &*pages.look(id) {
        Node::Leaf(page) => {
            let ghost es = page.pairs();
            proof {
                leaf_has(pages@, id, es, h, lo, hi);
            }
            let i = match page.search(k) {
                Ok(i) => {
                    proof {
                        lt_irreflexive(k@);
                        assert forall|j: int| 0 <= j < i implies lt(#[trigger] es[j].0, k@) by {
                            assert(lt(es[j].0, es[i as int].0));
                        }
                    }
                    i
                },
                Err(i) => {
                    proof {
                        if i < es.len() {
                            assert(lt(k@, es[i as int].0));
                            if lt(es[i as int].0, k@) {
                                lt_transitive(k@, es[i as int].0, k@);
                            }
                            lt_irreflexive(k@);
                        }
                    }
                    i
                },
            };
            let r = if i < page.entries.len() {
                let (a, v) = (page.entries[i].0.clone(), page.entries[i].1.clone());
                proof {
                    assert(a@ =~= es[i as int].0);
                    assert(v@ =~= es[i as int].1);
                }
                Some((a, v))
            } else {
                None
            };
            proof {
                leaf_first(es, k@, lo, hi, i as int, r);
                let in_leaf = |q: Bytes| look(map_of(es), q);
                assert forall|q: Bytes| #[trigger] all_of(q) == in_leaf(q) by {}
                assert forall|q: Bytes| #[trigger] in_leaf(q) == all_of(q) by {}
            }
            r
        },
        Node::Inner(cs) => {
            let ghost all = children(cs@);
            let ghost d = (h - 1) as nat;
            proof {
                inner_has(pages@, id, all, h, lo, hi);
            }
            let from = child_of(cs, k);
            let mut j = from;
            proof {
                assert forall|q: Bytes| within(q, lo, hi) && !lt(q, k@) && route(all, q) < from implies #[trigger] all_of(q) is None by {
                    // q < all[t + 1] <= all[from] <= k
                    route_covers(all, q);
                    let (t, f) = (route(all, q), from as int);
                    if t + 1 < f {
                        lt_transitive(q, all[t + 1].0, all[f].0);
                    }
                    lt_total(all[f].0, k@);
                    if lt(all[f].0, k@) {
                        lt_transitive(q, all[f].0, k@);
                    }
                }
            }
            while j < cs.len()
                invariant
                    all == children(cs@),
                    h > 0,
                    d == h - 1,
                    from <= j <= cs.len(),
                    covers(all, from as int, k@),
                    forest(pages@, all, d, lo, hi),
                    forall|q: Bytes| #[trigger] find(pages@, id, h, q) == find_in(pages@, all, d, q),
                    all_of == (|q: Bytes| find(pages@, id, h, q)),
                    forall|q: Bytes| within(q, lo, hi) && !lt(q, k@) && route(all, q) < j ==> #[trigger] all_of(q) is None,
                decreases cs.len() - j,
            {
                let ghost n = j as int;
                assert(all[n].1 == cs@[n].1);
                let r = next_in(pages, cs[j].1, k, Ghost(d), Ghost(all[n].0), Ghost(end(all, n, hi)));
                proof {
                    let part = |q: Bytes| find(pages@, all[n].1, d, q);
                    end_is(all, n, hi);
                    // What the child has for a key that is in it is what this has.
                    assert forall|q: Bytes| within(q, lo, hi) && route(all, q) == n implies #[trigger] all_of(q) == part(q) && within(q, all[n].0, end(all, n, hi)) by {
                        route_covers(all, q);
                        if n == 0 {
                            assert(all[0].0 == lo);
                        }
                    }
                    if r is Some {
                        let e = r->0;
                        let (a, v) = (e.0@, e.1@);
                        assert(part(a) == Some(v));
                        assert(within(all[n].0, lo, hi));
                        // `a` is in this child, and in the range.
                        assert(covers(all, n, a));
                        covers_once(all, n, a);
                        if lt(a, lo) {
                            le_lt(all[n].0, a, lo);
                        }
                        if n + 1 < all.len() {
                            assert(within(all[n + 1].0, lo, hi));
                            if let Some(top) = hi {
                                lt_transitive(a, all[n + 1].0, top);
                            }
                        }
                        assert(within(a, lo, hi));
                        assert(all_of(a) == Some(v));
                        assert forall|q: Bytes| within(q, lo, hi) && !lt(q, k@) && lt(q, a) implies #[trigger] all_of(q) is None by {
                            route_covers(all, q);
                            let t = route(all, q);
                            if t > n {
                                // a < all[n + 1] <= all[t] <= q
                                assert(lt(a, all[n + 1].0));
                                if n + 1 < t {
                                    lt_transitive(a, all[n + 1].0, all[t].0);
                                }
                                lt_transitive(q, a, all[t].0);
                            } else if t == n {
                                assert(all_of(q) == part(q));
                                assert(part(q) is None);
                            }
                        }
                    } else {
                        assert forall|q: Bytes| within(q, lo, hi) && !lt(q, k@) && route(all, q) < n + 1 implies #[trigger] all_of(q) is None by {
                            if route(all, q) == n {
                                assert(all_of(q) == part(q));
                                assert(part(q) is None);
                            }
                        }
                    }
                }
                if r.is_some() {
                    return r;
                }
                j += 1;
            }
            proof {
                assert forall|q: Bytes| within(q, lo, hi) && !lt(q, k@) implies #[trigger] all_of(q) is None by {
                    route_covers(all, q);
                }
            }
            None
        },
    }
}

pub struct Tree {
    pub root: u64,
    pub height: Ghost<nat>,
}

impl Tree {
    pub open spec fn ok(&self, pages: Shapes) -> bool {
        subtree(pages, self.root, self.height@, Seq::empty(), None)
    }

    /// What it has for each key.
    pub open spec fn has(&self, pages: Shapes, k: Bytes) -> Option<Bytes> {
        find(pages, self.root, self.height@, k)
    }

    /// Another handle of this version, as a snapshot or a branch.
    pub fn same(&self) -> (t: Self)
        ensures
            t == *self,
    {
        Tree { root: self.root, height: self.height }
    }

    pub fn new<P: Pages>(pages: &mut P) -> (t: Self)
        ensures
            grown(old(pages)@, final(pages)@),
            t.ok(final(pages)@),
            forall|k: Bytes| #[trigger] t.has(final(pages)@, k) is None,
    {
        let page = Page::new();
        let ghost es = page.pairs();
        proof {
            map_of_sorted(es);
            assert forall|i: int| 0 <= i < es.len() implies within(#[trigger] es[i].0, Seq::empty(), None) by {
                assert(has(es, es[i].0));
            }
        }
        let root = pages.add(Node::Leaf(page));
        proof {
            leaf_is(pages@, root, es, Seq::empty(), None);
        }
        Tree { root, height: Ghost(0) }
    }

    /// The version after an edit. This one stays as it was, for as long as its pages do.
    pub fn edit<P: Pages>(&self, pages: &mut P, c: Change) -> (t: Self)
        requires
            self.ok(old(pages)@),
        ensures
            grown(old(pages)@, final(pages)@),
            t.ok(final(pages)@),
            forall|q: Bytes| #[trigger] t.has(final(pages)@, q) == one(edit(c), q, self.has(old(pages)@, q)),
            self.ok(final(pages)@),
            forall|q: Bytes| #[trigger] self.has(final(pages)@, q) == self.has(old(pages)@, q),
    {
        let ghost was = pages@;
        let ghost h = self.height@;
        let ghost lo = Seq::<u8>::empty();
        let ghost e = edit(c);
        let split = change(pages, self.root, c, Ghost(h), Ghost(lo), Ghost(None));
        let ghost new = split.forest(lo);
        proof {
            kept(was, pages@, self.root, h, lo, None);
        }
        match split.second {
            None => {
                proof {
                    assert(new[0].1 == split.first);
                    end_is(new, 0, None);
                    assert forall|q: Bytes| #[trigger] find(pages@, split.first, h, q) == find_in(pages@, new, h, q) by {}
                }
                Tree { root: split.first, height: Ghost(h) }
            },
            Some(second) => {
                let mut cs: Vec<Child> = Vec::new();
                cs.push((Vec::new(), split.first));
                cs.push(second);
                let ghost before = pages@;
                proof {
                    assert(children(cs@) =~= new);
                }
                let root = pages.add(Node::Inner(cs));
                proof {
                    kept_forest(before, pages@, new, h, lo, None);
                    inner_is(pages@, root, new, h, lo, None);
                    kept(was, pages@, self.root, h, lo, None);
                    assert forall|q: Bytes| #[trigger] find(pages@, root, h + 1, q) == one(e, q, find(was, self.root, h, q)) by {
                        assert(find(pages@, root, h + 1, q) == find_in(pages@, new, h, q));
                        assert(find_in(pages@, new, h, q) == find_in(before, new, h, q));
                    }
                }
                Tree { root, height: Ghost(h + 1) }
            },
        }
    }

    pub fn get<P: Pages>(&self, pages: &P, k: &[u8]) -> (r: Option<Vec<u8>>)
        requires
            self.ok(pages@),
        ensures
            match r {
                Some(v) => self.has(pages@, k@) == Some(v@),
                None => self.has(pages@, k@) is None,
            },
    {
        let mut id = self.root;
        let ghost mut h = self.height@;
        let ghost mut lo = Seq::<u8>::empty();
        let ghost mut hi: Option<Bytes> = None;
        loop
            invariant
                subtree(pages@, id, h, lo, hi),
                find(pages@, id, h, k@) == self.has(pages@, k@),
            decreases h,
        {
            proof {
                is_there(pages@, id, h, lo, hi);
            }
            match &*pages.look(id) {
                Node::Leaf(page) => {
                    proof {
                        leaf_has(pages@, id, page.pairs(), h, lo, hi);
                    }
                    return match page.get(k) {
                        Some(v) => {
                            let v = v.clone();
                            Some(v)
                        },
                        None => None,
                    };
                },
                Node::Inner(cs) => {
                    proof {
                        inner_has(pages@, id, children(cs@), h, lo, hi);
                    }
                    let i = child_of(cs, k);
                    proof {
                        let all = children(cs@);
                        assert(find(pages@, id, h, k@) == find_in(pages@, all, (h - 1) as nat, k@));
                        covers_once(all, i as int, k@);
                        assert(all[i as int].1 == cs@[i as int].1);
                        lo = all[i as int].0;
                        hi = end(all, i as int, hi);
                        h = (h - 1) as nat;
                    }
                    id = cs[i].1;
                },
            }
        }
    }

    /// Replay a list: every key then has what the last edit of it says, or what it had. By
    /// `replay_is_last`, that is what `replay` makes of the map.
    pub fn replay<P: Pages>(&self, pages: &mut P, cs: Vec<Change>) -> (t: Self)
        requires
            self.ok(old(pages)@),
        ensures
            grown(old(pages)@, final(pages)@),
            t.ok(final(pages)@),
            forall|m: Map<Bytes, Bytes>, q: Bytes|
                (forall|k: Bytes| #[trigger] self.has(old(pages)@, k) == look(m, k)) ==> #[trigger] t.has(final(pages)@, q) == look(#[trigger] replay(m, edits(cs@)), q),
    {
        let ghost was = pages@;
        let ghost all = edits(cs@);
        let ghost before = *self;
        let mut t = Tree { root: self.root, height: self.height };
        proof {
            assert(all.take(0) =~= Seq::empty());
        }
        for c in it: cs
            invariant
                all == edits(cs@),
                grown(was, pages@),
                t.ok(pages@),
                forall|q: Bytes| #[trigger] t.has(pages@, q) == after(before.has(was, q), last_of(all.take(it.index@ as int), q)),
        {
            let ghost i = it.index@ as int;
            let ghost now = pages@;
            proof {
                assert(all.take(i + 1).drop_last() =~= all.take(i));
                assert(all.take(i + 1).last() == edit(c));
            }
            let u = t.edit(pages, c);
            proof {
                assert forall|q: Bytes| #[trigger] u.has(pages@, q) == after(before.has(was, q), last_of(all.take(i + 1), q)) by {
                    assert(t.has(now, q) == after(before.has(was, q), last_of(all.take(i), q)));
                }
            }
            t = u;
        }
        proof {
            assert(all.take(all.len() as int) =~= all);
            assert forall|m: Map<Bytes, Bytes>, q: Bytes|
                (forall|k: Bytes| #[trigger] before.has(was, k) == look(m, k)) implies #[trigger] t.has(pages@, q) == look(#[trigger] replay(m, all), q) by {
                replay_is_last(m, all, q);
                assert(before.has(was, q) == look(m, q));
            }
        }
        t
    }

    /// The first entry whose key is `k` or later.
    pub fn next<P: Pages>(&self, pages: &P, k: &[u8]) -> (r: Found)
        requires
            self.ok(pages@),
        ensures
            first_from(|q: Bytes| self.has(pages@, q), k@, Seq::empty(), None, r),
    {
        let r = next_in(pages, self.root, k, Ghost(self.height@), Ghost(Seq::empty()), Ghost(None));
        proof {
            let a = |q: Bytes| find(pages@, self.root, self.height@, q);
            let b = |q: Bytes| self.has(pages@, q);
            assert forall|q: Bytes| #[trigger] b(q) == a(q) by {}
            assert forall|q: Bytes| #[trigger] a(q) == b(q) by {}
        }
        r
    }
}

} // verus!
