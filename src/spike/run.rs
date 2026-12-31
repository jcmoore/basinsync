//! Workloads through the server's own `Stager`, and their replay by each engine.
use super::{
    codec::{self, Edits, Val, table},
    kv::{self, Engine, Redb, Work},
};
use crate::{
    cleanup, compaction,
    deltaflow::{Append, Request, encode},
    envbuf, event, heap,
    lexidecimal::Viewpoint,
    promotion, timeline,
    turso::{self, cow},
};
use anyhow::{Context, Result, ensure};
use num_bigint::BigUint;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Recorder {
    stager: timeline::Stager,
    snapshot: Option<timeline::Snapshot>,
    engine: Redb,
    out: BufWriter<File>,
    table: BufWriter<File>,
    checked: usize,
}
/// The columns that are random, or the time.
fn mask(edits: &Edits) -> Result<Edits> {
    let mut out = Edits::new();
    for ((id, k), v) in edits {
        let v = v.as_ref().map(|v| -> Result<_> {
            let t = table(*id);
            let mut row = codec::row(t, k, v)?;
            let hidden: &[usize] = match id {
                2 => &[2],
                11 => &[2, 5, 6],
                14 => &[2],
                16 => &[3],
                20 => &[2, 3],
                _ => &[],
            };
            for n in hidden {
                if !row[*n].text().is_empty() {
                    row[*n] = Val::from("*");
                }
            }
            Ok(codec::value(t, &row))
        });
        out.insert((*id, k.clone()), v.transpose()?);
    }
    Ok(out)
}
impl Recorder {
    fn step(
        &mut self,
        label: &str,
        commands: &[event::Command],
        work: Option<Work>,
        prepare: impl FnOnce(&mut timeline::Stager) -> Result<Option<timeline::Prepared>>,
    ) -> Result<bool> {
        let before = self.stager.prefix();
        super::take();
        let start = Instant::now();
        let prepared = prepare(&mut self.stager)?;
        let turso = start.elapsed();
        let Some(prepared) = prepared else { return Ok(false) };
        let phases = super::take();
        let event::Entry::Wal { edit, kernel, .. } = event::decode_entry(prepared.bytes())? else {
            unreachable!()
        };
        let kernel = kernel.context("no kernel edit")?;
        // Take the edits from the logical frames, and make an event of them.
        let start = Instant::now();
        let mut edits = Edits::new();
        let mut stats = codec::extract(0, &edit.logical.frames[0].0, &mut edits)?;
        let more = codec::extract(1, &kernel.logical.frames[0].0, &mut edits)?;
        stats.index_bytes += more.index_bytes;
        let encoded = codec::encode(&edits);
        let mut chunks = event::FlowChunks::new(&[])?;
        for command in commands {
            chunks.append_command(command)?;
        }
        let bytes = kv::event_of(chunks, prepared.milestone(), before.digest(), &encoded)?;
        event::entry_digest(&bytes)?;
        let derive = start.elapsed();
        ensure!(kv::edits_of(&bytes)? == encoded, "edits changed in their event");
        // Old rows, as a leader would get them: from the version before, which it still has.
        let mut old = [None; 5];
        if let Some(snapshot) = &self.snapshot {
            let read = |rows: &[turso::Rows; 2]| -> Result<super::zset::Changes> {
                super::zset::changes(&edits, |t, k| old_row(&rows[table(t).db as usize], table(t), k))
            };
            let start = Instant::now();
            let views = [&snapshot.view, snapshot.kernel_view.as_ref().context("no kernel view")?];
            let rows = [turso::Rows::of(views[0].connect()?), turso::Rows::of(views[1].connect()?)];
            old[0] = Some(us(start));
            let made = read(&rows)?;
            old[1] = Some(us(start));
            let start = Instant::now();
            ensure!(read(&rows)? == made, "a version changed");
            old[2] = Some(us(start));
            let mut past = self.engine.db_snapshot()?;
            let start = Instant::now();
            let again = super::zset::changes(&edits, |t, k| kv::Txn::get(&mut past, t, k))?;
            old[3] = Some(us(start));
            ensure!(again == made, "old rows differ");
            let start = Instant::now();
            std::hint::black_box(super::zset::pack(&made)?);
            old[4] = Some(us(start));
        }
        // Do the same over key/value tables, and check that it comes to the same.
        let mut native = None;
        let changing = |engine: &Redb, edits: Edits| -> Result<Edits> {
            let mut out = Edits::new();
            engine.read(&mut |tx| {
                for ((t, k), v) in &edits {
                    if tx.get(*t, k)? != *v {
                        out.insert((*t, k.clone()), v.clone());
                    }
                }
                Ok(())
            })?;
            Ok(out)
        };
        let expected = changing(&self.engine, edits.clone())?;
        let extra = {
            let engine = &self.engine;
            let mut extra = 0;
            engine.read(&mut |tx| {
                let cell = std::cell::RefCell::new(&mut *tx);
                extra = codec::index_bytes(&edits, |t, k| cell.borrow_mut().get(t, k))?;
                Ok(())
            })?;
            extra
        };
        if let Some(work) = work {
            // A reader keeps what was there, to compare.
            let past = self.engine.db_snapshot()?;
            let start = Instant::now();
            let (made, _) = kv::produce(&mut self.engine, prepared.milestone(), before.digest(), &work)?;
            native = Some(start.elapsed());
            let mut found = Edits::new();
            let mut past = past;
            for ((t, k), v) in made {
                if kv::Txn::get(&mut past, t, &k)? != v {
                    found.insert((t, k), v);
                }
            }
            let (a, b) = (mask(&found)?, mask(&expected)?);
            if a != b {
                for (k, v) in &a {
                    if b.get(k) != Some(v) {
                        eprintln!("ported {} {:?} {:?}", k.0, codec::read_key(&k.1)?, v.as_ref().map(|v| codec::row(table(k.0), &k.1, v)));
                    }
                }
                for (k, v) in &b {
                    if a.get(k) != Some(v) {
                        eprintln!("turso {} {:?} {:?}", k.0, codec::read_key(&k.1)?, v.as_ref().map(|v| codec::row(table(k.0), &k.1, v)));
                    }
                }
                anyhow::bail!("{label}: the ported transaction differs");
            }
            self.checked += 1;
        }
        kv::replay(&mut self.engine, &encoded)?;
        let size = |edit: &turso::wal::Edit| {
            let physical: usize = edit.physical.segments.iter().map(|s| s.0.len()).sum();
            let pages: usize = edit.physical.segments.iter().map(|s| (s.0.len() - 32) / (turso::PAGE_SIZE + 24)).sum();
            (edit.logical.frames[0].0.len() + 56, physical, pages)
        };
        let (main, kern) = (size(&edit), size(&kernel));
        let packed = |b: &[u8]| -> Result<usize> { Ok(zstd::bulk::compress(b, 3)?.len()) };
        if !label.starts_with("seed") {
            serde_json::to_writer(&mut self.table, &serde_json::json!({
                "label": label, "event": prepared.bytes().len(), "event_zstd": packed(prepared.bytes())?,
                "kv_event": bytes.len(), "kv_event_zstd": packed(&bytes)?,
                "logical": main.0 + kern.0, "physical": main.1 + kern.1, "pages": main.2 + kern.2,
                "kernel_physical": kern.1,
                "edits": encoded.len(), "edits_zstd": packed(&encoded)?, "edit_rows": edits.len(),
                "index_bytes": extra, "logical_index_bytes": stats.index_bytes,
                "turso_us": turso.as_secs_f64() * 1e6, "derive_us": derive.as_secs_f64() * 1e6,
                "old_open_us": old[0], "old_us": old[1], "old_kept_us": old[2], "old_redb_us": old[3], "pack_us": old[4],
                "native_us": native.map(|t| t.as_secs_f64() * 1e6),
                "phases_us": phases.iter().map(|(k, v)| (k.to_string(), *v as f64 / 1e3)).collect::<BTreeMap<_, _>>(),
            }))?;
            self.table.write_all(b"\n")?;
        }
        for part in [label.as_bytes(), prepared.bytes(), &bytes] {
            self.out.write_all(&(part.len() as u32).to_le_bytes())?;
            self.out.write_all(part)?;
        }
        self.snapshot = prepared.snapshot();
        Ok(true)
    }

