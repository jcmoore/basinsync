//! Changing API keys and grants. As `Directory::accepts` and `store` in `src/auth.rs`.
use crate::page::*;
use crate::ready::*;
use crate::replay::*;
use crate::store::*;
use vstd::prelude::*;

verus! {

pub const KEYS: u8 = 61;
pub const VERIFIERS: u8 = 62;
pub const GRANTS: u8 = 63;
pub const BY_USER: u8 = 64;

pub struct Grant {
    pub object: Vec<u8>,
    pub relation: Vec<u8>,
    pub user: Vec<u8>,
}

pub ghost struct Granted {
    pub object: Bytes,
    pub relation: Bytes,
    pub user: Bytes,
}

impl Grant {
    pub open spec fn view(&self) -> Granted {
        Granted { object: self.object@, relation: self.relation@, user: self.user@ }
    }
}

/// A key's id, and its row or that it is deleted. A row's columns are its verifier and four others.
pub struct KeyChange {
    pub id: Vec<u8>,
    pub row: Option<Vec<Column>>,
}

/// `deletes`, then `keys`, then `writes`.
pub struct Request {
    pub keys: Vec<KeyChange>,
    pub deletes: Vec<Grant>,
    pub writes: Vec<Grant>,
}

pub open spec fn grants(gs: Seq<Grant>) -> Seq<Granted> {
    Seq::new(gs.len(), |i: int| gs[i]@)
}

pub open spec fn ids(ks: Seq<KeyChange>) -> Seq<Bytes> {
    Seq::new(ks.len(), |i: int| ks[i].id@)
}

pub open spec fn rows(ks: Seq<KeyChange>) -> Seq<Option<Seq<Col>>> {
    Seq::new(ks.len(), |i: int| match ks[i].row {
        Some(cs) => Some(cols(cs@)),
        None => None,
    })
}

// Where each is.

#[verifier::opaque]
pub open spec fn key_row(id: Bytes) -> Bytes {
    seq![KEYS] + enc(id)
}

#[verifier::opaque]
pub open spec fn verifier_key(v: Bytes, id: Bytes) -> Bytes {
    seq![VERIFIERS] + enc(v) + enc(id)
}

#[verifier::opaque]
pub open spec fn grant_key(g: Granted) -> Bytes {
    seq![GRANTS] + enc(g.object) + enc(g.relation) + enc(g.user)
}

#[verifier::opaque]
pub open spec fn user_key(g: Granted) -> Bytes {
    seq![BY_USER] + enc(g.user) + enc(g.object) + enc(g.relation)
}

pub open spec fn in_table(k: Bytes, t: u8) -> bool {
    k.len() > 0 && k[0] == t
}

/// Each is in its own table, and no two are in one place.
proof fn places()
    ensures
        forall|a: Bytes| in_table(#[trigger] key_row(a), KEYS),
        forall|v: Bytes, a: Bytes| in_table(#[trigger] verifier_key(v, a), VERIFIERS),
        forall|g: Granted| in_table(#[trigger] grant_key(g), GRANTS),
        forall|g: Granted| in_table(#[trigger] user_key(g), BY_USER),
        forall|a: Bytes, b: Bytes| #[trigger] key_row(a) == #[trigger] key_row(b) ==> a == b,
        forall|v: Bytes, a: Bytes, w: Bytes, b: Bytes| #[trigger] verifier_key(v, a) == #[trigger] verifier_key(w, b) ==> v == w && a == b,
        forall|g: Granted, h: Granted| #[trigger] grant_key(g) == #[trigger] grant_key(h) ==> g == h,
        forall|g: Granted, h: Granted| #[trigger] user_key(g) == #[trigger] user_key(h) ==> g == h,
{
    reveal(key_row);
    reveal(verifier_key);
    reveal(grant_key);
    reveal(user_key);
    let none = Seq::<u8>::empty();
    assert forall|a: Bytes, b: Bytes| #[trigger] key_row(a) == #[trigger] key_row(b) implies a == b by {
        assert(key_row(a).skip(1) =~= enc(a) + none);
        assert(key_row(b).skip(1) =~= enc(b) + none);
        enc_apart(a, none, b, none);
    }
    assert forall|v: Bytes, a: Bytes, w: Bytes, b: Bytes| #[trigger] verifier_key(v, a) == #[trigger] verifier_key(w, b) implies v == w && a == b by {
        assert(verifier_key(v, a).skip(1) =~= enc(v) + enc(a));
        assert(verifier_key(w, b).skip(1) =~= enc(w) + enc(b));
        enc_apart(v, enc(a), w, enc(b));
        assert(enc(a) + none =~= enc(a) && enc(b) + none =~= enc(b));
        enc_apart(a, none, b, none);
    }
    assert forall|g: Granted, h: Granted| #[trigger] grant_key(g) == #[trigger] grant_key(h) implies g == h by {
        assert(grant_key(g).skip(1) =~= enc(g.object) + (enc(g.relation) + enc(g.user)));
        assert(grant_key(h).skip(1) =~= enc(h.object) + (enc(h.relation) + enc(h.user)));
        three_apart(g.object, g.relation, g.user, h.object, h.relation, h.user);
    }
    assert forall|g: Granted, h: Granted| #[trigger] user_key(g) == #[trigger] user_key(h) implies g == h by {
        assert(user_key(g).skip(1) =~= enc(g.user) + (enc(g.object) + enc(g.relation)));
        assert(user_key(h).skip(1) =~= enc(h.user) + (enc(h.object) + enc(h.relation)));
        three_apart(g.user, g.object, g.relation, h.user, h.object, h.relation);
    }
}

proof fn three_apart(a: Bytes, b: Bytes, c: Bytes, x: Bytes, y: Bytes, z: Bytes)
    requires
        enc(a) + (enc(b) + enc(c)) == enc(x) + (enc(y) + enc(z)),
    ensures
        a == x,
        b == y,
        c == z,
{
    let none = Seq::<u8>::empty();
    enc_apart(a, enc(b) + enc(c), x, enc(y) + enc(z));
    enc_apart(b, enc(c), y, enc(z));
    assert(enc(c) + none =~= enc(c) && enc(z) + none =~= enc(z));
    enc_apart(c, none, z, none);
}

// What must always be so.

pub open spec fn is_key(s: State, id: Bytes) -> bool {
    s.dom().contains(key_row(id))
}

pub open spec fn verifier(s: State, id: Bytes) -> Bytes {
    text_at(s[key_row(id)], 0)->0
}

/// The index of verifiers has an entry for each key, and nothing else.
pub open spec fn keys_exact(s: State) -> bool {
    &&& forall|id: Bytes| #[trigger] is_key(s, id) ==> text_at(s[key_row(id)], 0) is Some && s.dom().contains(verifier_key(verifier(s, id), id))
    &&& forall|k: Bytes| #[trigger] s.dom().contains(k) && in_table(k, VERIFIERS) ==> has_verifier(s, k)
}

pub open spec fn has_verifier(s: State, k: Bytes) -> bool {
    exists|id: Bytes| #[trigger] is_key(s, id) && k == verifier_key(verifier(s, id), id)
}

pub open spec fn granted(s: State, g: Granted) -> bool {
    s.dom().contains(grant_key(g))
}

/// The index of grants by user has an entry for each grant, and nothing else.
pub open spec fn grants_exact(s: State) -> bool {
    &&& forall|g: Granted| #[trigger] granted(s, g) ==> s.dom().contains(user_key(g))
    &&& forall|k: Bytes| #[trigger] s.dom().contains(k) && in_table(k, BY_USER) ==> has_grant(s, k)
}

pub open spec fn has_grant(s: State, k: Bytes) -> bool {
    exists|g: Granted| #[trigger] granted(s, g) && k == user_key(g)
}

pub open spec fn unique(s: State) -> bool {
    forall|a: Bytes, b: Bytes| #[trigger] is_key(s, a) && #[trigger] is_key(s, b) && verifier(s, a) == verifier(s, b) ==> a == b
}

/// `key:`
pub open spec fn user_of(id: Bytes) -> Bytes {
    seq![107u8, 101u8, 121u8, 58u8] + id
}

/// Every grant is to a key that is there.
pub open spec fn owned(s: State) -> bool {
    forall|g: Granted| #[trigger] granted(s, g) ==> exists|id: Bytes| #[trigger] is_key(s, id) && g.user == user_of(id)
}

pub open spec fn well(s: State) -> bool {
    keys_exact(s) && grants_exact(s) && unique(s) && owned(s)
}

/// So it can be, and it starts so.
pub proof fn empty_is_well()
    ensures
        well(Map::<Bytes, Bytes>::empty()),
{
}

// Which requests are accepted, and what they do.

pub open spec fn increasing(ids: Seq<Bytes>) -> bool {
    forall|i: int, j: int| 0 <= i < j < ids.len() ==> lt(#[trigger] ids[i], #[trigger] ids[j])
}

pub open spec fn can_go(s: State, id: Bytes, deletes: Seq<Granted>) -> bool {
    is_key(s, id) && forall|g: Granted| #[trigger] granted(s, g) && g.user == user_of(id) ==> deletes.contains(g)
}

/// Nobody else has the verifier, or whoever does is changed too.
pub open spec fn can_be(s: State, cs: Seq<Col>, named: Seq<Bytes>) -> bool {
    &&& cs.len() == 5
    &&& cs[0] is Text
    &&& forall|id: Bytes| #[trigger] is_key(s, id) && verifier(s, id) == cs[0]->Text_0 ==> named.contains(id)
}

pub open spec fn key_ok(s: State, ks: Seq<KeyChange>, deletes: Seq<Granted>, i: int) -> bool {
    match rows(ks)[i] {
        None => can_go(s, ids(ks)[i], deletes),
        Some(cs) => can_be(s, cs, ids(ks)),
    }
}

pub open spec fn new_verifier(ks: Seq<KeyChange>, i: int) -> Option<Col> {
    match rows(ks)[i] {
        Some(cs) => Some(cs[0]),
        None => None,
    }
}

pub open spec fn new_unique(ks: Seq<KeyChange>, n: int) -> bool {
    forall|i: int, j: int| 0 <= i < j < n && #[trigger] new_verifier(ks, i) is Some ==> new_verifier(ks, i) != #[trigger] new_verifier(ks, j)
}

/// Whether a key is there once the keys are changed.
pub open spec fn is_key_after(s: State, ks: Seq<KeyChange>, id: Bytes) -> bool {
    (is_key(s, id) && !ids(ks).contains(id)) || is_new(ks, id, ks.len() as int)
}

pub open spec fn is_new(ks: Seq<KeyChange>, id: Bytes, n: int) -> bool {
    exists|i: int| 0 <= i < n && #[trigger] ids(ks)[i] == id && rows(ks)[i] is Some
}

pub open spec fn write_ok(s: State, r: Request, g: Granted) -> bool {
    &&& exists|id: Bytes| #[trigger] is_key_after(s, r.keys@, id) && g.user == user_of(id)
    &&& granted(s, g) ==> grants(r.deletes@).contains(g)
}

/// THE RULE: what is refused is just what this is not.
pub open spec fn acceptable(s: State, r: Request) -> bool {
    let (deletes, writes) = (grants(r.deletes@), grants(r.writes@));
    &&& deletes.no_duplicates()
    &&& forall|i: int| 0 <= i < deletes.len() ==> granted(s, #[trigger] deletes[i])
    &&& increasing(ids(r.keys@))
    &&& forall|i: int| 0 <= i < r.keys.len() ==> #[trigger] key_ok(s, r.keys@, deletes, i)
    &&& new_unique(r.keys@, r.keys.len() as int)
    &&& writes.no_duplicates()
    &&& forall|i: int| 0 <= i < writes.len() ==> write_ok(s, r, #[trigger] writes[i])
}

pub open spec fn grants_after(s: State, t: State, deletes: Seq<Granted>, writes: Seq<Granted>) -> bool {
    forall|g: Granted| #[trigger] granted(t, g) <==> granted(s, g) && !deletes.contains(g) || writes.contains(g)
}

/// The keys of `t` are those of `s` without all that are named, and with the first `n` new ones.
pub open spec fn keys_after(s: State, t: State, ks: Seq<KeyChange>, n: int) -> bool {
    &&& forall|id: Bytes| #[trigger] is_key(t, id) <==> (is_key(s, id) && !ids(ks).contains(id)) || is_new(ks, id, n)
    &&& forall|id: Bytes| #[trigger] is_key(t, id) && !ids(ks).contains(id) ==> t[key_row(id)] == s[key_row(id)]
    &&& forall|i: int| 0 <= i < n && rows(ks)[i] is Some ==> t[key_row(#[trigger] ids(ks)[i])] == packed(rows(ks)[i]->0)
}

pub open spec fn else_same(s: State, t: State, a: u8, b: u8) -> bool {
    forall|k: Bytes| !in_table(k, a) && !in_table(k, b) ==> #[trigger] look(t, k) == look(s, k)
}

/// What a request does, and nothing else.
pub open spec fn done_to(s: State, t: State, r: Request) -> bool {
    &&& grants_after(s, t, grants(r.deletes@), grants(r.writes@))
    &&& keys_after(s, t, r.keys@, r.keys.len() as int)
    &&& forall|k: Bytes| !in_table(k, KEYS) && !in_table(k, VERIFIERS) && !in_table(k, GRANTS) && !in_table(k, BY_USER) ==> #[trigger] look(t, k) == look(s, k)
}

// Each step keeps the indexes exact.

proof fn drop_grant(s: State, g: Granted)
    requires
        grants_exact(s),
    ensures
        grants_exact(s.remove(grant_key(g)).remove(user_key(g))),
        forall|h: Granted| #[trigger] granted(s.remove(grant_key(g)).remove(user_key(g)), h) <==> granted(s, h) && h != g,
{
    places();
    let t = s.remove(grant_key(g)).remove(user_key(g));
    assert(forall|h: Granted| #[trigger] granted(t, h) <==> granted(s, h) && h != g);
    assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, BY_USER) implies has_grant(t, k) by {
        assert(s.dom().contains(k));
        let h = choose|h: Granted| #[trigger] granted(s, h) && k == user_key(h);
        assert(granted(t, h));
    }
    assert forall|h: Granted| #[trigger] granted(t, h) implies t.dom().contains(user_key(h)) by {
        assert(granted(s, h));
    }
}

proof fn add_grant(s: State, g: Granted, v: Bytes)
    requires
        grants_exact(s),
    ensures
        grants_exact(s.insert(grant_key(g), v).insert(user_key(g), v)),
        forall|h: Granted| #[trigger] granted(s.insert(grant_key(g), v).insert(user_key(g), v), h) <==> granted(s, h) || h == g,
{
    places();
    let t = s.insert(grant_key(g), v).insert(user_key(g), v);
    assert(forall|h: Granted| #[trigger] granted(t, h) <==> granted(s, h) || h == g);
    assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, BY_USER) implies has_grant(t, k) by {
        if k == user_key(g) {
            assert(granted(t, g));
        } else {
            assert(s.dom().contains(k));
            let h = choose|h: Granted| #[trigger] granted(s, h) && k == user_key(h);
            assert(granted(t, h));
        }
    }
    assert forall|h: Granted| #[trigger] granted(t, h) implies t.dom().contains(user_key(h)) by {
        if h != g {
            assert(granted(s, h));
        }
    }
}

proof fn drop_key(s: State, id: Bytes)
    requires
        keys_exact(s),
        is_key(s, id),
    ensures
        keys_exact(s.remove(key_row(id)).remove(verifier_key(verifier(s, id), id))),
        forall|o: Bytes| #[trigger] is_key(s.remove(key_row(id)).remove(verifier_key(verifier(s, id), id)), o) <==> is_key(s, o) && o != id,
        forall|o: Bytes| o != id ==> #[trigger] s.remove(key_row(id)).remove(verifier_key(verifier(s, id), id))[key_row(o)] == s[key_row(o)],
{
    places();
    let t = s.remove(key_row(id)).remove(verifier_key(verifier(s, id), id));
    assert(forall|o: Bytes| #[trigger] is_key(t, o) <==> is_key(s, o) && o != id);
    assert(forall|o: Bytes| o != id ==> #[trigger] t[key_row(o)] == s[key_row(o)]);
    assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, VERIFIERS) implies has_verifier(t, k) by {
        assert(s.dom().contains(k));
        let o = choose|o: Bytes| #[trigger] is_key(s, o) && k == verifier_key(verifier(s, o), o);
        assert(o != id);
        assert(is_key(t, o) && verifier(t, o) == verifier(s, o));
    }
    assert forall|o: Bytes| #[trigger] is_key(t, o) implies text_at(t[key_row(o)], 0) is Some && t.dom().contains(verifier_key(verifier(t, o), o)) by {
        assert(is_key(s, o));
        assert(verifier(t, o) == verifier(s, o));
    }
}

proof fn add_key(s: State, id: Bytes, row: Bytes, v: Bytes)
    requires
        keys_exact(s),
        !is_key(s, id),
        text_at(row, 0) == Some(v),
    ensures
        keys_exact(s.insert(key_row(id), row).insert(verifier_key(v, id), Seq::empty())),
        forall|o: Bytes| #[trigger] is_key(s.insert(key_row(id), row).insert(verifier_key(v, id), Seq::empty()), o) <==> is_key(s, o) || o == id,
        forall|o: Bytes| #[trigger] s.insert(key_row(id), row).insert(verifier_key(v, id), Seq::empty())[key_row(o)] == if o == id { row } else { s[key_row(o)] },
{
    places();
    let t = s.insert(key_row(id), row).insert(verifier_key(v, id), Seq::empty());
    assert(forall|o: Bytes| #[trigger] is_key(t, o) <==> is_key(s, o) || o == id);
    assert(forall|o: Bytes| #[trigger] t[key_row(o)] == if o == id { row } else { s[key_row(o)] });
    assert(verifier(t, id) == v);
    assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, VERIFIERS) implies has_verifier(t, k) by {
        if k == verifier_key(v, id) {
            assert(is_key(t, id));
        } else {
            assert(s.dom().contains(k));
            let o = choose|o: Bytes| #[trigger] is_key(s, o) && k == verifier_key(verifier(s, o), o);
            assert(is_key(t, o) && verifier(t, o) == verifier(s, o));
        }
    }
    assert forall|o: Bytes| #[trigger] is_key(t, o) implies text_at(t[key_row(o)], 0) is Some && t.dom().contains(verifier_key(verifier(t, o), o)) by {
        if o != id {
            assert(is_key(s, o));
            assert(verifier(t, o) == verifier(s, o));
        }
    }
}

// What runs.

fn row_at(id: &[u8]) -> (k: Vec<u8>)
    ensures
        k@ == key_row(id@),
{
    reveal(key_row);
    key_of(KEYS, id)
}

fn verifier_at(v: &[u8], id: &[u8]) -> (k: Vec<u8>)
    ensures
        k@ == verifier_key(v@, id@),
{
    reveal(verifier_key);
    let mut k = key_of(VERIFIERS, v);
    put_text(&mut k, id);
    k
}

fn grant_at(g: &Grant) -> (k: Vec<u8>)
    ensures
        k@ == grant_key(g@),
{
    reveal(grant_key);
    let mut k = key_of(GRANTS, g.object.as_slice());
    put_text(&mut k, g.relation.as_slice());
    put_text(&mut k, g.user.as_slice());
    k
}

fn user_at(g: &Grant) -> (k: Vec<u8>)
    ensures
        k@ == user_key(g@),
{
    reveal(user_key);
    let mut k = key_of(BY_USER, g.user.as_slice());
    put_text(&mut k, g.object.as_slice());
    put_text(&mut k, g.relation.as_slice());
    k
}

fn is_there<S: Store>(store: &S, k: &[u8]) -> (r: Result<bool, Fault>)
    ensures
        r matches Ok(b) ==> b == store@.dom().contains(k@),
{
    Ok(store.get(k)?.is_some())
}

fn find(ks: &Vec<KeyChange>, id: &[u8]) -> (r: Option<usize>)
    ensures
        r matches Some(i) ==> i < ks.len() && ids(ks@)[i as int] == id@,
        r is None ==> !ids(ks@).contains(id@),
{
    let mut i: usize = 0;
    while i < ks.len()
        invariant
            i <= ks.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] ids(ks@)[j] != id@,
        decreases ks.len() - i,
    {
        assert(ids(ks@)[i as int] == ks@[i as int].id@);
        if same_bytes(ks[i].id.as_slice(), id) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn has_among(gs: &Vec<Grant>, n: usize, g: &Grant) -> (r: bool)
    requires
        n <= gs.len(),
    ensures
        r == grants(gs@).take(n as int).contains(g@),
{
    let ghost all = grants(gs@);
    let mut i: usize = 0;
    while i < n
        invariant
            n <= gs.len(),
            i <= n,
            all == grants(gs@),
            forall|j: int| 0 <= j < i ==> #[trigger] all[j] != g@,
        decreases n - i,
    {
        let h = &gs[i];
        assert(all[i as int] == h@);
        if same_bytes(h.object.as_slice(), g.object.as_slice()) && same_bytes(h.relation.as_slice(), g.relation.as_slice()) && same_bytes(h.user.as_slice(), g.user.as_slice()) {
            assert(all.take(n as int)[i as int] == g@);
            return true;
        }
        i += 1;
    }
    false
}

fn check_deletes<S: Store>(store: &S, gs: &Vec<Grant>) -> (r: Result<bool, Fault>)
    ensures
        r matches Ok(b) ==> b == (grants(gs@).no_duplicates() && forall|i: int| 0 <= i < gs.len() ==> granted(store@, #[trigger] grants(gs@)[i])),
{
    let ghost all = grants(gs@);
    let mut i: usize = 0;
    while i < gs.len()
        invariant
            i <= gs.len(),
            all == grants(gs@),
            forall|j: int| 0 <= j < i ==> granted(store@, #[trigger] all[j]),
            forall|a: int, b: int| 0 <= a < b < i ==> all[a] != all[b],
        decreases gs.len() - i,
    {
        let g = &gs[i];
        assert(all[i as int] == g@);
        if has_among(gs, i, g) {
            proof {
                let j = choose|j: int| 0 <= j < i && all.take(i as int)[j] == g@;
                assert(all[j] == all[i as int]);
            }
            return Ok(false);
        }
        if !is_there(store, grant_at(g).as_slice())? {
            assert(!granted(store@, all[i as int]));
            return Ok(false);
        }
        assert forall|j: int| 0 <= j < i implies all[j] != all[i as int] by {
            assert(all.take(i as int)[j] == all[j]);
        }
        i += 1;
    }
    Ok(true)
}

fn check_ids(ks: &Vec<KeyChange>) -> (r: bool)
    ensures
        r == increasing(ids(ks@)),
{
    let ghost all = ids(ks@);
    let mut i: usize = 1;
    while i < ks.len()
        invariant
            1 <= i,
            all == ids(ks@),
            forall|a: int, b: int| 0 <= a < b < i && b < all.len() ==> lt(#[trigger] all[a], #[trigger] all[b]),
        decreases ks.len() - i,
    {
        assert(all[i - 1] == ks@[i - 1].id@ && all[i as int] == ks@[i as int].id@);
        if !less(ks[i - 1].id.as_slice(), ks[i].id.as_slice()) {
            return false;
        }
        assert forall|a: int| 0 <= a < i implies lt(#[trigger] all[a], all[i as int]) by {
            if a < i - 1 {
                lt_transitive(all[a], all[i - 1], all[i as int]);
            }
        }
        i += 1;
    }
    true
}

/// Whether a key has no grant but those that are deleted.
#[verifier::exec_allows_no_decreases_clause]
fn is_bare<S: Store>(store: &S, id: &[u8], deletes: &Vec<Grant>) -> (r: Result<bool, Fault>)
    requires
        grants_exact(store@),
    ensures
        r matches Ok(b) ==> b == forall|g: Granted| #[trigger] granted(store@, g) && g.user == user_of(id@) ==> grants(deletes@).contains(g),
{
    let ghost s = store@;
    let ghost gone = grants(deletes@);
    let ghost user = user_of(id@);
    let mut name: Vec<u8> = Vec::new();
    name.push(107);
    name.push(101);
    name.push(121);
    name.push(58);
    name.extend_from_slice(id);
    assert(name@ =~= user);
    let all = key_of(BY_USER, name.as_slice());
    let ghost p = all@;
    proof {
        places();
        assert forall|g: Granted| g.user == user implies under(p, #[trigger] user_key(g)) by {
            reveal(user_key);
            let k = user_key(g);
            assert(k =~= p + (enc(g.object) + enc(g.relation)));
            assert(k.take(p.len() as int) =~= p);
            assert(k.skip(p.len() as int) =~= enc(g.object) + enc(g.relation));
        }
        assert forall|g: Granted| under(p, #[trigger] user_key(g)) implies g.user == user by {
            reveal(user_key);
            let k = user_key(g);
            let x = k.skip(p.len() as int);
            assert(k =~= k.take(p.len() as int) + x);
            assert(k.skip(1) =~= enc(user) + x);
            assert(k.skip(1) =~= enc(g.user) + (enc(g.object) + enc(g.relation)));
            enc_apart(user, x, g.user, enc(g.object) + enc(g.relation));
        }
        assert forall|g: Granted| g.user == user implies !lt(#[trigger] user_key(g), p) by {
            under_after(p, user_key(g));
        }
    }
    let mut end = copy(all.as_slice());
    end.push(0xff);
    let mut from = copy(all.as_slice());
    loop
        invariant
            s == store@,
            grants_exact(s),
            gone == grants(deletes@),
            p == all@,
            end@ == p.push(0xff),
            le(p, from@),
            forall|g: Granted, h: Granted| #[trigger] user_key(g) == #[trigger] user_key(h) ==> g == h,
            forall|g: Granted| in_table(#[trigger] user_key(g), BY_USER),
            forall|g: Granted| under(p, #[trigger] user_key(g)) <==> g.user == user,
            user == user_of(id@),
            in_table(p, BY_USER),
            forall|g: Granted| #[trigger] granted(s, g) && g.user == user && lt(user_key(g), from@) ==> gone.contains(g),
    {
        let found = store.first(from.as_slice(), end.as_slice(), PAGE)?;
        let ghost es = pairs(found@);
        let mut i: usize = 0;
        while i < found.len()
            invariant
                s == store@,
                grants_exact(s),
                gone == grants(deletes@),
                p == all@,
                end@ == p.push(0xff),
                le(p, from@),
                in_table(p, BY_USER),
                forall|g: Granted, h: Granted| #[trigger] user_key(g) == #[trigger] user_key(h) ==> g == h,
                forall|g: Granted| under(p, #[trigger] user_key(g)) <==> g.user == user,
                user == user_of(id@),
                es == pairs(found@),
                i <= es.len(),
                firsts(s, from@, end@, PAGE as nat, es),
                forall|j: int, g: Granted| 0 <= j < i && (#[trigger] es[j]).0 == #[trigger] user_key(g) ==> gone.contains(g),
            decreases found.len() - i,
        {
            let k = found[i].0.as_slice();
            let ghost g = choose|g: Granted| #[trigger] granted(s, g) && k@ == user_key(g);
            proof {
                assert(k@ == es[i as int].0);
                le_lt(p, from@, k@);
                under_is_range(p, k@);
                assert(k@[0] == k@.take(p.len() as int)[0]);
                assert(s.dom().contains(k@) && in_table(k@, BY_USER));
                assert(has_grant(s, k@));
            }
            let mut j: usize = 0;
            let mut goes = false;
            while j < deletes.len() && !goes
                invariant
                    gone == grants(deletes@),
                    j <= deletes.len(),
                    k@ == user_key(g),
                    forall|g: Granted, h: Granted| #[trigger] user_key(g) == #[trigger] user_key(h) ==> g == h,
                    goes ==> gone.contains(g),
                    !goes ==> forall|n: int| 0 <= n < j ==> #[trigger] gone[n] != g,
                decreases deletes.len() - j,
            {
                assert(gone[j as int] == deletes@[j as int]@);
                goes = same_bytes(k, user_at(&deletes[j]).as_slice());
                j += 1;
            }
            if !goes {
                assert(granted(s, g) && g.user == user && !gone.contains(g));
                return Ok(false);
            }
            i += 1;
        }
        proof {
            assert forall|g: Granted| #[trigger] granted(s, g) && g.user == user && (es.len() < PAGE || le(user_key(g), es.last().0)) implies gone.contains(g) by {
                let k = user_key(g);
                assert(s.dom().contains(k));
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
        if found.len() < PAGE {
            return Ok(true);
        }
        let ghost was = from@;
        from = copy(found[found.len() - 1].0.as_slice());
        let ghost last = from@;
        proof {
            assert(last == es.last().0);
            assert(within(es[es.len() - 1].0, was, end@));
            le_lt(p, was, last);
            next_key(last, last);
            le_lt(p, last, last.push(0));
        }
        from.push(0);
        assert forall|g: Granted| #[trigger] granted(s, g) && g.user == user && lt(user_key(g), from@) implies gone.contains(g) by {
            next_key(last, user_key(g));
        }
    }
}

/// Whether nobody has a verifier but keys that are changed too.
fn is_free<S: Store>(store: &S, v: &[u8], ks: &Vec<KeyChange>) -> (r: Result<bool, Fault>)
    requires
        keys_exact(store@),
        unique(store@),
    ensures
        r matches Ok(b) ==> b == forall|id: Bytes| #[trigger] is_key(store@, id) && verifier(store@, id) == v@ ==> ids(ks@).contains(id),
{
    let ghost s = store@;
    let from = key_of(VERIFIERS, v);
    let mut end = copy(from.as_slice());
    end.push(0xff);
    let ghost p = from@;
    // A verifier has one key at most.
    let found = store.first(from.as_slice(), end.as_slice(), 1)?;
    let ghost es = pairs(found@);
    proof {
        places();
        assert forall|id: Bytes| within(#[trigger] verifier_key(v@, id), p, end@) by {
            reveal(verifier_key);
            let k = verifier_key(v@, id);
            assert(k.take(p.len() as int) =~= p);
            assert(k.skip(p.len() as int) =~= enc(id));
            under_is_range(p, k);
        }
    }
    if found.len() == 0 {
        assert forall|id: Bytes| #[trigger] is_key(s, id) && verifier(s, id) == v@ implies false by {
            assert(s.dom().contains(verifier_key(v@, id)));
            assert(has(es, verifier_key(v@, id)));
        }
        return Ok(true);
    }
    let k = found[0].0.as_slice();
    let ghost holder = choose|id: Bytes| #[trigger] is_key(s, id) && k@ == verifier_key(verifier(s, id), id);
    proof {
        assert(k@ == es[0].0);
        under_is_range(p, k@);
        assert(k@[0] == k@.take(p.len() as int)[0]);
        assert(has_verifier(s, k@));
        reveal(verifier_key);
        let x = k@.skip(p.len() as int);
        assert(k@ =~= k@.take(p.len() as int) + x);
        assert(k@.skip(1) =~= enc(v@) + x);
        assert(k@.skip(1) =~= enc(verifier(s, holder)) + enc(holder));
        enc_apart(v@, x, verifier(s, holder), enc(holder));
    }
    let mut i: usize = 0;
    while i < ks.len()
        invariant
            s == store@,
            unique(s),
            is_key(s, holder),
            verifier(s, holder) == v@,
            k@ == verifier_key(v@, holder),
            i <= ks.len(),
            forall|v: Bytes, a: Bytes, w: Bytes, b: Bytes| #[trigger] verifier_key(v, a) == #[trigger] verifier_key(w, b) ==> v == w && a == b,
            forall|j: int| 0 <= j < i ==> #[trigger] ids(ks@)[j] != holder,
        decreases ks.len() - i,
    {
        assert(ids(ks@)[i as int] == ks@[i as int].id@);
        if same_bytes(k, verifier_at(v, ks[i].id.as_slice()).as_slice()) {
            assert(ids(ks@)[i as int] == holder);
            return Ok(true);
        }
        i += 1;
    }
    assert(!ids(ks@).contains(holder));
    Ok(false)
}

fn check_keys<S: Store>(store: &S, ks: &Vec<KeyChange>, deletes: &Vec<Grant>) -> (r: Result<bool, Fault>)
    requires
        well(store@),
    ensures
        r matches Ok(b) ==> b == ((forall|i: int| 0 <= i < ks.len() ==> #[trigger] key_ok(store@, ks@, grants(deletes@), i)) && new_unique(ks@, ks.len() as int)),
{
    let mut i: usize = 0;
    while i < ks.len()
        invariant
            i <= ks.len(),
            well(store@),
            forall|j: int| 0 <= j < i ==> #[trigger] key_ok(store@, ks@, grants(deletes@), j),
            new_unique(ks@, i as int),
        decreases ks.len() - i,
    {
        let id = ks[i].id.as_slice();
        assert(ids(ks@)[i as int] == id@);
        match &ks[i].row {
            None => {
                assert(rows(ks@)[i as int] is None);
                if !is_there(store, row_at(id).as_slice())? || !is_bare(store, id, deletes)? {
                    assert(!key_ok(store@, ks@, grants(deletes@), i as int));
                    return Ok(false);
                }
            },
            Some(cs) => {
                assert(rows(ks@)[i as int] == Some(cols(cs@)));
                if cs.len() != 5 {
                    assert(!key_ok(store@, ks@, grants(deletes@), i as int));
                    return Ok(false);
                }
                assert(cols(cs@)[0] == cs@[0]@);
                let Column::Text(v) = &cs[0] else {
                    assert(!key_ok(store@, ks@, grants(deletes@), i as int));
                    return Ok(false);
                };
                if !is_free(store, v.as_slice(), ks)? {
                    assert(!key_ok(store@, ks@, grants(deletes@), i as int));
                    return Ok(false);
                }
                let mut j: usize = 0;
                while j < i
                    invariant
                        j <= i < ks.len(),
                        new_verifier(ks@, i as int) == Some(Col::Text(v@)),
                        forall|n: int| 0 <= n < i ==> #[trigger] key_ok(store@, ks@, grants(deletes@), n),
                        forall|n: int| 0 <= n < j ==> #[trigger] new_verifier(ks@, n) != Some(Col::Text(v@)),
                    decreases i - j,
                {
                    assert(key_ok(store@, ks@, grants(deletes@), j as int));
                    if let Some(other) = &ks[j].row {
                        assert(rows(ks@)[j as int] == Some(cols(other@)));
                        assert(cols(other@)[0] == other@[0]@);
                        if let Column::Text(w) = &other[0] {
                            if same_bytes(w.as_slice(), v.as_slice()) {
                                assert(new_verifier(ks@, j as int) == new_verifier(ks@, i as int));
                                return Ok(false);
                            }
                        }
                    }
                    j += 1;
                }
            },
        }
        assert(key_ok(store@, ks@, grants(deletes@), i as int));
        i += 1;
    }
    Ok(true)
}

fn check_writes<S: Store>(store: &S, r: &Request) -> (ok: Result<bool, Fault>)
    requires
        increasing(ids(r.keys@)),
    ensures
        ok matches Ok(b) ==> b == (grants(r.writes@).no_duplicates() && forall|i: int| 0 <= i < r.writes.len() ==> write_ok(store@, *r, #[trigger] grants(r.writes@)[i])),
{
    let ghost all = grants(r.writes@);
    let ghost gone = grants(r.deletes@);
    let mut i: usize = 0;
    while i < r.writes.len()
        invariant
            increasing(ids(r.keys@)),
            i <= r.writes.len(),
            all == grants(r.writes@),
            gone == grants(r.deletes@),
            forall|j: int| 0 <= j < i ==> write_ok(store@, *r, #[trigger] all[j]),
            forall|a: int, b: int| 0 <= a < b < i ==> all[a] != all[b],
        decreases r.writes.len() - i,
    {
        let g = &r.writes[i];
        assert(all[i as int] == g@);
        if has_among(&r.writes, i, g) {
            proof {
                let j = choose|j: int| 0 <= j < i && all.take(i as int)[j] == g@;
                assert(all[j] == all[i as int]);
            }
            return Ok(false);
        }
        let user = g.user.as_slice();
        if user.len() < 4 || user[0] != 107 || user[1] != 101 || user[2] != 121 || user[3] != 58 {
            assert forall|id: Bytes| g@.user != user_of(id) by {
                if g@.user == user_of(id) {
                    assert(user@[0] == 107 && user@[1] == 101 && user@[2] == 121 && user@[3] == 58);
                }
            }
            assert(!write_ok(store@, *r, all[i as int]));
            return Ok(false);
        }
        let id = vstd::slice::slice_subrange(user, 4, user.len());
        proof {
            assert(user_of(id@) =~= user@);
            assert forall|o: Bytes| user_of(o) == user@ implies o == id@ by {
                assert(user_of(o).skip(4) =~= o);
                assert(user_of(id@).skip(4) =~= id@);
            }
        }
        let there = match find(&r.keys, id) {
            Some(n) => {
                proof {
                    let ks = r.keys@;
                    assert(rows(ks)[n as int] is Some == ks[n as int].row is Some);
                    assert(ids(ks).contains(id@));
                    assert forall|m: int| 0 <= m < ks.len() && #[trigger] ids(ks)[m] == id@ implies m == n by {
                        lt_irreflexive(id@);
                    }
                    if ks[n as int].row is Some {
                        assert(is_new(ks, id@, ks.len() as int));
                    }
                }
                r.keys[n].row.is_some()
            },
            None => is_there(store, row_at(id).as_slice())?,
        };
        assert(there == is_key_after(store@, r.keys@, id@));
        if !there {
            assert(!write_ok(store@, *r, all[i as int]));
            return Ok(false);
        }
        assert(gone.take(gone.len() as int) =~= gone);
        if !has_among(&r.deletes, r.deletes.len(), g) && is_there(store, grant_at(g).as_slice())? {
            assert(!write_ok(store@, *r, all[i as int]));
            return Ok(false);
        }
        assert(write_ok(store@, *r, all[i as int]));
        assert forall|j: int| 0 <= j < i implies all[j] != all[i as int] by {
            assert(all.take(i as int)[j] == all[j]);
        }
        i += 1;
    }
    Ok(true)
}

pub fn accepts<S: Store>(store: &S, r: &Request) -> (ok: Result<bool, Fault>)
    requires
        well(store@),
    ensures
        ok matches Ok(b) ==> b == acceptable(store@, *r),
{
    Ok(check_deletes(store, &r.deletes)? && check_ids(&r.keys) && check_keys(store, &r.keys, &r.deletes)? && check_writes(store, r)?)
}

/// One more edit.
fn also(out: &mut Vec<Change>, c: Change, Ghost(s): Ghost<State>)
    ensures
        final(out)@ == old(out)@.push(c),
        replay(s, edits(final(out)@)) == apply(replay(s, edits(old(out)@)), edit(c)),
{
    let ghost was = edits(out@);
    out.push(c);
    proof {
        assert(edits(out@) =~= was.push(edit(c)));
        assert(was.push(edit(c)).drop_last() =~= was);
    }
}

pub open spec fn now(s: State, out: Seq<Change>) -> State {
    replay(s, edits(out))
}

fn drop_grants(out: &mut Vec<Change>, gs: &Vec<Grant>, Ghost(s): Ghost<State>)
    requires
        grants_exact(now(s, old(out)@)),
    ensures
        grants_exact(now(s, final(out)@)),
        grants_after(now(s, old(out)@), now(s, final(out)@), grants(gs@), Seq::empty()),
        else_same(now(s, old(out)@), now(s, final(out)@), GRANTS, BY_USER),
{
    let ghost (all, a) = (grants(gs@), now(s, out@));
    let mut i: usize = 0;
    while i < gs.len()
        invariant
            i <= gs.len(),
            all == grants(gs@),
            grants_exact(now(s, out@)),
            forall|g: Granted| #[trigger] granted(now(s, out@), g) <==> granted(a, g) && !all.take(i as int).contains(g),
            else_same(a, now(s, out@), GRANTS, BY_USER),
        decreases gs.len() - i,
    {
        let g = &gs[i];
        let ghost b = now(s, out@);
        proof {
            places();
            drop_grant(b, g@);
            assert(all.take(i + 1) =~= all.take(i as int).push(g@));
        }
        also(out, Change::Delete(grant_at(g)), Ghost(s));
        also(out, Change::Delete(user_at(g)), Ghost(s));
        assert(now(s, out@) == b.remove(grant_key(g@)).remove(user_key(g@)));
        assert(else_same(b, now(s, out@), GRANTS, BY_USER));
        assert forall|h: Granted| all.take(i + 1).contains(h) == (all.take(i as int).contains(h) || h == g@) by {
            push_contains(all.take(i as int), g@, h);
        }
        i += 1;
    }
    assert(all.take(i as int) =~= all);
}

proof fn push_contains<A>(s: Seq<A>, x: A, y: A)
    ensures
        s.push(x).contains(y) == (s.contains(y) || x == y),
{
    assert(s.push(x)[s.len() as int] == x);
    if s.contains(y) {
        let i = choose|i: int| 0 <= i < s.len() && s[i] == y;
        assert(s.push(x)[i] == y);
    }
}

fn add_grants(out: &mut Vec<Change>, gs: &Vec<Grant>, Ghost(s): Ghost<State>)
    requires
        grants_exact(now(s, old(out)@)),
    ensures
        grants_exact(now(s, final(out)@)),
        grants_after(now(s, old(out)@), now(s, final(out)@), Seq::empty(), grants(gs@)),
        else_same(now(s, old(out)@), now(s, final(out)@), GRANTS, BY_USER),
{
    let ghost (all, a) = (grants(gs@), now(s, out@));
    let mut i: usize = 0;
    while i < gs.len()
        invariant
            i <= gs.len(),
            all == grants(gs@),
            grants_exact(now(s, out@)),
            forall|g: Granted| #[trigger] granted(now(s, out@), g) <==> granted(a, g) || all.take(i as int).contains(g),
            else_same(a, now(s, out@), GRANTS, BY_USER),
        decreases gs.len() - i,
    {
        let g = &gs[i];
        let ghost b = now(s, out@);
        let (none, nil): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
        proof {
            assert(none@ =~= Seq::empty() && nil@ =~= Seq::empty());
            places();
            add_grant(b, g@, Seq::empty());
            assert(all.take(i + 1) =~= all.take(i as int).push(g@));
        }
        also(out, Change::Put(grant_at(g), none), Ghost(s));
        also(out, Change::Put(user_at(g), nil), Ghost(s));
        assert(now(s, out@) == b.insert(grant_key(g@), Seq::empty()).insert(user_key(g@), Seq::empty()));
        assert(else_same(b, now(s, out@), GRANTS, BY_USER));
        assert forall|h: Granted| all.take(i + 1).contains(h) == (all.take(i as int).contains(h) || h == g@) by {
            push_contains(all.take(i as int), g@, h);
        }
        i += 1;
    }
    assert(all.take(i as int) =~= all);
}

/// Take out the row and the verifier of every key that is named.
fn drop_keys<S: Store>(store: &S, out: &mut Vec<Change>, ks: &Vec<KeyChange>, Ghost(s): Ghost<State>)
    -> (r: Result<(), Fault>)
    requires
        s == store@,
        keys_exact(now(s, old(out)@)),
        increasing(ids(ks@)),
        forall|id: Bytes| look(now(s, old(out)@), #[trigger] key_row(id)) == look(s, key_row(id)),
    ensures
        r is Ok ==> keys_exact(now(s, final(out)@)) && keys_after(s, now(s, final(out)@), ks@, 0) && else_same(now(s, old(out)@), now(s, final(out)@), KEYS, VERIFIERS),
{
    let ghost (all, a) = (ids(ks@), now(s, out@));
    let mut i: usize = 0;
    while i < ks.len()
        invariant
            s == store@,
            i <= ks.len(),
            all == ids(ks@),
            increasing(all),
            keys_exact(now(s, out@)),
            forall|id: Bytes| #[trigger] is_key(now(s, out@), id) <==> is_key(s, id) && !all.take(i as int).contains(id),
            forall|id: Bytes| #[trigger] is_key(now(s, out@), id) ==> now(s, out@)[key_row(id)] == s[key_row(id)],
            else_same(a, now(s, out@), KEYS, VERIFIERS),
        decreases ks.len() - i,
    {
        let id = ks[i].id.as_slice();
        let ghost b = now(s, out@);
        proof {
            places();
            assert(all[i as int] == id@);
            assert(all.take(i + 1) =~= all.take(i as int).push(id@));
            assert forall|o: Bytes| all.take(i + 1).contains(o) == (all.take(i as int).contains(o) || o == id@) by {
                push_contains(all.take(i as int), id@, o);
            }
            assert(!all.take(i as int).contains(id@)) by {
                lt_irreflexive(id@);
                assert(forall|j: int| 0 <= j < i ==> all.take(i as int)[j] == #[trigger] all[j]);
            }
        }
        let at = row_at(id);
        if let Some(row) = store.get(at.as_slice())? {
            assert(look(s, key_row(id@)) == Some(row@));
            assert(is_key(s, id@));
            assert(is_key(b, id@));
            assert(b[key_row(id@)] == row@);
            let cs = unpack(row.as_slice())?;
            if cs.len() == 0 {
                return Err(Fault::Malformed);
            }
            assert(cols(cs@)[0] == cs@[0]@);
            let Column::Text(v) = &cs[0] else {
                return Err(Fault::Malformed);
            };
            assert(verifier(b, id@) == v@);
            proof {
                drop_key(b, id@);
            }
            let old = verifier_at(v.as_slice(), id);
            also(out, Change::Delete(at), Ghost(s));
            also(out, Change::Delete(old), Ghost(s));
            assert(now(s, out@) == b.remove(key_row(id@)).remove(verifier_key(v@, id@)));
            assert(else_same(b, now(s, out@), KEYS, VERIFIERS));
        } else {
            assert(!is_key(s, id@));
        }
        i += 1;
    }
    assert(all.take(i as int) =~= all);
    Ok(())
}

fn add_keys(out: &mut Vec<Change>, ks: &Vec<KeyChange>, Ghost(s): Ghost<State>) -> (r: Result<(), Fault>)
    requires
        keys_exact(now(s, old(out)@)),
        keys_after(s, now(s, old(out)@), ks@, 0),
        increasing(ids(ks@)),
        forall|i: int| 0 <= i < ks.len() && #[trigger] rows(ks@)[i] is Some ==> rows(ks@)[i]->0.len() == 5 && rows(ks@)[i]->0[0] is Text,
    ensures
        r is Ok ==> keys_exact(now(s, final(out)@)) && keys_after(s, now(s, final(out)@), ks@, ks.len() as int) && else_same(now(s, old(out)@), now(s, final(out)@), KEYS, VERIFIERS),
{
    let ghost (all, a) = (ids(ks@), now(s, out@));
    let mut i: usize = 0;
    while i < ks.len()
        invariant
            i <= ks.len(),
            all == ids(ks@),
            increasing(all),
            forall|i: int| 0 <= i < ks.len() && #[trigger] rows(ks@)[i] is Some ==> rows(ks@)[i]->0.len() == 5 && rows(ks@)[i]->0[0] is Text,
            keys_exact(now(s, out@)),
            keys_after(s, now(s, out@), ks@, i as int),
            else_same(a, now(s, out@), KEYS, VERIFIERS),
        decreases ks.len() - i,
    {
        let id = ks[i].id.as_slice();
        let ghost b = now(s, out@);
        proof {
            places();
            assert(all[i as int] == id@);
            assert forall|j: int| 0 <= j < all.len() && #[trigger] all[j] == id@ implies j == i by {
                lt_irreflexive(id@);
            }
            assert(all.contains(id@));
        }
        if let Some(cs) = &ks[i].row {
            assert(rows(ks@)[i as int] == Some(cols(cs@)));
            assert(cols(cs@)[0] == cs@[0]@);
            let Column::Text(v) = &cs[0] else {
                return Err(Fault::Malformed);
            };
            let row = pack(cs)?;
            let ghost row_ = row@;
            let none: Vec<u8> = Vec::new();
            proof {
                assert(none@ =~= Seq::empty());
                packed_back(cols(cs@));
                add_key(b, id@, row_, v@);
            }
            let new = verifier_at(v.as_slice(), id);
            also(out, Change::Put(row_at(id), row), Ghost(s));
            also(out, Change::Put(new, none), Ghost(s));
            assert(now(s, out@) == b.insert(key_row(id@), row_).insert(verifier_key(v@, id@), Seq::empty()));
            assert(else_same(b, now(s, out@), KEYS, VERIFIERS));
            assert forall|o: Bytes| is_new(ks@, o, i + 1) == (is_new(ks@, o, i as int) || o == id@) by {
                if o == id@ {
                    assert(ids(ks@)[i as int] == o);
                }
            }
        } else {
            assert(rows(ks@)[i as int] is None);
            assert forall|o: Bytes| is_new(ks@, o, i + 1) == is_new(ks@, o, i as int) by {
            }
        }
        i += 1;
    }
    Ok(())
}

/// The verifiers are unique after, and every grant's key is there.
proof fn stays_well(s: State, t: State, r: Request)
    requires
        well(s),
        acceptable(s, r),
        done_to(s, t, r),
        keys_exact(t),
        grants_exact(t),
    ensures
        well(t),
{
    let ks = r.keys@;
    let n = ks.len() as int;
    let deletes = grants(r.deletes@);
    assert forall|i: int| 0 <= i < n && rows(ks)[i] is Some implies Some(Col::Text(verifier(t, #[trigger] ids(ks)[i]))) == new_verifier(ks, i) by {
        assert(key_ok(s, ks, deletes, i));
        packed_back(rows(ks)[i]->0);
    }
    assert forall|a: Bytes, b: Bytes| #[trigger] is_key(t, a) && #[trigger] is_key(t, b) && verifier(t, a) == verifier(t, b) implies a == b by {
        let (new_a, new_b) = (is_new(ks, a, n), is_new(ks, b, n));
        if new_a && new_b {
            let i = choose|i: int| 0 <= i < n && #[trigger] ids(ks)[i] == a && rows(ks)[i] is Some;
            let j = choose|j: int| 0 <= j < n && #[trigger] ids(ks)[j] == b && rows(ks)[j] is Some;
            assert(new_verifier(ks, i) == new_verifier(ks, j));
        } else if new_a {
            let i = choose|i: int| 0 <= i < n && #[trigger] ids(ks)[i] == a && rows(ks)[i] is Some;
            assert(key_ok(s, ks, deletes, i));
            assert(is_key(s, b) && verifier(s, b) == verifier(t, b));
        } else if new_b {
            let j = choose|j: int| 0 <= j < n && #[trigger] ids(ks)[j] == b && rows(ks)[j] is Some;
            assert(key_ok(s, ks, deletes, j));
            assert(is_key(s, a) && verifier(s, a) == verifier(t, a));
        } else {
            assert(is_key(s, a) && is_key(s, b));
        }
    }
    assert forall|g: Granted| #[trigger] granted(t, g) implies exists|id: Bytes| #[trigger] is_key(t, id) && g.user == user_of(id) by {
        let writes = grants(r.writes@);
        if writes.contains(g) {
            let i = choose|i: int| 0 <= i < writes.len() && writes[i] == g;
            assert(write_ok(s, r, writes[i]));
            let id = choose|id: Bytes| #[trigger] is_key_after(s, ks, id) && g.user == user_of(id);
            assert(is_key(t, id));
        } else {
            assert(granted(s, g) && !deletes.contains(g));
            let id = choose|id: Bytes| #[trigger] is_key(s, id) && g.user == user_of(id);
            if ids(ks).contains(id) {
                let i = choose|i: int| 0 <= i < n && ids(ks)[i] == id;
                assert(key_ok(s, ks, deletes, i));
                assert(rows(ks)[i] is Some);
                assert(is_new(ks, id, n));
            }
            assert(is_key(t, id));
        }
    }
}

/// Make a change, or refuse it. Whether it was made.
pub fn change<S: Store>(store: &mut S, r: &Request) -> (ok: Result<bool, Fault>)
    requires
        well(old(store)@),
    ensures
        well(final(store)@),
        ok matches Ok(b) ==> b == acceptable(old(store)@, *r),
        ok == Ok::<bool, Fault>(true) ==> done_to(old(store)@, final(store)@, *r),
        ok != Ok::<bool, Fault>(true) ==> final(store)@ == old(store)@,
{
    if !accepts(store, r)? {
        return Ok(false);
    }
    let ghost s = store@;
    let mut out: Vec<Change> = Vec::new();
    proof {
        places();
        assert(edits(out@) =~= Seq::empty());
        assert forall|i: int| 0 <= i < r.keys.len() && #[trigger] rows(r.keys@)[i] is Some implies rows(r.keys@)[i]->0.len() == 5 && rows(r.keys@)[i]->0[0] is Text by {
            assert(key_ok(s, r.keys@, grants(r.deletes@), i));
        }
    }
    drop_grants(&mut out, &r.deletes, Ghost(s));
    let ghost a = now(s, out@);
    proof {
        keys_only(s, a, GRANTS, BY_USER);
    }
    drop_keys(store, &mut out, &r.keys, Ghost(s))?;
    let ghost b = now(s, out@);
    add_keys(&mut out, &r.keys, Ghost(s))?;
    let ghost c = now(s, out@);
    proof {
        grants_only(a, b);
        grants_only(b, c);
    }
    add_grants(&mut out, &r.writes, Ghost(s));
    let ghost d = now(s, out@);
    proof {
        keys_only(c, d, GRANTS, BY_USER);
        stays_well(s, d, *r);
    }
    store.apply(out)?;
    Ok(true)
}

/// Keys are as they were if only grants change.
proof fn keys_only(s: State, t: State, a: u8, b: u8)
    requires
        else_same(s, t, GRANTS, BY_USER),
        a == GRANTS && b == BY_USER,
    ensures
        keys_exact(s) ==> keys_exact(t),
        forall|id: Bytes| look(t, #[trigger] key_row(id)) == look(s, key_row(id)),
        forall|id: Bytes| #[trigger] is_key(t, id) == is_key(s, id),
        forall|id: Bytes| is_key(s, id) ==> #[trigger] t[key_row(id)] == s[key_row(id)],
{
    places();
    assert(forall|k: Bytes| !in_table(k, GRANTS) && !in_table(k, BY_USER) ==> (#[trigger] t.dom().contains(k) == (look(t, k) is Some)) && look(t, k) == look(s, k));
    assert forall|id: Bytes| #[trigger] is_key(t, id) == is_key(s, id) by {
        assert(look(t, key_row(id)) == look(s, key_row(id)));
    }
    assert forall|id: Bytes| is_key(s, id) implies #[trigger] t[key_row(id)] == s[key_row(id)] by {
        assert(look(t, key_row(id)) == look(s, key_row(id)));
    }
    if keys_exact(s) {
        assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, VERIFIERS) implies has_verifier(t, k) by {
            assert(look(t, k) == look(s, k));
            assert(s.dom().contains(k));
            let id = choose|id: Bytes| #[trigger] is_key(s, id) && k == verifier_key(verifier(s, id), id);
            assert(is_key(t, id) && verifier(t, id) == verifier(s, id));
        }
        assert forall|id: Bytes| #[trigger] is_key(t, id) implies text_at(t[key_row(id)], 0) is Some && t.dom().contains(verifier_key(verifier(t, id), id)) by {
            assert(is_key(s, id));
            let k = verifier_key(verifier(s, id), id);
            assert(look(t, k) == look(s, k));
        }
    }
}

/// Grants are as they were if only keys change.
proof fn grants_only(s: State, t: State)
    requires
        else_same(s, t, KEYS, VERIFIERS),
    ensures
        grants_exact(s) ==> grants_exact(t),
        forall|g: Granted| #[trigger] granted(t, g) == granted(s, g),
{
    places();
    assert forall|g: Granted| #[trigger] granted(t, g) == granted(s, g) by {
        assert(look(t, grant_key(g)) == look(s, grant_key(g)));
    }
    if grants_exact(s) {
        assert forall|k: Bytes| #[trigger] t.dom().contains(k) && in_table(k, BY_USER) implies has_grant(t, k) by {
            assert(look(t, k) == look(s, k));
            assert(s.dom().contains(k));
            let g = choose|g: Granted| #[trigger] granted(s, g) && k == user_key(g);
            assert(granted(t, g));
        }
        assert forall|g: Granted| #[trigger] granted(t, g) implies t.dom().contains(user_key(g)) by {
            assert(granted(s, g));
            assert(look(t, user_key(g)) == look(s, user_key(g)));
        }
    }
}

} // verus!
