//! Catching up by the net change of many events, and backups as a base with net changes since.
use super::{
    plain::{self, Store, compose, digest, each_row, indexed, inverse, put_row, read_row, start},
    run::{Events, Times, scratch, us},
    zset::{self, Changes, SetHash, Sum},
};
use crate::turso;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use sha2::{Digest, Sha384};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

/// Where the workload begins, after most of the seeding.
const FIRST: usize = 834;
const EVENTS: usize = 2244;
fn squeezed(b: &[u8]) -> Result<usize> {
    Ok(zstd::bulk::compress(b, 3)?.len())
}
fn starts(length: usize, count: usize) -> Vec<usize> {
    (0..count).map(|n| FIRST + n * (EVENTS - FIRST - length) / (count - 1).max(1)).collect()
}

/// The net change of ranges against the events in them.
pub fn sizes(dir: &Path) -> Result<()> {
    for (length, count) in [(10, 30), (100, 15), (1000, 5)] {
        for first in starts(length, count) {
            let mut events = Events::open_file(&dir.join("packed.bin"))?;
            for _ in 0..first {
                events.next()?;
            }
            let (mut raw, mut each, mut all, mut changes, mut whole) = (0, 0, vec![], 0, 0);
            let mut net = Changes::new();
            let mut labels = BTreeMap::<String, usize>::new();
            let mut spent = 0.0;
            for _ in 0..length {
                let (label, packed, event) = events.next()?.context("too few")?;
                *labels.entry(label).or_default() += 1;
                raw += packed.len();
                whole += squeezed(&event)?;
                each += squeezed(&packed)?;
                all.extend(&packed);
                let made = zset::unpacked(&packed)?;
                changes += made.len();
                let start = Instant::now();
                compose(&mut net, made)?;
                spent += us(start);
            }
            let packed = zset::pack(&net)?;
            println!("{}", json!({"length": length, "first": first, "changes": changes, "net_changes": net.len(),
                "raw": raw, "net_raw": packed.len(), "zstd_each": each, "zstd_together": squeezed(&all)?,
                "zstd_events": whole, "net_zstd": squeezed(&packed)?, "compose_us": spent, "labels": labels}));
        }
    }
    Ok(())
}

/// Apply ranges one event at a time, and at once.
pub fn ranges(dir: &Path, kind: &str, length: usize, count: usize, rounds: usize) -> Result<()> {
    let starts = starts(length, count);
    let mut at = starts[0];
    let (mut store, mut events, mut hash) = start(kind, dir, at)?;
    // Events that ranges share are read again.
    let mut ahead = std::collections::VecDeque::<Vec<u8>>::new();
    let mut checks = 0;
    for first in starts {
        while at < first {
            let packed = match ahead.pop_front() {
                Some(packed) => packed,
                None => events.next()?.context("too few")?.1,
            };
            hash.all(&zset::zset(&zset::unpacked(&packed)?));
            store.write(&mut |tx| plain::apply(tx, &packed))?;
            store.upkeep()?;
            at += 1;
        }
        while ahead.len() < length {
            ahead.push_back(events.next()?.context("too few")?.1);
        }
        let mut net = Changes::new();
        for packed in &ahead {
            compose(&mut net, zset::unpacked(packed)?)?;
        }
        let mut after = hash.clone();
        after.all(&zset::zset(&net));
        let (packed, back) = (zset::pack(&net)?, zset::pack(&inverse(net.clone()))?);
        let mut times = [vec![], vec![]];
        for round in 0..rounds {
            for way in [round % 2, 1 - round % 2] {
                let start = Instant::now();
                if way == 0 {
                    for packed in &ahead {
                        std::hint::black_box(Sha384::digest(packed));
                        store.write(&mut |tx| plain::apply(tx, packed))?;
                        store.upkeep()?;
                    }
                } else {
                    std::hint::black_box(Sha384::digest(&packed));
                    store.write(&mut |tx| plain::apply(tx, &packed))?;
                    store.upkeep()?;
                }
                times[way].push(us(start) / 1e3);
                if round == 0 {
                    let now = store.snap()?;
                    ensure!(digest(&*now)? == after && indexed(&*now)?, "another state");
                    checks += 1;
                }
                store.write(&mut |tx| plain::apply(tx, &back))?;
                store.upkeep()?;
            }
        }
        ensure!(digest(&*store.snap()?)? == hash, "not undone");
        println!("{}", json!({"engine": kind, "length": length, "first": first, "one_by_one_ms": times[0], "net_ms": times[1], "checked": checks}));
    }
    println!("{}", json!({"engine": kind, "sound": store.sound()?}));
    Ok(())
}

