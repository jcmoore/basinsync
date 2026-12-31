//! Backups of redb's own file, in chunks, against backups of rows and of sorted entries: what each
//! uploads, and how soon a server that has only the backup can answer, over a slow link.
use super::{
    codec::{self, Val, key, row, table},
    kv::{self, Engine, Redb, Txn},
    plain::{self, compose, each_row, load, read_row},
    run::{Events, scratch, us},
    zset::{self, Changes},
};
use anyhow::{Context, Result, ensure};
use redb::{ReadableDatabase, ReadableTable};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    os::unix::fs::FileExt,
    path::Path,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// Events that seed the database, before the workload.
const FIRST: usize = 834;
fn page_size() -> u64 {
    kv::page() as u64
}
type Entry = Vec<u8>;
/// Every key with its new value, or none if it went, index entries too.
type Puts = BTreeMap<Entry, Option<Entry>>;

fn squeeze(b: &[u8]) -> Result<Vec<u8>> {
    Ok(zstd::bulk::compress(b, 3)?)
}

// A file that remembers which pages were written.

#[derive(Debug)]
struct Tracked {
    file: File,
    dirty: Arc<Mutex<BTreeSet<u64>>>,
}
fn io(e: std::io::Error) -> redb::BackendError {
    e.into()
}
impl redb::StorageBackend for Tracked {
    fn len(&self) -> Result<u64, redb::BackendError> {
        Ok(self.file.metadata().map_err(io)?.len())
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.file.read_exact_at(out, at).map_err(io)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.file.set_len(len).map_err(io)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        Ok(())
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        let pages = at / page_size()..(at + data.len() as u64).div_ceil(page_size());
        self.dirty.lock().unwrap().extend(pages);
        self.file.write_all_at(data, at).map_err(io)
    }
}
struct Live {
    store: Redb,
    file: File,
    dirty: Arc<Mutex<BTreeSet<u64>>>,
}
impl Live {
    /// The state after `n` events, in a file that is as small as redb makes it.
    fn start(dir: &Path, n: usize) -> Result<Self> {
        let path = scratch("image-live");
        let file = File::options().create(true).truncate(true).read(true).write(true).open(&path)?;
        std::fs::remove_file(&path)?;
        let dirty = Arc::new(Mutex::new(BTreeSet::new()));
        let mut store = Redb::over(Tracked { file: file.try_clone()?, dirty: dirty.clone() }, true)?;
        let base = rows_after(dir, n)?;
        let mut input = std::io::BufReader::new(File::open(base)?);
        let mut done = false;
        while !done {
            store.write(&mut |tx| {
                for _ in 0..4096 {
                    let Some((t, k, v)) = read_row(&mut input)? else {
                        done = true;
                        break;
                    };
                    kv::apply(tx, t, &k, Some(&v))?;
                }
                Ok(())
            })?;
        }
        store.db.compact(redb::CompactionMode::Balanced)?;
        Ok(Self { store, file, dirty })
    }
    fn apply(&mut self, packed: &[u8]) -> Result<()> {
        self.store.write(&mut |tx| zset::unpack(packed, |t, k, old, new| zset::apply_known(tx, t, k, old, new)))
    }
    /// Have the file say where its free pages are, so that whoever opens it needn't read it all.
    fn settle(&mut self) -> Result<()> {
        self.store.quick = true;
        let done = self.store.write(&mut |tx| tx.put(0, b"backup", b""));
        self.store.quick = false;
        done
    }
}
/// Copies that make a state larger: 1 unless `COPIES` says otherwise.
fn copies() -> usize {
    std::env::var("COPIES").map_or(1, |n| n.parse().unwrap())
}
/// A text of a copy: each long run of hex in it is another, the same wherever it is, so that the
/// copies compress no better than what they are of.
fn renamed(text: &str, copy: usize) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let end = |run: &mut String, out: &mut String| {
        if run.len() >= 8 {
            let seed = Sha256::digest(format!("{copy}/{run}"));
            let mut more = seed.to_vec();
            while more.len() * 2 < run.len() {
                more.extend(Sha256::digest(&more));
            }
            let hex: String = more.iter().map(|b| format!("{b:02x}")).collect();
            out.push_str(&hex[..run.len()]);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_hexdigit() && !c.is_ascii_uppercase() {
            run.push(c);
        } else {
            end(&mut run, &mut out);
            out.push(c);
        }
    }
    end(&mut run, &mut out);
    out
}
/// The rows after `n` events, in order, with other copies whose keys have other text.
fn rows_after(dir: &Path, n: usize) -> Result<std::path::PathBuf> {
    let base = plain::base(dir, n)?.0;
    if copies() == 1 {
        return Ok(base);
    }
    let path = dir.join(format!("base-{n}-y{}.rows", copies()));
    if !path.exists() {
        let mut all = BTreeMap::new();
        each_row(&base, &mut |id, k, v| {
            let t = table(id);
            all.insert((id, k.to_vec()), v.to_vec());
            for copy in 1..copies() {
                let mut row = row(t, k, v)?;
                if t.pk.iter().any(|n| !matches!(row[*n], Val::Text(_))) {
                    return Ok(());
                }
                for val in &mut row {
                    if let Val::Text(text) = val {
                        *text = renamed(text, copy);
                    }
                }
                all.insert((id, codec::row_key(t, &row)), codec::value(t, &row));
            }
            Ok(())
        })?;
        let new = path.with_extension("new");
        let mut out = std::io::BufWriter::new(File::create(&new)?);
        for ((t, k), v) in all {
            plain::put_row(&mut out, t, &k, &v)?;
        }
        std::io::Write::flush(&mut out)?;
        drop(out);
        std::fs::rename(new, &path)?;
    }
    Ok(path)
}
fn skip(dir: &Path, n: usize) -> Result<Events> {
    let mut events = Events::open_file(&dir.join("packed.bin"))?;
    for _ in 0..n {
        events.next()?;
    }
    Ok(events)
}
fn middle(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

/// What a backup after every `every` events uploads, for each way.
pub fn sizes(dir: &Path, every: usize) -> Result<()> {
    let mut live = Live::start(dir, FIRST)?;
    live.settle()?;
    let mut events = skip(dir, FIRST)?;
    let start = live.file.metadata()?.len();
    const CHUNKS: [u64; 4] = [16 << 10, 64 << 10, 256 << 10, 1 << 20];
    let mut wrote = CHUNKS.map(|_| vec![]);
    let mut squeezed = CHUNKS.map(|_| vec![]);
    let (mut held, mut hashed, mut copied) = (vec![], vec![], vec![]);
    live.dirty.lock().unwrap().clear();
    let mut done = false;
    while !done {
        for n in 0..every {
            let Some((_, packed, _)) = events.next()? else {
                done = true;
                if n == 0 {
                    break;
                }
                break;
            };
            live.apply(&packed)?;
        }
        live.settle()?;
        let dirty = std::mem::take(&mut *live.dirty.lock().unwrap());
        let size = live.file.metadata()?.len();
        for (at, chunk) in CHUNKS.iter().enumerate() {
            let chunks: BTreeSet<_> = dirty.iter().map(|page| page * page_size() / chunk).collect();
            // The writer waits while these are copied; hashing and the rest can come later.
            let begin = Instant::now();
            let mut copies = vec![];
            for n in &chunks {
                let from = n * chunk;
                let mut bytes = vec![0; (size.saturating_sub(from)).min(*chunk) as usize];
                live.file.read_exact_at(&mut bytes, from)?;
                copies.push(bytes);
            }
            let copy = us(begin) / 1e3;
            let begin = Instant::now();
            let mut small = 0;
            for bytes in &copies {
                std::hint::black_box(Sha256::digest(bytes));
                small += squeeze(bytes)?.len();
            }
            if *chunk == 64 << 10 {
                held.push(copy);
                hashed.push(us(begin) / 1e3);
                copied.push(copies.len());
            }
            wrote[at].push(copies.iter().map(Vec::len).sum::<usize>());
            squeezed[at].push(small);
        }
    }
    let size = live.file.metadata()?.len();
    for (at, chunk) in CHUNKS.iter().enumerate() {
        let count = wrote[at].len();
        let sum = |v: &Vec<usize>| v.iter().sum::<usize>();
        let mid = |v: &Vec<usize>| middle(v.iter().map(|n| *n as f64).collect());
        println!("{}", json!({"way": "redb image", "every": every, "chunk": chunk, "backups": count,
            "raw_mean": sum(&wrote[at]) / count, "raw_median": mid(&wrote[at]),
            "zstd_mean": sum(&squeezed[at]) / count, "zstd_median": mid(&squeezed[at]), "zstd_all": sum(&squeezed[at]),
            "file_start": start, "file_end": size}));
    }
    println!("{}", json!({"way": "redb image", "every": every, "chunk": 65536, "writer_waits_ms_median": middle(held.clone()),
        "writer_waits_ms_max": held.iter().cloned().fold(0., f64::max), "hash_and_zstd_ms_median": middle(hashed)}));
    // The whole file, squeezed, and one that was made anew from the rows.
    let mut whole = vec![0; size as usize];
    live.file.read_exact_at(&mut whole, 0)?;
    let parts = |b: &[u8], n: usize| -> Result<usize> { b.chunks(n).map(|c| Ok(squeeze(c)?.len())).sum() };
    println!("{}", json!({"way": "redb image", "whole": whole.len(), "zstd_64k": parts(&whole, 1 << 16)?, "used": live.store.size()?}));
    Ok(())
}

// Sorted entries, in blocks.

/// What a net change does to every key, index entries included.
fn puts(changes: &Changes) -> Result<Puts> {
    let mut out = Puts::new();
    for ((t, k), (old, new)) in changes {
        let t = table(*t);
        let full = |t: u8, k: &[u8]| [&[t], k].concat();
        let rows = [old, new].map(|v| v.as_ref().map(|v| row(t, k, v)).transpose());
        let [was, now] = rows;
        let (was, now) = (was?, now?);
        for (index, cols) in t.idx {
            let entry = |r: &Vec<Val>| key(cols.iter().map(|c| &r[*c]));
            let (was, now) = (was.as_ref().map(entry), now.as_ref().map(entry));
            if was != now {
                if let Some(was) = was {
                    out.insert(full(*index, &was), None);
                }
                if let Some(now) = now {
                    out.insert(full(*index, &now), Some(vec![]));
                }
            }
        }
        out.insert(full(t.id, k), new.clone());
    }
    Ok(out)
}
/// Blocks of sorted entries, each squeezed, and the first key of each.
#[derive(Clone)]
struct Part {
    blocks: Vec<(Entry, Vec<u8>)>,
    count: usize,
}
fn write_entry(out: &mut Vec<u8>, last: &[u8], k: &[u8], v: Option<&[u8]>) {
    let shared = last.iter().zip(k).take_while(|(a, b)| a == b).count();
    codec::varint(out, shared as u64);
    codec::varint(out, (k.len() - shared) as u64);
    out.extend(&k[shared..]);
    codec::varint(out, v.map_or(0, |v| v.len() as u64 + 1));
    out.extend(v.unwrap_or_default());
}
fn entries(mut b: &[u8]) -> Result<Vec<(Entry, Option<Entry>)>> {
    let mut out: Vec<(Entry, Option<Entry>)> = vec![];
    while !b.is_empty() {
        let shared = codec::read_varint(&mut b)? as usize;
        let n = codec::read_varint(&mut b)? as usize;
        let mut k = out.last().map_or(vec![], |(k, _)| k[..shared].to_vec());
        k.extend(codec::take(&mut b, n)?);
        let v = match codec::read_varint(&mut b)? {
            0 => None,
            n => Some(codec::take(&mut b, n as usize - 1)?.to_vec()),
        };
        out.push((k, v));
    }
    Ok(out)
}
impl Part {
    fn of<'a>(all: impl Iterator<Item = (&'a Entry, Option<&'a Entry>)>, size: usize) -> Result<Self> {
        let mut part = Part { blocks: vec![], count: 0 };
        let (mut raw, mut first, mut last) = (vec![], vec![], vec![]);
        for (k, v) in all {
            if raw.len() >= size {
                part.blocks.push((std::mem::take(&mut first), squeeze(&raw)?));
                raw.clear();
                last.clear();
            }
            if raw.is_empty() {
                first = k.clone();
            }
            write_entry(&mut raw, &last, k, v.map(|v| v.as_slice()));
            last = k.clone();
            part.count += 1;
        }
        if !raw.is_empty() {
            part.blocks.push((first, squeeze(&raw)?));
        }
        Ok(part)
    }
    fn bytes(&self) -> usize {
        self.blocks.iter().map(|(_, b)| b.len()).sum::<usize>() + self.index()
    }
    /// What finds a block: its first key, its digest and its place.
    fn index(&self) -> usize {
        self.blocks.iter().map(|(k, _)| k.len() + 32 + 8).sum()
    }
}
fn base_entries(dir: &Path, n: usize) -> Result<Puts> {
    let mut all = Changes::new();
    each_row(&rows_after(dir, n)?, &mut |t, k, v| {
        all.insert((t, k.to_vec()), (None, Some(v.to_vec())));
        Ok(())
    })?;
    puts(&all)
}
/// Backups of entries in levels, as `net::levels` does with rows.
struct Levels {
    base: Puts,
    base_bytes: usize,
    runs: Vec<(usize, Puts, usize)>,
    block: usize,
    fan: usize,
}
impl Levels {
    fn new(base: Puts, block: usize, fan: usize) -> Result<(Self, usize)> {
        let base_bytes = Part::of(base.iter().map(|(k, v)| (k, v.as_ref())), block)?.bytes();
        Ok((Self { base, base_bytes, runs: vec![], block, fan }, base_bytes))
    }
    fn part(&self, puts: &Puts) -> Result<Part> {
        Part::of(puts.iter().map(|(k, v)| (k, v.as_ref())), self.block)
    }
    /// Returns how many bytes are uploaded.
    fn add(&mut self, net: Puts) -> Result<usize> {
        let bytes = self.part(&net)?.bytes();
        self.runs.push((0, net, bytes));
        let mut wrote = bytes;
        loop {
            let level = self.runs.last().unwrap().0;
            let from = self.runs.iter().rposition(|r| r.0 != level).map_or(0, |n| n + 1);
            if self.runs.len() - from < self.fan {
                break;
            }
            let mut all = Puts::new();
            for (_, puts, _) in self.runs.drain(from..) {
                all.extend(puts);
            }
            wrote = self.part(&all)?.bytes();
            self.runs.push((level + 1, all, wrote));
        }
        if self.runs.iter().map(|r| r.2).sum::<usize>() > self.base_bytes / 2 {
            for (_, puts, _) in self.runs.drain(..) {
                self.base.extend(puts);
            }
            self.base.retain(|_, v| v.is_some());
            self.base_bytes = self.part(&self.base)?.bytes();
            wrote = self.base_bytes;
        }
        Ok(wrote)
    }
    /// Oldest first.
    fn parts(&self) -> Result<Vec<Part>> {
        let runs = self.runs.iter().map(|(_, puts, _)| puts);
        std::iter::once(&self.base).chain(runs).map(|puts| self.part(puts)).collect()
    }
}
/// The levels after event `until`, and what each backup uploaded.
fn levels(dir: &Path, (from, until): (usize, usize), every: usize, block: usize) -> Result<(Levels, Vec<usize>)> {
    let (mut levels, _) = Levels::new(base_entries(dir, from)?, block, 4)?;
    let mut events = skip(dir, from)?;
    let mut wrote = vec![];
    let mut at = from;
    while at < until {
        let mut net = Changes::new();
        for _ in 0..every.min(until - at) {
            let Some((_, packed, _)) = events.next()? else {
                at = until;
                break;
            };
            compose(&mut net, zset::unpacked(&packed)?)?;
            at += 1;
        }
        if !net.is_empty() {
            wrote.push(levels.add(puts(&net)?)?);
        }
    }
    Ok((levels, wrote))
}
pub fn entry_sizes(dir: &Path, every: usize, until: usize) -> Result<()> {
    for block in [16 << 10, 64 << 10] {
        let start = Instant::now();
        let (levels, wrote) = levels(dir, (FIRST, until), every, block)?;
        let sum: usize = wrote.iter().sum();
        let parts = levels.parts()?;
        println!("{}", json!({"way": "sorted entries", "every": every, "block": block, "backups": wrote.len(),
            "zstd_mean": sum / wrote.len(), "zstd_median": middle(wrote.iter().map(|n| *n as f64).collect()), "zstd_all": sum,
            "zstd_max": wrote.iter().max(), "now": parts.iter().map(Part::bytes).sum::<usize>(), "parts": parts.len(),
            "blocks": parts.iter().map(|p| p.blocks.len()).sum::<usize>(), "index": parts.iter().map(Part::index).sum::<usize>(),
            "entries": parts.iter().map(|p| p.count).sum::<usize>(), "took_s": start.elapsed().as_secs_f64()}));
    }
    Ok(())
}
/// What Turso's images would upload in the same chunks.
pub fn turso_sizes(dir: &Path, every: usize) -> Result<()> {
    let (mut store, mut events, _) = plain::start("turso-cow", dir, FIRST)?;
    const CHUNKS: [usize; 2] = [16 << 10, 64 << 10];
    let mut last: HashMap<(usize, usize, usize), [u8; 32]> = HashMap::new();
    let mut wrote = CHUNKS.map(|_| vec![]);
    let mut whole = 0;
    let mut done = false;
    let mut first = true;
    while !done {
        if !first {
            for _ in 0..every {
                let Some((_, packed, _)) = events.next()? else {
                    done = true;
                    break;
                };
                store.write(&mut |tx| plain::apply(tx, &packed))?;
            }
        }
        let views = store.views().context("no views")??;
        whole = 0;
        let mut sums = CHUNKS.map(|_| 0);
        for (db, view) in views.iter().enumerate() {
            let mut image = vec![];
            view.copy_to(&mut image)?;
            whole += image.len();
            for (at, chunk) in CHUNKS.iter().enumerate() {
                for (n, bytes) in image.chunks(*chunk).enumerate() {
                    let digest: [u8; 32] = Sha256::digest(bytes).into();
                    if last.insert((db, at, n), digest) != Some(digest) && !first {
                        sums[at] += squeeze(bytes)?.len();
                    }
                }
            }
        }
        if !first {
            for (at, sum) in sums.into_iter().enumerate() {
                wrote[at].push(sum);
            }
        }
        first = false;
    }
    for (at, chunk) in CHUNKS.iter().enumerate() {
        let sum: usize = wrote[at].iter().sum();
        println!("{}", json!({"way": "turso image", "every": every, "chunk": chunk, "backups": wrote[at].len(), "whole": whole,
            "zstd_mean": sum / wrote[at].len(), "zstd_median": middle(wrote[at].iter().map(|n| *n as f64).collect()), "zstd_all": sum}));
    }
    Ok(())
}

