//! Reads, readers beside a writer, branches, backups, and whether files come out the same.
use super::{
    codec::{self, Edits, Val, table},
    kv::{self, Engine, Redb, Txn},
    run::{Events, Sql, Times, checked, genesis, scratch, us},
};
use crate::{
    timeline,
    turso::{self, cow},
};
use anyhow::{Context, Result, ensure};
use num_bigint::BigUint;
use sha2::{Digest, Sha384};
use std::{
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

fn node() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| format!("SELECT {} FROM userspace_nodes WHERE id=?1", table(11).cols.join(",")))
}
const HELD: &str = "SELECT node FROM userspace_edges WHERE retainer=?1 ORDER BY node LIMIT 64";
const QUEUE: &str = "SELECT flow,viewpoint FROM sweeping_tasks ORDER BY prioritized,flow,viewpoint LIMIT 16";

fn text(v: &str) -> turso_core::Value {
    turso_core::Value::build_text(v.to_owned())
}
/// An index in an order that looks random and is the same each time.
fn pick(n: usize, i: u64) -> usize {
    (i.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 20) as usize % n
}
fn say(value: serde_json::Value) {
    println!("{value}");
}

struct Keys {
    nodes: Vec<String>,
    retainers: Vec<String>,
    flows: Vec<String>,
}
fn keys(rows: &turso::Rows) -> Result<Keys> {
    let all = |sql: &str| rows.select(sql, [], |r| Ok(r.get::<String>(0)?));
    Ok(Keys {
        nodes: all("SELECT id FROM userspace_nodes")?,
        retainers: all("SELECT DISTINCT retainer FROM userspace_edges")?,
        flows: all("SELECT id FROM flows")?,
    })
}
fn turso_state(dir: &Path) -> Result<timeline::Snapshot> {
    let mut events = Events::open(dir)?;
    let mut state = timeline::State::default();
    let mut milestone = BigUint::ZERO;
    while let Some((_, bytes, _)) = events.next()? {
        milestone += 1u8;
        state.apply_entry(milestone.clone(), &bytes)?;
    }
    state.open_writers()?;
    state.snapshot()?.context("no snapshot")
}
/// Replay everything, `batch` events to a transaction, and hold a snapshot from the middle on.
fn fill(dir: &Path, store: &mut Redb, batch: usize, hold: bool) -> Result<()> {
    fill_with(dir, store, batch, &mut |store| if hold { Ok(Some(store.db_snapshot()?)) } else { Ok(None) })
}
fn fill_with<E: Engine, H>(dir: &Path, store: &mut E, batch: usize, hold: &mut dyn FnMut(&E) -> Result<Option<H>>) -> Result<()> {
    let mut events = Events::open(dir)?;
    store.write(&mut |tx| genesis(tx))?;
    let mut crc = 0;
    let (mut n, mut held) = (0, None);
    loop {
        let mut group = vec![];
        while group.len() < batch
            && let Some((_, _, bytes)) = events.next()?
        {
            group.push(checked(&bytes, &mut crc)?.to_vec());
        }
        if group.is_empty() {
            break;
        }
        n += group.len();
        store.write(&mut |tx| {
            for edits in &group {
                codec::decode(edits, |t, k, v| kv::apply(tx, t, k, v))?;
            }
            Ok(())
        })?;
        if held.is_none() && n > 1000 {
            held = hold(store)?;
        }
    }
    Ok(())
}