    fn commit(&mut self, label: &str, markers: Vec<(String, usize, BTreeSet<String>)>) -> Result<()> {
        let mut next = BTreeMap::new();
        let mut commands = vec![];
        for (n, (flow, length, edges)) in markers.into_iter().enumerate() {
            let viewpoint = match next.get(&flow) {
                Some(last) => Viewpoint::next(last),
                None => self.stager.expected(&flow)?,
            };
            next.insert(flow.clone(), viewpoint.clone());
            let mut proofs = heap::Proofs::new();
            self.stager.inspect_children(&edges, &mut proofs)?;
            let verified = proofs.into_iter().map(|(id, proof)| {
                let mut child = proof.map_err(|e| anyhow::anyhow!(e.code))?;
                if child.etag.is_empty() {
                    child.etag = etag(&id);
                }
                Ok((id, child))
            });
            let blob = noise(length, n as u64 ^ (self.checked as u64) << 20);
            let marker = event::Marker {
                leases: None,
                covers: "0".into(),
                context: Default::default(),
                edges,
                verified: verified.collect::<Result<_>>()?,
                viewpoint: viewpoint.decimal(),
                sha384: event::digest(&blob),
                blob,
            };
            commands.push(event::FlowCommand { markers: [(flow, marker)].into() });
        }
        let all: Vec<_> = commands.iter().cloned().map(event::Command::Commit).collect();
        self.step(label, &all, Some(Work::Batch(&all)), |s| s.prepare(commands).map(Some))?;
        Ok(())
    }
    fn deltas(&mut self, label: &str, flows: &[String], each: usize) -> Result<()> {
        let mut draft = crate::batch::Draft::default();
        let mut commands = vec![];
        for n in 0..each {
            for flow in flows {
                let at = draft.tail(flow, &self.stager)?.context("no such Flow")?.at;
                let bytes = noise(256, n as u64 ^ at.milestone.iter_u64_digits().next().unwrap_or(0) << 8);
                let append = Append {
                    update: uuid::Uuid::new_v4().as_bytes().to_vec(),
                    at,
                    events: vec![envbuf::nest(&envbuf::wrap(&bytes)?)?],
                    leases: None,
                    strength: vec![],
                };
                let request = Request::decode(encode(&[(flow.clone(), append)].into())?)?;
                commands.push(event::Command::Deltaflow(request.clone()));
                ensure!(draft.append(request, &self.stager)? == crate::batch::Verdict::Accepted);
            }
        }
        self.step(label, &commands, Some(Work::Batch(&commands)), |s| s.prepare_batch(&draft).map(Some))?;
        Ok(())
    }
    fn reserve(&mut self, label: &str, retainers: Vec<heap::Retainer>, nodes: Vec<heap::Node>, known: bool) -> Result<()> {
        let roots: BTreeSet<_> = (0..retainers.len()).collect();
        let nodes = nodes.into_iter().map(|node| Ok(heap::Rooted { roots: roots.clone(), node, known }));
        let mut request = heap::Request { retainers, nodes: nodes.collect(), proofs: Default::default() };
        self.stager.inspect_heap(&mut request)?;
        for (id, proof) in &mut request.proofs {
            if let Ok(child) = proof && child.etag.is_empty() {
                child.etag = etag(id);
            }
        }
        let work = Some(Work::Heap(&request));
        self.step(label, &[], work, |s| {
            let (prepared, outcome) = s.prepare_heap(&request)?;
            ensure!(outcome.errors.is_empty() && outcome.retainers.is_empty(), "{:?}", outcome.errors);
            Ok(prepared)
        })?;
        Ok(())
    }
    fn clean(&mut self, label: &str, tasks: usize, edges: usize, nodes: usize, most: usize) -> Result<usize> {
        let mut done = 0;
        while done < most {
            let work = cleanup::scan(self.snapshot.as_ref().unwrap(), tasks, nodes)?;
            let command = |tasks, erased, detaching| -> Result<_> {
                Ok(cleanup::Command { tasks, erased, detaching, freed_at: cleanup::now()?, edge_limit: edges })
            };
            let command = match label {
                "erase" => command(vec![], work.freed, vec![])?,
                _ if !work.tasks.is_empty() => command(work.tasks, vec![], vec![])?,
                _ => command(vec![], vec![], work.detaching)?,
            };
            if command.tasks.is_empty() && command.erased.is_empty() && command.detaching.is_empty() {
                break;
            }
            if !self.step(label, &[], Some(Work::Clean(&command)), |s| s.prepare_cleanup(command.clone()))? {
                break;
            }
            done += 1;
        }
        Ok(done)
    }
    /// Mark, promote and sign, `limit` at a time.
    fn promote(&mut self, label: &str, limit: usize, most: usize) -> Result<()> {
        for _ in 0..most {
            let work = promotion::scan(self.snapshot.as_ref().unwrap(), limit, limit)?;
            let at = cleanup::now()?;
            let signed = work.ready.into_iter().map(promotion::ConfirmedSign::simulated).collect();
            let commands = [
                work.marking,
                promotion::Command { promoted: work.promote, at: at.clone(), ..Default::default() },
                promotion::Command { signed, at, ..Default::default() },
            ];
            let mut changed = false;
            for command in commands {
                changed |= self.step(label, &[], None, |s| s.prepare_promotion(command))?;
            }
            if !changed {
                break;
            }
        }
        Ok(())
    }
}
fn etag(id: &str) -> String {
    format!("\"{:x}\"", md5::compute(id))
}
/// Bytes that do not compress.
fn noise(length: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e3779b97f4a7c15) | 1;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u8
    };
    (0..length).map(next).collect()
}
fn flow(n: usize) -> String {
    format!("workspace-{:08x}.document-{n:06}", (n as u32).wrapping_mul(0x9e3779b9))
}
fn node(height: u64, token: &str, length: u64, edges: BTreeSet<String>) -> heap::Node {
    let id = heap::node_id(height, 0, token.as_bytes(), length);
    heap::Node { context: Default::default(), id, length, edges }
}
fn stage(flow: &str, viewpoint: Viewpoint) -> heap::Retainer {
    heap::Retainer::Stage { flow: flow.into(), viewpoint }
}
fn leaves(tag: &str) -> Vec<heap::Node> {
    let leaf = |n: usize| node(0, &format!("{tag}/{n}"), 5 << 20 | n as u64, Default::default());
    (0..64).map(leaf).collect()
}

