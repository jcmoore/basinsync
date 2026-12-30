//! Events as Z-sets: every row that goes has weight -1, and every row that comes has +1.
use super::{
    codec::{self, Edits, read_varint, table, take, varint},
    kv::{self, Engine, Plain, Redb, Txn},
    run::{Events, Times, checked, genesis, scratch, us},
};
use anyhow::{Context, Result, ensure};
use redb::{ReadableDatabase, ReadableTable};
use sha2::{Digest, Sha384};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};

type Key = (u8, Vec<u8>);
/// Each row that an event changes, before and after. None is the same before and after.
pub type Changes = BTreeMap<Key, (Option<Vec<u8>>, Option<Vec<u8>>)>;
/// Whole rows (table, key, value) and their weights, none of them zero.
pub type Zset = BTreeMap<(u8, Vec<u8>, Vec<u8>), i64>;

pub fn changes(edits: &Edits, mut old: impl FnMut(u8, &[u8]) -> Result<Option<Vec<u8>>>) -> Result<Changes> {
    let mut out = Changes::new();
    for ((t, k), new) in edits {
        let old = old(*t, k)?;
        if old != *new {
            out.insert((*t, k.clone()), (old, new.clone()));
        }
    }
    Ok(out)
}
fn blob(out: &mut Vec<u8>, b: &[u8]) {
    varint(out, b.len() as u64);
    out.extend(b);
}
fn read_blob<'a>(b: &mut &'a [u8]) -> Result<&'a [u8]> {
    let n = read_varint(b)? as usize;
    take(b, n)
}
/// Form (b): each row whole, with its weight.
fn full_one(out: &mut Vec<u8>, (t, k): &Key, (old, new): &(Option<Vec<u8>>, Option<Vec<u8>>)) {
    for (sign, row) in [(0, old), (1, new)] {
        if let Some(v) = row {
            out.push(*t << 1 | sign);
            blob(out, k);
            blob(out, v);
        }
    }
}
pub fn full(changes: &Changes) -> Vec<u8> {
    let mut out = vec![];
    varint(&mut out, changes.values().map(|(a, b)| a.is_some() as u64 + b.is_some() as u64).sum());
    changes.iter().for_each(|(k, c)| full_one(&mut out, k, c));
    out
}
pub fn read_full(mut b: &[u8]) -> Result<Zset> {
    let mut out = Zset::new();
    for _ in 0..read_varint(&mut b)? {
        let head = take(&mut b, 1)?[0];
        let (k, v) = (read_blob(&mut b)?, read_blob(&mut b)?);
        add_row(&mut out, (head >> 1, k.to_vec(), v.to_vec()), if head & 1 == 1 { 1 } else { -1 });
    }
    ensure!(b.is_empty(), "bytes after the rows");
    Ok(out)
}
/// A value's columns, each as it is encoded.
fn columns(mut v: &[u8]) -> Result<Vec<&[u8]>> {
    let mut out = vec![];
    while !v.is_empty() {
        let start = v;
        let head = read_varint(&mut v)?;
        if head & 3 >= 2 {
            take(&mut v, (head >> 2) as usize)?;
        }
        out.push(&start[..start.len() - v.len()]);
    }
    Ok(out)
}
const DELETE: u8 = 0;
const INSERT: u8 = 1;
const UPDATE: u8 = 2;
/// Form (c): the key once, the new row, and the old values of the columns that changed.
fn pack_one(out: &mut Vec<u8>, (t, k): &Key, change: &(Option<Vec<u8>>, Option<Vec<u8>>)) -> Result<()> {
    match change {
        (Some(old), Some(new)) => {
            out.push(t << 2 | UPDATE);
            blob(out, k);
            blob(out, new);
            let (old, new) = (columns(old)?, columns(new)?);
            let differ = |n: &usize| old[*n] != new[*n];
            varint(out, (0..old.len()).filter(differ).map(|n| 1 << n).sum());
            (0..old.len()).filter(differ).for_each(|n| out.extend(old[n]));
        }
        (Some(row), None) | (None, Some(row)) => {
            out.push(t << 2 | if change.1.is_some() { INSERT } else { DELETE });
            blob(out, k);
            blob(out, row);
        }
        (None, None) => anyhow::bail!("no change"),
    }
    Ok(())
}
pub fn pack(changes: &Changes) -> Result<Vec<u8>> {
    let mut out = vec![];
    varint(&mut out, changes.len() as u64);
    changes.iter().try_for_each(|(k, c)| pack_one(&mut out, k, c))?;
    Ok(out)
}
pub fn unpack<'a>(mut b: &'a [u8], mut each: impl FnMut(u8, &'a [u8], Option<&[u8]>, Option<&'a [u8]>) -> Result<()>) -> Result<()> {
    for _ in 0..read_varint(&mut b)? {
        let head = take(&mut b, 1)?[0];
        let (k, row) = (read_blob(&mut b)?, read_blob(&mut b)?);
        match head & 3 {
            INSERT => each(head >> 2, k, None, Some(row))?,
            DELETE => each(head >> 2, k, Some(row), None)?,
            UPDATE => {
                let mask = read_varint(&mut b)?;
                let mut old = Vec::with_capacity(row.len());
                for (n, column) in columns(row)?.into_iter().enumerate() {
                    if mask >> n & 1 == 0 {
                        old.extend(column);
                        continue;
                    }
                    let start = b;
                    let head = read_varint(&mut b)?;
                    if head & 3 >= 2 {
                        take(&mut b, (head >> 2) as usize)?;
                    }
                    old.extend(&start[..start.len() - b.len()]);
                }
                each(head >> 2, k, Some(&old), Some(row))?;
            }
            _ => anyhow::bail!("bad kind"),
        }
    }
    ensure!(b.is_empty(), "bytes after the changes");
    Ok(())
}
pub fn unpacked(b: &[u8]) -> Result<Changes> {
    let mut out = Changes::new();
    unpack(b, |t, k, old, new| {
        out.insert((t, k.to_vec()), (old.map(Into::into), new.map(Into::into)));
        Ok(())
    })?;
    Ok(out)
}
fn add_row(z: &mut Zset, row: (u8, Vec<u8>, Vec<u8>), w: i64) {
    use std::collections::btree_map::Entry::*;
    match z.entry(row) {
        Vacant(e) => {
            e.insert(w);
        }
        Occupied(mut e) => {
            *e.get_mut() += w;
            if *e.get() == 0 {
                e.remove();
            }
        }
    }
}
pub fn zset(changes: &Changes) -> Zset {
    let mut out = Zset::new();
    for ((t, k), (old, new)) in changes {
        for (row, w) in [(old, -1), (new, 1)] {
            if let Some(v) = row {
                add_row(&mut out, (*t, k.clone(), v.clone()), w);
            }
        }
    }
    out
}
fn plus(mut a: Zset, b: &Zset) -> Zset {
    b.iter().for_each(|(row, w)| add_row(&mut a, row.clone(), *w));
    a
}
fn minus(z: &Zset) -> Zset {
    z.iter().map(|(row, w)| (row.clone(), -w)).collect()
}