fn read_kv<T: Txn>(keys: &Keys, n: u64, open: &mut dyn FnMut() -> Result<T>) -> Result<Times> {
    let mut t = Times::default();
    let mut tx = open()?;
    for i in 0..n {
        let k = codec::text_key(&[&keys.nodes[pick(keys.nodes.len(), i)]]);
        let start = Instant::now();
        let row = codec::row(table(11), &k, &tx.get(11, &k)?.context("no node")?)?;
        t.add("point", us(start));
        ensure!(row.len() == 9);
        let k = codec::text_key(&[&keys.retainers[pick(keys.retainers.len(), i)]]);
        let mut n = 0;
        let start = Instant::now();
        tx.scan(19, &k, &kv::after(&k), &mut |k, _| {
            std::hint::black_box(codec::read_key(k)?);
            n += 1;
            Ok(n < 64)
        })?;
        t.add("range", us(start));
        ensure!(n > 0);
        let mut n = 0;
        let start = Instant::now();
        tx.scan(15, &[], &[0xff], &mut |k, _| {
            std::hint::black_box(codec::read_key(k)?);
            n += 1;
            Ok(n < 16)
        })?;
        t.add("queue", us(start));
        if i < 2_000 {
            let k = codec::text_key(&[&keys.nodes[pick(keys.nodes.len(), i)]]);
            let start = Instant::now();
            let mut tx = open()?;
            t.add("open-snapshot", us(start));
            codec::row(table(11), &k, &tx.get(11, &k)?.context("no node")?)?;
            t.add("open-snapshot-and-point", us(start));
        }
    }
    Ok(t)
}
pub fn reads(dir: &Path) -> Result<()> {
    const N: u64 = 20_000;
    let snapshot = turso_state(dir)?;
    let mut t = Times::default();
    let rows = turso::Rows::of(snapshot.view.connect()?);
    let keys = keys(&rows)?;
    say(serde_json::json!({"nodes": keys.nodes.len(), "retainers": keys.retainers.len(), "flows": keys.flows.len()}));
    for i in 0..N {
        let id = &keys.nodes[pick(keys.nodes.len(), i)];
        let start = Instant::now();
        let n = rows.select(node(), [text(id)], |r| Ok(r.get::<String>(5)?))?.len();
        t.add("point", us(start));
        ensure!(n == 1);
        let retainer = &keys.retainers[pick(keys.retainers.len(), i)];
        let start = Instant::now();
        let n = rows.select(HELD, [text(retainer)], |r| Ok(r.get::<String>(0)?))?.len();
        t.add("range", us(start));
        ensure!(n > 0);
        let start = Instant::now();
        rows.select(QUEUE, [], |r| Ok(r.get::<String>(0)?))?;
        t.add("queue", us(start));
    }
    for i in 0..2_000 {
        let id = &keys.nodes[pick(keys.nodes.len(), i)];
        let start = Instant::now();
        let conn = snapshot.view.connect()?;
        t.add("open-snapshot", us(start));
        turso::Rows::of(conn).select(node(), [text(id)], |r| Ok(r.get::<String>(5)?))?;
        t.add("open-snapshot-and-point", us(start));
        // As the server does where it keeps no statement.
        let rows = turso::Rows::of(snapshot.view.connect()?);
        rows.select(QUEUE, [], |_| Ok(()))?;
        let start = Instant::now();
        rows.select(node(), [text(id)], |r| Ok(r.get::<String>(5)?))?;
        t.add("point-prepared-anew", us(start));
    }
    t.print("turso");

    for (what, single, over) in [("redb-single", true, false), ("redb-tables", false, false), ("redb-cow", true, true)] {
        let mut store = if over {
            Redb::over(kv::Cow(cow::Store::temporary_named(&[], turso::ID)?), single)?
        } else {
            Redb::plain(&scratch(what), single)?
        };
        fill(dir, &mut store, 1, false)?;
        read_kv(&keys, N, &mut || Ok(store.db_snapshot()?))?.print(what);
    }
    let mut store = super::own::Own::create(&scratch("own"))?;
    fill_with::<_, ()>(dir, &mut store, 1, &mut |_| Ok(None))?;
    read_kv(&keys, N, &mut || Ok(store.reading()))?.print("own");
    Ok(())
}