pub fn record(dir: &Path, flows: usize) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut r = Recorder {
        stager: timeline::State::default().into_stager(),
        snapshot: None,
        engine: Redb::plain(&dir.join("lockstep.redb"), true)?,
        out: BufWriter::new(File::create(dir.join("events.bin"))?),
        table: BufWriter::new(File::create(dir.join("events.jsonl"))?),
        checked: 0,
    };
    // What the databases begin with is in no logical frame.
    r.engine.write(&mut |tx| genesis(tx))?;
    let none = BTreeSet::new();
    for first in (0..flows).step_by(256) {
        let markers = (first..flows.min(first + 256)).map(|n| (flow(n), 64, none.clone()));
        r.commit("seed-commit", markers.collect())?;
    }
    r.clean("seed-sweep", 4096, 4096, 1, usize::MAX)?;
    r.promote("seed-promote", 4096, usize::MAX)?;
    let uploads = (flows / 32).max(16);
    let mut graphs = vec![];
    for n in 0..uploads {
        let (name, tag) = (flow(n), format!("seed/{n}"));
        let next = r.stager.expected(&name)?;
        let nodes = leaves(&tag);
        let ids: BTreeSet<_> = nodes.iter().map(|n| n.id.clone()).collect();
        r.reserve("seed-leaves", vec![stage(&name, next.clone())], nodes.clone(), false)?;
        let parent = node(1, &tag, 9000, ids);
        r.reserve("seed-parent", vec![stage(&name, next)], vec![parent.clone()], false)?;
        r.commit("seed-root", vec![(name, 64, [parent.id.clone()].into())])?;
        graphs.push((nodes, parent));
    }
    r.clean("seed-sweep", 4096, 4096, 1, usize::MAX)?;
    r.promote("seed-promote", 4096, usize::MAX)?;

    let pick = |n: usize| flow(n.wrapping_mul(7919) % flows);
    for n in 0..200 {
        r.commit("commit-1", vec![(pick(n), 1024, none.clone())])?;
    }
    for round in 0..20 {
        let markers = (0..256.min(flows)).map(|n| (pick(1000 + round * 256 + n), 1024, none.clone()));
        r.commit("commit-256", markers.collect())?;
    }
    for n in 0..200 {
        r.deltas("deltaflow-1", &[pick(n % 64)], 1)?;
    }
    for _ in 0..40 {
        let flows: Vec<_> = (0..64).map(pick).collect();
        r.deltas("deltaflow-256", &flows, 4)?;
    }
    r.clean("sweep-16-commits", 16, 256, 1, usize::MAX)?;
    let mut fresh = vec![];
    for n in 0..60 {
        let (name, tag) = (flow(n), format!("new/{n}"));
        let next = r.stager.expected(&name)?;
        let nodes = leaves(&tag);
        let ids: BTreeSet<_> = nodes.iter().map(|n| n.id.clone()).collect();
        r.reserve("upload-64-leaves", vec![stage(&name, next.clone())], nodes, false)?;
        let parent = node(1, &tag, 9000, ids);
        r.reserve("upload-parent-64-edges", vec![stage(&name, next)], vec![parent.clone()], false)?;
        fresh.push((name, parent));
    }
    // A Flow to compact: many leases, and many markers that each retain a node.
    let big = flow(1);
    let strength = |n: usize| (n as u64).to_be_bytes().to_vec();
    let lease = |n| heap::Retainer::Lease { flow: big.clone(), strength: strength(n) };
    for n in 0..60 {
        let (nodes, _) = &graphs[n % graphs.len()];
        r.reserve("lease-renewal-64", vec![lease(n)], nodes.clone(), true)?;
    }
    for n in 0..200 {
        let (nodes, _) = &graphs[n % graphs.len()];
        r.reserve("lease-renewal-1", vec![lease(100 + n)], nodes[..1].to_vec(), true)?;
    }
    for (n, (name, parent)) in fresh.into_iter().enumerate() {
        // Half of the uploads are abandoned.
        let edges = if n % 2 == 0 { [parent.id].into() } else { none.clone() };
        r.commit("commit-1-root", vec![(name, 1024, edges)])?;
    }
    r.clean("sweep-uploads", 16, 256, 1, usize::MAX)?;
    r.clean("sweep-uploads", 16, 256, 32, usize::MAX)?;
    r.clean("erase", 1, 1, 32, usize::MAX)?;
    for n in 0..8 {
        let (nodes, _) = &graphs[n % graphs.len()];
        let markers = nodes.iter().map(|n| (big.clone(), 64, [n.id.clone()].into()));
        r.commit("seed-history", markers.collect())?;
    }
    r.clean("seed-sweep", 4096, 4096, 1, usize::MAX)?;
    r.promote("promote-256", 256, usize::MAX)?;
    let through = r.stager.expected(&big)?;
    let through = Viewpoint::parse(&(through.decimal().parse::<u64>()? - 1).to_string())?;
    let recheck = compaction::after(Duration::from_secs(3600))?;
    let mut compact = |label: &str, step: compaction::Step| -> Result<bool> {
        let command = compaction::Command { flow: big.clone(), step, at: cleanup::now()?, edge_limit: 256 };
        r.step(label, &[], None, |s| s.prepare_compaction(&command))
    };
    ensure!(compact("compaction-begin", compaction::Step::Ask { viewpoint: through.clone(), recheck: recheck.clone() })?);
    ensure!(compact("compaction-begin", compaction::Step::Begin {
        viewpoint: through.clone(), floor: strength(1000), kept: vec![], recheck: recheck.clone(),
    })?);
    let erasure = Viewpoint::default();
    while compact("compaction-markers", compaction::Step::Markers { erasure: erasure.clone(), through: through.clone() })? {}
    while compact("compaction-leases", compaction::Step::Leases)? {}
    ensure!(compact("compaction-begin", compaction::Step::Done { erasure, recheck })?);
    r.out.flush()?;
    r.table.flush()?;
    // Both now have the same rows.
    let rows = same(r.snapshot.as_ref().unwrap(), &r.engine)?;
    eprintln!("{} transactions ported alike; {rows} rows are the same", r.checked);
    Ok(())
}
/// What `record` never does: nodes with a context, and BulkOrders, whose manifests can be long.
pub fn wide(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut r = Recorder {
        stager: timeline::State::default().into_stager(),
        snapshot: None,
        engine: Redb::plain(&dir.join("lockstep.redb"), true)?,
        out: BufWriter::new(File::create(dir.join("events.bin"))?),
        table: BufWriter::new(File::create(dir.join("events.jsonl"))?),
        checked: 0,
    };
    r.engine.write(&mut |tx| genesis(tx))?;
    let none = BTreeSet::new();
    r.commit("seed-commit", (0..256).map(|n| (flow(n), 64, none.clone())).collect())?;
    r.clean("seed-sweep", 4096, 4096, 1, usize::MAX)?;
    r.promote("seed-promote", 4096, usize::MAX)?;
    // The most that S3 metadata may have is 1,024 bytes, names and `ctx-` included.
    for (size, bytes) in [("context-100", 100), ("context-1000", 1000)] {
        let label = |what: &str| format!("{size}-{what}");
        for n in 0..12 {
            let (name, tag) = (flow(n), format!("{size}/{n}"));
            let next = r.stager.expected(&name)?;
            let mut nodes = leaves(&tag);
            for (i, node) in nodes.iter_mut().enumerate() {
                let text = noise(bytes / 2, (n * 64 + i + bytes) as u64).iter().map(|b| format!("{b:02x}")).collect();
                node.context = [("trace".into(), text)].into();
            }
            let ids: BTreeSet<_> = nodes.iter().map(|n| n.id.clone()).collect();
            r.reserve(&label("upload-64-leaves"), vec![stage(&name, next.clone())], nodes, false)?;
            // Only `etag` of each child changes.
            let parent = node(1, &tag, 9000, ids);
            r.reserve(&label("parent-64-edges"), vec![stage(&name, next)], vec![parent.clone()], false)?;
            // Half are abandoned.
            let edges = if n % 2 == 0 { [parent.id].into() } else { none.clone() };
            r.commit(&label("commit-1-root"), vec![(name, 1024, edges)])?;
        }
        // `marked`, then `promoted`.
        r.promote(&label("promote"), 256, usize::MAX)?;
        r.clean(&label("sweep"), 16, 256, 1, usize::MAX)?;
        r.clean(&label("sweep"), 16, 256, 32, usize::MAX)?;
        r.clean("erase", 1, 1, 32, usize::MAX)?;
        // The label chooses what is cleaned, so what is erased is told apart by its order.
    }
    for (events, flows) in [(16usize, 100..124), (256, 130..142), (4096, 150..154)] {
        for n in flows {
            let name = flow(n);
            for _ in 0..events.div_ceil(256) {
                r.deltas("seed-deltas", std::slice::from_ref(&name), events.min(256))?;
            }
            let source = crate::flow_orders::Source::of(r.snapshot.as_ref().unwrap())?;
            let planned: Vec<_> = source.plan(&name, usize::MAX)?.iter().map(|s| crate::flow_orders::Planned::of(&name, s)).collect();
            let done = planned.iter().map(|p| (name.clone(), p.manifest.lowest.clone(), etag(&name))).collect();
            for (what, change) in [
                ("plan", crate::archive::Change::Plan { flows: planned, basin: vec![] }),
                // Only `etag` changes.
                ("complete", crate::archive::Change::Complete { flows: done, basin: vec![] }),
            ] {
                let change = crate::kernel::Operation::Orders(change);
                r.step(&format!("orders-{events}-{what}"), &[], None, |s| Ok(Some(s.prepare_kernel(change)?.0)))?;
            }
        }
    }
    r.out.flush()?;
    r.table.flush()?;
    let rows = same(r.snapshot.as_ref().unwrap(), &r.engine)?;
    eprintln!("{} transactions ported alike; {rows} rows are the same", r.checked);
    Ok(())
}
/// The rows that the schemas themselves insert.
pub fn genesis(tx: &mut dyn kv::Txn) -> Result<()> {
    let one = || Val::Int(1);
    let t = Val::from;
    for (id, row) in [
        (1, vec![one(), t("0")]),
        (40, vec![one(), t("0")]),
        (41, vec![one(), t("1"), t("0")]),
        (50, vec![one(), t("0"), t("0"), t("0"), t("0"), t("")]),
    ] {
        let table = table(id);
        kv::apply(tx, id, &codec::row_key(table, &row), Some(&codec::value(table, &row)))?;
    }
    Ok(())
}
pub fn vals(row: &turso_core::Row, n: usize) -> Vec<Val> {
    use turso_core::{Numeric, Value};
    (0..n).map(|n| match row.get_value(n) {
        Value::Null => Val::Null,
        Value::Numeric(Numeric::Integer(i)) => Val::Int(*i),
        Value::Text(t) => Val::Text(t.as_str().into()),
        Value::Blob(b) => Val::Blob(b.to_vec()),
        other => panic!("{other:?}"),
    }).collect()
}
/// Compare every row, one by one, and tell how many there are.
fn same(snapshot: &timeline::Snapshot, engine: &dyn Engine) -> Result<usize> {
    let conns = [snapshot.view.connect()?, snapshot.kernel_view.as_ref().unwrap().connect()?];
    let mut count = 0;
    engine.read(&mut |tx| {
        for t in codec::TABLES.iter().filter(|t| t.db < 2) {
            let mut here = 0;
            let sql = format!("SELECT {} FROM {}", t.cols.join(","), t.name);
            turso::Rows::of(conns[t.db as usize].clone()).each(&sql, [], |row| {
                let row = vals(row, t.cols.len());
                let k = codec::row_key(t, &row);
                ensure!(tx.get(t.id, &k)?.as_deref() == Some(&codec::value(t, &row)[..]), "{} differs: {row:?}", t.name);
                for (index, cols) in t.idx {
                    let k = codec::key(cols.iter().map(|c| &row[*c]));
                    ensure!(tx.get(*index, &k)?.is_some(), "{} lacks an index entry", t.name);
                }
                here += 1;
                Ok(true)
            })?;
            for index in std::iter::once(t.id).chain(t.idx.iter().map(|i| i.0)) {
                let mut n = 0;
                tx.scan(index, &[], &[0xff], &mut |_, _| { n += 1; Ok(true) })?;
                ensure!(n == here, "{} has {here} rows, and {n} in {index}", t.name);
            }
            count += here;
        }
        Ok(())
    })?;
    Ok(count)
}

