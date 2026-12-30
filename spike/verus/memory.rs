//! A store of pages in memory, only to show that something can do what `Pages` asks.
use crate::page::*;
use crate::tree::*;
use std::sync::Arc;
use vstd::prelude::*;

verus! {

global size_of usize == 8;

pub struct Memory {
    pub nodes: Vec<Arc<Node>>,
}

pub open spec fn shapes(nodes: Seq<Arc<Node>>) -> Shapes
    decreases nodes.len(),
{
    if nodes.len() == 0 {
        Map::empty()
    } else {
        shapes(nodes.drop_last()).insert((nodes.len() - 1) as u64, nodes.last().shape())
    }
}

pub proof fn shapes_are(nodes: Seq<Arc<Node>>)
    requires
        nodes.len() <= u64::MAX,
    ensures
        forall|id: u64| #[trigger] shapes(nodes).dom().contains(id) <==> id < nodes.len(),
        forall|id: u64| id < nodes.len() ==> #[trigger] shapes(nodes)[id] == nodes[id as int].shape(),
    decreases nodes.len(),
{
    if nodes.len() > 0 {
        shapes_are(nodes.drop_last());
    }
}

/// Memory runs out long before this.
#[verifier::exec_allows_no_decreases_clause]
fn stop()
    ensures
        false,
{
    loop {
    }
}

impl Pages for Memory {
    open spec fn view(&self) -> Shapes {
        shapes(self.nodes@)
    }

    fn look(&self, id: u64) -> (node: Arc<Node>) {
        let n = self.nodes.len();
        proof {
            assert(n <= u64::MAX);
            shapes_are(self.nodes@);
        }
        self.nodes[id as usize].clone()
    }

    fn add(&mut self, node: Node) -> (id: u64) {
        proof {
            shapes_are(self.nodes@);
        }
        let id = self.nodes.len();
        if id == usize::MAX {
            stop();
        }
        self.nodes.push(Arc::new(node));
        proof {
            assert(self.nodes@.drop_last() =~= old(self).nodes@);
        }
        id as u64
    }

    fn full(node: &Node) -> bool {
        match node {
            Node::Leaf(p) => p.entries.len() > 4,
            Node::Inner(cs) => cs.len() > 4,
        }
    }
}

/// So a tree can be made and changed, and it has what was put there.
pub fn example() {
    let mut pages = Memory { nodes: Vec::new() };
    let t = Tree::new(&mut pages);
    let mut k: Vec<u8> = Vec::new();
    k.push(7);
    let (a, b) = (k.clone(), k.clone());
    assert(a@ =~= k@ && b@ =~= k@);
    let u = t.edit(&mut pages, Change::Put(a, b));
    let got = u.get(&pages, k.as_slice());
    assert(u.has(pages@, k@) == Some(k@));
    assert(got.is_some());
    let old = t.get(&pages, k.as_slice());
    assert(old.is_none());
}

} // verus!