/// A digest of a set of rows that a row can be added to and taken from.
pub trait SetHash: Clone + PartialEq + Default {
    fn add(&mut self, t: u8, k: &[u8], v: &[u8], w: i64);
    fn all(&mut self, z: &Zset) {
        z.iter().for_each(|((t, k, v), w)| self.add(*t, k, v, *w));
    }
}
fn head(t: u8, k: &[u8]) -> Vec<u8> {
    // The key's length keeps (key, value) from being read as another.
    let mut out = vec![t];
    varint(&mut out, k.len() as u64);
    out
}
/// The sum of the rows' SHA-384, modulo 2^384.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Sum([u64; 6]);
impl SetHash for Sum {
    fn add(&mut self, t: u8, k: &[u8], v: &[u8], w: i64) {
        let hash = Sha384::new().chain_update(head(t, k)).chain_update(k).chain_update(v).finalize();
        // Weights are small, and nearly all are 1 or -1.
        for _ in 0..w.unsigned_abs() {
            let mut carry = false;
            for (limb, b) in self.0.iter_mut().zip(hash.as_chunks::<8>().0) {
                let x = u64::from_le_bytes(*b);
                let (a, c) = if w > 0 { limb.overflowing_add(x) } else { limb.overflowing_sub(x) };
                let (a, d) = if w > 0 { a.overflowing_add(carry as u64) } else { a.overflowing_sub(carry as u64) };
                (*limb, carry) = (a, c | d);
            }
        }
    }
}
/// LtHash16: BLAKE3's first 2,048 bytes as 1,024 numbers of 16 bits, each summed alone.
#[derive(Clone, PartialEq)]
pub struct Lt(Box<[u16; 1024]>);
impl Default for Lt {
    fn default() -> Self {
        Self(Box::new([0; 1024]))
    }
}
impl SetHash for Lt {
    fn add(&mut self, t: u8, k: &[u8], v: &[u8], w: i64) {
        let mut bytes = [0; 2048];
        let mut hash = blake3::Hasher::new();
        hash.update(&head(t, k)).update(k).update(v);
        hash.finalize_xof().fill(&mut bytes);
        for (lane, b) in self.0.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *lane = lane.wrapping_add(u16::from_le_bytes(*b).wrapping_mul(w as u16));
        }
    }
}
#[derive(Clone, PartialEq, Default)]
pub struct Both(pub Sum, pub Lt);
impl SetHash for Both {
    fn add(&mut self, t: u8, k: &[u8], v: &[u8], w: i64) {
        self.0.add(t, k, v, w);
        self.1.add(t, k, v, w);
    }
}
pub fn from_rows<H: SetHash>(store: &dyn Engine) -> Result<H> {
    let mut hash = H::default();
    kv::dump(store, &mut |t, k, v| {
        hash.add(t.id, k, v, 1);
        Ok(())
    })?;
    Ok(hash)
}

