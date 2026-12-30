//! Named ordered tables, their keys and values, and edits of them, taken from Turso's logical frames.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Val {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}
impl From<&str> for Val {
    fn from(s: &str) -> Self {
        Val::Text(s.into())
    }
}
impl Val {
    pub fn text(&self) -> &str {
        match self {
            Val::Text(s) => s,
            _ => "",
        }
    }
}

pub struct Table {
    pub id: u8,
    /// 0 is default.turso, 1 is kernel.turso, 2 is auth.turso.
    pub db: u8,
    pub name: &'static str,
    pub cols: &'static [&'static str],
    pub pk: &'static [usize],
    pub idx: &'static [(u8, &'static [usize])],
}
macro_rules! t {
    ($id:expr,$db:expr,$name:expr,[$($c:expr),*],$pk:expr,$idx:expr) => {
        Table{id:$id,db:$db,name:$name,cols:&[$($c),*],pk:&$pk,idx:&$idx}
    };
}
pub const TABLES: &[Table] = &[
    t!(1, 0, "basin", ["id", "milestone"], [0], []),
    t!(2, 0, "flows", ["id", "viewpoint", "revision", "source", "source_milestone", "source_strength"], [0], [(3, &[3, 4, 0])]),
    t!(4, 0, "flow_tails", ["flow", "milestone", "update_id", "strength", "coordinate", "crc32c", "compacted", "compacted_coordinate", "compacted_crc32c"], [0], []),
    t!(5, 0, "bulk_orders", ["flow", "lowest", "highest", "coordinate", "bulkmanifest_start", "base_crc32c", "crc32c", "update_id", "manifest", "etag"], [0, 1], [(6, &[9, 0, 1])]),
    t!(7, 0, "flow_locks", ["holder", "target", "milestone", "created"], [0], [(8, &[1, 2, 0])]),
    t!(9, 0, "marker_ranges", ["flow", "downstream", "upstream", "blob_offset", "content_length", "sha384", "covers", "weakest", "strongest"], [0, 1], [(10, &[2, 0, 1])]),
    t!(11, 0, "userspace_nodes", ["id", "content_length", "reserved", "etag", "promoted", "revision", "freed", "marked", "context"], [0], [(12, &[4, 7, 0]), (13, &[6, 0])]),
    t!(14, 0, "sweeping_tasks", ["flow", "viewpoint", "prioritized"], [0, 1], [(15, &[2, 0, 1])]),
    t!(16, 0, "marking_tasks", ["flow", "viewpoint", "upstream", "prioritized"], [0, 1], [(17, &[3, 0, 1])]),
    t!(18, 0, "userspace_edges", ["node", "retainer"], [0, 1], [(19, &[1, 0])]),
    t!(20, 0, "staging_areas", ["flow", "viewpoint", "opened", "heartbeat"], [0], [(21, &[3, 0])]),
    t!(22, 0, "flow_compactions", ["flow", "viewpoint", "finished", "floor"], [0], []),
    t!(23, 0, "compaction_tasks", ["flow", "viewpoint", "prioritized"], [0], [(24, &[2, 0])]),
    t!(25, 0, "kept_ranges", ["flow", "viewpoint", "after", "through", "weakest", "strongest"], [0, 1], []),
    t!(26, 0, "erasure_tasks", ["flow", "viewpoint", "until", "after", "through", "prioritized"], [0, 1], [(27, &[5, 0, 1])]),
    t!(40, 1, "basin", ["id", "milestone"], [0], []),
    t!(41, 1, "kernel_state", ["id", "next_viewpoint", "activity"], [0], []),
    t!(42, 1, "kernelspace_nodes", ["id", "content_length", "reserved", "etag", "promoted", "revision", "freed", "marked", "context", "sha384"], [0], [(43, &[6, 0]), (44, &[4, 7, 0])]),
    t!(45, 1, "kernelspace_edges", ["node", "retainer"], [0, 1], [(46, &[1, 0])]),
    t!(47, 1, "marking_tasks", ["flow", "viewpoint", "upstream", "prioritized"], [0, 1], [(48, &[3, 0, 1])]),
    t!(49, 1, "kernel_commits", ["viewpoint", "upstream", "covered", "sha384"], [0], []),
    t!(50, 1, "kernel_compactions", ["id", "requested", "through", "finished", "viewpoint", "recheck"], [0], []),
    t!(51, 1, "bulk_orders", ["lowest", "highest", "coordinate", "bulkmanifest_start", "base_crc32c", "crc32c", "etag"], [0], []),
    t!(60, 2, "basin", ["id", "milestone"], [0], []),
    t!(61, 2, "api_keys", ["id", "verifier", "name", "attributes", "expires", "disabled"], [0], [(62, &[1, 0])]),
    t!(63, 2, "grants", ["object", "relation", "user"], [0, 1, 2], [(64, &[2, 0, 1])]),
];
pub fn table(id: u8) -> &'static Table {
    TABLES.iter().find(|t| t.id == id).expect("no such table")
}

