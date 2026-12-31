//! Ordered key/value stores, and the server's transactions over them.
use super::codec::{self, Edits, TABLES, Table, Val, key, row, row_key, table, text_key, value};
use crate::{batch, cleanup, deltaflow, event, heap, lexidecimal::Viewpoint, turso::cow};
use anyhow::{Context, Result, ensure};
use redb::{ReadableDatabase, ReadableTable};
use std::{
    collections::{BTreeMap, HashMap},
    os::unix::fs::FileExt,
    sync::Arc,
};

pub type Each<'a> = &'a mut dyn FnMut(&[u8], &[u8]) -> Result<bool>;
pub trait Txn {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, t: u8, k: &[u8], v: &[u8]) -> Result<()>;
    fn del(&mut self, t: u8, k: &[u8]) -> Result<()>;
    /// Entries from `from` on, and before `to`, for as long as `each` returns `true`.
    fn scan(&mut self, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()>;
}
pub trait Engine {
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()>;
    fn read(&self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()>;
    fn size(&self) -> Result<u64>;
}

pub static WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A file that is never synced, as Turso's are not here.
#[derive(Debug)]
pub struct Plain(pub std::fs::File);
fn io(e: std::io::Error) -> redb::BackendError {
    e.into()
}
impl redb::StorageBackend for Plain {
    fn len(&self) -> Result<u64, redb::BackendError> {
        Ok(self.0.metadata().map_err(io)?.len())
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.0.read_exact_at(out, at).map_err(io)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.0.set_len(len).map_err(io)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        Ok(())
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        WRITTEN.fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
        self.0.write_all_at(data, at).map_err(io)
    }
}
/// The same over the copy-on-write files that Turso's databases are in.
pub struct Cow(pub Arc<cow::Store>);
impl std::fmt::Debug for Cow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cow")
    }
}
impl redb::StorageBackend for Cow {
    fn len(&self) -> Result<u64, redb::BackendError> {
        self.0.raw_len().map_err(io)
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.0.raw_read(at, out).map_err(io)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.0.raw_set_len(len).map_err(io)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        Ok(())
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        self.0.raw_write(at, data).map_err(io)
    }
}