// Recovery over a link.

/// A store that answers each request after `wait`, up to 16 at once, and shares `rate` bytes a second.
struct Link {
    wait: Duration,
    rate: f64,
    free: Mutex<Instant>,
    places: (Mutex<usize>, Condvar),
    asked: Mutex<(usize, usize)>,
}
impl Link {
    fn new(ms: f64, mib: f64) -> Arc<Self> {
        Arc::new(Self {
            wait: Duration::from_secs_f64(ms / 1e3),
            rate: mib * 1048576.,
            free: Mutex::new(Instant::now()),
            places: (Mutex::new(16), Condvar::new()),
            asked: Default::default(),
        })
    }
    fn fetch(&self, bytes: usize) {
        {
            let mut places = self.places.1.wait_while(self.places.0.lock().unwrap(), |n| *n == 0).unwrap();
            *places -= 1;
        }
        let first = Instant::now() + self.wait;
        let end = {
            let mut free = self.free.lock().unwrap();
            *free = (*free).max(first) + Duration::from_secs_f64(bytes as f64 / self.rate);
            *free
        };
        std::thread::sleep(end.saturating_duration_since(Instant::now()));
        *self.places.0.lock().unwrap() += 1;
        self.places.1.notify_one();
        let mut asked = self.asked.lock().unwrap();
        asked.0 += 1;
        asked.1 += bytes;
    }
    fn asked(&self) -> (usize, usize) {
        *self.asked.lock().unwrap()
    }
}