type Bytes = &'static [u8];
const WEIGHTS: redb::TableDefinition<Bytes, i64> = redb::TableDefinition::new("weights");
/// The sum of Z-sets on disk: each whole row, and its weight unless that is zero.
struct Folded(redb::Database);
impl Folded {
    fn new(name: &str) -> Result<Self> {
        let file = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(scratch(name))?;
        let db = redb::Builder::new().set_cache_size(8 << 20).create_with_backend(Plain(file))?;
        let tx = db.begin_write()?;
        tx.open_table(WEIGHTS)?;
        tx.commit()?;
        Ok(Self(db))
    }
    /// Add a Z-set, and tell whether every weight that it changed is now 0 or 1.
    fn add(&self, z: &Zset) -> Result<bool> {
        let tx = self.0.begin_write()?;
        let mut good = true;
        {
            let mut table = tx.open_table(WEIGHTS)?;
            for ((t, k, v), w) in z {
                let mut row = vec![*t];
                row.extend(k);
                row.extend(v);
                let now = table.get(&row[..])?.map_or(0, |w| w.value()) + w;
                good &= now == 0 || now == 1;
                if now == 0 {
                    table.remove(&row[..])?;
                } else {
                    table.insert(&row[..], now)?;
                }
            }
        }
        tx.commit()?;
        Ok(good)
    }
    /// Whether it has the rows of `store`, each once, and nothing else.
    fn is(&self, store: &dyn Engine) -> Result<bool> {
        let table = self.0.begin_read()?.open_table(WEIGHTS)?;
        let mut mine = table.iter()?;
        let mut same = true;
        kv::dump(store, &mut |t, k, v| {
            same = same && match mine.next().transpose()? {
                Some((row, w)) => {
                    let (row, n) = (row.value(), 1 + k.len());
                    w.value() == 1 && row.len() == n + v.len() && row[0] == t.id && row[1..n] == *k && row[n..] == *v
                }
                None => false,
            };
            Ok(())
        })?;
        Ok(same && mine.next().is_none())
    }
    fn equals(&self, before: &redb::ReadTransaction) -> Result<bool> {
        let (a, b) = (self.0.begin_read()?.open_table(WEIGHTS)?, before.open_table(WEIGHTS)?);
        let (mut a, mut b) = (a.iter()?, b.iter()?);
        loop {
            match (a.next().transpose()?, b.next().transpose()?) {
                (None, None) => return Ok(true),
                (Some(a), Some(b)) if a.0.value() == b.0.value() && a.1.value() == b.1.value() => {}
                _ => return Ok(false),
            }
        }
    }
}
fn get(store: &Redb) -> Result<impl FnMut(u8, &[u8]) -> Result<Option<Vec<u8>>> + use<>> {
    let mut tx = store.db_snapshot()?;
    Ok(move |t: u8, k: &[u8]| tx.get(t, k))
}
fn edits_in(bytes: &[u8]) -> Result<Edits> {
    let mut out = Edits::new();
    codec::decode(bytes, |t, k, v| {
        out.insert((t, k.to_vec()), v.map(Into::into));
        Ok(())
    })?;
    Ok(out)
}