/// Wrong net changes, and which checks notice.
pub fn bug(dir: &Path, bug: &str) -> Result<()> {
    let mut found = BTreeMap::<&str, usize>::new();
    let starts = starts(100, 8);
    for first in &starts {
        let (mut store, mut events, hash) = start("redb", dir, *first)?;
        let (mut net, mut truth) = (Changes::new(), Changes::new());
        let mut follows = true;
        for n in 0..100 {
            let made = zset::unpacked(&events.next()?.context("too few")?.1)?;
            compose(&mut truth, made.clone())?;
            if bug == "skip" && n == 50 {
                continue;
            }
            for (key, (old, new)) in made {
                let before = net.get(&key).cloned();
                follows &= before.as_ref().is_none_or(|b| b.1 == old);
                let first = match (bug, before) {
                    // The latest old value, not the first.
                    ("last-old", _) | (_, None) => old,
                    (_, Some(before)) => before.0,
                };
                if first == new {
                    net.remove(&key);
                } else if bug == "no-deletes" && new.is_none() {
                    net.remove(&key);
                } else {
                    net.insert(key, (first, new));
                }
            }
        }
        // What an honest publisher says that the state is after these.
        let (mut want, mut claimed) = (hash.clone(), hash.clone());
        want.all(&zset::zset(&truth));
        claimed.all(&zset::zset(&net));
        let packed = zset::pack(&net)?;
        let mut olds = true;
        let before = store.snap()?;
        for ((t, k), (old, _)) in &net {
            olds &= before.get(*t, k)? == *old;
        }
        store.write(&mut |tx| plain::apply(tx, &packed))?;
        let now = store.snap()?;
        for (what, good) in [
            ("each change follows the one before", follows),
            ("old rows are those of the store", olds),
            ("digest from the net change", claimed == want),
            ("digest of the rows", digest(&*now)? == want),
            ("the two digests agree", digest(&*now)? == claimed),
            ("index entries are those of the rows", indexed(&*now)?),
        ] {
            *found.entry(what).or_default() += !good as usize;
        }
    }
    println!("{}", json!({"bug": bug, "ranges": starts.len(), "ranges_where_it_was_noticed": found}));
    Ok(())
}

type Item = ((u8, Vec<u8>), Option<Vec<u8>>, Option<Vec<u8>>);
struct Out<W: Write>(W, Sha384, u64);
impl<W: Write> Write for Out<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.update(&b[..n]);
        self.2 += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