/// Pieces of something in S3, each kept in a local file once it is fetched.
struct Pieces {
    link: Arc<Link>,
    /// Squeezed, and where each goes.
    remote: Vec<Vec<u8>>,
    /// 0 not there, 1 being fetched, 2 there.
    have: (Mutex<Vec<u8>>, Condvar),
    size: usize,
    local: File,
}
impl Pieces {
    fn new(link: Arc<Link>, remote: Vec<Vec<u8>>, size: usize) -> Result<Arc<Self>> {
        let path = scratch("pieces");
        let local = File::options().create(true).truncate(true).read(true).write(true).open(&path)?;
        std::fs::remove_file(path)?;
        // What is empty needs no request: the list says so.
        let empty = squeeze(&vec![0; size])?;
        let have = remote.iter().map(|b| if *b == empty { 2 } else { 0 }).collect();
        let have = (Mutex::new(have), Condvar::new());
        Ok(Arc::new(Self { link, remote, have, size, local }))
    }
    fn need(&self, n: usize) -> Result<()> {
        {
            let mut have = self.have.0.lock().unwrap();
            loop {
                match have[n] {
                    0 => break,
                    2 => return Ok(()),
                    _ => have = self.have.1.wait(have).unwrap(),
                }
            }
            have[n] = 1;
        }
        self.link.fetch(self.remote[n].len());
        self.keep(n)
    }
    /// Fetch those of a range that are not there or on their way, in one request.
    fn need_all(&self, range: std::ops::Range<usize>) -> Result<()> {
        let wanted: Vec<_> = {
            let mut have = self.have.0.lock().unwrap();
            let wanted = range.filter(|n| have[*n] == 0).collect::<Vec<_>>();
            wanted.iter().for_each(|n| have[*n] = 1);
            wanted
        };
        if wanted.is_empty() {
            return Ok(());
        }
        self.link.fetch(wanted.iter().map(|n| self.remote[*n].len()).sum());
        for n in wanted {
            self.keep(n)?;
        }
        Ok(())
    }
    fn keep(&self, n: usize) -> Result<()> {
        // As a server would, check what came.
        std::hint::black_box(Sha256::digest(&self.remote[n]));
        let bytes = zstd::bulk::decompress(&self.remote[n], self.size * 2)?;
        self.local.write_all_at(&bytes, (n * self.size) as u64)?;
        self.have.0.lock().unwrap()[n] = 2;
        self.have.1.notify_all();
        Ok(())
    }
    fn fill(self: &Arc<Self>) -> Vec<std::thread::JoinHandle<Result<()>>> {
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let some = (0..15).map(|_| {
            let (this, next) = (self.clone(), next.clone());
            std::thread::spawn(move || {
                loop {
                    // About 1 MiB of what they become at once.
                    let some = ((1 << 20) / this.size).max(1);
                    let n = next.fetch_add(some, std::sync::atomic::Ordering::Relaxed);
                    if n >= this.remote.len() {
                        return Ok(());
                    }
                    this.need_all(n..(n + some).min(this.remote.len()))?;
                }
            })
        });
        some.collect()
    }
}
struct Lazy {
    pieces: Arc<Pieces>,
    /// How long the image was.
    image: u64,
}
impl std::fmt::Debug for Lazy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lazy")
    }
}
impl Lazy {
    fn need(&self, at: u64, n: usize) -> Result<(), redb::BackendError> {
        let size = self.pieces.size as u64;
        let end = (at + n as u64).min(self.image);
        for piece in at / size..end.div_ceil(size) {
            self.pieces.need(piece as usize).map_err(|e| io(std::io::Error::other(e.to_string())))?;
        }
        Ok(())
    }
}
impl redb::StorageBackend for Lazy {
    fn len(&self) -> Result<u64, redb::BackendError> {
        Ok(self.pieces.local.metadata().map_err(io)?.len())
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.need(at, out.len())?;
        self.pieces.local.read_exact_at(out, at).map_err(io)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.pieces.local.set_len(len).map_err(io)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        Ok(())
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        self.need(at, data.len())?;
        self.pieces.local.write_all_at(data, at).map_err(io)
    }
}

