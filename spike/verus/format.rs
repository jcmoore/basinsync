//! The bytes of a page: what `decode` makes of what `encode` wrote is the same node.
use crate::page::*;
use crate::replay::*;
use crate::tree::*;
use vstd::bytes::*;
use vstd::prelude::*;
use vstd::slice::slice_subrange;

verus! {

pub open spec fn sized(b: Bytes) -> Bytes {
    spec_u32_to_le_bytes(b.len() as u32) + b
}

pub open spec fn of_pairs(es: Pairs) -> Bytes
    decreases es.len(),
{
    if es.len() == 0 {
        Seq::empty()
    } else {
        sized(es[0].0) + (sized(es[0].1) + of_pairs(es.skip(1)))
    }
}

pub open spec fn of_children(cs: Children) -> Bytes
    decreases cs.len(),
{
    if cs.len() == 0 {
        Seq::empty()
    } else {
        sized(cs[0].0) + (spec_u64_to_le_bytes(cs[0].1) + of_children(cs.skip(1)))
    }
}

pub open spec fn bytes_of(s: Shape) -> Bytes {
    match s {
        Shape::Leaf(es) => seq![0u8] + (spec_u32_to_le_bytes(es.len() as u32) + of_pairs(es)),
        Shape::Inner(cs) => seq![1u8] + (spec_u32_to_le_bytes(cs.len() as u32) + of_children(cs)),
    }
}

pub open spec fn short(b: Bytes) -> bool {
    b.len() <= u32::MAX
}

/// Whether its lengths can be written.
pub open spec fn fits(s: Shape) -> bool {
    match s {
        Shape::Leaf(es) => es.len() <= u32::MAX && forall|i: int| 0 <= i < es.len() ==> short((#[trigger] es[i]).0) && short(es[i].1),
        Shape::Inner(cs) => cs.len() <= u32::MAX && forall|i: int| 0 <= i < cs.len() ==> short((#[trigger] cs[i]).0),
    }
}

fn put_bytes(out: &mut Vec<u8>, b: &Vec<u8>)
    requires
        short(b@),
    ensures
        final(out)@ == old(out)@ + sized(b@),
{
    let ghost was = out@;
    let mut n = u32_to_le_bytes(b.len() as u32);
    out.append(&mut n);
    out.extend_from_slice(b.as_slice());
    assert(out@ =~= was + sized(b@));
}

pub fn encode(node: &Node) -> (out: Vec<u8>)
    requires
        fits(node.shape()),
    ensures
        out@ == bytes_of(node.shape()),
{
    let mut out: Vec<u8> = Vec::new();
    match node {
        Node::Leaf(page) => {
            let ghost es = page.pairs();
            out.push(0);
            let mut n = u32_to_le_bytes(page.entries.len() as u32);
            out.append(&mut n);
            let mut i = 0;
            proof {
                assert(es.skip(0) =~= es);
                assert(out@ + of_pairs(es) =~= bytes_of(node.shape()));
            }
            while i < page.entries.len()
                invariant
                    i <= page.entries.len(),
                    es == page.pairs(),
                    fits(Shape::Leaf(es)),
                    out@ + of_pairs(es.skip(i as int)) == bytes_of(Shape::Leaf(es)),
                decreases page.entries.len() - i,
            {
                let ghost was = out@;
                assert(short(es[i as int].0) && short(es[i as int].1));
                put_bytes(&mut out, &page.entries[i].0);
                put_bytes(&mut out, &page.entries[i].1);
                proof {
                    let rest = es.skip(i as int);
                    assert(rest.skip(1) =~= es.skip(i + 1));
                    assert(rest[0] == es[i as int]);
                    assert(out@ + of_pairs(rest.skip(1)) =~= was + of_pairs(rest));
                }
                i += 1;
            }
            assert(out@ =~= out@ + of_pairs(es.skip(i as int)));
        },
        Node::Inner(cs) => {
            let ghost all = children(cs@);
            out.push(1);
            let mut n = u32_to_le_bytes(cs.len() as u32);
            out.append(&mut n);
            let mut i = 0;
            proof {
                assert(all.skip(0) =~= all);
                assert(out@ + of_children(all) =~= bytes_of(node.shape()));
            }
            while i < cs.len()
                invariant
                    i <= cs.len(),
                    all == children(cs@),
                    fits(Shape::Inner(all)),
                    out@ + of_children(all.skip(i as int)) == bytes_of(Shape::Inner(all)),
                decreases cs.len() - i,
            {
                let ghost was = out@;
                assert(short(all[i as int].0));
                put_bytes(&mut out, &cs[i].0);
                let mut id = u64_to_le_bytes(cs[i].1);
                out.append(&mut id);
                proof {
                    let rest = all.skip(i as int);
                    assert(rest.skip(1) =~= all.skip(i + 1));
                    assert(rest[0] == all[i as int]);
                    assert(out@ + of_children(rest.skip(1)) =~= was + of_children(rest));
                }
                i += 1;
            }
            assert(out@ =~= out@ + of_children(all.skip(i as int)));
        },
    }
    out
}

fn read_u32(b: &[u8], at: usize, Ghost(n): Ghost<u32>, Ghost(rest): Ghost<Bytes>) -> (r: (u32, usize))
    requires
        at <= b.len(),
        b@.skip(at as int) == spec_u32_to_le_bytes(n) + rest,
    ensures
        r.0 == n,
        r.1 <= b.len(),
        b@.skip(r.1 as int) == rest,
{
    proof {
        lemma_auto_spec_u32_to_from_le_bytes();
        assert(b@.skip(at as int).len() == 4 + rest.len());
    }
    let four = slice_subrange(b, at, at + 4);
    proof {
        assert(four@ =~= b@.skip(at as int).take(4));
        assert(four@ =~= spec_u32_to_le_bytes(n));
        assert(b@.skip(at + 4) =~= b@.skip(at as int).skip(4));
        assert(b@.skip(at + 4) =~= rest);
    }
    (u32_from_le_bytes(four), at + 4)
}

fn read_bytes(b: &[u8], at: usize, Ghost(k): Ghost<Bytes>, Ghost(rest): Ghost<Bytes>) -> (r: (Vec<u8>, usize))
    requires
        at <= b.len(),
        short(k),
        b@.skip(at as int) == sized(k) + rest,
    ensures
        r.0@ == k,
        r.1 <= b.len(),
        b@.skip(r.1 as int) == rest,
{
    assert(sized(k) + rest =~= spec_u32_to_le_bytes(k.len() as u32) + (k + rest));
    let (n, at) = read_u32(b, at, Ghost(k.len() as u32), Ghost(k + rest));
    assert(b@.skip(at as int).len() == k.len() + rest.len());
    let to = at + n as usize;
    let part = slice_subrange(b, at, to);
    proof {
        assert(part@ =~= b@.skip(at as int).take(k.len() as int));
        assert(part@ =~= k);
        assert(b@.skip(to as int) =~= b@.skip(at as int).skip(k.len() as int));
        assert(b@.skip(to as int) =~= rest);
    }
    let mut v: Vec<u8> = Vec::with_capacity(n as usize);
    v.extend_from_slice(part);
    assert(v@ =~= k);
    (v, to)
}

pub fn decode(b: &[u8], Ghost(s): Ghost<Shape>) -> (node: Node)
    requires
        fits(s),
        b@ == bytes_of(s),
    ensures
        node.shape() == s,
{
    proof {
        match s {
            Shape::Leaf(es) => {
                assert(b@.skip(1) =~= spec_u32_to_le_bytes(es.len() as u32) + of_pairs(es));
            },
            Shape::Inner(cs) => {
                assert(b@.skip(1) =~= spec_u32_to_le_bytes(cs.len() as u32) + of_children(cs));
            },
        }
    }
    let tag = b[0];
    if tag == 0 {
        let ghost es = s->Leaf_0;
        let (n, mut at) = read_u32(b, 1, Ghost(es.len() as u32), Ghost(of_pairs(es)));
        let mut entries: Vec<Entry> = Vec::with_capacity(n as usize);
        let mut i: u32 = 0;
        assert(es.skip(0) =~= es);
        while i < n
            invariant
                fits(Shape::Leaf(es)),
                n == es.len(),
                i <= n,
                at <= b.len(),
                entries.len() == i,
                forall|j: int| 0 <= j < i ==> (#[trigger] entries@[j]).0@ == es[j].0 && entries@[j].1@ == es[j].1,
                b@.skip(at as int) == of_pairs(es.skip(i as int)),
            decreases n - i,
        {
            let ghost rest = es.skip(i as int);
            let ghost after = of_pairs(rest.skip(1));
            assert(short(es[i as int].0) && short(es[i as int].1));
            assert(rest.skip(1) =~= es.skip(i + 1));
            let (k, next) = read_bytes(b, at, Ghost(rest[0].0), Ghost(sized(rest[0].1) + after));
            let (v, next) = read_bytes(b, next, Ghost(rest[0].1), Ghost(after));
            at = next;
            entries.push((k, v));
            i += 1;
        }
        let page = Page { entries };
        assert(page.pairs() =~= es);
        Node::Leaf(page)
    } else {
        let ghost all = s->Inner_0;
        let (n, mut at) = read_u32(b, 1, Ghost(all.len() as u32), Ghost(of_children(all)));
        let mut cs: Vec<Child> = Vec::with_capacity(n as usize);
        let mut i: u32 = 0;
        assert(all.skip(0) =~= all);
        while i < n
            invariant
                fits(Shape::Inner(all)),
                n == all.len(),
                i <= n,
                at <= b.len(),
                cs.len() == i,
                forall|j: int| 0 <= j < i ==> (#[trigger] cs@[j]).0@ == all[j].0 && cs@[j].1 == all[j].1,
                b@.skip(at as int) == of_children(all.skip(i as int)),
            decreases n - i,
        {
            let ghost rest = all.skip(i as int);
            let ghost after = of_children(rest.skip(1));
            assert(short(all[i as int].0));
            assert(rest.skip(1) =~= all.skip(i + 1));
            let (k, next) = read_bytes(b, at, Ghost(rest[0].0), Ghost(spec_u64_to_le_bytes(rest[0].1) + after));
            proof {
                lemma_auto_spec_u64_to_from_le_bytes();
                assert(b@.skip(next as int).len() == 8 + after.len());
            }
            let eight = slice_subrange(b, next, next + 8);
            proof {
                assert(eight@ =~= b@.skip(next as int).take(8));
                assert(eight@ =~= spec_u64_to_le_bytes(rest[0].1));
                assert(b@.skip(next + 8) =~= b@.skip(next as int).skip(8));
                assert(b@.skip(next + 8) =~= after);
            }
            let id = u64_from_le_bytes(eight);
            at = next + 8;
            cs.push((k, id));
            i += 1;
        }
        assert(children(cs@) =~= all);
        Node::Inner(cs)
    }
}

} // verus!
