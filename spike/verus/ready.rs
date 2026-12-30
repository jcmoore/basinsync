//! When a node may be marked or promoted, and when a marker's sign may be written: once all that it
//! refers to is. A child that is missing is not ready. As `promotion::promotion_ready` and the updates
//! in `turso::promotion::transact_promotion`.
use crate::page::*;
use crate::replay::*;
use crate::store::*;
use vstd::prelude::*;

verus! {

pub const NODES: u8 = 11;
/// The index of edges by retainer, and then node.
pub const RETAINED: u8 = 19;
pub const ETAG: usize = 2;
pub const PROMOTED: usize = 3;
pub const REVISION: usize = 4;
pub const FREED: usize = 5;
pub const MARKED: usize = 6;
pub const WIDTH: usize = 8;

/// The text in a column of a row.
pub open spec fn text_at(v: Bytes, n: int) -> Option<Bytes> {
    match unpacked(v) {
        Some(cs) => if 0 <= n < cs.len() && cs[n] is Text {
            Some(cs[n]->Text_0)
        } else {
            None
        },
        None => None,
    }
}

pub open spec fn node_key(id: Bytes) -> Bytes {
    seq![NODES] + enc(id)
}

pub open spec fn held_by(owner: Bytes) -> Bytes {
    seq![RETAINED] + enc(owner)
}

pub open spec fn filled(v: Bytes, col: int) -> bool {
    text_at(v, col) matches Some(t) && t.len() > 0
}

/// Whether there is such a node, and its column has a time in it.
pub open spec fn done(s: State, node: Bytes, col: int) -> bool {
    s.dom().contains(node) && filled(s[node], col)
}

/// THE RULE: all that `owner` retains is there and done. `x` is a node's id, as a key has it.
pub open spec fn ready(s: State, owner: Bytes, col: int) -> bool {
    forall|x: Bytes| plain(x) && s.dom().contains(#[trigger] (held_by(owner) + x)) ==> done(s, seq![NODES] + x, col)
}

fn text(c: &Column) -> (r: Option<&Vec<u8>>)
    ensures
        r matches Some(t) ==> c@ == Col::Text(t@),
        r is None ==> !(c@ is Text),
{
    match c {
        Column::Text(t) => Some(t),
        _ => None,
    }
}

/// The column of a row that must have it.
fn is_filled(v: &[u8], col: usize) -> (r: Result<bool, Fault>)
    ensures
        r matches Ok(b) ==> b == filled(v@, col as int),
{
    let cs = unpack(v)?;
    if col >= cs.len() {
        return Err(Fault::Malformed);
    }
    assert(cols(cs@)[col as int] == cs@[col as int]@);
    match text(&cs[col]) {
        Some(t) => Ok(t.len() > 0),
        None => Err(Fault::Malformed),
    }
}

/// How many edges are read at once.
pub const PAGE: usize = 256;

#[verifier::exec_allows_no_decreases_clause]
pub fn is_ready<S: Store>(store: &S, owner: &[u8], col: usize) -> (r: Result<bool, Fault>)
    ensures
        r matches Ok(b) ==> b == ready(store@, owner@, col as int),
{
    let all = key_of(RETAINED, owner);
    let ghost p = all@;
    let ghost s = store@;
    let mut end = copy(all.as_slice());
    end.push(0xff);
    let mut from = copy(all.as_slice());
    assert forall|x: Bytes| plain(x) implies !lt(#[trigger] (p + x), p) by {
        assert((p + x).take(p.len() as int) =~= p);
        assert((p + x).skip(p.len() as int) =~= x);
        under_after(p, p + x);
    }
    loop
        invariant
            s == store@,
            p == all@,
            p == held_by(owner@),
            end@ == p.push(0xff),
            le(p, from@),
            forall|x: Bytes| plain(x) && s.dom().contains(#[trigger] (p + x)) && lt(p + x, from@) ==> done(s, seq![NODES] + x, col as int),
    {
        let edges = store.first(from.as_slice(), end.as_slice(), PAGE)?;
        let ghost es = pairs(edges@);
        let mut i: usize = 0;
        while i < edges.len()
            invariant
                s == store@,
                p == all@,
                p == held_by(owner@),
                end@ == p.push(0xff),
                le(p, from@),
                es == pairs(edges@),
                i <= es.len(),
                firsts(s, from@, end@, PAGE as nat, es),
                forall|j: int| 0 <= j < i ==> done(s, seq![NODES] + (#[trigger] es[j]).0.skip(p.len() as int), col as int),
            decreases edges.len() - i,
        {
            let edge = edges[i].0.as_slice();
            proof {
                assert(edge@ == es[i as int].0);
                le_lt(p, from@, edge@);
                if from@ == edge@ {
                }
                under_is_range(p, edge@);
            }
            // The rest of its key is the node's.
            let mut node: Vec<u8> = Vec::new();
            node.push(NODES);
            node.extend_from_slice(vstd::slice::slice_subrange(edge, all.len(), edge.len()));
            let ghost x = edge@.skip(p.len() as int);
            assert(node@ =~= seq![NODES] + x);
            assert(p + x =~= edge@);
            let done = match store.get(node.as_slice())? {
                Some(row) => is_filled(row.as_slice(), col)?,
                None => false,
            };
            if !done {
                return Ok(false);
            }
            i += 1;
        }
        proof {
            assert forall|x: Bytes| plain(x) && s.dom().contains(#[trigger] (p + x)) && (es.len() < PAGE || le(p + x, es.last().0)) implies done(s, seq![NODES] + x, col as int) by {
                let k = p + x;
                assert(k.take(p.len() as int) =~= p);
                assert(k.skip(p.len() as int) =~= x);
                under_is_range(p, k);
                lt_total(k, from@);
                if !lt(k, from@) {
                    assert(within(k, from@, end@));
                    if !(has(es, k)) {
                        assert(past(es, k));
                        assert(lt(es[es.len() - 1].0, k));
                        lt_asymmetric(es.last().0, k);
                    }
                    let j = choose|j: int| 0 <= j < es.len() && #[trigger] es[j].0 == k;
                }
            }
        }
        if edges.len() < PAGE {
            return Ok(true);
        }
        let ghost was = from@;
        from = copy(edges[edges.len() - 1].0.as_slice());
        proof {
            assert(from@ == es.last().0);
            assert(within(es[es.len() - 1].0, was, end@));
            next_key(from@, p);
            le_lt(p, was, from@);
            le_lt(p, from@, from@.push(0));
            assert forall|k: Bytes| lt(k, #[trigger] from@.push(0)) implies le(k, from@) by {
                next_key(from@, k);
            }
        }
        let ghost last = from@;
        from.push(0);
        assert forall|x: Bytes| plain(x) && s.dom().contains(#[trigger] (p + x)) && lt(p + x, from@) implies done(s, seq![NODES] + x, col as int) by {
            next_key(last, p + x);
        }
    }
}

// Marking and promoting one node.

pub enum Phase {
    Mark,
    /// With the ETag that was seen.
    Promote(Vec<u8>),
}

pub open spec fn column(p: Phase) -> int {
    match p {
        Phase::Mark => MARKED as int,
        Phase::Promote(_) => PROMOTED as int,
    }
}

/// Whether a node's own row allows it.
pub open spec fn allows(cs: Seq<Col>, revision: Bytes, phase: Phase) -> bool {
    &&& cs.len() == WIDTH
    &&& cs[REVISION as int] == Col::Text(revision)
    &&& cs[FREED as int] == Col::Text(Seq::empty())
    &&& cs[column(phase)] == Col::Text(Seq::empty())
    &&& match phase {
        Phase::Mark => cs[ETAG as int] is Text && cs[ETAG as int]->Text_0.len() > 0,
        Phase::Promote(etag) => cs[MARKED as int] is Text && cs[MARKED as int]->Text_0.len() > 0 && cs[ETAG as int] == Col::Text(etag@),
    }
}

pub open spec fn may(s: State, id: Bytes, revision: Bytes, phase: Phase) -> bool {
    let k = node_key(id);
    &&& s.dom().contains(k)
    &&& unpacked(s[k]) matches Some(cs) && allows(cs, revision, phase)
    &&& ready(s, id, column(phase))
}

fn same(c: &Column, t: &[u8]) -> (r: bool)
    ensures
        r == (c@ == Col::Text(t@)),
{
    match text(c) {
        Some(b) => same_bytes(b.as_slice(), t),
        None => false,
    }
}

fn some_text(c: &Column) -> (r: bool)
    ensures
        r == (c@ is Text && c@->Text_0.len() > 0),
{
    match text(c) {
        Some(b) => b.len() > 0,
        None => false,
    }
}

fn is_allowed(cs: &Vec<Column>, revision: &[u8], phase: &Phase) -> (r: bool)
    ensures
        r == allows(cols(cs@), revision@, *phase),
{
    if cs.len() != WIDTH {
        return false;
    }
    let empty: Vec<u8> = Vec::new();
    assert(empty@ =~= Seq::empty());
    let (col, more) = match phase {
        Phase::Mark => (MARKED, some_text(&cs[ETAG])),
        Phase::Promote(etag) => (PROMOTED, some_text(&cs[MARKED]) && same(&cs[ETAG], etag.as_slice())),
    };
    same(&cs[REVISION], revision) && same(&cs[FREED], empty.as_slice()) && same(&cs[col], empty.as_slice()) && more
}

/// The row with the column of this phase filled.
pub open spec fn stamped(v: Bytes, phase: Phase, at: Bytes) -> Bytes {
    packed(unpacked(v)->0.update(column(phase), Col::Text(at)))
}

/// Mark or promote a node, if it may be. Whether it was.
pub fn advance<S: Store>(store: &mut S, id: &[u8], revision: &[u8], phase: Phase, at: &[u8]) -> (r: Result<bool, Fault>)
    ensures
        r matches Ok(b) ==> b == may(old(store)@, id@, revision@, phase),
        r == Ok::<bool, Fault>(true) ==> final(store)@ == old(store)@.insert(
            node_key(id@),
            stamped(old(store)@[node_key(id@)], phase, at@),
        ),
        r != Ok::<bool, Fault>(true) ==> final(store)@ == old(store)@,
{
    let k = key_of(NODES, id);
    let Some(row) = store.get(k.as_slice())? else {
        return Ok(false);
    };
    let mut cs = unpack(row.as_slice())?;
    if !is_allowed(&cs, revision, &phase) {
        return Ok(false);
    }
    let col = match phase {
        Phase::Mark => MARKED,
        Phase::Promote(_) => PROMOTED,
    };
    if !is_ready(store, id, col)? {
        return Ok(false);
    }
    let ghost was = cols(cs@);
    cs.set(col, Column::Text(copy(at)));
    assert(cols(cs@) =~= was.update(col as int, Col::Text(at@)));
    let row = pack(&cs)?;
    let mut changes: Vec<Change> = Vec::new();
    let ghost e = Edit::Put(k@, row@);
    changes.push(Change::Put(k, row));
    proof {
        assert(edits(changes@) =~= seq![e]);
        reveal_with_fuel(replay, 2);
        assert(seq![e].drop_last() =~= Seq::empty());
    }
    store.apply(changes)?;
    Ok(true)
}

/// Every node that is done retains only what is done.
pub open spec fn closed(s: State, col: int) -> bool {
    forall|id: Bytes| done(s, #[trigger] node_key(id), col) ==> ready(s, id, col)
}

/// So the order in which nodes are done keeps this so, for marks and for promotions.
pub proof fn advance_keeps(s: State, id: Bytes, revision: Bytes, phase: Phase, at: Bytes, col: int)
    requires
        may(s, id, revision, phase),
        at.len() > 0,
        col == MARKED || col == PROMOTED,
        closed(s, col),
    ensures
        closed(s.insert(node_key(id), stamped(s[node_key(id)], phase, at)), col),
{
    let k = node_key(id);
    let t = s.insert(k, stamped(s[k], phase, at));
    let cs = unpacked(s[k])->0;
    packed_back(cs.update(column(phase), Col::Text(at)));
    // What was done still is.
    assert(forall|n: Bytes| done(s, n, col) ==> done(t, n, col));
    assert(forall|n: Bytes| n != k ==> done(t, n, col) == done(s, n, col));
    assert(col != column(phase) ==> done(t, k, col) == done(s, k, col));
    assert forall|o: Bytes| ready(s, o, col) implies ready(t, o, col) by {
        assert forall|x: Bytes| plain(x) && t.dom().contains(#[trigger] (held_by(o) + x)) implies done(t, seq![NODES] + x, col) by {
            assert((held_by(o) + x)[0] == RETAINED);
            assert(k[0] == NODES);
            assert(s.dom().contains(held_by(o) + x));
        }
    }
    assert forall|o: Bytes| done(t, #[trigger] node_key(o), col) implies ready(t, o, col) by {
        if node_key(o) == k {
            assert(o == id) by {
                assert(k.skip(1) =~= enc(id) + Seq::empty());
                assert(node_key(o).skip(1) =~= enc(o) + Seq::empty());
                enc_apart(o, Seq::empty(), id, Seq::empty());
            }
            if col != column(phase) {
                assert(done(s, k, col));
            }
        } else {
            assert(done(s, node_key(o), col));
        }
    }
}

/// Each retains the next.
pub open spec fn chain(s: State, owner: Bytes, path: Seq<Bytes>) -> bool
    decreases path.len(),
{
    path.len() == 0 || s.dom().contains(held_by(owner) + enc(path[0])) && chain(s, path[0], path.skip(1))
}

/// So a root that is ready has all below it done, however deep: it is a certificate.
pub proof fn ready_is_whole(s: State, owner: Bytes, path: Seq<Bytes>, col: int)
    requires
        closed(s, col),
        ready(s, owner, col),
        chain(s, owner, path),
    ensures
        forall|i: int| 0 <= i < path.len() ==> done(s, node_key(#[trigger] path[i]), col),
    decreases path.len(),
{
    if path.len() > 0 {
        assert(plain(enc(path[0])));
        assert(done(s, node_key(path[0]), col));
        ready_is_whole(s, path[0], path.skip(1), col);
        assert forall|i: int| 0 <= i < path.len() implies done(s, node_key(#[trigger] path[i]), col) by {
            if i > 0 {
                assert(path[i] == path.skip(1)[i - 1]);
            }
        }
    }
}

} // verus!