/// Entries that are read where they are, below those changed since.
struct Merged {
    parts: Vec<(Vec<Entry>, usize)>,
    pieces: Arc<Pieces>,
    over: Redb,
    /// Blocks that were read last.
    hot: Mutex<(usize, HashMap<usize, (usize, Arc<Vec<(Entry, Option<Entry>)>>)>)>,
}
impl Merged {
    fn block(&self, n: usize) -> Result<Arc<Vec<(Entry, Option<Entry>)>>> {
        {
            let mut hot = self.hot.lock().unwrap();
            hot.0 += 1;
            let now = hot.0;
            if let Some((used, block)) = hot.1.get_mut(&n) {
                *used = now;
                return Ok(block.clone());
            }
        }
        self.pieces.need(n)?;
        let mut head = [0; 4];
        let at = (n * self.pieces.size) as u64;
        self.pieces.local.read_exact_at(&mut head, at)?;
        let mut raw = vec![0; u32::from_le_bytes(head) as usize];
        self.pieces.local.read_exact_at(&mut raw, at + 4)?;
        let block = Arc::new(entries(&raw)?);
        let mut hot = self.hot.lock().unwrap();
        let now = hot.0;
        // About as much as redb's cache.
        if hot.1.len() >= 24 {
            let old = *hot.1.iter().min_by_key(|(_, (used, _))| *used).unwrap().0;
            hot.1.remove(&old);
        }
        hot.1.insert(n, (now, block.clone()));
        Ok(block)
    }
    /// Entries from a key until another, up to `limit`, as they are now.
    fn range(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<(Entry, Entry)>> {
        let read = self.over.db.begin_read()?;
        let changes = read.open_table(OVER)?;
        let mut over = changes.range(from..to)?;
        let mut heads: Vec<Option<(Entry, Option<Entry>)>> = vec![];
        let mut places = vec![];
        for (firsts, start) in &self.parts {
            let n = firsts.partition_point(|k| k.as_slice() <= from).saturating_sub(1);
            let block = self.block(start + n)?;
            let i = block.partition_point(|(k, _)| k.as_slice() < from);
            places.push((n, i));
            heads.push(None);
        }
        let pull = |p: usize, place: &mut (usize, usize)| -> Result<Option<(Entry, Option<Entry>)>> {
            let (firsts, start) = &self.parts[p];
            loop {
                if place.0 >= firsts.len() || (place.1 == 0 && firsts[place.0].as_slice() >= to) {
                    return Ok(None);
                }
                let block = self.block(start + place.0)?;
                if let Some(entry) = block.get(place.1) {
                    place.1 += 1;
                    return Ok((entry.0.as_slice() < to).then(|| entry.clone()));
                }
                *place = (place.0 + 1, 0);
            }
        };
        for p in 0..places.len() {
            heads[p] = pull(p, &mut places[p])?;
        }
        let step = |over: &mut redb::Range<&'static [u8], &'static [u8]>| -> Result<_> {
            Ok(over.next().transpose()?.map(|(k, v)| {
                let v = v.value();
                (k.value().to_vec(), (v[0] == 1).then(|| v[1..].to_vec()))
            }))
        };
        let mut top = step(&mut over)?;
        let mut out = vec![];
        while out.len() < limit {
            let least = heads.iter().flatten().chain(&top).map(|(k, _)| k).min().cloned();
            let Some(least) = least else { break };
            let mut found = None;
            // The newest has it: oldest part first.
            for p in 0..places.len() {
                if heads[p].as_ref().is_some_and(|(k, _)| *k == least) {
                    found = heads[p].take().map(|(_, v)| v);
                    heads[p] = pull(p, &mut places[p])?;
                }
            }
            if top.as_ref().is_some_and(|(k, _)| *k == least) {
                found = top.take().map(|(_, v)| v);
                top = step(&mut over)?;
            }
            if let Some(Some(v)) = found {
                out.push((least, v));
            }
        }
        Ok(out)
    }
    fn get(&self, k: &[u8]) -> Result<Option<Entry>> {
        let read = self.over.db.begin_read()?;
        if let Some(v) = read.open_table(OVER)?.get(k)? {
            let v = v.value();
            return Ok((v[0] == 1).then(|| v[1..].to_vec()));
        }
        for (firsts, start) in self.parts.iter().rev() {
            let n = firsts.partition_point(|first| first.as_slice() <= k);
            if n == 0 {
                continue;
            }
            let block = self.block(start + n - 1)?;
            if let Ok(i) = block.binary_search_by(|(key, _)| key.as_slice().cmp(k)) {
                return Ok(block[i].1.clone());
            }
        }
        Ok(None)
    }
    fn apply(&mut self, changes: &Changes) -> Result<()> {
        // Check the old rows, as a follower does.
        for ((t, k), (old, _)) in changes {
            ensure!(self.get(&[&[*t], k.as_slice()].concat())? == *old, "an old row differs");
        }
        let txn = self.over.db.begin_write()?;
        {
            let mut table = txn.open_table(OVER)?;
            for (k, v) in puts(changes)? {
                let v = v.map_or(vec![0], |v| [&[1], v.as_slice()].concat());
                table.insert(k.as_slice(), v.as_slice())?;
            }
        }
        txn.commit()?;
        Ok(())
    }
}
const OVER: redb::TableDefinition<&[u8], &[u8]> = redb::TableDefinition::new("over");

/// What a server does with a state.
trait Server {
    fn get(&self, k: &[u8]) -> Result<Option<Entry>>;
    fn range(&self, from: &[u8], to: &[u8], limit: usize) -> Result<usize>;
    fn apply(&mut self, changes: &Changes) -> Result<()>;
}
impl Server for Merged {
    fn get(&self, k: &[u8]) -> Result<Option<Entry>> {
        Merged::get(self, k)
    }
    fn range(&self, from: &[u8], to: &[u8], limit: usize) -> Result<usize> {
        Ok(Merged::range(self, from, to, limit)?.len())
    }
    fn apply(&mut self, changes: &Changes) -> Result<()> {
        Merged::apply(self, changes)
    }
}
impl Server for Redb {
    fn get(&self, k: &[u8]) -> Result<Option<Entry>> {
        self.db_snapshot()?.get(k[0], &k[1..])
    }
    fn range(&self, from: &[u8], to: &[u8], limit: usize) -> Result<usize> {
        let mut n = 0;
        self.db_snapshot()?.scan(from[0], &from[1..], &to[1..], &mut |_, _| {
            n += 1;
            Ok(n < limit)
        })?;
        Ok(n)
    }
    fn apply(&mut self, changes: &Changes) -> Result<()> {
        self.write(&mut |tx| {
            for ((t, k), (old, new)) in changes {
                ensure!(tx.get(*t, k)? == *old, "an old row differs");
                zset::apply_known(tx, *t, k, old.as_deref(), new.as_deref())?;
            }
            Ok(())
        })
    }
}

/// Recover at event `at` and go on through `tail` more, by each way, over a link.
pub fn recover(dir: &Path, how: &str, piece: usize, links: &str, rounds: usize, eager: bool) -> Result<()> {
    let (at, tail) = (2144, 100);
    let mut events = skip(dir, at)?;
    let mut next = vec![];
    for _ in 0..tail {
        next.push(zset::unpacked(&events.next()?.context("too few events")?.1)?);
    }
    // The state then: what the base has, and what the events since have changed.
    let mut state = BTreeMap::new();
    each_row(&rows_after(dir, FIRST)?, &mut |t, k, v| {
        state.insert((t, k.to_vec()), v.to_vec());
        Ok(())
    })?;
    let change = |state: &mut BTreeMap<_, _>, changes: &Changes| {
        for (key, (_, new)) in changes {
            match new {
                Some(new) => state.insert(key.clone(), new.clone()),
                None => state.remove(key),
            };
        }
    };
    let mut before = skip(dir, FIRST)?;
    for _ in FIRST..at {
        change(&mut state, &zset::unpacked(&before.next()?.context("too few events")?.1)?);
    }
    // What will be read: rows and their edges, spread over all Flows and nodes.
    let (mut wanted, mut owners) = (vec![], BTreeSet::new());
    for (t, k) in state.keys() {
        if *t == 2 || *t == 11 {
            wanted.push([&[*t], k.as_slice()].concat());
        }
        if *t == 18 {
            // The index of edges by what retains them.
            owners.insert([&[19], key([&codec::read_key(k)?[1]]).as_slice()].concat());
        }
    }
    let owners: Vec<_> = owners.into_iter().collect();
    let place = |i: usize, n: usize| i.wrapping_mul(0x9e3779b1) % n;
    let pick = |i: usize| &wanted[place(i, wanted.len())];
    // Made before the clock starts.
    #[derive(Clone)]
    enum Kind {
        Image(Vec<Vec<u8>>, u64),
        Entries(Vec<Part>),
        Rows(Vec<u8>),
    }
    let kind = match how {
        "redb-image" => {
            let mut live = Live::start(dir, FIRST)?;
            let mut events = skip(dir, FIRST)?;
            for _ in FIRST..at {
                live.apply(&events.next()?.context("too few events")?.1)?;
            }
            live.settle()?;
            let size = live.file.metadata()?.len();
            let mut whole = vec![0; size as usize];
            live.file.read_exact_at(&mut whole, 0)?;
            Kind::Image(whole.chunks(piece).map(squeeze).collect::<Result<_>>()?, size)
        }
        "entries" => Kind::Entries(levels(dir, (FIRST, at), 10, piece)?.0.parts()?),
        "rows" => {
            let mut raw = vec![];
            for ((t, k), v) in &state {
                plain::put_row(&mut raw, *t, k, v)?;
            }
            Kind::Rows(squeeze(&raw)?)
        }
        _ => anyhow::bail!("no way {how}"),
    };
    next.iter().for_each(|changes| change(&mut state, changes));
    let links = links.split(',').flat_map(|link| (0..rounds).map(move |_| link));
    for link in links {
    let (ms, mib) = link.split_once('/').context("ms/MiB")?;
    let (ms, mib): (f64, f64) = (ms.parse()?, mib.parse()?);
    let link = Link::new(ms, mib);
    let kind = kind.clone();
    let begin = Instant::now();
    let (mut server, pieces): (Box<dyn Server>, Option<Arc<Pieces>>) = match kind {
        Kind::Image(remote, size) => {
            // The list of chunks, 32 bytes each, comes first, as an index of blocks does below.
            link.fetch(remote.len() * 40);
            let pieces = Pieces::new(link.clone(), remote, piece)?;
            pieces.local.set_len(size)?;
            let filling = if eager { pieces.fill() } else { vec![] };
            for thread in filling {
                thread.join().unwrap()?;
            }
            let store = Redb::over(Lazy { pieces: pieces.clone(), image: size }, true)?;
            (Box::new(store), Some(pieces))
        }
        Kind::Entries(parts) => {
            link.fetch(parts.iter().map(Part::index).sum());
            let (mut firsts, mut remote) = (vec![], vec![]);
            for part in parts {
                firsts.push((part.blocks.iter().map(|(k, _)| k.clone()).collect(), remote.len()));
                remote.extend(part.blocks.into_iter().map(|(_, b)| b));
            }
            // A block may be a little larger than asked. Its place starts with its length.
            let mut widest = 0;
            let remote: Vec<_> = (remote.into_iter())
                .map(|b| {
                    let raw = zstd::bulk::decompress(&b, 16 << 20)?;
                    widest = widest.max(raw.len() + 4);
                    squeeze(&[&(raw.len() as u32).to_le_bytes(), raw.as_slice()].concat())
                })
                .collect::<Result<_>>()?;
            let pieces = Pieces::new(link.clone(), remote, widest)?;
            let over = Redb::plain(&scratch("over"), true)?;
            let txn = over.db.begin_write()?;
            txn.open_table(OVER)?;
            txn.commit()?;
            for thread in if eager { pieces.fill() } else { vec![] } {
                thread.join().unwrap()?;
            }
            (Box::new(Merged { parts: firsts, pieces: pieces.clone(), over, hot: Default::default() }), Some(pieces))
        }
        Kind::Rows(bytes) => {
            // In ranges of 1 MiB at once, as a large object is best fetched.
            let threads: Vec<_> = (bytes.chunks(1 << 20).map(<[u8]>::len))
                .map(|n| (link.clone(), n))
                .map(|(link, n)| std::thread::spawn(move || link.fetch(n)))
                .collect();
            threads.into_iter().for_each(|t| t.join().unwrap());
            std::hint::black_box(Sha256::digest(&bytes));
            let mut store = Redb::plain(&scratch("rows"), true)?;
            let mut input = std::io::BufReader::new(zstd::Decoder::new(bytes.as_slice())?);
            let mut done = false;
            while !done {
                store.write(&mut |tx| {
                    for _ in 0..4096 {
                        let Some((t, k, v)) = read_row(&mut input)? else {
                            done = true;
                            break;
                        };
                        zset::apply_known(tx, t, &k, None, Some(&v))?;
                    }
                    Ok(())
                })?;
            }
            (Box::new(store), None)
        }
    };
    let opened = us(begin) / 1e3;
    ensure!(server.get(pick(1))?.is_some(), "a row is missing");
    let first = us(begin) / 1e3;
    let asked_first = link.asked();
    let filling = match (&pieces, eager) {
        (Some(pieces), false) if std::env::var("NO_FILL").is_err() => pieces.fill(),
        _ => vec![],
    };
    let mut reads = |server: &dyn Server, from: usize, n: usize| -> Result<Vec<f64>> {
        let mut times = vec![];
        for i in from..from + n {
            let start = Instant::now();
            if i % 4 == 3 {
                let from = &owners[place(i, owners.len())];
                let end = [from.as_slice(), &[0xff]].concat();
                std::hint::black_box(server.range(from, &end, 64)?);
            } else {
                std::hint::black_box(server.get(pick(i))?);
            }
            times.push(us(start));
        }
        Ok(times)
    };
    let hundred = reads(&*server, 2, 100)?;
    let read = us(begin) / 1e3;
    let asked_reads = link.asked();
    let mut slowest = 0f64;
    for changes in &next {
        let start = Instant::now();
        server.apply(changes)?;
        slowest = slowest.max(us(start) / 1e3);
    }
    let caught = us(begin) / 1e3;
    let asked_caught = link.asked();
    for thread in filling {
        thread.join().unwrap()?;
    }
    let full = us(begin) / 1e3;
    // Warm up, then what it is like from then on.
    reads(&*server, 1000, 4000)?;
    let after = reads(&*server, 5000, 20000)?;
    // Every row is what the events come to.
    let mut wrong = 0;
    for ((t, k), v) in &state {
        wrong += (server.get(&[&[*t], k.as_slice()].concat())?.as_ref() != Some(v)) as usize;
    }
    ensure!(wrong == 0, "{wrong} rows differ");
    let asked = link.asked();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    println!("{}", json!({"way": how, "copies": copies(), "piece": piece, "link_ms": ms, "link_mib": mib, "eager": eager,
        "opened_ms": opened, "first_ms": first, "first_asked": asked_first,
        "read_ms": read, "read_asked": asked_reads, "read_median_ms": middle(hundred.clone()) / 1e3,
        "caught_up_ms": caught, "caught_up_asked": asked_caught, "slowest_event_ms": slowest,
        "full_ms": full, "asked": asked, "later_reads_us": mean(&after)}));
    }
    Ok(())
}
/// Typed rows and changes, for `vortex/`.
pub fn export(dir: &Path, out: &Path) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(out)?;
    let mut rows = std::io::BufWriter::new(File::create(out.join("rows.bin"))?);
    let put = |out: &mut dyn Write, vals: &[Val]| -> Result<()> {
        for v in vals {
            let (tag, bytes) = match v {
                Val::Null => (0u8, vec![]),
                Val::Int(i) => (1, i.to_le_bytes().to_vec()),
                Val::Text(s) => (2, s.as_bytes().to_vec()),
                Val::Blob(b) => (3, b.clone()),
            };
            out.write_all(&[tag])?;
            out.write_all(&(bytes.len() as u32).to_le_bytes())?;
            out.write_all(&bytes)?;
        }
        Ok(())
    };
    each_row(&plain::base(dir, 2244)?.0, &mut |t, k, v| {
        rows.write_all(&[t, table(t).cols.len() as u8])?;
        put(&mut rows, &row(table(t), k, v)?)
    })?;
    rows.flush()?;
    // Each event: how many changes, then each as its table, its width, 1 for an old row or 2 for a new one or 3, and those.
    let mut all = std::io::BufWriter::new(File::create(out.join("events.bin"))?);
    let mut events = skip(dir, FIRST)?;
    while let Some((_, packed, _)) = events.next()? {
        let changes = zset::unpacked(&packed)?;
        all.write_all(&(changes.len() as u32).to_le_bytes())?;
        all.write_all(&(packed.len() as u32).to_le_bytes())?;
        for ((t, k), (old, new)) in &changes {
            all.write_all(&[*t, table(*t).cols.len() as u8, old.is_some() as u8 | (new.is_some() as u8) << 1])?;
            for v in [old, new].into_iter().flatten() {
                put(&mut all, &row(table(*t), k, v)?)?;
            }
        }
    }
    all.flush()?;
    let names: BTreeMap<_, _> = codec::TABLES.iter().map(|t| (t.id, json!({"name": t.name, "db": t.db, "cols": t.cols, "pk": t.pk}))).collect();
    std::fs::write(out.join("tables.json"), serde_json::to_vec(&names)?)?;
    let _ = load;
    Ok(())
}

