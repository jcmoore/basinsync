//! Replaying edits of an ordered map. All here is specification and proof; none of it runs.
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;

pub ghost enum Edit {
    Put(Bytes, Bytes),
    Delete(Bytes),
}

pub open spec fn key(e: Edit) -> Bytes {
    match e {
        Edit::Put(k, _) => k,
        Edit::Delete(k) => k,
    }
}

pub open spec fn apply(m: Map<Bytes, Bytes>, e: Edit) -> Map<Bytes, Bytes> {
    match e {
        Edit::Put(k, v) => m.insert(k, v),
        Edit::Delete(k) => m.remove(k),
    }
}

pub open spec fn replay(m: Map<Bytes, Bytes>, es: Seq<Edit>) -> Map<Bytes, Bytes>
    decreases es.len(),
{
    if es.len() == 0 {
        m
    } else {
        apply(replay(m, es.drop_last()), es.last())
    }
}

/// Replaying one list and then another is replaying both as one.
pub proof fn replay_add(m: Map<Bytes, Bytes>, a: Seq<Edit>, b: Seq<Edit>)
    ensures
        replay(m, a + b) == replay(replay(m, a), b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        replay_add(m, a, b.drop_last());
    }
}

/// Any prefix, and then the rest, is the whole.
pub proof fn replay_prefix(m: Map<Bytes, Bytes>, es: Seq<Edit>, n: int)
    requires
        0 <= n <= es.len(),
    ensures
        replay(replay(m, es.take(n)), es.skip(n)) == replay(m, es),
{
    replay_add(m, es.take(n), es.skip(n));
    assert(es.take(n) + es.skip(n) =~= es);
}

/// A Timeline: each event has a list of edits.
pub open spec fn replay_events(m: Map<Bytes, Bytes>, events: Seq<Seq<Edit>>) -> Map<Bytes, Bytes>
    decreases events.len(),
{
    if events.len() == 0 {
        m
    } else {
        replay(replay_events(m, events.drop_last()), events.last())
    }
}

/// A backup after any event, and then the events after it, is every event.
pub proof fn replay_from_backup(m: Map<Bytes, Bytes>, events: Seq<Seq<Edit>>, n: int)
    requires
        0 <= n <= events.len(),
    ensures
        replay_events(replay_events(m, events.take(n)), events.skip(n)) == replay_events(m, events),
    decreases events.len() - n,
{
    if n == events.len() {
        assert(events.take(n) =~= events);
        assert(events.skip(n) =~= Seq::empty());
    } else {
        assert(events.drop_last().take(n) =~= events.take(n));
        assert(events.drop_last().skip(n) =~= events.skip(n).drop_last());
        replay_from_backup(m, events.drop_last(), n);
        assert(events.skip(n).last() == events.last());
    }
}

/// What a list does to one key: the last edit of it, if there is one.
pub open spec fn last_of(es: Seq<Edit>, k: Bytes) -> Option<Edit>
    decreases es.len(),
{
    if es.len() == 0 {
        None
    } else if key(es.last()) == k {
        Some(es.last())
    } else {
        last_of(es.drop_last(), k)
    }
}

pub open spec fn after(was: Option<Bytes>, e: Option<Edit>) -> Option<Bytes> {
    match e {
        None => was,
        Some(Edit::Put(_, v)) => Some(v),
        Some(Edit::Delete(_)) => None,
    }
}

pub open spec fn look(m: Map<Bytes, Bytes>, k: Bytes) -> Option<Bytes> {
    if m.dom().contains(k) {
        Some(m[k])
    } else {
        None
    }
}

pub proof fn replay_is_last(m: Map<Bytes, Bytes>, es: Seq<Edit>, k: Bytes)
    ensures
        look(replay(m, es), k) == after(look(m, k), last_of(es, k)),
    decreases es.len(),
{
    if es.len() > 0 {
        replay_is_last(m, es.drop_last(), k);
    }
}

/// Lists that leave every key the same last edit do the same. So a transaction may be written
/// as the last edit of each key, in the order of its keys.
pub proof fn coalesce(m: Map<Bytes, Bytes>, a: Seq<Edit>, b: Seq<Edit>)
    requires
        forall|k: Bytes| last_of(a, k) == last_of(b, k),
    ensures
        replay(m, a) == replay(m, b),
{
    let (x, y) = (replay(m, a), replay(m, b));
    assert forall|k: Bytes| look(x, k) == look(y, k) by {
        replay_is_last(m, a, k);
        replay_is_last(m, b, k);
    }
    assert forall|k: Bytes| x.dom().contains(k) == y.dom().contains(k) by {
        assert(look(x, k) == look(y, k));
    }
    assert forall|k: Bytes| x.dom().contains(k) implies x[k] == y[k] by {
        assert(look(x, k) == look(y, k));
    }
    assert(x =~= y);
}

/// Replaying an event again, right after itself, changes nothing.
pub proof fn idempotent(m: Map<Bytes, Bytes>, es: Seq<Edit>)
    ensures
        replay(replay(m, es), es) == replay(m, es),
{
    let once = replay(m, es);
    let twice = replay(once, es);
    assert forall|k: Bytes| look(once, k) == look(twice, k) by {
        replay_is_last(m, es, k);
        replay_is_last(once, es, k);
    }
    assert forall|k: Bytes| once.dom().contains(k) == twice.dom().contains(k) by {
        assert(look(once, k) == look(twice, k));
    }
    assert forall|k: Bytes| once.dom().contains(k) implies once[k] == twice[k] by {
        assert(look(once, k) == look(twice, k));
    }
    assert(once =~= twice);
}

} // verus!
