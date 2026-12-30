//! Which of a Flow's leases compaction may release. As `heap::releasable`, and the loop over it in
//! `turso::compaction::releasable`.
use crate::page::*;
use crate::replay::*;
use crate::store::*;
use vstd::prelude::*;

verus! {

/// The strengths that a kept event or marker relies on, both ends too.
pub struct Band {
    pub min: Vec<u8>,
    pub max: Vec<u8>,
}

pub open spec fn covers(b: Band, s: Bytes) -> bool {
    le(b.min@, s) && le(s, b.max@)
}

pub open spec fn covered(bands: Seq<Band>, s: Bytes) -> bool {
    exists|i: int| 0 <= i < bands.len() && covers(#[trigger] bands[i], s)
}

/// THE RULE: a lease goes if it is below the floor, and no kept band covers it.
pub open spec fn goes(floor: Bytes, bands: Seq<Band>, s: Bytes) -> bool {
    lt(s, floor) && !covered(bands, s)
}

pub open spec fn digit(d: u8) -> u8 {
    if d < 10 {
        (48 + d) as u8
    } else {
        (87 + d) as u8
    }
}

pub open spec fn hex(s: Bytes) -> Bytes
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        seq![digit((s[0] / 16) as u8), digit((s[0] % 16) as u8)] + hex(s.skip(1))
    }
}

/// What holds the leases of one strength. `flow` is all that comes before the strength.
pub open spec fn window(flow: Bytes, s: Bytes) -> Bytes {
    flow + hex(s)
}

proof fn hex_order(a: Bytes, b: Bytes)
    ensures
        lt(hex(a), hex(b)) == lt(a, b),
    decreases a.len(),
{
    reveal_with_fuel(lt, 3);
    if a.len() > 0 && b.len() > 0 {
        hex_order(a.skip(1), b.skip(1));
        assert(hex(a).skip(1).skip(1) =~= hex(a.skip(1)));
        assert(hex(b).skip(1).skip(1) =~= hex(b.skip(1)));
        assert(hex(a)[0] == digit((a[0] / 16) as u8) && hex(a).skip(1)[0] == digit((a[0] % 16) as u8));
        assert(hex(b)[0] == digit((b[0] / 16) as u8) && hex(b).skip(1)[0] == digit((b[0] % 16) as u8));
    }
}

proof fn window_order(flow: Bytes, a: Bytes, b: Bytes)
    ensures
        lt(window(flow, a), window(flow, b)) == lt(a, b),
        le(window(flow, a), window(flow, b)) == le(a, b),
{
    hex_order(a, b);
    lt_after_same(flow, hex(a), hex(b));
    lt_total(a, b);
    if lt(b, a) {
        hex_order(b, a);
        lt_after_same(flow, hex(b), hex(a));
        lt_irreflexive(window(flow, a));
        lt_asymmetric(b, a);
    }
}

fn window_of(flow: &[u8], s: &[u8]) -> (r: Vec<u8>)
    ensures
        r@ == window(flow@, s@),
{
    let mut out = copy(flow);
    let mut i: usize = 0;
    assert(s@.skip(0) =~= s@);
    while i < s.len()
        invariant
            i <= s.len(),
            out@ + hex(s@.skip(i as int)) == window(flow@, s@),
        decreases s.len() - i,
    {
        let ghost (was, rest) = (out@, s@.skip(i as int));
        assert(rest.skip(1) =~= s@.skip(i + 1));
        let (a, b) = (s[i] / 16, s[i] % 16);
        out.push(if a < 10 { 48 + a } else { 87 + a });
        out.push(if b < 10 { 48 + b } else { 87 + b });
        assert(out@ + hex(rest.skip(1)) =~= was + hex(rest));
        i += 1;
    }
    assert(out@ + hex(s@.skip(i as int)) =~= out@);
    out
}