// Pages that backups share, as a tree of pages would.

/// What a backup of some files uploads if it shares every page that the last one had.
#[derive(Default)]
struct Shared {
    files: Vec<Vec<u8>>,
    pages: Vec<Vec<[u8; 32]>>,
    known: std::collections::HashSet<[u8; 32]>,
    /// Which group of 16 pages has each page now, of each file, and how large each group is.
    held: Vec<Vec<usize>>,
    first: BTreeMap<&'static str, usize>,
    last: BTreeMap<&'static str, usize>,
    groups: Vec<(usize, usize)>,
    /// By name, for each backup.
    found: BTreeMap<&'static str, Vec<usize>>,
}
impl Shared {
    /// Pages in one node of the tree, and what it has of each: 32 bytes of digest and 8 of place.
    const NODE: usize = 64;
    const EDGE: usize = 40;
    fn add(&mut self, files: Vec<Vec<u8>>, first: bool) -> Result<()> {
        let size = page_size() as usize;
        let hashed: Vec<Vec<[u8; 32]>> =
            files.iter().map(|f| f.chunks(size).map(|p| *blake3::hash(p).as_bytes()).collect()).collect();
        let mut now: BTreeMap<&'static str, usize> = BTreeMap::new();
        for (n, (file, pages)) in files.iter().zip(&hashed).enumerate() {
            let old = self.pages.get(n).cloned().unwrap_or_default();
            let changed: Vec<usize> = (0..pages.len()).filter(|p| old.get(*p) != Some(&pages[*p])).collect();
            // Of those, the ones whose contents were nowhere in the last backup.
            let fresh: Vec<usize> = changed.iter().copied().filter(|p| !self.known.contains(&pages[*p])).collect();
            let page = |p: usize| &file[p * size..((p + 1) * size).min(file.len())];
            let packed = |all: &[usize], by: usize| -> Result<usize> {
                all.chunks(by).map(|some| Ok(squeeze(&some.iter().flat_map(|p| page(*p)).copied().collect::<Vec<_>>())?.len())).sum()
            };
            let mut nodes = 0;
            let (mut at, mut span) = (changed.clone(), pages.len());
            while span > 1 && !at.is_empty() {
                at.iter_mut().for_each(|p| *p /= Self::NODE);
                at.dedup();
                nodes += at.iter().map(|n| (span - n * Self::NODE).min(Self::NODE) * Self::EDGE).sum::<usize>();
                span = span.div_ceil(Self::NODE);
            }
            // Where a reader finds each page, if every backup writes its changed pages in groups of 16.
            if self.held.len() <= n {
                self.held.push(vec![]);
            }
            self.held[n].resize(pages.len(), 0);
            for some in changed.chunks((64 << 10) / size) {
                self.groups.push((packed(some, (64 << 10) / size)?, some.len()));
                some.iter().for_each(|p| self.held[n][*p] = self.groups.len() - 1);
            }
            *now.entry("pages changed").or_default() += changed.len();
            *now.entry("pages new").or_default() += fresh.len();
            *now.entry("tree nodes").or_default() += nodes;
            // Instead of a tree, a list of what changed.
            *now.entry("list").or_default() += changed.len() * (Self::EDGE + 4);
            *now.entry("each page alone").or_default() += packed(&fresh, 1)?;
            *now.entry("16 pages together").or_default() += packed(&fresh, (64 << 10) / size)?;
            for (name, pages) in [("chunks of 16 KB", (16 << 10) / size), ("chunks of 64 KB", (64 << 10) / size)] {
                let mut chunks: Vec<usize> = changed.iter().map(|p| p / pages).collect();
                chunks.dedup();
                for c in chunks {
                    let from = c * pages * size;
                    *now.entry(name).or_default() += squeeze(&file[from..(from + pages * size).min(file.len())])?.len();
                }
            }
            // The least that a comparison with the whole last backup could leave, which a reader needs to undo it.
            if let (false, Some(last), false) = (first, self.files.get(n), fresh.is_empty()) {
                let mut out = zstd::stream::write::Encoder::with_ref_prefix(vec![], 3, last)?;
                out.window_log(27)?;
                out.long_distance_matching(true)?;
                for p in &fresh {
                    std::io::Write::write_all(&mut out, page(*p))?;
                }
                *now.entry("bytes against the last").or_default() += out.finish()?.len();
            }
        }
        if !first {
            for name in ["pages changed", "pages new", "tree nodes", "list", "each page alone", "16 pages together", "chunks of 16 KB", "chunks of 64 KB", "bytes against the last"] {
                self.found.entry(name).or_default().push(now.get(name).copied().unwrap_or_default());
            }
        }
        let mut live: BTreeMap<usize, usize> = BTreeMap::new();
        self.held.iter().flatten().for_each(|g| *live.entry(*g).or_default() += 1);
        *now.entry("requests to load all").or_default() = live.len();
        *now.entry("bytes to load all").or_default() = live.keys().map(|g| self.groups[*g].0).sum();
        *now.entry("bytes of live pages").or_default() = live.iter().map(|(g, n)| self.groups[*g].0 * n / self.groups[*g].1).sum();
        *now.entry("bytes of all backups").or_default() = self.groups.iter().map(|g| g.0).sum();
        if first {
            self.first = now.clone();
        }
        self.last = now.clone();
        self.known = hashed.iter().flatten().copied().collect();
        (self.files, self.pages) = (files, hashed);
        Ok(())
    }
}
pub fn page_sizes(dir: &Path, every: usize, how: &str) -> Result<()> {
    let mut shared = Shared::default();
    let read = |file: &File| -> Result<Vec<u8>> {
        let mut all = vec![0; file.metadata()?.len() as usize];
        file.read_exact_at(&mut all, 0)?;
        Ok(all)
    };
    let mut batches = |apply: &mut dyn FnMut(&[Vec<u8>]) -> Result<Vec<Vec<u8>>>| -> Result<()> {
        shared.add(apply(&[])?, true)?;
        let mut events = skip(dir, FIRST)?;
        loop {
            let mut some = vec![];
            while some.len() < every {
                let Some((_, packed, _)) = events.next()? else { break };
                some.push(packed.to_vec());
            }
            if some.is_empty() {
                return Ok(());
            }
            shared.add(apply(&some)?, false)?;
        }
    };
    match how {
        // As a server has it, a transaction for each event; or a copy that is written once for each backup.
        "redb" | "redb-once" => {
            let mut live = Live::start(dir, FIRST)?;
            batches(&mut |some| {
                if how == "redb" {
                    some.iter().try_for_each(|packed| live.apply(packed))?;
                } else {
                    live.store.write(&mut |tx| {
                        some.iter().try_for_each(|packed| zset::unpack(packed, |t, k, old, new| zset::apply_known(tx, t, k, old, new)))
                    })?;
                }
                live.settle()?;
                Ok(vec![read(&live.file)?])
            })?;
        }
        "sqlite" | "turso-cow" => {
            let (mut store, _, _) = plain::start(how, dir, FIRST)?;
            batches(&mut |some| {
                for packed in some {
                    store.write(&mut |tx| plain::apply(tx, packed))?;
                }
                if let Some(views) = store.views() {
                    return views?.iter().map(|view| {
                        let mut image = vec![];
                        view.copy_to(&mut image)?;
                        Ok(image)
                    }).collect();
                }
                store.paths().iter().filter(|p| !p.to_string_lossy().ends_with("-wal") && !p.to_string_lossy().ends_with("-shm")).map(|path| {
                    let (busy, ..): (i64, i64, i64) = rusqlite::Connection::open(path)?
                        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    ensure!(busy == 0, "a checkpoint was refused");
                    read(&File::open(path)?)
                }).collect()
            })?;
        }
        _ => anyhow::bail!("no way {how}"),
    }
    let whole: usize = shared.files.iter().map(Vec::len).sum();
    for name in ["requests to load all", "bytes to load all", "bytes of live pages", "bytes of all backups"] {
        println!("{}", json!({"way": how, "page": page_size(), "every": every, "what": name, "at_first": shared.first[name], "at_last": shared.last[name]}));
    }
    for (name, all) in &shared.found {
        println!("{}", json!({"way": how, "page": page_size(), "every": every, "what": name, "backups": all.len(), "whole": whole,
            "mean": all.iter().sum::<usize>() / all.len(), "median": middle(all.iter().map(|n| *n as f64).collect())}));
    }
    Ok(())
}