type Bytes = &'static [u8];
fn name(t: u8) -> String {
    format!("{t:03}")
}
fn joined(t: u8, k: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(k.len() + 1);
    out.push(t);
    out.extend(k);
    out
}
/// The bytes that each engine may cache in this process: 2 MiB unless `SPIKE_CACHE` says otherwise.
pub fn cache() -> usize {
    std::env::var("SPIKE_CACHE").map_or(2 << 20, |n| n.parse().unwrap())
}
/// The size of redb's and SQLite's pages: 4 KiB unless `SPIKE_PAGE` says otherwise.
pub fn page() -> usize {
    std::env::var("SPIKE_PAGE").map_or(4096, |n| n.parse().unwrap())
}
pub struct Redb {
    pub db: redb::Database,
    /// Whether one tree has every table, by a byte before each key.
    pub single: bool,
    pub quick: bool,
}
impl Redb {
    pub fn over(backend: impl redb::StorageBackend, single: bool) -> Result<Self> {
        let mut builder = redb::Builder::new();
        builder.set_cache_size(cache());
        builder.set_page_size(page());
        let db = builder.create_with_backend(backend)?;
        Ok(Self { db, single, quick: false })
    }
    pub fn db_snapshot(&self) -> Result<Reading> {
        Ok(Reading::new(self.db.begin_read()?, self.single))
    }
    pub fn plain(path: &std::path::Path, single: bool) -> Result<Self> {
        let file = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(path)?;
        Self::over(Plain(file), single)
    }
}
struct Writing<'t> {
    txn: &'t redb::WriteTransaction,
    single: bool,
    open: HashMap<u8, redb::Table<'t, Bytes, Bytes>>,
}
impl<'t> Writing<'t> {
    fn table(&mut self, t: u8) -> Result<&mut redb::Table<'t, Bytes, Bytes>> {
        let t = if self.single { 0 } else { t };
        if !self.open.contains_key(&t) {
            let name = name(t);
            let def = redb::TableDefinition::<Bytes, Bytes>::new(&name);
            self.open.insert(t, self.txn.open_table(def)?);
        }
        Ok(self.open.get_mut(&t).unwrap())
    }
}
fn scan_in(
    table: &impl ReadableTable<Bytes, Bytes>,
    single: bool,
    t: u8,
    from: &[u8],
    to: &[u8],
    each: Each,
) -> Result<()> {
    let (a, b);
    let (from, to) = if single {
        (a, b) = (joined(t, from), joined(t, to));
        (&a[..], &b[..])
    } else {
        (from, to)
    };
    for entry in table.range(from..to)? {
        let (k, v) = entry?;
        if !each(&k.value()[single as usize..], v.value())? {
            break;
        }
    }
    Ok(())
}
impl Txn for Writing<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let single = self.single;
        let table = self.table(t)?;
        let found = if single { table.get(&joined(t, k)[..])? } else { table.get(k)? };
        Ok(found.map(|v| v.value().to_vec()))
    }
    fn put(&mut self, t: u8, k: &[u8], v: &[u8]) -> Result<()> {
        let single = self.single;
        let table = self.table(t)?;
        if single { table.insert(&joined(t, k)[..], v)? } else { table.insert(k, v)? };
        Ok(())
    }
    fn del(&mut self, t: u8, k: &[u8]) -> Result<()> {
        let single = self.single;
        let table = self.table(t)?;
        if single { table.remove(&joined(t, k)[..])? } else { table.remove(k)? };
        Ok(())
    }
    fn scan(&mut self, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()> {
        let single = self.single;
        scan_in(self.table(t)?, single, t, from, to, each)
    }
}
/// Do something in a transaction, which is neither committed nor aborted here.
pub fn within(txn: &redb::WriteTransaction, single: bool, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()> {
    f(&mut Writing { txn, single, open: HashMap::new() })
}
pub struct Reading {
    pub txn: redb::ReadTransaction,
    pub single: bool,
    pub open: HashMap<u8, redb::ReadOnlyTable<Bytes, Bytes>>,
}
impl Reading {
    pub fn new(txn: redb::ReadTransaction, single: bool) -> Self {
        Self { txn, single, open: HashMap::new() }
    }
    pub fn table(&mut self, t: u8) -> Result<Option<&redb::ReadOnlyTable<Bytes, Bytes>>> {
        let t = if self.single { 0 } else { t };
        if !self.open.contains_key(&t) {
            let name = name(t);
            let def = redb::TableDefinition::<Bytes, Bytes>::new(&name);
            match self.txn.open_table(def) {
                Ok(table) => self.open.insert(t, table),
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
        }
        Ok(self.open.get(&t))
    }
}
impl Txn for Reading {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let single = self.single;
        let Some(table) = self.table(t)? else { return Ok(None) };
        let found = if single { table.get(&joined(t, k)[..])? } else { table.get(k)? };
        Ok(found.map(|v| v.value().to_vec()))
    }
    fn put(&mut self, _: u8, _: &[u8], _: &[u8]) -> Result<()> {
        anyhow::bail!("reading")
    }
    fn del(&mut self, _: u8, _: &[u8]) -> Result<()> {
        anyhow::bail!("reading")
    }
    fn scan(&mut self, t: u8, from: &[u8], to: &[u8], each: Each) -> Result<()> {
        let single = self.single;
        match self.table(t)? {
            Some(table) => scan_in(table, single, t, from, to, each),
            None => Ok(()),
        }
    }
}
impl Engine for Redb {
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()> {
        let mut txn = self.db.begin_write()?;
        txn.set_quick_repair(self.quick);
        {
            let mut tx = Writing { txn: &txn, single: self.single, open: HashMap::new() };
            f(&mut tx)?;
        }
        txn.commit()?;
        Ok(())
    }
    fn read(&self, f: &mut dyn FnMut(&mut dyn Txn) -> Result<()>) -> Result<()> {
        f(&mut Reading::new(self.db.begin_read()?, self.single))
    }
    fn size(&self) -> Result<u64> {
        let stats = self.db.begin_write()?.stats()?;
        Ok(stats.allocated_pages() * stats.page_size() as u64)
    }
}

/// Put or delete one row and its index entries.
pub fn apply(tx: &mut dyn Txn, id: u8, k: &[u8], v: Option<&[u8]>) -> Result<()> {
    let t = table(id);
    if !t.idx.is_empty() {
        let was = tx.get(id, k)?.map(|v| row(t, k, &v)).transpose()?;
        let now = v.map(|v| row(t, k, v)).transpose()?;
        for (index, cols) in t.idx {
            let entry = |r: &Vec<Val>| key(cols.iter().map(|c| &r[*c]));
            let (was, now) = (was.as_ref().map(entry), now.as_ref().map(entry));
            if was != now {
                if let Some(was) = was {
                    tx.del(*index, &was)?;
                }
                if let Some(now) = now {
                    tx.put(*index, &now, &[])?;
                }
            }
        }
    }
    match v {
        Some(v) => tx.put(id, k, v),
        None => tx.del(id, k),
    }
}
/// Replay an event's edits.
pub fn replay(engine: &mut dyn Engine, edits: &[u8]) -> Result<()> {
    engine.write(&mut |tx| codec::decode(edits, |t, k, v| apply(tx, t, k, v)))
}

/// Keys that start with `prefix`.
pub fn after(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    end.push(0xff);
    end
}
pub struct Rows<'a> {
    pub tx: &'a mut dyn Txn,
    pub edits: Edits,
}
const BASIN: u8 = 1;
const FLOWS: u8 = 2;
const TAILS: u8 = 4;
const LOCKS: u8 = 7;
const RANGES: u8 = 9;
const NODES: u8 = 11;
const SWEEPING: u8 = 14;
const MARKING: u8 = 16;
const EDGES: u8 = 18;
const RETAINED: u8 = 19;
const STAGING: u8 = 20;
const COMPACTIONS: u8 = 22;
fn s(text: impl Into<String>) -> Val {
    Val::Text(text.into())
}
impl Rows<'_> {
    pub fn get(&mut self, t: u8, k: &[&str]) -> Result<Option<Vec<Val>>> {
        let k = text_key(k);
        self.tx.get(t, &k)?.map(|v| row(table(t), &k, &v)).transpose()
    }
    fn put(&mut self, t: u8, new: Vec<Val>) -> Result<()> {
        let t = table(t);
        let (k, v) = (row_key(t, &new), value(t, &new));
        apply(self.tx, t.id, &k, Some(&v))?;
        self.edits.insert((t.id, k), Some(v));
        Ok(())
    }
    fn del(&mut self, t: u8, k: &[&str]) -> Result<()> {
        let k = text_key(k);
        apply(self.tx, t, &k, None)?;
        self.edits.insert((t, k), None);
        Ok(())
    }
    fn any(&mut self, t: u8, prefix: &[&str]) -> Result<bool> {
        let k = text_key(prefix);
        let mut any = false;
        self.tx.scan(t, &k, &after(&k), &mut |_, _| {
            any = true;
            Ok(false)
        })?;
        Ok(any)
    }
    /// Up to `limit` nodes that a retainer holds, in order.
    pub fn held(&mut self, retainer: &str, limit: usize) -> Result<Vec<String>> {
        let k = text_key(&[retainer]);
        let mut found = vec![];
        if limit > 0 {
            self.tx.scan(RETAINED, &k, &after(&k), &mut |k, _| {
                found.push(codec::read_key(k)?[1].text().to_owned());
                Ok(found.len() < limit)
            })?;
        }
        Ok(found)
    }
    fn end(&mut self, milestone: &str) -> Result<()> {
        let one = Val::Int(1);
        self.put(BASIN, vec![one.clone(), s(milestone)])?;
        self.put(40, vec![one.clone(), s(milestone)])?;
        let kernel = table(41);
        let k = key([&one]);
        let mut state = row(kernel, &k, &self.tx.get(41, &k)?.context("no kernel_state")?)?;
        state[2] = s(milestone);
        self.put(41, state)
    }

    /// `turso::commit`.
    fn commit<'m>(
        &mut self,
        upstream: &str,
        markers: impl IntoIterator<Item = (&'m String, &'m event::Marker)>,
        ranges: &[event::BlobRange],
    ) -> Result<()> {
        let now = cleanup::now()?;
        for (flow, marker) in markers {
            let viewpoint = marker.validate()?;
            let owner = heap::marker_retainer(flow, &viewpoint);
            for id in &marker.edges {
                let proof = marker.verified.get(id).context("unverified marker edge")?;
                let mut node = self.get(NODES, &[id])?.context("no such node")?;
                fresh(&node, proof)?;
                node[3] = s(proof.etag.clone());
                self.put(NODES, node)?;
                if self.get(EDGES, &[id, &owner])?.is_none() {
                    self.put(EDGES, vec![s(id.clone()), s(owner.clone())])?;
                }
            }
            let place = [flow.as_str(), &marker.viewpoint];
            if self.get(MARKING, &place)?.is_none() {
                self.put(MARKING, vec![s(place[0]), s(place[1]), s(upstream), s(now.clone())])?;
            }
            let was = self.get(FLOWS, &[flow])?;
            let mut row = was.unwrap_or_else(|| new_flow(flow));
            row[1] = s(place[1]);
            self.put(FLOWS, row)?;
            if self.get(STAGING, &[flow])?.is_some_and(|r| r[1].text() == place[1]) {
                self.del(STAGING, &[flow])?;
            }
            if self.get(SWEEPING, &place)?.is_none() {
                self.put(SWEEPING, vec![s(place[0]), s(place[1]), s(now.clone())])?;
            }
        }
        for range in ranges {
            if range.viewpoint == Viewpoint::first() {
                let lock = self.get(LOCKS, &[&heap::branch_holder(&range.flow)])?;
                ensure!(lock.is_none(), "branches are not ported");
            }
            let end = |of: fn(&deltaflow::Leases) -> &Vec<u8>| {
                range.leases.as_ref().map_or(Val::Null, |l| Val::Blob(of(l).clone()))
            };
            self.put(RANGES, vec![
                s(range.flow.clone()),
                s(range.viewpoint.lexidecimal()),
                s(upstream),
                Val::Int(range.offset as i64),
                Val::Int(range.length as i64),
                s(range.sha384.clone()),
                s(crate::lexidecimal::encode(&range.covers.clone().into())),
                end(|l| &l.min),
                end(|l| &l.max),
            ])?;
        }
        Ok(())
    }
    fn tail(&mut self, flow: &str, row: &deltaflow::Row) -> Result<()> {
        let was = self.get(TAILS, &[flow])?;
        let mut new = was.unwrap_or_else(|| {
            let mut new = vec![Val::Null; 9];
            (new[0], new[6], new[7], new[8]) = (s(flow), s("0zg0"), s("0"), s("00000000"));
            new
        });
        new[1] = s(deltaflow::positive(&row.at.milestone));
        new[2] = Val::Blob(row.at.update.clone());
        new[3] = Val::Blob(row.strength.clone());
        new[4] = s(row.coordinate.to_string());
        new[5] = s(crate::checksum::format(row.crc32c));
        self.put(TAILS, new)
    }
    /// `plan_heap` and `transact_heap`, in one pass, for requests that nothing refuses.
    fn reserve(&mut self, request: &heap::Request) -> Result<()> {
        let now = cleanup::now()?;
        let mut stages = BTreeMap::new();
        for retainer in &request.retainers {
            let flow = retainer.flow();
            match retainer {
                heap::Retainer::Stage { viewpoint, .. } => {
                    let at = self.get(FLOWS, &[flow])?;
                    let at = at.map_or(Ok(Viewpoint::default()), |r| Viewpoint::parse(r[1].text()))?;
                    ensure!(at.next() == *viewpoint, "refused");
                    stages.insert(flow, viewpoint);
                }
                heap::Retainer::Lease { strength, .. } => {
                    ensure!(self.get(FLOWS, &[flow])?.is_some(), "refused");
                    if let Some(c) = self.get(COMPACTIONS, &[flow])? {
                        ensure!(c[3] <= Val::Blob(strength.clone()), "refused");
                    }
                }
            }
        }
        for (flow, viewpoint) in stages {
            if self.get(FLOWS, &[flow])?.is_none() {
                self.put(FLOWS, new_flow(flow))?;
            }
            let was = self.get(STAGING, &[flow])?;
            let opened = was.map_or(s(now.clone()), |r| r[2].clone());
            self.put(STAGING, vec![s(flow), s(viewpoint.decimal()), opened, s(now.clone())])?;
        }
        for rooted in request.nodes.iter() {
            let rooted = rooted.as_ref().map_err(|e| anyhow::anyhow!(e.code))?;
            let node = &rooted.node;
            let current = self.get(NODES, &[&node.id])?;
            if let Some(current) = &current {
                ensure!(current[6].text().is_empty(), "refused");
                if rooted.known {
                    let proof = request.proofs.get(&node.id).context("unverified")?;
                    let proof = proof.as_ref().map_err(|e| anyhow::anyhow!(e.code))?;
                    fresh(current, proof)?;
                    if current[3].text().is_empty() {
                        let mut row = current.clone();
                        row[3] = s(proof.etag.clone());
                        self.put(NODES, row)?;
                    }
                } else {
                    let edges = self.held(&node.id, usize::MAX)?;
                    ensure!(edges.iter().eq(&node.edges), "refused");
                }
            } else {
                ensure!(!rooted.known, "refused");
                for id in &node.edges {
                    let proof = request.proofs.get(id).context("unverified")?;
                    let proof = proof.as_ref().map_err(|e| anyhow::anyhow!(e.code))?;
                    let mut child = self.get(NODES, &[id])?.context("no such child")?;
                    fresh(&child, proof)?;
                    if child[3].text().is_empty() {
                        child[3] = s(proof.etag.clone());
                        self.put(NODES, child)?;
                    }
                }
                self.put(NODES, vec![
                    s(node.id.clone()),
                    Val::Int(node.length as i64),
                    s(now.clone()),
                    s(""),
                    s(""),
                    s(uuid::Uuid::new_v4().to_string()),
                    s(""),
                    s(""),
                    s(serde_json::to_string(&node.context)?),
                ])?;
                for child in &node.edges {
                    self.put(EDGES, vec![s(child.clone()), s(node.id.clone())])?;
                }
            }
            for root in &rooted.roots {
                let retainer = request.retainers[*root].key();
                if self.get(EDGES, &[&node.id, &retainer])?.is_none() {
                    self.put(EDGES, vec![s(node.id.clone()), s(retainer)])?;
                }
            }
        }
        Ok(())
    }
    fn release(&mut self, nodes: Vec<String>, retainer: &str, at: &str) -> Result<()> {
        for id in nodes {
            self.del(EDGES, &[&id, retainer])?;
            if !self.any(EDGES, &[&id])?
                && let Some(mut node) = self.get(NODES, &[&id])?
                && node[6].text().is_empty()
            {
                node[6] = s(at);
                self.put(NODES, node)?;
            }
        }
        Ok(())
    }
    /// `plan_cleanup` and `transact_cleanup`.
    fn clean(&mut self, command: &cleanup::Command) -> Result<()> {
        let (mut budget, at) = (command.edge_limit, &command.freed_at);
        for task in &command.tasks {
            let place = [task.flow.as_str(), &task.viewpoint];
            if budget == 0 {
                break;
            }
            let Some(mut row) = self.get(SWEEPING, &place)? else { continue };
            let owner = heap::retainer(&task.flow, &Viewpoint::parse(&task.viewpoint)?);
            let nodes = self.held(&owner, budget)?;
            budget -= nodes.len();
            self.release(nodes, &owner, at)?;
            if self.held(&owner, 1)?.is_empty() {
                self.del(SWEEPING, &place)?;
            } else {
                row[2] = s(at.clone());
                self.put(SWEEPING, row)?;
            }
        }
        let is = |row: &Option<Vec<Val>>, node: &cleanup::Freed| {
            row.as_ref().is_some_and(|r| {
                r[5].text() == node.revision && r[6].text() == node.freed && !node.freed.is_empty()
            })
        };
        for parent in &command.detaching {
            if budget > 0 && is(&self.get(NODES, &[&parent.id])?, parent) {
                let nodes = self.held(&parent.id, budget)?;
                budget -= nodes.len();
                self.release(nodes, &parent.id, at)?;
            }
        }
        for node in &command.erased {
            if is(&self.get(NODES, &[&node.id])?, node)
                && !self.any(EDGES, &[&node.id])?
                && self.held(&node.id, 1)?.is_empty()
            {
                self.del(NODES, &[&node.id])?;
            }
        }
        Ok(())
    }
}
fn new_flow(flow: &str) -> Vec<Val> {
    let revision = s(uuid::Uuid::new_v4().to_string());
    vec![s(flow), s("0"), revision, Val::Null, Val::Null, Val::Null]
}
fn fresh(node: &[Val], proof: &heap::Child) -> Result<()> {
    ensure!(
        node[5].text() == proof.revision
            && node[1] == Val::Int(proof.length as i64)
            && node[6].text().is_empty()
            && !proof.etag.is_empty()
            && (node[3].text().is_empty() || node[3].text() == proof.etag),
        "child changed"
    );
    Ok(())
}