/// Fold every event, and check each. A `bug` is planted in what is written, to see what notices.
pub fn check(dir: &Path, bug: &str, limit: usize, every: usize) -> Result<()> {
    let tag = |what: &str| format!("zset-{what}-{bug}");
    let mut store = Redb::plain(&scratch(&tag("rows")), true)?;
    store.write(&mut |tx| genesis(tx))?;
    let (each, ranges) = (Folded::new(&tag("each"))?, Folded::new(&tag("ranges"))?);
    let mut start = Zset::new();
    kv::dump(&store, &mut |t, k, v| {
        add_row(&mut start, (t.id, k.to_vec(), v.to_vec()), 1);
        Ok(())
    })?;
    each.add(&start)?;
    ranges.add(&start)?;
    let mut digest = Both::default();
    digest.all(&start);
    let mut failed = BTreeMap::<&str, (usize, usize)>::new();
    let (mut n, mut crc) = (0, 0);
    let mut events = Events::open(dir)?;
    // A range is summed in two ways: one by one, and as two halves.
    let (mut left, mut right, mut whole, mut length, mut until) = (Zset::new(), Zset::new(), Zset::new(), 0, 1);
    let (mut most, mut compared) = (0, 0);
    while n < limit
        && let Some((_, _, bytes)) = events.next()?
    {
        n += 1;
        let mut note = |what: &'static str, good: bool| {
            let entry = failed.entry(what).or_insert((0, 0));
            if !good {
                entry.0 += 1;
                if entry.1 == 0 {
                    entry.1 = n;
                }
            }
        };
        let plain = checked(&bytes, &mut crc)?;
        let mut old = get(&store)?;
        let edits = edits_in(plain)?;
        let made = changes(&edits, |t, k| if bug == "late-read" { Ok(edits[&(t, k.to_vec())].clone()) } else { old(t, k) })?;
        let mut written = zset(&made);
        match bug {
            // The old rows of updates are left out.
            "update-old" => written.retain(|(t, k, _), w| *w > 0 || made[&(*t, k.clone())].1.is_none()),
            "delete-old" => written.retain(|(t, k, _), w| *w > 0 || made[&(*t, k.clone())].1.is_some()),
            _ => {}
        }
        // Through the bytes of each form.
        let b = if ["update-old", "delete-old"].contains(&bug) { written } else { read_full(&full(&made))? };
        let packed = if bug == "packed-column" {
            // One changed column of each update is taken to be unchanged.
            let mut made = made.clone();
            for (old, new) in made.values_mut() {
                if let (Some(old), Some(new)) = (old, new) {
                    let (mut a, b) = (columns(old)?, columns(new)?);
                    let at = (0..a.len()).rfind(|n| a[*n] != b[*n]).unwrap();
                    a[at] = b[at];
                    *old = a.concat();
                }
            }
            made.retain(|_, (old, new)| old != new);
            pack(&made)?
        } else {
            pack(&made)?
        };
        let c = zset(&unpacked(&packed)?);
        note("b and c are the same", b == c);
        // A bug in the packed form is followed through as if that were what is stored.
        let z = if bug == "packed-column" { c } else { b };

        let before = each.0.begin_read()?;
        kv::replay(&mut store, plain)?;
        note("weights are 0 or 1", each.add(&z)?);
        digest.all(&z);
        // Whole states are only compared at some events when they are large.
        if n % every == 0 {
            compared += 1;
            note("rows are the same", each.is(&store)?);
            let undone = each.add(&minus(&z))?;
            note("undone by its negative", undone && each.equals(&before)?);
            each.add(&z)?;
            let fresh: Both = from_rows(&store)?;
            note("SHA-384 sum is the same", fresh.0 == digest.0);
            note("LtHash is the same", fresh.1 == digest.1);
        }
        drop(before);

        length += 1;
        if length * 2 <= until { left = plus(left, &z) } else { right = plus(right, &z) }
        whole = plus(whole, &z);
        if length == until {
            most = most.max(length);
            note("a range summed in halves is the same", plus(std::mem::take(&mut left), &std::mem::take(&mut right)) == whole);
            ranges.add(&std::mem::take(&mut whole))?;
            let now = each.0.begin_read()?;
            note("a range at once is the same", ranges.equals(&now)?);
            (length, until) = (0, 1 + n * 2_654_435_761 % 37);
        }
    }
    let mut out = serde_json::Map::new();
    for (what, (count, first)) in &failed {
        out.insert((*what).into(), if *count == 0 { "held".into() } else { format!("failed {count} times, first at event {first}").into() });
    }
    println!("{}", serde_json::json!({"dir": dir.file_name().unwrap().to_str(), "bug": bug, "events": n, "whole_states_compared": compared, "longest_range": most, "checks": out}));
    if bug == "none" {
        ensure!(failed.values().all(|f| f.0 == 0), "a check failed");
        tamper(&mut store, &digest)?;
    }
    Ok(())
}
/// Change, remove and add rows, and see that both digests notice each.
fn tamper(store: &mut Redb, digest: &Both) -> Result<()> {
    let mut keys = vec![];
    let mut n = 0u64;
    let total = { let mut n = 0u64; kv::dump(store, &mut |_, _, _| { n += 1; Ok(()) })?; n };
    kv::dump(store, &mut |t, k, _| {
        n += 1;
        if n % (total / 25).max(1) == 0 {
            keys.push((t.id, k.to_vec()));
        }
        Ok(())
    })?;
    let mut seen = BTreeMap::<&str, [usize; 3]>::new();
    for (n, (t, k)) in keys.iter().enumerate() {
        let was = get(store)?(*t, k)?.context("no row")?;
        let (u, l) = &keys[(n + 1) % keys.len()];
        let other = get(store)?(*u, l)?.context("no row")?;
        for what in ["changed", "missing", "extra", "values swapped", "value moved to another key"] {
            // Raw writes: a digest is of rows, and needs no valid columns.
            let mut new = was.clone();
            let mut extra = k.clone();
            extra.push(1);
            match new.last_mut() {
                Some(b) => *b ^= 1,
                None => new.push(0),
            }
            store.write(&mut |tx| match what {
                "changed" => tx.put(*t, k, &new),
                "missing" => tx.del(*t, k),
                "extra" => tx.put(*t, &extra, &was),
                "values swapped" => { tx.put(*t, k, &other)?; tx.put(*u, l, &was) }
                _ => { tx.del(*t, k)?; tx.put(*t, &extra, &was) }
            })?;
            let now: Both = from_rows(store)?;
            let count = seen.entry(what).or_default();
            // Rows without a value swap to what they were.
            if !(what == "values swapped" && other == was) {
                count[0] += 1;
                count[1] += (now.0 != digest.0) as usize;
                count[2] += (now.1 != digest.1) as usize;
            }
            store.write(&mut |tx| { tx.del(*t, &extra)?; tx.put(*t, k, &was)?; tx.put(*u, l, &other) })?;
        }
    }
    ensure!(from_rows::<Both>(store)? == *digest, "the rows were not put back");
    println!("{}", serde_json::json!({"tampered": seen, "columns": ["tries", "noticed by SHA-384 sum", "noticed by LtHash"]}));
    ensure!(seen.values().all(|c| c[0] == c[1] && c[0] == c[2]), "one was not noticed");
    Ok(())
}

