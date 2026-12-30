//! The proven tree over a file. What is here is not proven: the file, the cache, which pages a
//! commit writes, and when a page's place can be used again.
use super::kv::{self, Each, Engine, Txn};
use anyhow::{Result, ensure};
use proven::{
    format,
    page::Change,
    tree::{Node, Pages, Tree},
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    os::unix::fs::FileExt,
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
};
use vstd::prelude::Ghost;

/// A page's place in the file, which is sparse. Most pages have up to 4 KiB, and one that has a
/// single large entry can have more.
const SLOT: u64 = 1 << 16;
const PAGE: usize = 4096;
const CACHE: usize = 2 << 20;

#[derive(Default)]
struct Cache {
    hot: HashMap<u64, (Arc<Node>, usize)>,
    cold: HashMap<u64, (Arc<Node>, usize)>,
    size: usize,
}
impl Cache {
    fn get(&mut self, id: u64) -> Option<Arc<Node>> {
        if let Some((node, _)) = self.hot.get(&id) {
            return Some(node.clone());
        }
        let (node, size) = self.cold.remove(&id)?;
        self.put(id, node.clone(), size);
        Some(node)
    }
    fn put(&mut self, id: u64, node: Arc<Node>, size: usize) {
        self.size += size;
        self.hot.insert(id, (node, size));
        if self.size > CACHE / 2 {
            self.cold = std::mem::take(&mut self.hot);
            self.size = 0;
        }
    }
    fn forget(&mut self, id: u64) {
        self.cold.remove(&id);
        if let Some((_, size)) = self.hot.remove(&id) {
            self.size -= size;
        }
    }
}
struct Disk {
    file: File,
    next: u64,
    free: Vec<u64>,
    /// Pages that are not in the file yet.
    dirty: HashMap<u64, Arc<Node>>,
    cache: Mutex<Cache>,
}
fn size(node: &Node) -> usize {
    match node {
        Node::Leaf(page) => 5 + page.entries.iter().map(|(k, v)| 8 + k.len() + v.len()).sum::<usize>(),
        Node::Inner(cs) => 5 + cs.iter().map(|(k, _)| 12 + k.len()).sum::<usize>(),
    }
}
impl Pages for Disk {
    fn look(&self, id: u64) -> Arc<Node> {
        if let Some(node) = self.dirty.get(&id) {
            return node.clone();
        }
        if let Some(node) = self.cache.lock().unwrap().get(id) {
            return node;
        }
        let mut b = vec![0; PAGE];
        let n = self.file.read_at(&mut b, id * SLOT).unwrap();
        // A page starts with its own length.
        let len = u32::from_le_bytes(b[..4].try_into().unwrap()) as usize + 4;
        if len > n {
            b.resize(len, 0);
            self.file.read_exact_at(&mut b, id * SLOT).unwrap();
        }
        let node = Arc::new(format::decode(&b[4..len], Ghost::assume_new()));
        self.cache.lock().unwrap().put(id, node.clone(), len);
        node
    }
    fn add(&mut self, node: Node) -> u64 {
        let id = self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        self.dirty.insert(id, Arc::new(node));
        id
    }
    fn full(node: &Node) -> bool {
        size(node) + 4 > PAGE
    }
}
impl Disk {
    /// Write the pages that `new` has, and take back the places of those that only `old` has.
    fn commit(&mut self, old: Option<u64>, new: u64) -> Result<()> {
        let mut dirty = std::mem::take(&mut self.dirty);
        let (mut todo, mut kept) = (vec![new], HashSet::new());
        while let Some(id) = todo.pop() {
            let Some(node) = dirty.remove(&id) else {
                kept.insert(id);
                continue;
            };
            if let Node::Inner(cs) = &*node {
                todo.extend(cs.iter().map(|c| c.1));
            }
            let body = format::encode(&node);
            let mut b = (body.len() as u32).to_le_bytes().to_vec();
            b.extend(body);
            ensure!(b.len() as u64 <= SLOT, "a page of {} bytes", b.len());
            self.file.write_all_at(&b, id * SLOT)?;
            kv::WRITTEN.fetch_add(b.len() as u64, Relaxed);
            self.cache.lock().unwrap().put(id, node, b.len());
        }
        // Those that this transaction made and then replaced.
        self.free.extend(dirty.into_keys());
        let mut todo: Vec<_> = old.into_iter().collect();
        while let Some(id) = todo.pop() {
            if kept.contains(&id) {
                continue;
            }
            if let Node::Inner(cs) = &*self.look(id) {
                todo.extend(cs.iter().map(|c| c.1));
            }
            self.cache.lock().unwrap().forget(id);
            self.free.push(id);
        }
        Ok(())
    }
}
pub struct Own {
    disk: Disk,
    tree: Tree,
}
struct Writing<'a> {
    disk: &'a mut Disk,
    tree: Tree,
}
fn joined(t: u8, k: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(k.len() + 1);
    out.push(t);
    out.extend(k);
    out
}
fn scan(disk: &Disk, tree: &Tree, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()> {
    let (mut at, to) = (joined(t, from), joined(t, to));
    while let Some((k, v)) = tree.next(disk, &at) {
        if k >= to || !each(&k[1..], &v)? {
            break;
        }
        at = k;
        // The next key that there can be.
        at.push(0);
    }
    Ok(())
}
impl Txn for Writing<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.tree.get(self.disk, &joined(t, k)))
    }
    fn put(&mut self, t: u8, k: &[u8], v: &[u8]) -> Result<()> {
        self.tree = self.tree.edit(self.disk, Change::Put(joined(t, k), v.to_vec()));
        Ok(())
    }
    fn del(&mut self, t: u8, k: &[u8]) -> Result<()> {
        self.tree = self.tree.edit(self.disk, Change::Delete(joined(t, k)));
        Ok(())
    }
    fn scan(&mut self, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()> {
        scan(self.disk, &self.tree, t, from, to, each)
    }
}
pub struct Reading<'a>(&'a Own);
impl Txn for Reading<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.0.tree.get(&self.0.disk, &joined(t, k)))
    }
    fn put(&mut self, _: u8, _: &[u8], _: &[u8]) -> Result<()> {
        anyhow::bail!("reading")
    }
    fn del(&mut self, _: u8, _: &[u8]) -> Result<()> {
        anyhow::bail!("reading")
    }
    fn scan(&mut self, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()> {
        scan(&self.0.disk, &self.0.tree, t, from, to, each)
    }
}
impl Own {
    pub fn create(path: &Path) -> Result<Self> {
        let file = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(path)?;
        let mut disk = Disk { file, next: 0, free: vec![], dirty: HashMap::new(), cache: Mutex::default() };
        let tree = Tree::new(&mut disk);
        disk.commit(None, tree.root)?;
        Ok(Self { disk, tree })
    }
    pub fn reading(&self) -> Reading<'_> {
        Reading(self)
    }
}
impl Engine for Own {
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()> {
        let mut tx = Writing { tree: self.tree.same(), disk: &mut self.disk };
        // A failed one leaves pages that nothing names. A real store would drop them.
        f(&mut tx)?;
        let new = tx.tree;
        if new.root != self.tree.root {
            self.disk.commit(Some(self.tree.root), new.root)?;
        }
        self.tree = new;
        Ok(())
    }
    fn read(&self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()> {
        f(&mut Reading(self))
    }
    fn size(&self) -> Result<u64> {
        Ok((self.disk.next - self.disk.free.len() as u64) * PAGE as u64)
    }
}
pub fn open(kind: &str, path: &Path) -> Result<Box<dyn Engine>> {
    ensure!(kind == "own", "no engine {kind}");
    Ok(Box::new(Own::create(path)?))
}