/// One small edit: a Flow's staging area, which has an index entry that moves.
fn touch(flow: &str, i: u64) -> Vec<u8> {
    let t = table(20);
    let row = [flow.into(), Val::from("1"), Val::from("2026-12-30"), Val::Text(format!("2026-12-30 {i:012}"))];
    codec::encode(&Edits::from([((20, codec::row_key(t, &row)), Some(codec::value(t, &row)))]))
}
const SPAN: Duration = Duration::from_millis(1500);
type Read1 = Box<dyn FnMut(u64) -> Result<()> + Send>;
/// Commits each second and reads each second, alone and together.
fn beside(what: &str, write: &mut dyn FnMut(u64) -> Result<()>, reader: &dyn Fn() -> Result<Read1>) -> Result<()> {
    let mut at = 0;
    for round in 0..3 {
        for (threads, writes) in [(0, true), (1, false), (1, true), (4, false), (4, true)] {
            let (stop, reads) = (AtomicBool::new(false), AtomicU64::new(0));
            let readers = (0..threads).map(|_| reader()).collect::<Result<Vec<_>>>()?;
            let mut t = vec![];
            let start = Instant::now();
            std::thread::scope(|s| -> Result<()> {
                for (n, mut read) in readers.into_iter().enumerate() {
                    let (stop, reads) = (&stop, &reads);
                    s.spawn(move || {
                        let mut i = n as u64 * 1_000_003;
                        while !stop.load(Relaxed) {
                            read(i).unwrap();
                            i += 1;
                            reads.fetch_add(1, Relaxed);
                        }
                    });
                }
                while start.elapsed() < SPAN {
                    if writes {
                        at += 1;
                        let one = Instant::now();
                        let done = write(at);
                        if done.is_err() {
                            stop.store(true, Relaxed);
                        }
                        done?;
                        t.push(us(one));
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                stop.store(true, Relaxed);
                Ok(())
            })?;
            let secs = start.elapsed().as_secs_f64();
            t.sort_by(f64::total_cmp);
            let of = |q: f64| t.get((t.len().max(1) as f64 * q) as usize).copied();
            say(serde_json::json!({"engine": what, "round": round, "readers": threads, "writer": writes,
                "reads_per_s": reads.load(Relaxed) as f64 / secs, "commits_per_s": t.len() as f64 / secs,
                "commit_p50_us": of(0.5), "commit_p99_us": of(0.99)}));
        }
    }
    Ok(())
}
pub fn readers(dir: &Path) -> Result<()> {
    let snapshot = turso_state(dir)?;
    let keys = Arc::new(keys(&turso::Rows::of(snapshot.view.connect()?))?);
    {
        let sql = Sql::over(snapshot.view.clone(), turso::ID)?;
        let branch = &sql.branch;
        beside(
            "turso-sql",
            &mut |i| sql.apply(&touch(&keys.flows[pick(keys.flows.len(), i)], i), 0),
            &|| {
                let rows = turso::Rows::of(branch.snapshot()?.connect()?);
                let keys = keys.clone();
                Ok(Box::new(move |i| {
                    let id = &keys.nodes[pick(keys.nodes.len(), i)];
                    let n = rows.select(node(), [text(id)], |r| Ok(r.get::<String>(5)?))?.len();
                    ensure!(n == 1);
                    Ok(())
                }))
            },
        )?;
    }
    let mut store = Redb::plain(&scratch("readers"), true)?;
    fill(dir, &mut store, 1, false)?;
    let store = std::cell::RefCell::new(store);
    beside(
        "redb-single",
        &mut |i| kv::replay(&mut *store.borrow_mut(), &touch(&keys.flows[pick(keys.flows.len(), i)], i)),
        &|| {
            let mut tx = store.borrow().db_snapshot()?;
            let keys = keys.clone();
            Ok(Box::new(move |i| {
                let k = codec::text_key(&[&keys.nodes[pick(keys.nodes.len(), i)]]);
                codec::row(table(11), &k, &tx.get(11, &k)?.context("no node")?)?;
                Ok(())
            }))
        },
    )
}

pub fn forks(dir: &Path) -> Result<()> {
    const N: u64 = 200;
    let snapshot = turso_state(dir)?;
    let keys = keys(&turso::Rows::of(snapshot.view.connect()?))?;
    let flow = |i| &keys.flows[pick(keys.flows.len(), i)];
    let mut t = Times::default();
    for i in 0..N {
        let start = Instant::now();
        let sql = Sql::over(snapshot.view.clone(), turso::ID)?;
        t.add("fork-open", us(start));
        sql.apply(&touch(flow(i), i), 0)?;
        t.add("fork-open-commit", us(start));
        if i == 0 {
            say(serde_json::json!({"engine": "turso", "image": snapshot.view.size()}));
        }
    }
    t.print("turso-sql");
    for (what, quick) in [("redb-cow", false), ("redb-cow-quick", true)] {
        let file = cow::Store::temporary_named(&[], turso::ID)?;
        let mut store = Redb::over(kv::Cow(file.clone()), true)?;
        fill(dir, &mut store, 1, false)?;
        store.quick = quick;
        // Its last commit decides whether opening a copy has to walk the whole of it.
        kv::replay(&mut store, &touch(flow(0), 0))?;
        file.seal();
        let view = file.pin()?;
        let mut t = Times::default();
        let start = Instant::now();
        for i in 0..N {
            if start.elapsed() > Duration::from_secs(15) {
                break;
            }
            let start = Instant::now();
            let fork = cow::Store::fork(view.clone())?;
            let mut store = Redb::over(kv::Cow(fork), true)?;
            t.add("fork-open", us(start));
            store.quick = quick;
            kv::replay(&mut store, &touch(flow(i), i))?;
            t.add("fork-open-commit", us(start));
        }
        t.print(what);
        // What it costs each commit to be opened quickly.
        drop(view);
        let mut t = Times::default();
        for i in 0..2_000 {
            let start = Instant::now();
            kv::replay(&mut store, &touch(flow(i), i))?;
            t.add("one-row-commit", us(start));
        }
        t.print(what);
    }
    Ok(())
}

struct Hashed<W>(W, Sha384, u64);
impl<W: Write> Write for Hashed<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.1.update(b);
        self.2 += b.len() as u64;
        self.0.write_all(b)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
/// Every row in order, without index entries.
fn dump(store: &dyn Engine, out: &mut dyn Write) -> Result<u64> {
    let mut rows = 0;
    let mut head = vec![];
    kv::dump(store, &mut |t, k, v| {
        head.clear();
        head.push(t.id);
        codec::varint(&mut head, k.len() as u64);
        head.extend(k);
        codec::varint(&mut head, v.len() as u64);
        out.write_all(&head)?;
        out.write_all(v)?;
        rows += 1;
        Ok(())
    })?;
    Ok(rows)
}
fn restore(input: &mut dyn Read, store: &mut Redb) -> Result<u64> {
    let mut total = 0;
    fn varint(input: &mut dyn Read) -> std::io::Result<usize> {
        let (mut n, mut shift, mut b) = (0, 0, [0]);
        loop {
            input.read_exact(&mut b)?;
            n |= ((b[0] & 127) as usize) << shift;
            if b[0] < 128 {
                return Ok(n);
            }
            shift += 7;
        }
    }
    loop {
        let mut n = 0;
        store.write(&mut |tx| {
            while n < 20_000 {
                let mut id = [0];
                if input.read(&mut id)? == 0 {
                    break;
                }
                let mut k = vec![0; varint(input)?];
                input.read_exact(&mut k)?;
                let mut v = vec![0; varint(input)?];
                input.read_exact(&mut v)?;
                kv::apply(tx, id[0], &k, Some(&v))?;
                n += 1;
            }
            Ok(())
        })?;
        total += n;
        if n < 20_000 {
            return Ok(total);
        }
    }
}
pub fn backups(dir: &Path) -> Result<()> {
    let snapshot = turso_state(dir)?;
    let path = scratch("backup");
    for round in 0..3 {
        let start = Instant::now();
        let mut bytes = 0;
        for view in [&snapshot.view, snapshot.kernel_view.as_ref().unwrap()] {
            view.export()?;
            bytes += view.size();
        }
        say(serde_json::json!({"what": "turso images", "round": round, "bytes": bytes, "ms": us(start) / 1e3}));
        for (n, view) in [&snapshot.view, snapshot.kernel_view.as_ref().unwrap()].into_iter().enumerate() {
            let start = Instant::now();
            let file = std::fs::File::create(&path)?;
            let mut out = zstd::Encoder::new(Hashed(file, Sha384::new(), 0), 3)?;
            view.copy_to(&mut out)?;
            let bytes = out.finish()?.2;
            say(serde_json::json!({"what": "turso image, zstd", "db": n, "round": round, "bytes": bytes, "ms": us(start) / 1e3}));
        }
    }
    let file = scratch("backed-up");
    let mut store = Redb::plain(&file, true)?;
    fill(dir, &mut store, 1, false)?;
    say(serde_json::json!({"what": "redb file", "bytes": std::fs::metadata(&file)?.len(), "allocated": store.size()?}));
    for round in 0..3 {
        let start = Instant::now();
        let mut out = Hashed(BufWriter::with_capacity(1 << 16, std::fs::File::create(&path)?), Sha384::new(), 0);
        let rows = dump(&store, &mut out)?;
        out.flush()?;
        say(serde_json::json!({"what": "rows", "round": round, "rows": rows, "bytes": out.2, "ms": us(start) / 1e3}));
        let start = Instant::now();
        let mut out = zstd::Encoder::new(Hashed(std::fs::File::create(&path)?, Sha384::new(), 0), 3)?;
        dump(&store, &mut out)?;
        let bytes = out.finish()?.2;
        say(serde_json::json!({"what": "rows, zstd", "round": round, "bytes": bytes, "ms": us(start) / 1e3}));
        let start = Instant::now();
        let restored = scratch("restored");
        let mut again = Redb::plain(&restored, true)?;
        let mut input = zstd::Decoder::new(BufReader::new(std::fs::File::open(&path)?))?;
        let n = restore(&mut input, &mut again)?;
        say(serde_json::json!({"what": "restore rows", "round": round, "rows": n, "ms": us(start) / 1e3,
            "file": std::fs::metadata(&restored)?.len(), "allocated": again.size()?}));
        ensure!(n == rows, "restored {n} of {rows}");
    }
    Ok(())
}

/// The bytes of the file, and of the rows, after the same edits in several ways.
pub fn same(dir: &Path) -> Result<()> {
    for (what, single, batch, hold) in [
        ("once", true, 1, false),
        ("again", true, 1, false),
        ("a snapshot held", true, 1, true),
        ("10 events to a commit", true, 10, false),
        ("a tree each, once", false, 1, false),
        ("a tree each, again", false, 1, false),
    ] {
        let path = scratch("same");
        let mut store = Redb::plain(&path, single)?;
        kv::WRITTEN.store(0, Relaxed);
        fill(dir, &mut store, batch, hold)?;
        let written = kv::WRITTEN.load(Relaxed);
        let mut rows = Hashed(std::io::sink(), Sha384::new(), 0);
        dump(&store, &mut rows)?;
        let allocated = store.size()?;
        drop(store);
        let mut file = Hashed(std::io::sink(), Sha384::new(), 0);
        std::io::copy(&mut std::fs::File::open(&path)?, &mut file)?;
        let hex = |h: Sha384| format!("{:x}", h.finalize())[..16].to_owned();
        say(serde_json::json!({"what": what, "file": hex(file.1), "file_bytes": file.2, "allocated": allocated,
            "rows": hex(rows.1), "row_bytes": rows.2, "written": written}));
    }
    let path = scratch("same");
    let mut store = super::own::Own::create(&path)?;
    kv::WRITTEN.store(0, Relaxed);
    fill_with::<_, ()>(dir, &mut store, 1, &mut |_| Ok(None))?;
    let written = kv::WRITTEN.load(Relaxed);
    let mut rows = Hashed(std::io::sink(), Sha384::new(), 0);
    dump(&store, &mut rows)?;
    let used = std::os::unix::fs::MetadataExt::blocks(&std::fs::metadata(&path)?) * 512;
    say(serde_json::json!({"what": "own", "file_bytes": used, "allocated": store.size()?,
        "rows": format!("{:x}", rows.1.finalize())[..16].to_owned(), "row_bytes": rows.2, "written": written}));
    Ok(())
}