/// The bytes of each event in three forms, and what each table adds.
pub fn sizes(dir: &Path) -> Result<()> {
    let mut store = Redb::plain(&scratch("zset-sizes"), true)?;
    store.write(&mut |tx| genesis(tx))?;
    let mut events = Events::open(dir)?;
    let mut out = BufWriter::new(File::create(dir.join("packed.bin"))?);
    let mut crc = 0;
    while let Some((label, _, bytes)) = events.next()? {
        let plain = checked(&bytes, &mut crc)?;
        let edits = edits_in(plain)?;
        let made = changes(&edits, get(&store)?)?;
        let (b, c) = (full(&made), pack(&made)?);
        ensure!(read_full(&b)? == zset(&made) && unpacked(&c)? == made, "a form is not what was written");
        // The event with other edits. Its length prefixes are as they were, so it may be off by some bytes.
        let at = plain.as_ptr() as usize - bytes.as_ptr() as usize;
        let with = |edits: &[u8]| [&bytes[..at], edits, &bytes[at + plain.len()..]].concat();
        let (event_b, event_c) = (with(&b), with(&c));
        let packed = |b: &[u8]| -> Result<usize> { Ok(zstd::bulk::compress(b, 3)?.len()) };
        let mut tables = BTreeMap::<String, [usize; 6]>::new();
        for (key, new) in &edits {
            let t = table(key.0);
            let entry = tables.entry([["default", "kernel", "auth"][t.db as usize], t.name].join(".")).or_default();
            entry[0] += codec::encode(&[(key.clone(), new.clone())].into()).len() - 1;
            let Some(change) = made.get(key) else { continue };
            let (mut b, mut c) = (vec![], vec![]);
            full_one(&mut b, key, change);
            pack_one(&mut c, key, change)?;
            entry[1] += b.len();
            entry[2] += c.len();
            entry[3 + match change { (None, _) => 0, (_, Some(_)) => 1, _ => 2 }] += 1;
        }
        println!("{}", serde_json::json!({
            "label": label, "edits": edits.len(), "same": edits.len() - made.len(),
            "a": bytes.len(), "b": event_b.len(), "c": event_c.len(),
            "az": packed(&bytes)?, "bz": packed(&event_b)?, "cz": packed(&event_c)?,
            "edits_a": plain.len(), "edits_b": b.len(), "edits_c": c.len(), "tables": tables,
        }));
        for part in [label.as_bytes(), &c, &event_c] {
            out.write_all(&(part.len() as u32).to_le_bytes())?;
            out.write_all(part)?;
        }
        kv::replay(&mut store, plain)?;
    }
    out.flush()?;
    Ok(())
}