pub open spec fn by_min(bands: Seq<Band>) -> bool {
    forall|i: int, j: int| 0 <= i < j < bands.len() ==> le((#[trigger] bands[i]).min@, (#[trigger] bands[j]).min@)
}

pub open spec fn valid(bands: Seq<Band>) -> bool {
    forall|i: int| 0 <= i < bands.len() ==> le((#[trigger] bands[i]).min@, bands[i].max@)
}

pub open spec fn same_bands(a: Seq<Band>, b: Seq<Band>) -> bool {
    &&& forall|i: int| 0 <= i < a.len() ==> b.contains(#[trigger] a[i])
    &&& forall|i: int| 0 <= i < b.len() ==> a.contains(#[trigger] b[i])
}

/// There are few.
fn sort(bands: Vec<Band>) -> (r: Vec<Band>)
    ensures
        by_min(r@),
        same_bands(r@, bands@),
{
    let ghost all = bands@;
    let mut out: Vec<Band> = Vec::new();
    let mut left = bands;
    while left.len() > 0
        invariant
            by_min(out@),
            left@.len() <= all.len(),
            left@ == all.take(left@.len() as int),
            same_bands(out@, all.skip(left@.len() as int)),
        decreases left.len(),
    {
        let ghost n = left@.len() as int;
        let ghost was = out@;
        let band = left.pop().unwrap();
        let mut i: usize = 0;
        while i < out.len() && less(out[i].min.as_slice(), band.min.as_slice())
            invariant
                i <= out.len(),
                out@ == was,
                forall|j: int| 0 <= j < i ==> lt((#[trigger] out@[j]).min@, band.min@),
            decreases out.len() - i,
        {
            i += 1;
        }
        out.insert(i, band);
        proof {
            let now = out@;
            let rest = all.skip(n - 1);
            assert(band == all[n - 1]);
            assert(rest =~= seq![band] + all.skip(n));
            assert(now =~= was.insert(i as int, band));
            assert(now[i as int] == band);
            assert forall|a: int, b: int| 0 <= a < b < now.len() implies le((#[trigger] now[a]).min@, (#[trigger] now[b]).min@) by {
                let (p, q) = (if a < i { a } else { a - 1 }, if b < i { b } else { b - 1 });
                if a == i {
                    if i < was.len() {
                        lt_total(was[i as int].min@, band.min@);
                        le_lt(band.min@, was[i as int].min@, was[q].min@);
                    }
                } else if b != i {
                    assert(now[a] == was[p] && now[b] == was[q]);
                }
            }
            assert forall|j: int| 0 <= j < now.len() implies rest.contains(#[trigger] now[j]) by {
                if j == i {
                    assert(rest[0] == band);
                } else {
                    let p = if j < i { j } else { j - 1 };
                    assert(now[j] == was[p]);
                    let q = choose|q: int| 0 <= q < all.skip(n).len() && all.skip(n)[q] == was[p];
                    assert(rest[q + 1] == now[j]);
                }
            }
            assert forall|j: int| 0 <= j < rest.len() implies now.contains(#[trigger] rest[j]) by {
                if j > 0 {
                    assert(rest[j] == all.skip(n)[j - 1]);
                    let q = choose|q: int| 0 <= q < was.len() && was[q] == all.skip(n)[j - 1];
                    assert(now[if q < i { q } else { q + 1 }] == rest[j]);
                }
            }
            assert(left@ =~= all.take(n - 1));
        }
    }
    assert(all.skip(0) =~= all);
    out
}

pub type Range = (Vec<u8>, Vec<u8>);

pub open spec fn in_range(r: Range, w: Bytes) -> bool {
    within(w, r.0@, r.1@)
}

pub open spec fn in_some(rs: Seq<Range>, w: Bytes) -> bool {
    exists|i: int| 0 <= i < rs.len() && in_range(#[trigger] rs[i], w)
}

/// One after another, from `flow` up to `end`.
pub open spec fn in_order(rs: Seq<Range>, flow: Bytes, end: Bytes) -> bool {
    &&& forall|i: int| 0 <= i < rs.len() ==> le(flow, (#[trigger] rs[i]).0@) && le(rs[i].1@, end)
    &&& forall|i: int, j: int| 0 <= i < j < rs.len() ==> le((#[trigger] rs[i]).1@, (#[trigger] rs[j]).0@)
}

/// What one band does: the leases before it go, and it moves the start past itself.
proof fn one_band(f: Bytes, floor_: Bytes, all: Seq<Band>, i: int, was: Seq<Range>, now: Seq<Range>, from: Bytes, to: Bytes, next_: Bytes)
    requires
        0 < i <= all.len(),
        by_min(all),
        valid(all),
        le(f, from),
        in_order(was, f, window(f, floor_)),
        forall|j: int| 0 <= j < was.len() ==> le((#[trigger] was[j]).1@, from),
        forall|s: Bytes| lt(#[trigger] window(f, s), from) ==> in_some(was, window(f, s)) == goes(floor_, all, s),
        forall|j: int, s: Bytes| 0 <= j < i - 1 && covers(#[trigger] all[j], s) ==> lt(#[trigger] window(f, s), from),
        next_ == if lt(window(f, all[i - 1].min@), window(f, floor_)) { window(f, all[i - 1].min@) } else { window(f, floor_) },
        lt(from, next_) ==> now.len() == was.len() + 1 && now == was.push(now.last()) && now.last().0@ == from && now.last().1@ == next_,
        !lt(from, next_) ==> now == was,
        to == if lt(from, window(f, all[i - 1].max@).push(0)) { window(f, all[i - 1].max@).push(0) } else { from },
    ensures
        le(f, to),
        in_order(now, f, window(f, floor_)),
        forall|j: int| 0 <= j < now.len() ==> le((#[trigger] now[j]).1@, to),
        forall|s: Bytes| lt(#[trigger] window(f, s), to) ==> in_some(now, window(f, s)) == goes(floor_, all, s),
        forall|j: int, s: Bytes| 0 <= j < i && covers(#[trigger] all[j], s) ==> lt(#[trigger] window(f, s), to),
{
    let band = all[i - 1];
    let (low_, high, end) = (window(f, band.min@), window(f, band.max@), window(f, floor_));
    let over_ = high.push(0);
    next_key(high, high);
    window_order(f, band.min@, band.max@);
    le_lt(low_, high, over_);
    lt_total(low_, end);
    le_lt(next_, low_, over_);
    lt_total(from, next_);
    lt_total(from, over_);
    le_lt(from, over_, to);
    le_lt(next_, over_, to);
    le_lt(f, from, to);
    if lt(from, next_) {
        assert(now =~= was.push(now[was.len() as int]));
        assert(now[was.len() as int].0@ == from && now[was.len() as int].1@ == next_);
    }
    assert forall|j: int| 0 <= j < now.len() implies le((#[trigger] now[j]).1@, to) by {
        if j < was.len() {
            assert(now[j] == was[j]);
            le_lt(was[j].1@, from, to);
        }
    }
    assert(in_order(now, f, end)) by {
        assert forall|a: int, b: int| 0 <= a < b < now.len() implies le((#[trigger] now[a]).1@, (#[trigger] now[b]).0@) by {
            assert(now[a] == was[a]);
            if b < was.len() {
                assert(now[b] == was[b]);
            }
        }
        assert forall|a: int| 0 <= a < now.len() implies le(f, (#[trigger] now[a]).0@) && le(now[a].1@, end) by {
            if a < was.len() {
                assert(now[a] == was[a]);
            }
        }
    }
    assert forall|j: int, s: Bytes| 0 <= j < i && covers(#[trigger] all[j], s) implies lt(#[trigger] window(f, s), to) by {
        if j < i - 1 {
            le_lt(window(f, s), from, to);
        } else {
            window_order(f, s, band.max@);
            next_key(high, window(f, s));
            le_lt(window(f, s), over_, to);
        }
    }
    assert forall|s: Bytes| lt(#[trigger] window(f, s), to) implies in_some(now, window(f, s)) == goes(floor_, all, s) by {
        let w = window(f, s);
        in_more(was, now, w);
        lt_total(w, from);
        if lt(w, from) {
            if le(from, w) {
                lt_asymmetric(w, from);
            }
        } else {
            assert(!in_some(was, w)) by {
                if in_some(was, w) {
                    let j = choose|j: int| 0 <= j < was.len() && in_range(#[trigger] was[j], w);
                    le_lt(w, was[j].1@, from);
                }
            }
            window_order(f, s, band.min@);
            window_order(f, s, floor_);
            le_lt(w, low_, end);
            le_lt(w, end, low_);
            le_lt(from, w, next_);
            lt_total(s, band.min@);
            if lt(s, band.min@) {
                assert(!covered(all, s)) by {
                    if covered(all, s) {
                        let j = choose|j: int| 0 <= j < all.len() && covers(#[trigger] all[j], s);
                        if j >= i {
                            le_lt(band.min@, all[j].min@, s);
                            lt_asymmetric(s, band.min@);
                        } else if j == i - 1 {
                            lt_asymmetric(s, band.min@);
                        }
                    }
                }
            } else {
                assert(to == over_);
                next_key(high, w);
                window_order(f, s, band.max@);
                assert(covers(all[i - 1], s));
                if lt(w, next_) {
                    le_lt(low_, w, next_);
                    lt_irreflexive(low_);
                    le_lt(low_, w, low_);
                }
            }
        }
    }
}

/// The windows whose leases go, as ranges of retainers.
pub fn releasable(flow: &[u8], floor: &[u8], bands: Vec<Band>) -> (r: Vec<Range>)
    requires
        valid(bands@),
    ensures
        forall|s: Bytes| in_some(r@, #[trigger] window(flow@, s)) == goes(floor@, bands@, s),
        in_order(r@, flow@, window(flow@, floor@)),
{
    let ghost given = bands@;
    let bands = sort(bands);
    let ghost all = bands@;
    let end = window_of(flow, floor);
    let mut start = copy(flow);
    let mut ranges: Vec<Range> = Vec::new();
    let mut i: usize = 0;
    let ghost f = flow@;
    proof {
        assert(valid(all)) by {
            assert forall|j: int| 0 <= j < all.len() implies le((#[trigger] all[j]).min@, all[j].max@) by {
                let q = choose|q: int| 0 <= q < given.len() && given[q] == all[j];
            }
        }
        assert forall|s: Bytes| covered(all, s) == covered(given, s) by {
            if covered(all, s) {
                let j = choose|j: int| 0 <= j < all.len() && covers(#[trigger] all[j], s);
                let q = choose|q: int| 0 <= q < given.len() && given[q] == all[j];
                assert(covers(given[q], s));
            }
            if covered(given, s) {
                let j = choose|j: int| 0 <= j < given.len() && covers(#[trigger] given[j], s);
                let q = choose|q: int| 0 <= q < all.len() && all[q] == given[j];
                assert(covers(all[q], s));
            }
        }
    }
    assert forall|s: Bytes| !lt(#[trigger] window(f, s), f) by {
        let none = Seq::<u8>::empty();
        assert(f + none =~= f);
        lt_after_same(f, hex(s), none);
    }
    while i < bands.len()
        invariant
            f == flow@,
            all == bands@,
            by_min(all),
            valid(all),
            i <= all.len(),
            end@ == window(f, floor@),
            le(f, start@),
            in_order(ranges@, f, end@),
            forall|j: int| 0 <= j < ranges.len() ==> le((#[trigger] ranges@[j]).1@, start@),
            // Below `start` all is decided, and from there on no band before this one matters.
            forall|s: Bytes| lt(#[trigger] window(f, s), start@) ==> in_some(ranges@, window(f, s)) == goes(floor@, all, s),
            forall|j: int, s: Bytes| 0 <= j < i && covers(#[trigger] all[j], s) ==> lt(#[trigger] window(f, s), start@),
        decreases bands.len() - i,
    {
        let ghost (was, from, band) = (ranges@, start@, all[i as int]);
        let low = window_of(flow, bands[i].min.as_slice());
        let ghost low_ = low@;
        let next = if less(low.as_slice(), end.as_slice()) {
            low
        } else {
            copy(end.as_slice())
        };
        let ghost next_ = next@;
        if less(start.as_slice(), next.as_slice()) {
            ranges.push((copy(start.as_slice()), next));
        }
        // The least key after that of its strongest.
        let mut over = window_of(flow, bands[i].max.as_slice());
        let ghost high = over@;
        over.push(0);
        if less(start.as_slice(), over.as_slice()) {
            start = over;
        }
        i += 1;
        proof {
            one_band(f, floor@, all, i as int, was, ranges@, from, start@, next_);
        }
    }
    let ghost (was, from) = (ranges@, start@);
    if less(start.as_slice(), end.as_slice()) {
        ranges.push((start, end));
    }
    proof {
        let (now, end) = (ranges@, window(f, floor@));
        lt_total(from, end);
        if lt(from, end) {
            assert(now =~= was.push(now[was.len() as int]));
            assert(now[was.len() as int].0@ == from && now[was.len() as int].1@ == end);
        }
        assert forall|a: int, b: int| 0 <= a < b < now.len() implies le((#[trigger] now[a]).1@, (#[trigger] now[b]).0@) by {
            assert(now[a] == was[a]);
            if b < was.len() {
                assert(now[b] == was[b]);
            }
        }
        assert forall|a: int| 0 <= a < now.len() implies le(f, (#[trigger] now[a]).0@) && le(now[a].1@, end) by {
            if a < was.len() {
                assert(now[a] == was[a]);
            }
        }
        assert forall|s: Bytes| in_some(now, #[trigger] window(f, s)) == goes(floor@, given, s) by {
            let w = window(f, s);
            in_more(was, now, w);
            window_order(f, s, floor@);
            lt_total(w, from);
            le_lt(from, w, end);
            if lt(w, from) {
                if le(from, w) {
                    lt_asymmetric(w, from);
                }
            } else {
                if in_some(was, w) {
                    let j = choose|j: int| 0 <= j < was.len() && in_range(#[trigger] was[j], w);
                    le_lt(w, was[j].1@, from);
                }
                if covered(all, s) {
                    let j = choose|j: int| 0 <= j < all.len() && covers(#[trigger] all[j], s);
                }
            }
        }
    }
    ranges
}

/// What one range more adds, if there is one.
proof fn in_more(was: Seq<Range>, now: Seq<Range>, w: Bytes)
    requires
        now == was || now.len() == was.len() + 1 && now == was.push(now.last()),
    ensures
        in_some(now, w) == (in_some(was, w) || now != was && in_range(now.last(), w)),
{
    if now != was {
        assert(forall|j: int| 0 <= j < was.len() ==> #[trigger] now[j] == was[j]);
        if in_some(was, w) {
            let j = choose|j: int| 0 <= j < was.len() && in_range(#[trigger] was[j], w);
            assert(in_range(now[j], w));
        }
        assert(now[was.len() as int] == now.last());
    }
}

// The edges in those ranges.

pub const RETAINED: u8 = 19;

/// The key of an edge in the index by retainer. `x` is the node, as a key has it.
pub open spec fn edge(retainer: Bytes, x: Bytes) -> Bytes {
    seq![RETAINED] + enc(retainer) + x
}

pub open spec fn starts(r: Bytes) -> Bytes {
    seq![RETAINED] + enc(r)
}

pub open spec fn in_keys(rs: Seq<Range>, n: int, k: Bytes) -> bool {
    exists|i: int| 0 <= i < n && within(k, starts((#[trigger] rs[i]).0@), starts(rs[i].1@))
}

proof fn starts_order(a: Bytes, x: Bytes, b: Bytes)
    requires
        plain(x),
    ensures
        lt(edge(a, x), starts(b)) == lt(a, b),
        le(starts(b), edge(a, x)) == le(b, a),
{
    let none = Seq::<u8>::empty();
    let t = seq![RETAINED];
    assert(edge(a, x) =~= t + (enc(a) + x));
    assert(starts(b) =~= t + (enc(b) + none));
    lt_after_same(t, enc(a) + x, enc(b) + none);
    lt_after_same(t, enc(b) + none, enc(a) + x);
    lt_irreflexive(a);
    if a == b {
        lt_after_same(enc(a), x, none);
        lt_after_same(enc(a), none, x);
        if x.len() == 0 {
            assert(x =~= none);
        }
    } else {
        enc_order(a, x, b, none);
        enc_order(b, none, a, x);
        if edge(a, x) == starts(b) {
            assert((t + (enc(a) + x)).skip(1) =~= enc(a) + x);
            assert((t + (enc(b) + none)).skip(1) =~= enc(b) + none);
            enc_apart(a, x, b, none);
        }
    }
}

proof fn starts_keep(a: Bytes, b: Bytes)
    requires
        le(a, b),
    ensures
        le(starts(a), starts(b)),
{
    let none = Seq::<u8>::empty();
    assert(edge(a, none) =~= starts(a));
    starts_order(a, none, b);
}

/// Up to `limit` edges of the leases that go, in order.
pub fn releases<S: Store>(store: &S, flow: &[u8], floor: &[u8], bands: Vec<Band>, limit: usize) -> (r: Result<Vec<Entry>, Fault>)
    requires
        valid(bands@),
    ensures
        r matches Ok(found) ==> {
            let es = pairs(found@);
            &&& sorted(es)
            &&& es.len() <= limit
            // Each is an edge of this Flow's leases,
            &&& entries_of(store@, starts(flow@), starts(window(flow@, floor@)), es)
            // of a strength that goes,
            &&& forall|s: Bytes, x: Bytes| plain(x) && has(es, #[trigger] edge(window(flow@, s), x)) ==> goes(floor@, bands@, s)
            // and all of those are here, if there is room.
            &&& es.len() < limit ==> forall|s: Bytes, x: Bytes| plain(x) && goes(floor@, bands@, s) && store@.dom().contains(#[trigger] edge(window(flow@, s), x)) ==> has(es, edge(window(flow@, s), x))
        },
{
    let ghost (given, s) = (bands@, store@);
    let ranges = releasable(flow, floor, bands);
    let ghost rs = ranges@;
    let ghost (lo, hi) = (starts(flow@), starts(window(flow@, floor@)));
    let mut found: Vec<Entry> = Vec::new();
    let mut i: usize = 0;
    while i < ranges.len() && found.len() < limit
        invariant
            s == store@,
            rs == ranges@,
            in_order(rs, flow@, window(flow@, floor@)),
            lo == starts(flow@),
            hi == starts(window(flow@, floor@)),
            i <= rs.len(),
            found.len() <= limit,
            sorted(pairs(found@)),
            entries_of(s, lo, hi, pairs(found@)),
            forall|j: int| 0 <= j < found.len() ==> in_keys(rs, i as int, (#[trigger] pairs(found@)[j]).0),
            found.len() < limit ==> forall|k: Bytes| #[trigger] s.dom().contains(k) && in_keys(rs, i as int, k) ==> has(pairs(found@), k),
        decreases ranges.len() - i,
    {
        let ghost was = pairs(found@);
        let from = key_of(RETAINED, ranges[i].0.as_slice());
        let to = key_of(RETAINED, ranges[i].1.as_slice());
        let mut more = store.first(from.as_slice(), to.as_slice(), limit - found.len())?;
        let ghost new = pairs(more@);
        found.append(&mut more);
        proof {
            let now = pairs(found@);
            let n = i as int;
            assert(now =~= was + new);
            assert(from@ == starts(rs[n].0@) && to@ == starts(rs[n].1@));
            starts_keep(flow@, rs[n].0@);
            starts_keep(rs[n].1@, window(flow@, floor@));
            assert forall|j: int| 0 <= j < now.len() implies {
                &&& within((#[trigger] now[j]).0, lo, hi)
                &&& s.dom().contains(now[j].0)
                &&& s[now[j].0] == now[j].1
                &&& in_keys(rs, n + 1, now[j].0)
            } by {
                if j < was.len() {
                    assert(now[j] == was[j]);
                    let a = choose|a: int| 0 <= a < n && within(was[j].0, starts((#[trigger] rs[a]).0@), starts(rs[a].1@));
                    assert(within(now[j].0, starts(rs[a].0@), starts(rs[a].1@)));
                } else {
                    assert(now[j] == new[j - was.len()]);
                    le_lt(lo, from@, now[j].0);
                    le_lt(now[j].0, to@, hi);
                    assert(within(now[j].0, starts(rs[n].0@), starts(rs[n].1@)));
                }
            }
            assert forall|a: int, b: int| 0 <= a < b < now.len() implies lt(#[trigger] now[a].0, #[trigger] now[b].0) by {
                if b < was.len() {
                    assert(now[a] == was[a] && now[b] == was[b]);
                } else if a >= was.len() {
                    assert(now[a] == new[a - was.len()] && now[b] == new[b - was.len()]);
                } else {
                    assert(now[a] == was[a] && now[b] == new[b - was.len()]);
                    let c = choose|c: int| 0 <= c < n && within(was[a].0, starts((#[trigger] rs[c]).0@), starts(rs[c].1@));
                    starts_keep(rs[c].1@, rs[n].0@);
                    le_lt(now[a].0, starts(rs[c].1@), from@);
                    le_lt(now[a].0, from@, now[b].0);
                }
            }
            if found.len() < limit {
                assert forall|k: Bytes| #[trigger] s.dom().contains(k) && in_keys(rs, n + 1, k) implies has(now, k) by {
                    let a = choose|a: int| 0 <= a < n + 1 && within(k, starts((#[trigger] rs[a]).0@), starts(rs[a].1@));
                    if a < n {
                        assert(in_keys(rs, n, k));
                        let j = choose|j: int| 0 <= j < was.len() && #[trigger] was[j].0 == k;
                        assert(now[j].0 == k);
                    } else {
                        assert(has(new, k));
                        let j = choose|j: int| 0 <= j < new.len() && #[trigger] new[j].0 == k;
                        assert(now[was.len() + j].0 == k);
                    }
                }
            }
        }
        i += 1;
    }
    proof {
        let es = pairs(found@);
        assert forall|t: Bytes, x: Bytes| plain(x) implies in_keys(rs, rs.len() as int, #[trigger] edge(window(flow@, t), x)) == goes(floor@, given, t) by {
            let w = window(flow@, t);
            let k = edge(w, x);
            assert forall|a: int| 0 <= a < rs.len() implies within(k, starts((#[trigger] rs[a]).0@), starts(rs[a].1@)) == in_range(rs[a], w) by {
                starts_order(w, x, rs[a].0@);
                starts_order(w, x, rs[a].1@);
            }
            if in_some(rs, w) {
                let a = choose|a: int| 0 <= a < rs.len() && in_range(#[trigger] rs[a], w);
                assert(within(k, starts(rs[a].0@), starts(rs[a].1@)));
            }
        }
        assert forall|t: Bytes, x: Bytes| plain(x) && has(es, #[trigger] edge(window(flow@, t), x)) implies goes(floor@, given, t) by {
            let k = edge(window(flow@, t), x);
            let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == k;
            let a = choose|a: int| 0 <= a < i && within(k, starts((#[trigger] rs[a]).0@), starts(rs[a].1@));
            assert(in_keys(rs, rs.len() as int, k));
        }
    }
    Ok(found)
}

} // verus!
