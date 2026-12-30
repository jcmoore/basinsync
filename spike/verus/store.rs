//! What a rule may ask of a store, and the bytes that its keys and rows are. A rule that is proven
//! against `Store` is right on anything that does what `Store` says.
use crate::page::*;
use crate::replay::*;
use std::cmp::Ordering;
use vstd::prelude::*;

verus! {

pub type State = Map<Bytes, Bytes>;

/// What went wrong below a rule. A rule never goes on after one.
pub enum Fault {
    Storage(String),
    Malformed,
}

pub open spec fn le(a: Bytes, b: Bytes) -> bool {
    a == b || lt(a, b)
}

pub open spec fn within(k: Bytes, from: Bytes, to: Bytes) -> bool {
    le(from, k) && lt(k, to)
}

/// Each is an entry of the store, in the range.
pub open spec fn entries_of(m: State, from: Bytes, to: Bytes, es: Pairs) -> bool {
    forall|i: int| 0 <= i < es.len() ==> {
        &&& within((#[trigger] es[i]).0, from, to)
        &&& m.dom().contains(es[i].0)
        &&& m[es[i].0] == es[i].1
    }
}

/// The first entries of a range, in order: all of them, or `limit`.
pub open spec fn firsts(m: State, from: Bytes, to: Bytes, limit: nat, es: Pairs) -> bool {
    &&& sorted(es)
    &&& es.len() <= limit
    &&& entries_of(m, from, to, es)
    &&& forall|k: Bytes| #[trigger] m.dom().contains(k) && within(k, from, to) ==> has(es, k) || es.len() == limit && past(es, k)
}

pub open spec fn past(es: Pairs, k: Bytes) -> bool {
    forall|i: int| 0 <= i < es.len() ==> lt((#[trigger] es[i]).0, k)
}

/// The last entries of a range, from its end.
pub open spec fn lasts(m: State, from: Bytes, to: Bytes, limit: nat, es: Pairs) -> bool {
    &&& forall|i: int, j: int| 0 <= i < j < es.len() ==> lt(#[trigger] es[j].0, #[trigger] es[i].0)
    &&& es.len() <= limit
    &&& entries_of(m, from, to, es)
    &&& forall|k: Bytes| #[trigger] m.dom().contains(k) && within(k, from, to) ==> has(es, k) || es.len() == limit && before(es, k)
}

pub open spec fn before(es: Pairs, k: Bytes) -> bool {
    forall|i: int| 0 <= i < es.len() ==> lt(k, (#[trigger] es[i]).0)
}

pub open spec fn seen(v: Option<Vec<u8>>) -> Option<Bytes> {
    match v {
        Some(v) => Some(v@),
        None => None,
    }
}

/// An ordered store of bytes. The first byte of a key is its table.
pub trait Store {
    spec fn view(&self) -> State;

    fn get(&self, k: &[u8]) -> (r: Result<Option<Vec<u8>>, Fault>)
        ensures
            r matches Ok(v) ==> seen(v) == look(self@, k@),
    ;

    fn first(&self, from: &[u8], to: &[u8], limit: usize) -> (r: Result<Vec<Entry>, Fault>)
        ensures
            r matches Ok(es) ==> firsts(self@, from@, to@, limit as nat, pairs(es@)),
    ;

    fn last(&self, from: &[u8], to: &[u8], limit: usize) -> (r: Result<Vec<Entry>, Fault>)
        ensures
            r matches Ok(es) ==> lasts(self@, from@, to@, limit as nat, pairs(es@)),
    ;

    /// Puts and deletes, in order: all of them, or none.
    fn apply(&mut self, changes: Vec<Change>) -> (r: Result<(), Fault>)
        ensures
            r is Ok ==> final(self)@ == replay(old(self)@, edits(changes@)),
            r is Err ==> final(self)@ == old(self)@,
    ;
}

// Order.

pub proof fn lt_total(a: Bytes, b: Bytes)
    ensures
        a == b || lt(a, b) || lt(b, a),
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

pub proof fn lt_asymmetric(a: Bytes, b: Bytes)
    requires
        lt(a, b),
    ensures
        !lt(b, a),
        a != b,
{
    lt_irreflexive(a);
    if lt(b, a) {
        lt_transitive(a, b, a);
    }
}

pub proof fn le_lt(a: Bytes, b: Bytes, c: Bytes)
    ensures
        le(a, b) && lt(b, c) ==> lt(a, c),
        lt(a, b) && le(b, c) ==> lt(a, c),
        le(a, b) && le(b, c) ==> le(a, c),
{
    if lt(a, b) && lt(b, c) {
        lt_transitive(a, b, c);
    }
}

pub proof fn lt_after_same(p: Bytes, x: Bytes, y: Bytes)
    ensures
        lt(p + x, p + y) == lt(x, y),
    decreases p.len(),
{
    if p.len() == 0 {
        assert(p + x =~= x);
        assert(p + y =~= y);
    } else {
        assert((p + x).skip(1) =~= p.skip(1) + x);
        assert((p + y).skip(1) =~= p.skip(1) + y);
        lt_after_same(p.skip(1), x, y);
    }
}

/// A key and a zero byte is the least key after it.
pub proof fn next_key(x: Bytes, y: Bytes)
    ensures
        lt(y, x.push(0)) == le(y, x),
        lt(x, x.push(0)),
    decreases x.len(),
{
    reveal_with_fuel(lt, 2);
    if x.len() == 0 {
        if y.len() > 0 {
            assert(!lt(y, x.push(0)));
        } else {
            assert(y =~= x);
        }
    } else {
        assert(x.push(0).skip(1) =~= x.skip(1).push(0));
        if y.len() > 0 {
            next_key(x.skip(1), y.skip(1));
            if y[0] == x[0] && y.skip(1) == x.skip(1) {
                assert(x =~= seq![x[0]] + x.skip(1));
                assert(y =~= seq![y[0]] + y.skip(1));
            }
        } else {
            next_key(x.skip(1), x.skip(1));
        }
    }
}

// Keys: text, one after another, each of which ends in a zero byte that no other byte of it looks like.

/// The bytes of a text and of what follows it.
pub open spec fn code(a: Bytes, x: Bytes) -> Bytes
    decreases a.len(),
{
    if a.len() == 0 {
        seq![0u8] + x
    } else if a[0] == 0 {
        seq![0u8, 0xffu8] + code(a.skip(1), x)
    } else {
        seq![a[0]] + code(a.skip(1), x)
    }
}

pub open spec fn enc(a: Bytes) -> Bytes {
    seq![3u8] + code(a, Seq::empty())
}

/// What may follow a text in a key: another, or nothing.
pub open spec fn plain(x: Bytes) -> bool {
    x.len() == 0 || x[0] != 0xff
}

pub proof fn code_then(a: Bytes, x: Bytes)
    ensures
        code(a, x) == code(a, Seq::empty()) + x,
    decreases a.len(),
{
    if a.len() > 0 {
        code_then(a.skip(1), x);
    }
    assert(code(a, x) =~= code(a, Seq::empty()) + x);
}

proof fn code_apart(a: Bytes, x: Bytes, b: Bytes, y: Bytes)
    requires
        plain(x),
        plain(y),
        code(a, x) == code(b, y),
    ensures
        a == b,
        x == y,
    decreases a.len(),
{
    let (p, q) = (code(a, x), code(b, y));
    if a.len() == 0 {
        assert(p.skip(1) =~= x);
        if b.len() == 0 {
            assert(q.skip(1) =~= y);
            assert(a =~= b);
        } else if b[0] == 0 {
            assert(q[1] == 0xff);
            assert(x[0] == p[1]);
        } else {
            assert(p[0] == 0 && q[0] == b[0]);
        }
    } else if b.len() == 0 {
        assert(q.skip(1) =~= y);
        if a[0] == 0 {
            assert(p[1] == 0xff);
            assert(y[0] == q[1]);
        } else {
            assert(q[0] == 0 && p[0] == a[0]);
        }
    } else {
        assert(p[0] == a[0] && q[0] == b[0]);
        if a[0] == 0 {
            assert(p.skip(2) =~= code(a.skip(1), x));
            assert(q.skip(2) =~= code(b.skip(1), y));
        } else {
            assert(p.skip(1) =~= code(a.skip(1), x));
            assert(q.skip(1) =~= code(b.skip(1), y));
        }
        code_apart(a.skip(1), x, b.skip(1), y);
        assert(a =~= seq![a[0]] + a.skip(1));
        assert(b =~= seq![b[0]] + b.skip(1));
    }
}

/// One key can be read in one way only.
pub proof fn enc_apart(a: Bytes, x: Bytes, b: Bytes, y: Bytes)
    requires
        plain(x),
        plain(y),
        enc(a) + x == enc(b) + y,
    ensures
        a == b,
        x == y,
{
    code_then(a, x);
    code_then(b, y);
    assert((enc(a) + x).skip(1) =~= code(a, x));
    assert((enc(b) + y).skip(1) =~= code(b, y));
    code_apart(a, x, b, y);
}

proof fn code_order(a: Bytes, x: Bytes, b: Bytes, y: Bytes)
    requires
        plain(x),
        plain(y),
        a != b,
    ensures
        lt(code(a, x), code(b, y)) == lt(a, b),
    decreases a.len(),
{
    reveal_with_fuel(lt, 3);
    let (p, q) = (code(a, x), code(b, y));
    if a.len() == 0 {
        assert(p.skip(1) =~= x);
        if b.len() == 0 {
            assert(a =~= b);
        } else if b[0] == 0 {
            assert(q.skip(1) =~= seq![0xffu8] + code(b.skip(1), y));
        }
    } else if b.len() == 0 {
        assert(q.skip(1) =~= y);
        if a[0] == 0 {
            assert(p.skip(1) =~= seq![0xffu8] + code(a.skip(1), x));
        }
    } else if a[0] == b[0] {
        if a.skip(1) == b.skip(1) {
            assert(a =~= seq![a[0]] + a.skip(1));
            assert(b =~= seq![b[0]] + b.skip(1));
        }
        code_order(a.skip(1), x, b.skip(1), y);
        if a[0] == 0 {
            assert(p.skip(1).skip(1) =~= code(a.skip(1), x));
            assert(q.skip(1).skip(1) =~= code(b.skip(1), y));
        } else {
            assert(p.skip(1) =~= code(a.skip(1), x));
            assert(q.skip(1) =~= code(b.skip(1), y));
        }
    }
}

/// Keys are in the order of their texts.
pub proof fn enc_order(a: Bytes, x: Bytes, b: Bytes, y: Bytes)
    requires
        plain(x),
        plain(y),
        a != b,
    ensures
        lt(enc(a) + x, enc(b) + y) == lt(a, b),
{
    code_then(a, x);
    code_then(b, y);
    code_order(a, x, b, y);
    assert(enc(a) + x =~= seq![3u8] + code(a, x));
    assert(enc(b) + y =~= seq![3u8] + code(b, y));
    lt_after_same(seq![3u8], code(a, x), code(b, y));
}

/// Whether a key starts with `p`, and goes on as a key can.
pub open spec fn under(p: Bytes, k: Bytes) -> bool {
    &&& k.len() >= p.len()
    &&& k.take(p.len() as int) == p
    &&& plain(k.skip(p.len() as int))
}

/// Those are the keys from `p` to `p` and 0xff.
pub proof fn under_is_range(p: Bytes, k: Bytes)
    ensures
        within(k, p, p.push(0xff)) == under(p, k),
    decreases p.len(),
{
    reveal_with_fuel(lt, 2);
    if p.len() == 0 {
        assert(k.take(0) =~= p);
        assert(k.skip(0) =~= k);
        if k.len() == 0 {
            assert(k =~= p);
        }
    } else if k.len() > 0 {
        let (q, l) = (p.skip(1), k.skip(1));
        under_is_range(q, l);
        assert(p.push(0xff).skip(1) =~= q.push(0xff));
        assert(p =~= seq![p[0]] + q);
        assert(k =~= seq![k[0]] + l);
        if p[0] == k[0] {
            if k.len() >= p.len() {
                assert(k.skip(p.len() as int) =~= l.skip(q.len() as int));
                assert(k.take(p.len() as int) =~= seq![k[0]] + l.take(q.len() as int));
                assert(k.take(p.len() as int).skip(1) =~= l.take(q.len() as int));
            }
        } else if k.len() >= p.len() {
            assert(k.take(p.len() as int)[0] == k[0]);
        }
    } else {
        assert(!within(k, p, p.push(0xff)));
    }
}

/// A key under `p` is not before it.
pub proof fn under_after(p: Bytes, k: Bytes)
    requires
        under(p, k),
    ensures
        !lt(k, p),
{
    under_is_range(p, k);
    lt_irreflexive(p);
    if lt(p, k) {
        lt_asymmetric(p, k);
    }
}

pub fn less(a: &[u8], b: &[u8]) -> (r: bool)
    ensures
        r == lt(a@, b@),
{
    proof {
        lt_irreflexive(a@);
        if lt(b@, a@) {
            lt_asymmetric(b@, a@);
        }
    }
    matches!(compare(a, b), Ordering::Less)
}

pub fn same_bytes(a: &[u8], b: &[u8]) -> (r: bool)
    ensures
        r == (a@ == b@),
{
    proof {
        lt_irreflexive(a@);
    }
    matches!(compare(a, b), Ordering::Equal)
}

/// `enc` of `b`, after what is in `out`.
pub fn put_text(out: &mut Vec<u8>, b: &[u8])
    ensures
        final(out)@ == old(out)@ + enc(b@),
{
    let ghost was = out@;
    out.push(3);
    let mut i: usize = 0;
    proof {
        assert(b@.skip(0) =~= b@);
        assert(out@ + code(b@, Seq::empty()) =~= was + enc(b@));
    }
    while i < b.len()
        invariant
            i <= b.len(),
            out@ + code(b@.skip(i as int), Seq::empty()) == was + enc(b@),
        decreases b.len() - i,
    {
        let ghost (now, rest) = (out@, b@.skip(i as int));
        assert(rest.skip(1) =~= b@.skip(i + 1));
        out.push(b[i]);
        if b[i] == 0 {
            out.push(0xff);
        }
        assert(out@ + code(rest.skip(1), Seq::empty()) =~= now + code(rest, Seq::empty()));
        i += 1;
    }
    out.push(0);
    assert(b@.skip(i as int) =~= Seq::empty());
    assert(out@ =~= was + enc(b@));
}

pub fn copy(b: &[u8]) -> (r: Vec<u8>)
    ensures
        r@ == b@,
{
    let mut r: Vec<u8> = Vec::with_capacity(b.len());
    r.extend_from_slice(b);
    assert(r@ =~= b@);
    r
}

/// The key of a table's row whose key is one text, or the start of those that start with it.
pub fn key_of(table: u8, text: &[u8]) -> (k: Vec<u8>)
    ensures
        k@ == seq![table] + enc(text@),
{
    let mut k: Vec<u8> = Vec::new();
    k.push(table);
    put_text(&mut k, text);
    assert(k@ =~= seq![table] + enc(text@));
    k
}

// Rows: the columns that a key lacks, each a varint whose low two bits are its type, and bytes.

pub enum Column {
    Null,
    Int(u64),
    Text(Vec<u8>),
    Blob(Vec<u8>),
}

pub ghost enum Col {
    Null,
    Int(nat),
    Text(Bytes),
    Blob(Bytes),
}

impl Column {
    pub open spec fn view(&self) -> Col {
        match self {
            Column::Null => Col::Null,
            Column::Int(n) => Col::Int(*n as nat),
            Column::Text(b) => Col::Text(b@),
            Column::Blob(b) => Col::Blob(b@),
        }
    }
}

pub open spec fn cols(cs: Seq<Column>) -> Seq<Col> {
    Seq::new(cs.len(), |i: int| cs[i]@)
}

pub open spec fn varint(n: nat) -> Bytes
    decreases n,
{
    if n < 128 {
        seq![n as u8]
    } else {
        seq![(n % 128 + 128) as u8] + varint(n / 128)
    }
}

/// A number, and what follows it.
pub open spec fn unvarint(b: Bytes) -> Option<(nat, Bytes)>
    decreases b.len(),
{
    if b.len() == 0 {
        None
    } else if b[0] < 128 {
        Some((b[0] as nat, b.skip(1)))
    } else {
        match unvarint(b.skip(1)) {
            Some((n, rest)) => Some(((n * 128 + b[0] - 128) as nat, rest)),
            None => None,
        }
    }
}

proof fn varint_back(n: nat, x: Bytes)
    ensures
        unvarint(varint(n) + x) == Some((n, x)),
    decreases n,
{
    let b = varint(n) + x;
    if n < 128 {
        assert(b.skip(1) =~= x);
    } else {
        varint_back(n / 128, x);
        assert(b.skip(1) =~= varint(n / 128) + x);
    }
}

pub open spec fn head(c: Col) -> nat {
    match c {
        Col::Null => 0,
        Col::Int(n) => n * 4 + 1,
        Col::Text(b) => b.len() * 4 + 2,
        Col::Blob(b) => b.len() * 4 + 3,
    }
}

pub open spec fn body(c: Col) -> Bytes {
    match c {
        Col::Text(b) => b,
        Col::Blob(b) => b,
        _ => Seq::empty(),
    }
}

pub open spec fn packed(cs: Seq<Col>) -> Bytes
    decreases cs.len(),
{
    if cs.len() == 0 {
        Seq::empty()
    } else {
        varint(head(cs[0])) + (body(cs[0]) + packed(cs.skip(1)))
    }
}

/// A column, and what follows it.
pub open spec fn uncol(b: Bytes) -> Option<(Col, Bytes)> {
    match unvarint(b) {
        None => None,
        Some((h, rest)) => {
            let n = (h / 4) as int;
            if h % 4 == 0 {
                Some((Col::Null, rest))
            } else if h % 4 == 1 {
                Some((Col::Int(h / 4), rest))
            } else if n > rest.len() {
                None
            } else if h % 4 == 2 {
                Some((Col::Text(rest.take(n)), rest.skip(n)))
            } else {
                Some((Col::Blob(rest.take(n)), rest.skip(n)))
            }
        },
    }
}

/// The columns of a row, if it is one.
pub open spec fn unpacked(b: Bytes) -> Option<Seq<Col>>
    decreases b.len(),
{
    if b.len() == 0 {
        Some(Seq::empty())
    } else {
        match uncol(b) {
            Some((c, rest)) => if rest.len() < b.len() {
                match unpacked(rest) {
                    Some(cs) => Some(seq![c] + cs),
                    None => None,
                }
            } else {
                None
            },
            None => None,
        }
    }
}

/// What is read of a row is what was written.
pub proof fn packed_back(cs: Seq<Col>)
    ensures
        unpacked(packed(cs)) == Some(cs),
    decreases cs.len(),
{
    if cs.len() == 0 {
        assert(cs =~= Seq::empty());
    } else {
        let (c, rest) = (cs[0], packed(cs.skip(1)));
        packed_back(cs.skip(1));
        varint_back(head(c), body(c) + rest);
        assert((body(c) + rest).skip(body(c).len() as int) =~= rest);
        assert((body(c) + rest).take(body(c).len() as int) =~= body(c));
        assert(Seq::<u8>::empty() + rest =~= rest);
        assert(varint(head(c)).len() > 0);
        assert(seq![c] + cs.skip(1) =~= cs);
    }
}

fn read_varint(b: &[u8], at: usize, most: u8) -> (r: Option<(u64, usize)>)
    requires
        at <= b.len(),
    ensures
        r matches Some((n, to)) ==> at < to <= b.len() && unvarint(b@.skip(at as int)) == Some((n as nat, b@.skip(to as int))),
    decreases most,
{
    if at == b.len() || most == 0 {
        return None;
    }
    assert(b@.skip(at as int).skip(1) =~= b@.skip(at + 1));
    if b[at] < 128 {
        return Some((b[at] as u64, at + 1));
    }
    match read_varint(b, at + 1, most - 1) {
        Some((n, to)) if n < 0x1_0000_0000_0000 => Some((n * 128 + (b[at] - 128) as u64, to)),
        _ => None,
    }
}

fn put_varint(out: &mut Vec<u8>, n: u64)
    ensures
        final(out)@ == old(out)@ + varint(n as nat),
    decreases n,
{
    let ghost was = out@;
    if n < 128 {
        out.push(n as u8);
        assert(out@ =~= was + varint(n as nat));
    } else {
        out.push((n % 128 + 128) as u8);
        put_varint(out, n / 128);
        assert(out@ =~= was + varint(n as nat));
    }
}

pub fn unpack(b: &[u8]) -> (r: Result<Vec<Column>, Fault>)
    ensures
        r matches Ok(cs) ==> unpacked(b@) == Some(cols(cs@)),
{
    let mut cs: Vec<Column> = Vec::new();
    let mut at: usize = 0;
    proof {
        assert(b@.skip(0) =~= b@);
        assert(cols(cs@) =~= Seq::empty());
        if unpacked(b@) is Some {
            assert(Seq::<Col>::empty() + unpacked(b@)->0 =~= unpacked(b@)->0);
        }
    }
    while at < b.len()
        invariant
            at <= b.len(),
            unpacked(b@) == match unpacked(b@.skip(at as int)) {
                Some(rest) => Some(cols(cs@) + rest),
                None => None,
            },
        decreases b.len() - at,
    {
        let ghost (was, now) = (cols(cs@), b@.skip(at as int));
        let (h, next) = match read_varint(b, at, 10) {
            Some(r) => r,
            None => return Err(Fault::Malformed),
        };
        let kind = h % 4;
        let c;
        let mut to = next;
        if kind == 0 {
            c = Column::Null;
        } else if kind == 1 {
            c = Column::Int(h / 4);
        } else {
            let n = h / 4;
            if n > (b.len() - next) as u64 {
                return Err(Fault::Malformed);
            }
            to = next + n as usize;
            let part = copy(vstd::slice::slice_subrange(b, next, to));
            assert(part@ =~= b@.skip(next as int).take(n as int));
            assert(b@.skip(to as int) =~= b@.skip(next as int).skip(n as int));
            c = if kind == 2 { Column::Text(part) } else { Column::Blob(part) };
        }
        assert(uncol(now) == Some((c@, b@.skip(to as int))));
        cs.push(c);
        proof {
            assert(cols(cs@) =~= was.push(c@));
            if unpacked(b@.skip(to as int)) is Some {
                let rest = unpacked(b@.skip(to as int))->0;
                assert(was + (seq![c@] + rest) =~= cols(cs@) + rest);
            }
        }
        at = to;
    }
    assert(b@.skip(at as int) =~= Seq::empty());
    assert(cols(cs@) + Seq::<Col>::empty() =~= cols(cs@));
    Ok(cs)
}

/// Whether lengths and numbers are such that two bits more fit.
pub open spec fn small(cs: Seq<Col>) -> bool {
    forall|i: int| 0 <= i < cs.len() ==> head(#[trigger] cs[i]) <= u64::MAX
}

pub fn pack(cs: &Vec<Column>) -> (r: Result<Vec<u8>, Fault>)
    ensures
        r matches Ok(b) ==> b@ == packed(cols(cs@)),
{
    let mut out: Vec<u8> = Vec::new();
    let mut i: usize = 0;
    let ghost all = cols(cs@);
    proof {
        assert(all.skip(0) =~= all);
        assert(out@ + packed(all) =~= packed(all));
    }
    while i < cs.len()
        invariant
            i <= cs.len(),
            all == cols(cs@),
            out@ + packed(all.skip(i as int)) == packed(all),
        decreases cs.len() - i,
    {
        let ghost (was, rest) = (out@, all.skip(i as int));
        let most = 0x3fff_ffff_ffff_ffffu64;
        assert(rest.skip(1) =~= all.skip(i + 1));
        assert(rest[0] == cs@[i as int]@);
        match &cs[i] {
            Column::Null => put_varint(&mut out, 0),
            Column::Int(n) => {
                if *n > most {
                    return Err(Fault::Malformed);
                }
                put_varint(&mut out, *n * 4 + 1);
            },
            Column::Text(b) => {
                if b.len() as u64 > most {
                    return Err(Fault::Malformed);
                }
                put_varint(&mut out, b.len() as u64 * 4 + 2);
                out.extend_from_slice(b.as_slice());
            },
            Column::Blob(b) => {
                if b.len() as u64 > most {
                    return Err(Fault::Malformed);
                }
                put_varint(&mut out, b.len() as u64 * 4 + 3);
                out.extend_from_slice(b.as_slice());
            },
        }
        proof {
            let c = rest[0];
            assert(out@ =~= was + (varint(head(c)) + body(c)));
            assert(out@ + packed(rest.skip(1)) =~= was + packed(rest));
        }
        i += 1;
    }
    assert(all.skip(i as int) =~= Seq::empty());
    assert(out@ + Seq::<u8>::empty() =~= out@);
    Ok(out)
}

} // verus!