pub struct Events(BufReader<File>);
impl Events {
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_file(&dir.join("events.bin"))
    }
    pub fn open_file(path: &Path) -> Result<Self> {
        Ok(Self(BufReader::with_capacity(1 << 20, File::open(path)?)))
    }
    fn part(&mut self) -> Result<Option<Vec<u8>>> {
        let mut n = [0; 4];
        if self.0.read(&mut n[..1])? == 0 {
            return Ok(None);
        }
        self.0.read_exact(&mut n[1..])?;
        let mut bytes = vec![0; u32::from_le_bytes(n) as usize];
        self.0.read_exact(&mut bytes)?;
        Ok(Some(bytes))
    }
    /// A label, an event of today's, and the same with neutral edits.
    pub fn next(&mut self) -> Result<Option<(String, Vec<u8>, Vec<u8>)>> {
        let Some(label) = self.part()? else { return Ok(None) };
        let (a, b) = (self.part()?.context("cut")?, self.part()?.context("cut")?);
        Ok(Some((String::from_utf8(label)?, a, b)))
    }
}

/// Upserts and deletes of rows by their primary keys.
pub struct Sql {
    pub branch: turso::Branch,
    pub rows: turso::Rows,
}
impl Sql {
    pub fn new(state: &turso::State, name: &str) -> Result<Self> {
        Self::over(state.view()?.clone(), name)
    }
    pub fn over(view: std::sync::Arc<cow::View>, name: &str) -> Result<Self> {
        let branch = turso::Branch::of(view, name)?;
        let rows = turso::Rows::of(branch.spike_connection().clone());
        Ok(Self { branch, rows })
    }
    pub fn apply(&self, edits: &[u8], db: u8) -> Result<()> {
        self.apply_reading(edits, db, None)
    }
    /// The same, and read each row before it is changed if there is somewhere to put it.
    pub fn apply_reading(&self, edits: &[u8], db: u8, mut old: Option<&mut Vec<Option<Vec<u8>>>>) -> Result<()> {
        self.branch.transaction(|_| {
            codec::decode(edits, |id, k, v| {
                let t = table(id);
                if t.db != db {
                    return Ok(());
                }
                if let Some(old) = &mut old {
                    old.push(old_row(&self.rows, t, k)?);
                }
                let of = |v: Val| match v {
                    Val::Null => turso_core::Value::Null,
                    Val::Int(i) => turso_core::Value::from_i64(i),
                    Val::Text(t) => turso_core::Value::build_text(t),
                    Val::Blob(b) => turso_core::Value::from_blob(b),
                };
                match v {
                    Some(v) => {
                        let row = codec::row(t, k, v)?;
                        self.rows.each(upsert(t), row.into_iter().map(of), |_| Ok(true))
                    }
                    None => self.rows.each(delete(t), codec::read_key(k)?.into_iter().map(of), |_| Ok(true)),
                }
            })
        })
    }
}
/// A row by its primary key, as a value.
pub fn old_row(rows: &turso::Rows, t: &codec::Table, k: &[u8]) -> Result<Option<Vec<u8>>> {
    static SQL: std::sync::Mutex<BTreeMap<u8, &str>> = std::sync::Mutex::new(BTreeMap::new());
    let sql = cached(&SQL, t.id, || {
        let pk: Vec<_> = t.pk.iter().enumerate().map(|(n, c)| format!("{}=?{}", t.cols[*c], n + 1)).collect();
        format!("SELECT {} FROM {} WHERE {}", t.cols.join(","), t.name, pk.join(" AND "))
    });
    let of = |v: Val| match v {
        Val::Null => turso_core::Value::Null,
        Val::Int(i) => turso_core::Value::from_i64(i),
        Val::Text(t) => turso_core::Value::build_text(t),
        Val::Blob(b) => turso_core::Value::from_blob(b),
    };
    let mut found = None;
    rows.each(sql, codec::read_key(k)?.into_iter().map(of), |row| {
        found = Some(codec::value(t, &vals(row, t.cols.len())));
        Ok(true)
    })?;
    Ok(found)
}
fn cached(map: &'static std::sync::Mutex<BTreeMap<u8, &'static str>>, id: u8, make: impl FnOnce() -> String) -> &'static str {
    map.lock().unwrap().entry(id).or_insert_with(|| Box::leak(make().into_boxed_str()))
}
pub fn upsert(t: &codec::Table) -> &'static str {
    static SQL: std::sync::Mutex<BTreeMap<u8, &str>> = std::sync::Mutex::new(BTreeMap::new());
    cached(&SQL, t.id, || {
        let marks: Vec<_> = (1..=t.cols.len()).map(|n| format!("?{n}")).collect();
        let pk: Vec<_> = t.pk.iter().map(|n| t.cols[*n]).collect();
        let rest = t.cols.iter().enumerate().filter(|(n, _)| !t.pk.contains(n));
        let rest: Vec<_> = rest.map(|(_, c)| format!("{c}=excluded.{c}")).collect();
        let then = if rest.is_empty() { "NOTHING".into() } else { format!("UPDATE SET {}", rest.join(",")) };
        format!("INSERT INTO {}({}) VALUES({}) ON CONFLICT({}) DO {then}", t.name, t.cols.join(","), marks.join(","), pk.join(","))
    })
}
pub fn delete(t: &codec::Table) -> &'static str {
    static SQL: std::sync::Mutex<BTreeMap<u8, &str>> = std::sync::Mutex::new(BTreeMap::new());
    cached(&SQL, t.id, || {
        let pk: Vec<_> = t.pk.iter().enumerate().map(|(n, c)| format!("{}=?{}", t.cols[*c], n + 1)).collect();
        format!("DELETE FROM {} WHERE {}", t.name, pk.join(" AND "))
    })
}