/// Keys whose byte order is the order of their columns, as FoundationDB's tuples have it.
pub fn put_key(out: &mut Vec<u8>, v: &Val) {
    let bytes = |out: &mut Vec<u8>, tag, b: &[u8]| {
        out.push(tag);
        for &x in b {
            out.push(x);
            if x == 0 {
                out.push(0xff);
            }
        }
        out.push(0);
    };
    match v {
        Val::Null => out.push(1),
        Val::Int(i) => {
            out.push(2);
            out.extend(((*i as u64) ^ (1 << 63)).to_be_bytes());
        }
        Val::Text(s) => bytes(out, 3, s.as_bytes()),
        Val::Blob(b) => bytes(out, 4, b),
    }
}
pub fn key<'a>(vals: impl IntoIterator<Item = &'a Val>) -> Vec<u8> {
    let mut out = vec![];
    for v in vals {
        put_key(&mut out, v);
    }
    out
}
pub fn text_key(vals: &[&str]) -> Vec<u8> {
    let mut out = vec![];
    for v in vals {
        put_key(&mut out, &Val::from(*v));
    }
    out
}
pub fn read_key(mut b: &[u8]) -> Result<Vec<Val>> {
    let mut out = vec![];
    while let Some((&tag, rest)) = b.split_first() {
        b = rest;
        out.push(match tag {
            1 => Val::Null,
            2 => {
                let (n, rest) = b.split_first_chunk::<8>().context("short key")?;
                b = rest;
                Val::Int((u64::from_be_bytes(*n) ^ (1 << 63)) as i64)
            }
            3 | 4 => {
                let mut s = vec![];
                loop {
                    let (&x, rest) = b.split_first().context("short key")?;
                    b = rest;
                    if x == 0 {
                        if b.first() == Some(&0xff) {
                            b = &b[1..];
                        } else {
                            break;
                        }
                    }
                    s.push(x);
                }
                if tag == 3 { Val::Text(String::from_utf8(s)?) } else { Val::Blob(s) }
            }
            _ => anyhow::bail!("bad key tag"),
        });
    }
    Ok(out)
}
pub fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}
pub fn read_varint(b: &mut &[u8]) -> Result<u64> {
    let (mut n, mut shift) = (0u64, 0);
    loop {
        let (&x, rest) = b.split_first().context("short varint")?;
        *b = rest;
        n |= ((x & 0x7f) as u64) << shift;
        if x & 0x80 == 0 {
            return Ok(n);
        }
        shift += 7;
        ensure!(shift < 64, "long varint");
    }
}
pub fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, rest) = b.split_at_checked(n).context("short bytes")?;
    *b = rest;
    Ok(a)
}
/// The columns that the key lacks. Each is one varint, whose low two bits are its type, and bytes.
pub fn value(t: &Table, row: &[Val]) -> Vec<u8> {
    let mut out = vec![];
    for (n, v) in row.iter().enumerate() {
        if t.pk.contains(&n) {
            continue;
        }
        match v {
            Val::Null => out.push(0),
            Val::Int(i) => varint(&mut out, ((*i as u64) << 2) | 1),
            Val::Text(s) => {
                varint(&mut out, ((s.len() as u64) << 2) | 2);
                out.extend(s.as_bytes());
            }
            Val::Blob(b) => {
                varint(&mut out, ((b.len() as u64) << 2) | 3);
                out.extend(b);
            }
        }
    }
    out
}
pub fn row(t: &Table, k: &[u8], mut v: &[u8]) -> Result<Vec<Val>> {
    let keys = read_key(k)?;
    let mut out = Vec::with_capacity(t.cols.len());
    for n in 0..t.cols.len() {
        if let Some(at) = t.pk.iter().position(|p| *p == n) {
            out.push(keys[at].clone());
            continue;
        }
        let head = read_varint(&mut v)?;
        let len = (head >> 2) as usize;
        out.push(match head & 3 {
            0 => Val::Null,
            1 => Val::Int((head >> 2) as i64),
            2 => Val::Text(std::str::from_utf8(take(&mut v, len)?)?.into()),
            _ => Val::Blob(take(&mut v, len)?.to_vec()),
        });
    }
    Ok(out)
}
pub fn row_key(t: &Table, row: &[Val]) -> Vec<u8> {
    key(t.pk.iter().map(|n| &row[*n]))
}