// Recovery at the head of the Timeline: from an image that shares pages, or from a whole one and what changed since.

struct Group {
    pack: usize,
    pages: Vec<usize>,
    bytes: Vec<u8>,
}
/// Where the pages of an image are, after backups that each wrote what had changed.
struct Layout {
    owner: Vec<usize>,
    groups: Vec<Group>,
    size: u64,
    /// What each backup uploaded: pages, pages of older packs written again, and the tree.
    wrote: Vec<[usize; 3]>,
}
const NODE: usize = 64;
const EDGE: usize = 40;
impl Layout {
    /// Of a backup at `from`, and one after every `every` events until `until`.
    fn build(dir: &Path, from: usize, until: usize, every: usize) -> Result<Self> {
        let size = page_size() as usize;
        let mut live = Live::start(dir, FIRST)?;
        let mut events = skip(dir, FIRST)?;
        for _ in FIRST..from {
            live.apply(&events.next()?.context("too few events")?.1)?;
        }
        let mut this = Self { owner: vec![], groups: vec![], size: 0, wrote: vec![] };
        let mut known: Vec<[u8; 32]> = vec![];
        let mut at = from;
        let mut pack = 0;
        loop {
            live.settle()?;
            this.size = live.file.metadata()?.len();
            let pages = this.size.div_ceil(size as u64) as usize;
            known.resize(pages, [0; 32]);
            this.owner.resize(pages, usize::MAX);
            let dirty = std::mem::take(&mut *live.dirty.lock().unwrap());
            let read = |p: usize| -> Result<Vec<u8>> {
                let mut bytes = vec![0; size];
                live.file.read_exact_at(&mut bytes, (p * size) as u64)?;
                Ok(bytes)
            };
            let mut changed = vec![];
            for p in if pack == 0 { (0..pages).collect::<Vec<_>>() } else { dirty.into_iter().map(|p| p as usize).filter(|p| *p < pages).collect() } {
                let digest = *blake3::hash(&read(p)?).as_bytes();
                if known[p] != digest {
                    known[p] = digest;
                    changed.push(p);
                }
            }
            let mut wrote = [this.pack(&changed, pack, &read)?, 0, 0];
            // Once half of what the packs have is unused, write what is left in the emptiest again.
            loop {
                let mut live: BTreeMap<usize, usize> = BTreeMap::new();
                this.owner.iter().for_each(|g| *live.entry(*g).or_default() += 1);
                let mut packs: BTreeMap<usize, (f64, f64, Vec<usize>)> = BTreeMap::new();
                for (n, g) in this.groups.iter().enumerate() {
                    let used = live.get(&n).copied().unwrap_or_default();
                    let pack = packs.entry(g.pack).or_default();
                    pack.0 += g.bytes.len() as f64;
                    pack.1 += g.bytes.len() as f64 * used as f64 / g.pages.len() as f64;
                    if used > 0 {
                        pack.2.push(n);
                    }
                }
                packs.retain(|_, p| !p.2.is_empty());
                let (all, used) = packs.values().fold((0., 0.), |s, p| (s.0 + p.0, s.1 + p.1));
                if all <= 2. * used {
                    break;
                }
                let (_, (_, _, groups)) = packs.into_iter().filter(|(n, _)| *n != pack).min_by(|a, b| (a.1.1 / a.1.0).total_cmp(&(b.1.1 / b.1.0))).unwrap();
                let mut again: Vec<usize> = groups.iter().flat_map(|g| this.groups[*g].pages.iter().copied().filter(|p| this.owner[*p] == *g).collect::<Vec<_>>()).collect();
                again.sort();
                wrote[1] += this.pack(&again, pack, &read)?;
                changed.extend(again);
            }
            changed.sort();
            changed.dedup();
            let (mut nodes, mut span) = (changed, pages);
            while span > 1 {
                nodes.iter_mut().for_each(|p| *p /= NODE);
                nodes.dedup();
                wrote[2] += nodes.iter().map(|n| (span - n * NODE).min(NODE) * EDGE).sum::<usize>();
                span = span.div_ceil(NODE);
            }
            this.wrote.push(wrote);
            pack += 1;
            if at >= until {
                return Ok(this);
            }
            for _ in 0..every.min(until - at) {
                live.apply(&events.next()?.context("too few events")?.1)?;
                at += 1;
            }
        }
    }
    fn pack(&mut self, pages: &[usize], pack: usize, read: &dyn Fn(usize) -> Result<Vec<u8>>) -> Result<usize> {
        let mut all = 0;
        for some in pages.chunks((64 << 10) / page_size() as usize) {
            let raw = some.iter().map(|p| read(*p)).collect::<Result<Vec<_>>>()?.concat();
            let bytes = squeeze(&raw)?;
            all += bytes.len();
            some.iter().for_each(|p| self.owner[*p] = self.groups.len());
            self.groups.push(Group { pack, pages: some.to_vec(), bytes });
        }
        Ok(all)
    }
}
struct Packs {
    link: Arc<Link>,
    layout: Arc<Layout>,
    /// Of each group, and of the tree's nodes that are there. 0 not there, 1 being fetched, 2 there.
    have: (Mutex<(Vec<u8>, std::collections::HashSet<(usize, usize)>)>, Condvar),
    local: File,
}
impl Packs {
    fn new(link: Arc<Link>, layout: Arc<Layout>) -> Result<Arc<Self>> {
        let path = scratch("packs");
        let local = File::options().create(true).truncate(true).read(true).write(true).open(&path)?;
        std::fs::remove_file(path)?;
        local.set_len(layout.size)?;
        let mut there = vec![0; layout.groups.len()];
        // What is empty needs no request: the tree says so.
        for (n, g) in layout.groups.iter().enumerate() {
            let raw = zstd::bulk::decompress(&g.bytes, 1 << 17)?;
            if raw.iter().all(|b| *b == 0) {
                there[n] = 2;
            }
        }
        Ok(Arc::new(Self { link, layout, have: (Mutex::new((there, Default::default())), Condvar::new()), local }))
    }
    fn need(&self, page: usize) -> Result<()> {
        // The nodes above it, from the root down.
        let mut above = vec![];
        let (mut span, mut n, mut level) = (self.layout.owner.len(), page, 0);
        while span > 1 {
            n /= NODE;
            span = span.div_ceil(NODE);
            above.push((level, n));
            level += 1;
        }
        let group = self.layout.owner[page];
        if self.have.0.lock().unwrap().0[group] == 2 {
            return Ok(());
        }
        for node in above.into_iter().rev() {
            if self.have.0.lock().unwrap().1.insert(node) {
                self.link.fetch(NODE * EDGE);
            }
        }
        {
            let mut have = self.have.0.lock().unwrap();
            loop {
                match have.0[group] {
                    0 => break,
                    2 => return Ok(()),
                    _ => have = self.have.1.wait(have).unwrap(),
                }
            }
            have.0[group] = 1;
        }
        self.link.fetch(self.layout.groups[group].bytes.len());
        self.keep(group)
    }
    fn keep(&self, n: usize) -> Result<()> {
        let group = &self.layout.groups[n];
        std::hint::black_box(Sha256::digest(&group.bytes));
        let raw = zstd::bulk::decompress(&group.bytes, 1 << 17)?;
        for (page, bytes) in group.pages.iter().zip(raw.chunks(page_size() as usize)) {
            if self.layout.owner[*page] == n {
                self.local.write_all_at(bytes, *page as u64 * page_size())?;
            }
        }
        self.have.0.lock().unwrap().0[n] = 2;
        self.have.1.notify_all();
        Ok(())
    }
    /// Fetch all that is left behind what is asked for: neighbours in a pack together, up to about 1 MiB.
    fn fill(self: &Arc<Self>) -> Vec<std::thread::JoinHandle<Result<()>>> {
        let used: BTreeSet<usize> = self.layout.owner.iter().copied().collect();
        let mut runs: Vec<Vec<usize>> = vec![];
        for n in used {
            match runs.last_mut() {
                Some(run) if run.len() < 16 && run.last() == Some(&(n - 1)) && self.layout.groups[n - 1].pack == self.layout.groups[n].pack => run.push(n),
                _ => runs.push(vec![n]),
            }
        }
        let runs = Arc::new(runs);
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // The rest of the tree, from each pack that has some of it.
        let packs = self.layout.groups.iter().map(|g| g.pack).collect::<BTreeSet<_>>().len();
        let tree = self.layout.owner.len() * EDGE / packs;
        let trees = Arc::new(std::sync::atomic::AtomicUsize::new(packs));
        (0..15).map(|_| {
            let (this, runs, next, trees) = (self.clone(), runs.clone(), next.clone(), trees.clone());
            std::thread::spawn(move || {
                use std::sync::atomic::Ordering::Relaxed;
                while trees.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok() {
                    this.link.fetch(tree);
                }
                loop {
                    let Some(run) = runs.get(next.fetch_add(1, Relaxed)) else { return Ok(()) };
                    let wanted: Vec<_> = {
                        let mut have = this.have.0.lock().unwrap();
                        let wanted: Vec<_> = run.iter().copied().filter(|n| have.0[*n] == 0).collect();
                        wanted.iter().for_each(|n| have.0[*n] = 1);
                        wanted
                    };
                    if !wanted.is_empty() {
                        this.link.fetch(wanted.iter().map(|n| this.layout.groups[*n].bytes.len()).sum());
                        wanted.into_iter().try_for_each(|n| this.keep(n))?;
                    }
                }
            })
        }).collect()
    }
}
impl std::fmt::Debug for Packs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Packs")
    }
}
#[derive(Debug)]
struct Packed(Arc<Packs>);
impl Packed {
    fn need(&self, at: u64, n: usize) -> Result<(), redb::BackendError> {
        let end = (at + n as u64).min(self.0.layout.size);
        for page in at / page_size()..end.div_ceil(page_size()) {
            self.0.need(page as usize).map_err(|e| io(std::io::Error::other(e.to_string())))?;
        }
        Ok(())
    }
}
impl redb::StorageBackend for Packed {
    fn len(&self) -> Result<u64, redb::BackendError> {
        Ok(self.0.local.metadata().map_err(io)?.len())
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.need(at, out.len())?;
        self.0.local.read_exact_at(out, at).map_err(io)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.0.local.set_len(len).map_err(io)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        Ok(())
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        self.need(at, data.len())?;
        self.0.local.write_all_at(data, at).map_err(io)
    }
}