/// What a server does for one event.
pub enum Work<'a> {
    Batch(&'a [event::Command]),
    Heap(&'a heap::Request),
    Clean(&'a cleanup::Command),
}
/// Batches are decided against what is there, as `Draft` does over Turso.
struct Past<'a>(std::cell::RefCell<Rows<'a>>);
impl batch::Before for Past<'_> {
    fn place(&self, flow: &str) -> Result<event::Place> {
        let mut rows = self.0.borrow_mut();
        let at = rows.get(FLOWS, &[flow])?;
        let at = at.map_or(Ok(Viewpoint::default()), |r| Viewpoint::parse(r[1].text()))?;
        if at.is_none() {
            return Ok(Default::default());
        }
        let place = rows.get(RANGES, &[flow, &at.lexidecimal()])?.context("no marker")?;
        let covers = crate::lexidecimal::decode(place[6].text())?.to_biguint().context("negative")?;
        Ok(event::Place { viewpoint: at, covers })
    }
    fn tail(&self, flow: &str) -> Result<Option<deltaflow::Row>> {
        let mut rows = self.0.borrow_mut();
        let blob = |v: &Val| match v {
            Val::Blob(b) => b.clone(),
            _ => vec![],
        };
        let Some(r) = rows.get(TAILS, &[flow])? else {
            let flow = rows.get(FLOWS, &[flow])?;
            return Ok(flow.map(|r| deltaflow::Row { strength: blob(&r[5]), ..Default::default() }));
        };
        Ok(Some(deltaflow::Row {
            at: deltaflow::Position {
                milestone: crate::lexidecimal::decode(r[1].text())?.to_biguint().context("negative")?,
                update: blob(&r[2]),
            },
            strength: blob(&r[3]),
            coordinate: r[4].text().parse()?,
            crc32c: crate::checksum::parse(r[5].text())?,
        }))
    }
    fn is_branch(&self, flow: &str) -> Result<bool> {
        let row = self.0.borrow_mut().get(FLOWS, &[flow])?;
        Ok(row.is_some_and(|r| r[3] != Val::Null))
    }
    fn strength(&self, _: &str, _: &num_bigint::BigUint) -> Result<Vec<u8>> {
        Ok(vec![])
    }
}
/// Decide and do it, and encode an event of it.
pub fn produce(
    engine: &mut dyn Engine,
    milestone: &num_bigint::BigUint,
    parent: Option<&str>,
    work: &Work,
) -> Result<(Edits, Vec<u8>)> {
    let mut edits = Edits::new();
    let mut chunks = event::FlowChunks::new(&[])?;
    let text = milestone.to_string();
    engine.write(&mut |tx| {
        let mut rows = Rows { tx, edits: Edits::new() };
        match work {
            Work::Batch(commands) => {
                for command in *commands {
                    chunks.append_command(command)?;
                }
                let past = Past(rows.into());
                let draft = batch::Draft::replay(commands.to_vec(), &past)?;
                rows = past.0.into_inner();
                let upstream = crate::lexidecimal::encode(&milestone.clone().into());
                rows.commit(&upstream, draft.markers(), chunks.ranges())?;
                for (flow, row) in draft.spike_rows() {
                    rows.tail(flow, row)?;
                }
            }
            Work::Heap(request) => rows.reserve(request)?,
            Work::Clean(command) => rows.clean(command)?,
        }
        rows.end(&text)?;
        edits = std::mem::take(&mut rows.edits);
        Ok(())
    })?;
    let bytes = event_of(chunks, milestone, parent, &codec::encode(&edits))?;
    event::entry_digest(&bytes)?;
    Ok((edits, bytes))
}
#[derive(serde::Serialize)]
struct Ingest<'a> {
    base: String,
    edits: &'a serde_bytes::Bytes,
    milestone: &'a str,
    parent: Option<&'a str>,
    version: &'a str,
}
/// An event as today's, with these edits in place of Turso's.
pub fn event_of(
    chunks: event::FlowChunks,
    milestone: &num_bigint::BigUint,
    parent: Option<&str>,
    edits: &[u8],
) -> Result<Vec<u8>> {
    let milestone = milestone.to_string();
    chunks.finish_body(&Ingest {
        base: milestone.clone(),
        edits: serde_bytes::Bytes::new(edits),
        milestone: &milestone,
        parent,
        version: "kv/1",
    })
}
/// The edits that such an event has.
pub fn edits_of(bytes: &[u8]) -> Result<&[u8]> {
    let content = event::envelope(bytes)?.content;
    let frames = crate::envbuf::all(content)?;
    let ingest = &frames[frames.len() - 2];
    let body = event::tuple(ingest.content)?.index(3)?.get_map()?;
    Ok(body.index("edits")?.get_blob()?.0)
}

/// Everything there is, in order, to compare or to back up.
pub fn dump(engine: &dyn Engine, each: &mut dyn FnMut(&Table, &[u8], &[u8]) -> Result<()>) -> Result<()> {
    engine.read(&mut |tx| {
        for t in TABLES {
            tx.scan(t.id, &[], &[0xff], &mut |k, v| {
                each(t, k, v)?;
                Ok(true)
            })?;
        }
        Ok(())
    })
}