#[derive(Default)]
pub struct Times(BTreeMap<String, Vec<f64>>);
impl Times {
    pub fn add(&mut self, label: &str, us: f64) {
        self.0.entry(label.into()).or_default().push(us);
    }
    pub fn print(mut self, what: &str) {
        for (label, times) in &mut self.0 {
            times.sort_by(f64::total_cmp);
            let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
            println!("{}", serde_json::json!({
                "engine": what, "label": label, "n": times.len(), "p10_us": at(0.1), "p50_us": at(0.5),
                "p90_us": at(0.9), "mean_us": times.iter().sum::<f64>() / times.len() as f64,
            }));
        }
    }
}
pub fn us(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e6
}
/// What a replaying server checks of an event before its edits.
pub fn checked<'a>(bytes: &'a [u8], crc: &mut u32) -> Result<&'a [u8]> {
    *crc = crate::checksum::event(*crc, bytes)?;
    event::entry_digest(bytes)?;
    kv::edits_of(bytes)
}
pub fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(std::env::var("BASINSYNC_SCRATCH_DIR").expect("BASINSYNC_SCRATCH_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}-{}", std::process::id()))
}
pub fn open(kind: &str) -> Result<Box<dyn Engine>> {
    let path = scratch(kind);
    let mut engine: Box<dyn Engine> = match kind {
        "redb-single" => Box::new(Redb::plain(&path, true)?),
        "redb-tables" => Box::new(Redb::plain(&path, false)?),
        "redb-cow" => {
            let store = cow::Store::temporary_named(&[], turso::ID)?;
            Box::new(Redb::over(kv::Cow(store), true)?)
        }
        _ => anyhow::bail!("no engine {kind}"),
    };
    engine.write(&mut |tx| genesis(tx))?;
    Ok(engine)
}