/// Answer at event 2144 + `tail`, from a backup at 2144 that is an image with shared pages (`since` 0), or a whole image
/// of `since` events before and the net changes after it. The events of the tail are fetched one by one either way.
/// `over`: answer from the changes laid over the image, before they are in it.
pub fn head(dir: &Path, since: usize, tail: usize, links: &str, rounds: usize) -> Result<()> {
    let at = 2144;
    let mut state = BTreeMap::new();
    each_row(&rows_after(dir, FIRST)?, &mut |t, k, v| {
        state.insert((t, k.to_vec()), v.to_vec());
        Ok(())
    })?;
    let mut events = skip(dir, FIRST)?;
    let (mut changes, mut later) = (Changes::new(), vec![]);
    for n in FIRST..at + tail {
        let packed = events.next()?.context("too few events")?.1.to_vec();
        let made = zset::unpacked(&packed)?;
        for (key, (_, new)) in &made {
            match new {
                Some(new) => state.insert(key.clone(), new.clone()),
                None => state.remove(key),
            };
        }
        if n >= at {
            later.push(packed);
        } else if n >= at - since {
            compose(&mut changes, made)?;
        }
    }
    let layout = Arc::new(if since == 0 { Layout::build(dir, FIRST, at, 10)? } else { Layout::build(dir, at - since, at - since, 10)? });
    let changes = squeeze(&zset::pack(&changes)?)?;
    let wanted: Vec<_> = state.keys().filter(|(t, _)| *t == 2 || *t == 11).cloned().collect();
    let pick = |i: usize| &wanted[i.wrapping_mul(0x9e3779b1) % wanted.len()];
    for over in [false, true] {
    for link in links.split(',').flat_map(|link| (0..rounds).map(move |_| link)) {
        let (ms, mib) = link.split_once('/').context("ms/MiB")?;
        let (ms, mib): (f64, f64) = (ms.parse()?, mib.parse()?);
        let link = Link::new(ms, mib);
        let packs = Packs::new(link.clone(), layout.clone())?;
        let begin = Instant::now();
        // The root.
        link.fetch(4096);
        let (net, store) = std::thread::scope(|s| -> Result<_> {
            let net = s.spawn(|| -> Result<Changes> {
                std::thread::scope(|s| {
                    if since > 0 {
                        for part in changes.chunks(1 << 20) {
                            s.spawn(|| link.fetch(part.len()));
                        }
                    }
                    for event in &later {
                        // With its commands, an event is about twice its edits.
                        s.spawn(|| link.fetch(event.len() * 2));
                    }
                });
                let mut net = Changes::new();
                if since > 0 {
                    std::hint::black_box(Sha256::digest(&changes));
                    net = zset::unpacked(&zstd::bulk::decompress(&changes, 256 << 20)?)?;
                }
                for event in &later {
                    std::hint::black_box(Sha256::digest(event));
                    compose(&mut net, zset::unpacked(event)?)?;
                }
                Ok(net)
            });
            let store = Redb::over(Packed(packs.clone()), true)?;
            Ok((net.join().unwrap()?, store))
        })?;
        let mut server: Box<dyn Server> = Box::new(store);
        let laid = if over { Some(puts(&net)?) } else { None };
        let mut applied = 0.;
        let mut filling = vec![];
        if !over {
            // Applying touches pages all over, so fetch them all meanwhile.
            filling = packs.fill();
            server.apply(&net)?;
            applied = us(begin) / 1e3;
        }
        let get = |server: &dyn Server, (t, k): &(u8, Vec<u8>)| -> Result<Option<Entry>> {
            let k = [&[*t], k.as_slice()].concat();
            match laid.as_ref().and_then(|laid| laid.get(&k)) {
                Some(new) => Ok(new.clone()),
                None => server.get(&k),
            }
        };
        ensure!(get(&*server, pick(1))?.as_ref() == state.get(pick(1)), "a row differs");
        let first = us(begin) / 1e3;
        let asked_first = link.asked();
        if over {
            filling = packs.fill();
        }
        for i in 2..102 {
            ensure!(get(&*server, pick(i))?.as_ref() == state.get(pick(i)), "a row differs");
        }
        let hundred = us(begin) / 1e3;
        if over {
            server.apply(&net)?;
            applied = us(begin) / 1e3;
        }
        for thread in filling {
            thread.join().unwrap()?;
        }
        let full = us(begin) / 1e3;
        let mut wrong = 0;
        for ((t, k), v) in &state {
            wrong += (server.get(&[&[*t], k.as_slice()].concat())?.as_ref() != Some(v)) as usize;
        }
        ensure!(wrong == 0, "{wrong} rows differ");
        println!("{}", json!({"since": since, "tail": tail, "page": page_size(), "copies": copies(), "over": over, "link_ms": ms, "link_mib": mib,
            "changes": if since > 0 { changes.len() } else { 0 }, "rows_changed": net.len(), "first_ms": first, "first_asked": asked_first, "hundred_ms": hundred,
            "applied_ms": applied, "full_ms": full, "asked": link.asked()}));
    }
    }
    let medians: Vec<f64> = if layout.wrote.len() > 1 {
        (0..3).map(|n| middle(layout.wrote.iter().skip(1).map(|w| w[n] as f64).collect())).collect()
    } else {
        vec![]
    };
    let mean = |n: usize| layout.wrote.iter().skip(1).map(|w| w[n]).sum::<usize>() / (layout.wrote.len() - 1).max(1);
    println!("{}", json!({"since": since, "page": page_size(), "copies": copies(), "image": layout.wrote[0], "backups": layout.wrote.len() - 1,
        "mean_pages": mean(0), "mean_again": mean(1), "mean_tree": mean(2),
        "medians": medians}));
    Ok(())
}