/// As `kv::apply`, for one whose old row is known.
pub fn apply_known(tx: &mut dyn Txn, id: u8, k: &[u8], old: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
    let t = table(id);
    if !t.idx.is_empty() {
        let was = old.map(|v| codec::row(t, k, v)).transpose()?;
        let now = new.map(|v| codec::row(t, k, v)).transpose()?;
        for (index, cols) in t.idx {
            let entry = |r: &Vec<codec::Val>| codec::key(cols.iter().map(|c| &r[*c]));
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
    match new {
        Some(v) => tx.put(id, k, v),
        None => tx.del(id, k),
    }
}
/// A follower over redb that gets the old rows: by reading them, or from a packed event.
pub fn follow(dir: &Path, how: &str) -> Result<()> {
    let mut store = Redb::plain(&scratch(how), true)?;
    store.write(&mut |tx| genesis(tx))?;
    let mut t = Times::default();
    let mut crc = 0;
    let packed = how == "redb-packed";
    let mut events = if packed { Events::open_file(&dir.join("packed.bin"))? } else { Events::open(dir)? };
    while let Some((label, edits, bytes)) = events.next()? {
        let start = Instant::now();
        let mut old = vec![];
        if packed {
            // The same checks of a whole event, and then its edits, which are kept beside it here.
            crc = crate::checksum::append(crc, &bytes);
            std::hint::black_box(crate::event::digest(&bytes));
            store.write(&mut |tx| {
                unpack(&edits, |id, k, was, new| {
                    apply_known(tx, id, k, was, new)?;
                    old.push(was.map(<[u8]>::to_vec));
                    Ok(())
                })
            })?;
        } else {
            let edits = checked(&bytes, &mut crc)?;
            store.write(&mut |tx| {
                codec::decode(edits, |id, k, new| {
                    let was = tx.get(id, k)?;
                    apply_known(tx, id, k, was.as_deref(), new)?;
                    old.push(was);
                    Ok(())
                })
            })?;
        }
        t.add(&label, us(start));
        std::hint::black_box(old);
    }
    t.print(how);
    Ok(())
}
/// What each digest costs for an event whose old and new rows are at hand, and for all rows.
pub fn digests(dir: &Path) -> Result<()> {
    fn one<H: SetHash>(what: &str, dir: &Path) -> Result<()> {
        let mut store = Redb::plain(&scratch(what), true)?;
        store.write(&mut |tx| genesis(tx))?;
        let mut hash: H = from_rows(&store)?;
        let mut events = Events::open_file(&dir.join("packed.bin"))?;
        let mut t = Times::default();
        let (mut rows, mut spent) = (0, 0.0);
        while let Some((label, packed, _)) = events.next()? {
            let made = unpacked(&packed)?;
            let start = Instant::now();
            for ((id, k), (old, new)) in &made {
                for (row, w) in [(old, -1), (new, 1)] {
                    if let Some(v) = row {
                        hash.add(*id, k, v, w);
                        rows += 1;
                    }
                }
            }
            t.add(&label, us(start));
            spent += us(start);
            store.write(&mut |tx| made.iter().try_for_each(|((id, k), (_, new))| match new {
                Some(v) => tx.put(*id, k, v),
                None => tx.del(*id, k),
            }))?;
        }
        t.print(what);
        for round in 0..3 {
            let start = Instant::now();
            ensure!(from_rows::<H>(&store)? == hash, "{what} differs");
            println!("{}", serde_json::json!({"engine": what, "from_scratch_ms": us(start) / 1e3, "round": round, "us_per_row": spent / rows as f64, "rows_hashed": rows}));
        }
        Ok(())
    }
    one::<Sum>("sha384-sum", dir)?;
    one::<Lt>("lthash", dir)
}