/// What an event does to the tables, last write only.
pub type Edits = BTreeMap<(u8, Vec<u8>), Option<Vec<u8>>>;
pub fn encode(edits: &Edits) -> Vec<u8> {
    let mut out = vec![];
    varint(&mut out, edits.len() as u64);
    for ((t, k), v) in edits {
        out.push(*t << 1 | v.is_some() as u8);
        varint(&mut out, k.len() as u64);
        out.extend(k);
        if let Some(v) = v {
            varint(&mut out, v.len() as u64);
            out.extend(v);
        }
    }
    out
}
pub fn decode<'a>(
    mut b: &'a [u8],
    mut each: impl FnMut(u8, &'a [u8], Option<&'a [u8]>) -> Result<()>,
) -> Result<()> {
    for _ in 0..read_varint(&mut b)? {
        let head = take(&mut b, 1)?[0];
        let n = read_varint(&mut b)? as usize;
        let k = take(&mut b, n)?;
        let v = if head & 1 == 1 {
            let n = read_varint(&mut b)? as usize;
            Some(take(&mut b, n)?)
        } else {
            None
        };
        each(head >> 1, k, v)?;
    }
    ensure!(b.is_empty(), "bytes after the edits");
    Ok(())
}
/// Edits with their secondary index entries too, as a design that derives nothing would carry.
pub fn index_bytes(edits: &Edits, old: impl Fn(u8, &[u8]) -> Result<Option<Vec<u8>>>) -> Result<usize> {
    let mut n = 0;
    for ((id, k), v) in edits {
        let t = table(*id);
        if t.idx.is_empty() {
            continue;
        }
        let was = old(*id, k)?.map(|v| row(t, k, &v)).transpose()?;
        let now = v.as_ref().map(|v| row(t, k, v)).transpose()?;
        for (_, cols) in t.idx {
            let entry = |r: &Vec<Val>| key(cols.iter().map(|c| &r[*c]));
            let (was, now) = (was.as_ref().map(entry), now.as_ref().map(entry));
            if was != now {
                n += was.map_or(0, |k| k.len() + 3) + now.map_or(0, |k| k.len() + 3);
            }
        }
    }
    Ok(n)
}

fn sqlite_varint(b: &mut &[u8]) -> Result<u64> {
    let mut n = 0u64;
    for i in 0..9 {
        let x = take(b, 1)?[0];
        if i == 8 {
            return Ok(n << 8 | x as u64);
        }
        n = n << 7 | (x & 0x7f) as u64;
        if x & 0x80 == 0 {
            break;
        }
    }
    Ok(n)
}
pub fn record(b: &[u8]) -> Result<Vec<Val>> {
    let mut head = b;
    let size = sqlite_varint(&mut head)? as usize;
    let used = b.len() - head.len();
    let (mut head, mut body) = (&b[used..size], &b[size..]);
    let mut out = vec![];
    while !head.is_empty() {
        let kind = sqlite_varint(&mut head)?;
        let mut int = |n: usize| -> Result<Val> {
            let b = take(&mut body, n)?;
            let first = if b[0] & 0x80 != 0 { -1i64 } else { 0 };
            Ok(Val::Int(b.iter().fold(first, |n, x| n << 8 | *x as i64)))
        };
        out.push(match kind {
            0 => Val::Null,
            1..=4 => int(kind as usize)?,
            5 => int(6)?,
            6 => int(8)?,
            8 => Val::Int(0),
            9 => Val::Int(1),
            n if n >= 12 && n % 2 == 0 => Val::Blob(take(&mut body, (n as usize - 12) / 2)?.into()),
            n if n >= 13 => {
                Val::Text(std::str::from_utf8(take(&mut body, (n as usize - 13) / 2)?)?.into())
            }
            n => anyhow::bail!("serial type {n}"),
        });
    }
    Ok(out)
}