/// What backups upload that are a whole image now and then, and net changes of rows after it, merged by 4: a new image comes
/// once what changed since takes `1 / share` of the last.
pub fn whole(dir: &Path, every: usize, share: usize) -> Result<()> {
    let mut live = Live::start(dir, FIRST)?;
    let mut events = skip(dir, FIRST)?;
    let image = |live: &mut Live| -> Result<usize> {
        live.settle()?;
        let size = live.file.metadata()?.len();
        let mut bytes = vec![0; 64 << 10];
        let mut all = 0;
        for at in (0..size).step_by(64 << 10) {
            let n = (size - at).min(64 << 10) as usize;
            live.file.read_exact_at(&mut bytes[..n], at)?;
            all += squeeze(&bytes[..n])?.len();
        }
        Ok(all)
    };
    let mut last = image(&mut live)?;
    let mut levels: Vec<(usize, Changes, usize)> = vec![];
    let (mut images, mut changed, mut parts) = (vec![], vec![], vec![]);
    'all: loop {
        let mut net = Changes::new();
        for _ in 0..every {
            let Some((_, packed, _)) = events.next()? else { break 'all };
            live.apply(&packed)?;
            compose(&mut net, zset::unpacked(&packed)?)?;
        }
        let mut level = 0;
        while levels.iter().filter(|l| l.0 == level).count() == 3 {
            let from = levels.len() - 3;
            let mut merged = Changes::new();
            for (_, older, _) in levels.drain(from..) {
                compose(&mut merged, older)?;
            }
            compose(&mut merged, net)?;
            net = merged;
            level += 1;
        }
        let size = squeeze(&zset::pack(&net)?)?.len();
        levels.push((level, net, size));
        if levels.iter().map(|l| l.2).sum::<usize>() * share > last {
            last = image(&mut live)?;
            images.push(last);
            levels.clear();
            changed.push(last);
        } else {
            changed.push(size);
        }
        parts.push(levels.len());
    }
    let count = changed.len();
    println!("{}", json!({"every": every, "share": share, "page": page_size(), "copies": copies(), "backups": count, "images": images,
        "mean": changed.iter().sum::<usize>() / count, "median": middle(changed.iter().map(|n| *n as f64).collect()),
        "mean_changes": (changed.iter().sum::<usize>() - images.iter().sum::<usize>()) / (count - images.len()).max(1),
        "since_now": levels.iter().map(|l| l.2).sum::<usize>(), "last_image": last, "most_parts": parts.iter().max()}));
    Ok(())
}