struct Hashing<R: Read>(R, Sha384);
impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(b)?;
        self.1.update(&b[..n]);
        Ok(n)
    }
}
#[derive(Clone)]
struct Run {
    path: PathBuf,
    level: usize,
    bytes: u64,
    /// Whether it has rows, and not changes.
    rows: bool,
}
struct Writer {
    out: zstd::Encoder<'static, Out<BufWriter<std::fs::File>>>,
    run: Run,
}
impl Writer {
    fn new(path: PathBuf, level: usize, rows: bool) -> Result<Self> {
        let out = Out(BufWriter::new(std::fs::File::create(&path)?), Sha384::new(), 0);
        Ok(Self { out: zstd::Encoder::new(out, 3)?, run: Run { path, level, bytes: 0, rows } })
    }
    fn put(&mut self, (key, old, new): Item) -> Result<()> {
        if self.run.rows {
            ensure!(old.is_none(), "a base has rows only");
            return put_row(&mut self.out, key.0, &key.1, &new.context("no row")?);
        }
        let one = zset::pack(&[(key, (old, new))].into())?;
        self.out.write_all(&(one.len() as u32).to_le_bytes())?;
        self.out.write_all(&one)?;
        Ok(())
    }
    fn end(mut self) -> Result<Run> {
        let mut out = self.out.finish()?;
        out.flush()?;
        self.run.bytes = out.2;
        Ok(self.run)
    }
}
struct Reader {
    input: BufReader<zstd::Decoder<'static, BufReader<Hashing<std::fs::File>>>>,
    rows: bool,
    head: Option<Item>,
}
impl Reader {
    fn open(run: &Run) -> Result<Self> {
        let file = Hashing(std::fs::File::open(&run.path)?, Sha384::new());
        let mut out = Self { input: BufReader::with_capacity(1 << 16, zstd::Decoder::new(file)?), rows: run.rows, head: None };
        out.step()?;
        Ok(out)
    }
    fn step(&mut self) -> Result<Option<Item>> {
        let next = if self.rows {
            read_row(&mut self.input)?.map(|(t, k, v)| ((t, k), None, Some(v)))
        } else if self.input.fill_buf()?.is_empty() {
            None
        } else {
            let mut n = [0; 4];
            self.input.read_exact(&mut n)?;
            let mut one = vec![0; u32::from_le_bytes(n) as usize];
            self.input.read_exact(&mut one)?;
            zset::unpacked(&one)?.into_iter().next().map(|(k, (a, b))| (k, a, b))
        };
        if let (Some(next), Some(head)) = (&next, &self.head) {
            ensure!(next.0 > head.0, "out of order");
        }
        Ok(std::mem::replace(&mut self.head, next))
    }
}
/// The sum of runs, the oldest first, one row of each in memory at a time.
struct Merge(Vec<Reader>);
impl Merge {
    fn of(runs: &[Run]) -> Result<Self> {
        Ok(Self(runs.iter().map(Reader::open).collect::<Result<_>>()?))
    }
    fn next(&mut self) -> Result<Option<Item>> {
        loop {
            let Some(key) = self.0.iter().filter_map(|r| r.head.as_ref()).map(|h| &h.0).min().cloned() else { return Ok(None) };
            let mut sum: Option<Item> = None;
            for run in &mut self.0 {
                if run.head.as_ref().is_some_and(|h| h.0 == key) {
                    let next = run.step()?.unwrap();
                    sum = Some(match sum {
                        None => next,
                        Some((k, old, was)) => {
                            ensure!(was == next.1, "a run does not follow the one before it");
                            (k, old, next.2)
                        }
                    });
                }
            }
            let sum = sum.unwrap();
            if sum.1 != sum.2 {
                return Ok(Some(sum));
            }
        }
    }
}
fn merged(runs: &[Run], path: PathBuf, level: usize, rows: bool) -> Result<Run> {
    let (mut from, mut to) = (Merge::of(runs)?, Writer::new(path, level, rows)?);
    while let Some(item) = from.next()? {
        to.put(item)?;
    }
    to.end()
}
fn squeezed_base(dir: &Path, n: usize, path: PathBuf) -> Result<Run> {
    let rows = plain::base(dir, n)?.0;
    let mut out = Writer::new(path, 0, true)?;
    each_row(&rows, &mut |t, k, v| out.put(((t, k.to_vec()), None, Some(v.to_vec()))))?;
    out.end()
}
/// Back up after every `every` events: the net change, merged by `fan` into larger ones.
pub fn levels(dir: &Path, every: usize, fan: usize) -> Result<()> {
    let home = dir.join(format!("levels-{every}-{fan}"));
    std::fs::create_dir_all(&home)?;
    let mut names = 0;
    let mut name = |what: &str| {
        names += 1;
        home.join(format!("{names:04}-{what}"))
    };
    let mut hash = plain::base(dir, FIRST)?.1;
    let mut base = squeezed_base(dir, FIRST, name("base"))?;
    let first_base = base.bytes;
    let mut runs: Vec<Run> = vec![];
    let mut events = Events::open_file(&dir.join("packed.bin"))?;
    for _ in 0..FIRST {
        events.next()?;
    }
    let (mut wrote, mut most, mut bases, mut most_read, mut checked) = (vec![], 0, 0, 0, 0);
    let mut spent = vec![];
    let mut done = false;
    while !done {
        let mut net = Changes::new();
        let start = Instant::now();
        for _ in 0..every {
            let Some((_, packed, _)) = events.next()? else {
                done = true;
                break;
            };
            let made = zset::unpacked(&packed)?;
            hash.all(&zset::zset(&made));
            compose(&mut net, made)?;
        }
        if net.is_empty() {
            break;
        }
        let mut out = Writer::new(name("run"), 0, false)?;
        for (key, (old, new)) in net {
            out.put((key, old, new))?;
        }
        runs.push(out.end()?);
        let mut new = 1;
        loop {
            let level = runs.last().unwrap().level;
            let from = runs.iter().rposition(|r| r.level != level).map_or(0, |n| n + 1);
            if fan == 0 || runs.len() - from < fan {
                break;
            }
            let run = merged(&runs[from..], name("run"), level + 1, false)?;
            runs.truncate(from);
            runs.push(run);
            new = 1;
        }
        let mut bytes = runs[runs.len() - new..].iter().map(|r| r.bytes).sum::<u64>();
        if runs.iter().map(|r| r.bytes).sum::<u64>() > base.bytes / 2 {
            runs.insert(0, base);
            base = merged(&runs, name("base"), 0, true)?;
            bytes = base.bytes;
            runs.clear();
            bases += 1;
        }
        spent.push(us(start) / 1e3);
        wrote.push(bytes);
        most = most.max(runs.len() + 1);
        most_read = most_read.max(base.bytes + runs.iter().map(|r| r.bytes).sum::<u64>());
        // The sum of what is there is the state.
        if done || wrote.len() % (200 / every).max(1) == 0 {
            let mut all = vec![base.clone()];
            all.extend(runs.iter().cloned());
            let (mut sum, mut from) = (Sum::default(), Merge::of(&all)?);
            while let Some((key, _, new)) = from.next()? {
                sum.add(key.0, &key.1, &new.context("a row that is gone")?, 1);
            }
            ensure!(sum == hash, "a backup is not the state");
            checked += 1;
        }
    }
    let list: Vec<_> = std::iter::once(&base).chain(&runs).map(|r| json!([r.path, r.rows, r.bytes])).collect();
    std::fs::write(home.join("last.json"), serde_json::to_vec(&list)?)?;
    let total: u64 = wrote.iter().sum();
    let count = wrote.len();
    wrote.sort();
    spent.sort_by(f64::total_cmp);
    println!("{}", json!({"every": every, "fan": fan, "backups": count, "total": total, "mean": total / count as u64,
        "median": wrote[count / 2], "max": wrote[count - 1], "first_base": first_base, "new_bases": bases,
        "most_objects": most, "objects_now": list.len(), "most_bytes_to_read": most_read,
        "bytes_now": base.bytes + runs.iter().map(|r| r.bytes).sum::<u64>(), "median_ms": spent[count / 2], "max_ms": spent[count - 1], "checked": checked}));
    Ok(())
}
/// Recover the last state from a backup.
pub fn recover(dir: &Path, kind: &str, how: &str) -> Result<()> {
    let hash = plain::base(dir, EVENTS)?.1;
    if how == "image" {
        // As now: whole databases, uploaded as they are.
        let (store, _, _) = start("turso-cow", dir, EVENTS)?;
        let mut files = vec![];
        for (n, view) in turso_views(&*store)?.iter().enumerate() {
            let (path, name) = (scratch(&format!("image-{n}")), [turso::ID, crate::kernel::ID][n]);
            let mut out = BufWriter::new(std::fs::File::create(&path)?);
            let digest = view.copy_to(&mut out)?;
            out.flush()?;
            files.push((path, name, digest, view.size()));
        }
        drop(store);
        let begin = Instant::now();
        let mut bytes = 0;
        let mut rows = vec![];
        for (path, name, digest, size) in &files {
            let incoming = turso::cow::Incoming::new(name)?;
            let mut out = Out(std::fs::File::create(&incoming.path)?, Sha384::new(), 0);
            std::io::copy(&mut BufReader::with_capacity(1 << 20, std::fs::File::open(path)?), &mut out)?;
            ensure!(format!("{:x}", out.1.finalize()) == *digest, "another image");
            rows.push(turso::State::latest_in(&incoming.store()?)?);
            bytes += size;
        }
        rows.iter().try_for_each(|r| r.milestone().map(drop))?;
        println!("{}", json!({"engine": "turso-cow", "how": how, "ms": us(begin) / 1e3, "bytes": bytes, "objects": 2}));
        return Ok(());
    }
    let runs: Vec<Run> = match how {
        "rows" => vec![squeezed_base(dir, EVENTS, scratch("whole"))?],
        "events" => vec![squeezed_base(dir, FIRST, scratch("whole"))?],
        _ => {
            let list: Vec<(PathBuf, bool, u64)> = serde_json::from_slice(&std::fs::read(dir.join(how).join("last.json"))?)?;
            list.into_iter().map(|(path, rows, bytes)| Run { path, rows, bytes, level: 0 }).collect()
        }
    };
    let mut t = Times::default();
    let begin = Instant::now();
    let mut store = plain::open(kind)?;
    let mut from = Merge::of(&runs)?;
    let rows = plain::load(&mut *store, &mut || Ok(from.next()?.map(|(k, _, v)| (k.0, k.1, v.expect("a row")))))?;
    let mut tail = 0;
    if how == "events" {
        let mut events = Events::open_file(&dir.join("packed.bin"))?;
        for _ in 0..FIRST {
            events.next()?;
        }
        let begin = Instant::now();
        while let Some((_, packed, _)) = events.next()? {
            std::hint::black_box(Sha384::digest(&packed));
            store.write(&mut |tx| plain::apply(tx, &packed))?;
            store.upkeep()?;
            tail += packed.len() as u64;
        }
        t.add("events", us(begin));
    }
    let snap = store.snap()?;
    snap.get(1, &super::codec::key([&super::codec::Val::Int(1)].into_iter()))?.context("no Milestone")?;
    let ms = us(begin) / 1e3;
    ensure!(digest(&*snap)? == hash && indexed(&*snap)?, "another state");
    println!("{}", json!({"engine": kind, "how": how, "ms": ms, "rows": rows, "objects": runs.len(),
        "bytes": runs.iter().map(|r| r.bytes).sum::<u64>(), "tail_raw": tail}));
    Ok(())
}
fn turso_views(store: &dyn Store) -> Result<[std::sync::Arc<turso::cow::View>; 2]> {
    match store.views() {
        Some(views) => views,
        None => bail!("no views"),
    }
}