pub fn replay(dir: &Path, engine: &str) -> Result<()> {
    let mut events = Events::open(dir)?;
    let mut times = Times::default();
    let mut milestone = BigUint::ZERO;
    let mut crc = 0;
    match engine {
        "turso" => {
            let mut state = timeline::State::default();
            while let Some((label, bytes, _)) = events.next()? {
                milestone += 1u8;
                super::take();
                let start = Instant::now();
                state.apply_entry(milestone.clone(), &bytes)?;
                times.add(&label, us(start));
                for (phase, ns) in super::take() {
                    times.add(&format!("{label}/{phase}"), ns as f64 / 1e3);
                }
            }
        }
        "turso-logical" => {
            let mut states: Option<[turso::State; 2]> = None;
            while let Some((label, bytes, _)) = events.next()? {
                let start = Instant::now();
                crc = crate::checksum::event(crc, &bytes)?;
                event::entry_digest(&bytes)?;
                let event::Entry::Wal { edit, kernel, .. } = event::decode_entry(&bytes)? else { unreachable!() };
                let kernel = kernel.unwrap();
                let [main, kern] = match states.take() {
                    Some(states) => states,
                    None => [
                        turso::State::from_image(&edit.logical.base.as_ref().unwrap().0)?,
                        turso::State::named(crate::kernel::ID, &kernel.logical.base.as_ref().unwrap().0)?,
                    ],
                };
                states = Some([main.spike_logical(&edit.logical)?, kern.spike_logical(&kernel.logical)?]);
                times.add(&label, us(start));
            }
        }
        "turso-sql" | "turso-sql-old" => {
            let main = Sql::new(&turso::State::genesis()?, turso::ID)?;
            let kern = Sql::new(&turso::State::kernel_genesis(&BigUint::ZERO)?, crate::kernel::ID)?;
            while let Some((label, _, bytes)) = events.next()? {
                let start = Instant::now();
                let edits = checked(&bytes, &mut crc)?;
                let mut old = (engine == "turso-sql-old").then(Vec::new);
                main.apply_reading(edits, 0, old.as_mut())?;
                kern.apply_reading(edits, 1, old.as_mut())?;
                times.add(&label, us(start));
                std::hint::black_box(old);
            }
        }
        _ => {
            let mut store = open(engine)?;
            while let Some((label, _, bytes)) = events.next()? {
                let start = Instant::now();
                let edits = checked(&bytes, &mut crc)?;
                kv::replay(&mut *store, edits)?;
                times.add(&label, us(start));
            }
        }
    }
    times.print(engine);
    Ok(())
}