/// What a logical frame does to one database's tables, and how many index records it also has.
pub fn extract(db: u8, frame: &[u8], out: &mut Edits) -> Result<Stats> {
    let word = |at: usize| u32::from_le_bytes(frame[at..at + 4].try_into().unwrap());
    let long = |at: usize| u64::from_le_bytes(frame[at..at + 8].try_into().unwrap()) as usize;
    ensure!(word(0) == 0x5845564D, "expected a frame with portable changes");
    let (size, count, extension) = (long(4), word(12), long(24));
    let mut ext = &frame[40..40 + extension];
    let mut names: BTreeMap<i32, &'static Table> = BTreeMap::new();
    while !ext.is_empty() {
        let head = take(&mut ext, 8)?;
        let len = u32::from_le_bytes(head[4..8].try_into()?) as usize;
        let mut record = take(&mut ext, len)?;
        ensure!(read_varint(&mut record)? as usize == record.len(), "a message's length");
        // Field 12 is a string, 13 an object: its id and which string names it.
        let (mut strings, mut objects) = (vec![], vec![]);
        while !record.is_empty() {
            let tag = read_varint(&mut record)?;
            if tag & 7 != 2 {
                read_varint(&mut record)?;
                continue;
            }
            let len = read_varint(&mut record)? as usize;
            let mut field = take(&mut record, len)?;
            match tag >> 3 {
                12 => strings.push(std::str::from_utf8(field)?),
                13 => {
                    read_varint(&mut field)?;
                    let id = read_varint(&mut field)?;
                    let id = (id >> 1) as i64 ^ -((id & 1) as i64);
                    read_varint(&mut field)?;
                    objects.push((id as i32, read_varint(&mut field)? as usize));
                }
                _ => {}
            }
        }
        for (id, name) in objects {
            let found = TABLES.iter().find(|t| t.db == db && t.name == strings[name]);
            if let Some(t) = found {
                names.insert(id, t);
            }
        }
    }
    let start = 40 + extension;
    let mut ops = &frame[start..start + size];
    let mut stats = Stats::default();
    for _ in 0..count {
        let head = take(&mut ops, 6)?;
        let (tag, flags) = (head[0], head[1]);
        let id = i32::from_le_bytes(head[2..6].try_into()?);
        let len = sqlite_varint(&mut ops)? as usize;
        let mut payload = take(&mut ops, len)?;
        let extension = if flags & 2 != 0 {
            let len = sqlite_varint(&mut ops)? as usize;
            take(&mut ops, len)?
        } else {
            &[]
        };
        match tag {
            0 => {
                let t = names.get(&id).context("a table without a name")?;
                let rowid = sqlite_varint(&mut payload)? as i64;
                let mut row = record(payload)?;
                if t.cols[0] == "id" && row[0] == Val::Null {
                    row[0] = Val::Int(rowid);
                }
                ensure!(row.len() == t.cols.len(), "{} has {} columns", t.name, row.len());
                out.insert((t.id, row_key(t, &row)), Some(value(t, &row)));
                stats.rows += 1;
            }
            1 => {
                let t = names.get(&id).context("a table without a name")?;
                let mut ext = extension;
                let mut pk = None;
                while !ext.is_empty() {
                    let tag = read_varint(&mut ext)?;
                    if tag & 7 == 2 {
                        let len = read_varint(&mut ext)? as usize;
                        let field = take(&mut ext, len)?;
                        if tag >> 3 == 2 {
                            pk = Some(record(field)?);
                        }
                    } else {
                        read_varint(&mut ext)?;
                    }
                }
                let k = key(pk.context("a delete without its key")?.iter());
                // The same key may come back under another rowid.
                out.entry((t.id, k)).or_insert(None);
                stats.rows += 1;
            }
            2 | 3 => {
                stats.index_rows += 1;
                stats.index_bytes += 7 + len;
            }
            _ => {}
        }
    }
    Ok(stats)
}
#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub rows: usize,
    pub index_rows: usize,
    pub index_bytes: usize,
}
