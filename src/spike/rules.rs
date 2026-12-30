//! Rules that Verus has proven, over redb files, against the SQL that they would replace.
use super::codec::{self, Val, table, text_key};
use super::kv::{self, Reading, Redb, Txn};
use super::run::{scratch, us, vals};
use crate::{auth, heap, lexidecimal, promotion, turso};
use anyhow::{Context, Result, ensure};
use redb::ReadableTable;
use proven::page::{Change, Entry};
use proven::store::{Column, Fault, Store};
use proven::{auth as rule_auth, leases, model::Model, ready};
use serde_json::json;
use std::{cell::RefCell, collections::BTreeMap, sync::Arc, time::Instant};

/// What `proven::store::Store` asks, by redb on a file: this is trusted, and tested by `contract`.
pub struct Disk {
    pub redb: Redb,
    now: RefCell<Reading>,
}
fn fault(error: impl std::fmt::Debug) -> Fault {
    Fault::Storage(format!("{error:?}"))
}
fn thrown(error: Fault) -> anyhow::Error {
    match error {
        Fault::Storage(text) => anyhow::anyhow!(text),
        Fault::Malformed => anyhow::anyhow!("a malformed row"),
    }
}
fn nonce() -> u128 {
    std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
}
impl Disk {
    fn new() -> Result<Self> {
        let redb = Redb::plain(&scratch(&format!("rules-{}", nonce())), false)?;
        let now = RefCell::new(redb.db_snapshot()?);
        Ok(Self { redb, now })
    }
    fn range(&self, from: &[u8], to: &[u8], limit: usize, back: bool) -> Result<Vec<Entry>> {
        ensure!(!from.is_empty() && !to.is_empty() && from[0] == to[0], "a range of two tables");
        let mut now = self.now.borrow_mut();
        let Some(table) = now.table(from[0])? else { return Ok(vec![]) };
        if from >= to {
            return Ok(vec![]);
        }
        let own = |entry: Result<(redb::AccessGuard<&[u8]>, redb::AccessGuard<&[u8]>), redb::StorageError>| {
            let (k, v) = entry?;
            let mut key = vec![from[0]];
            key.extend(k.value());
            anyhow::Ok((key, v.value().to_vec()))
        };
        let found = table.range(&from[1..]..&to[1..])?;
        if back { found.rev().take(limit).map(own).collect() } else { found.take(limit).map(own).collect() }
    }
    /// Give up after the first `stop`, if it is given.
    fn write(&mut self, changes: Vec<Change>, stop: Option<usize>) -> Result<()> {
        let txn = self.redb.db.begin_write()?;
        kv::within(&txn, false, &mut |tx| {
            for (n, change) in changes.iter().enumerate() {
                ensure!(Some(n) != stop, "stopped");
                match change {
                    Change::Put(k, v) => tx.put(k[0], &k[1..], v)?,
                    Change::Delete(k) => tx.del(k[0], &k[1..])?,
                }
            }
            Ok(())
        })?;
        txn.commit()?;
        *self.now.borrow_mut() = self.redb.db_snapshot()?;
        Ok(())
    }
}
impl Store for Disk {
    fn get(&self, k: &[u8]) -> Result<Option<Vec<u8>>, Fault> {
        self.now.borrow_mut().get(k[0], &k[1..]).map_err(fault)
    }
    fn first(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>, Fault> {
        self.range(from, to, limit, false).map_err(fault)
    }
    fn last(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>, Fault> {
        self.range(from, to, limit, true).map_err(fault)
    }
    fn apply(&mut self, changes: Vec<Change>) -> Result<(), Fault> {
        self.write(changes, None).map_err(fault)
    }
}

/// SplitMix64.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn one<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn bytes(&mut self, most: usize) -> Vec<u8> {
        let n = self.below(most + 1);
        (0..n).map(|_| *self.one(&[0, 1, 0x0f, 0x10, 0x61, 0xfe, 0xff])).collect()
    }
}

/// Whether redb does what `Store` says, as the proven model does.
pub fn contract(cases: usize, seed: u64) -> Result<()> {
    let mut dice = Dice(seed);
    let (mut disk, mut model) = (Disk::new()?, Model::new());
    let (mut calls, mut entries, mut stopped) = (0, 0, 0);
    let key = |dice: &mut Dice| {
        let mut k = vec![*dice.one(&[7u8, 8])];
        k.extend(dice.bytes(4));
        k
    };
    for case in 0..cases {
        let changes: Vec<(Vec<u8>, Option<Vec<u8>>)> =
            (0..dice.below(9)).map(|_| (key(&mut dice), dice.chance(65).then(|| dice.bytes(3)))).collect();
        let made = || {
            changes.iter().map(|(k, v)| match v {
                Some(v) => Change::Put(k.clone(), v.clone()),
                None => Change::Delete(k.clone()),
            }).collect::<Vec<_>>()
        };
        if case % 5 == 0 && !changes.is_empty() {
            // One that fails part way leaves nothing.
            ensure!(disk.write(made(), Some(dice.below(changes.len()))).is_err(), "not stopped");
            stopped += 1;
        } else {
            disk.apply(made()).map_err(thrown)?;
            model.apply(made()).map_err(thrown)?;
        }
        for _ in 0..12 {
            let (from, mut to) = (key(&mut dice), key(&mut dice));
            to[0] = from[0];
            let limit = *dice.one(&[0, 1, 2, 5, 1000]);
            ensure!(disk.get(&from).map_err(thrown)? == model.get(&from).map_err(thrown)?, "get {from:?}");
            let (a, b) = (disk.first(&from, &to, limit).map_err(thrown)?, model.first(&from, &to, limit).map_err(thrown)?);
            ensure!(a == b, "first {from:?} {to:?} {limit}");
            let (c, d) = (disk.last(&from, &to, limit).map_err(thrown)?, model.last(&from, &to, limit).map_err(thrown)?);
            ensure!(c == d, "last {from:?} {to:?} {limit}");
            calls += 3;
            entries += a.len() + c.len();
        }
    }
    println!("{}", json!({"contract": cases, "seed": seed, "reads": calls, "entries": entries, "stopped": stopped, "same": true}));
    Ok(())
}

struct Sql {
    conn: Arc<turso_core::Connection>,
    rows: turso::Rows,
    _db: Arc<turso_core::Database>,
}
fn cell(v: &Val) -> turso_core::Value {
    match v {
        Val::Null => turso_core::Value::Null,
        Val::Int(i) => turso_core::Value::from_i64(*i),
        Val::Text(t) => turso_core::Value::build_text(t.clone()),
        Val::Blob(b) => turso_core::Value::from_blob(b.clone()),
    }
}
impl Sql {
    fn new(schema: &str) -> Result<Self> {
        let path = scratch(&format!("rules-sql-{}", nonce()));
        let db = turso::spike_plain(path.to_str().unwrap(), true)?;
        let conn = db.connect(turso_core::ConnectOpts::new())?;
        conn.pragma_update("journal_mode", "'wal'")?;
        conn.pragma_update("synchronous", "off")?;
        conn.execute(schema)?;
        Ok(Self { rows: turso::Rows::of(conn.clone()), conn, _db: db })
    }
    fn run(&self, sql: &str, values: &[Val]) -> Result<()> {
        self.rows.each(sql, values.iter().map(cell), |_| Ok(true))
    }
    fn insert(&self, t: u8, row: &[Val]) -> Result<()> {
        self.run(super::run::upsert(table(t)), row)
    }
    /// A table as redb would have it.
    fn table(&self, t: u8) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
        let t = table(t);
        let mut out = BTreeMap::new();
        self.rows.each(&format!("SELECT {} FROM {}", t.cols.join(","), t.name), [], |row| {
            let row = vals(row, t.cols.len());
            out.insert(codec::row_key(t, &row), codec::value(t, &row));
            Ok(true)
        })?;
        Ok(out)
    }
}
impl Disk {
    fn insert(&mut self, t: u8, rows: &[Vec<Val>]) -> Result<()> {
        let txn = self.redb.db.begin_write()?;
        kv::within(&txn, false, &mut |tx| {
            rows.iter().try_for_each(|row| kv::apply(tx, t, &codec::row_key(table(t), row), Some(&codec::value(table(t), row))))
        })?;
        txn.commit()?;
        *self.now.borrow_mut() = self.redb.db_snapshot()?;
        Ok(())
    }
    fn table(&self, t: u8) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
        let mut out = BTreeMap::new();
        self.now.borrow_mut().scan(t, &[], &[0xff; 9], &mut |k, v| {
            out.insert(k.to_vec(), v.to_vec());
            Ok(true)
        })?;
        Ok(out)
    }
    /// Whether an index has an entry for each row, and nothing else.
    fn exact(&self, t: u8) -> Result<()> {
        let t = table(t);
        for (index, cols) in t.idx {
            let mut wanted = BTreeMap::new();
            for (k, v) in self.table(t.id)? {
                let row = codec::row(t, &k, &v)?;
                wanted.insert(codec::key(cols.iter().map(|c| &row[*c])), vec![]);
            }
            ensure!(self.table(*index)? == wanted, "index {index} of {} is not exact", t.name);
        }
        Ok(())
    }
    fn clear(&mut self, tables: &[u8]) -> Result<()> {
        let mut changes = vec![];
        for t in tables {
            changes.extend(self.table(*t)?.into_keys().map(|k| Change::Delete([&[*t], &k[..]].concat())));
        }
        self.write(changes, None)
    }
}
fn t(text: impl Into<String>) -> Val {
    Val::Text(text.into())
}

/// Rule a: which leases compaction releases.
pub fn leases_agree(cases: usize, seed: u64) -> Result<()> {
    let mut dice = Dice(seed);
    let sql = Sql::new(&turso::spike_schemas()[0])?;
    let mut disk = Disk::new()?;
    let flows = ["f", "f/v", "g"];
    let (mut released, mut kept, mut full) = (0, 0, 0);
    for _ in 0..cases {
        sql.conn.execute("BEGIN")?;
        for name in ["flows", "flow_compactions", "kept_ranges", "userspace_edges"] {
            sql.run(&format!("DELETE FROM {name}"), &[])?;
        }
        disk.clear(&[18, 19])?;
        let flow = *dice.one(&flows);
        let floor = dice.bytes(3);
        let one = lexidecimal::encode(&1.into());
        let viewpoint = lexidecimal::Viewpoint::parse("1")?;
        sql.insert(2, &[t(flow), t("1"), t("r"), Val::Null, Val::Null, Val::Null])?;
        sql.insert(22, &[t(flow), t(viewpoint.lexidecimal()), t(viewpoint.lexidecimal()), Val::Blob(floor.clone())])?;
        let mut bands = vec![];
        for n in 0..dice.below(6) {
            let (a, b) = (dice.bytes(3), dice.bytes(3));
            let ends = (!dice.chance(15)).then(|| (a.clone().min(b.clone()), a.max(b)));
            let at = lexidecimal::Viewpoint::parse(&(n + 1).to_string())?.lexidecimal();
            let blob = |b: Option<&Vec<u8>>| b.map_or(Val::Null, |b| Val::Blob(b.clone()));
            let (min, max) = (blob(ends.as_ref().map(|e| &e.0)), blob(ends.as_ref().map(|e| &e.1)));
            sql.insert(25, &[t(flow), t(at), t(one.clone()), t(one.clone()), min, max])?;
            bands.extend(ends.map(|(min, max)| leases::Band { min, max }));
        }
        let mut edges = std::collections::BTreeSet::new();
        for _ in 0..dice.below(24) {
            let owner = if dice.chance(6) {
                heap::marker_retainer(flow, &viewpoint)
            } else {
                heap::leasing_window(if dice.chance(85) { flow } else { *dice.one(&flows) }, &dice.bytes(3))
            };
            edges.insert((format!("z{}", dice.below(4)), owner));
        }
        let edges: Vec<_> = edges.into_iter().map(|(node, owner)| vec![t(node), t(owner)]).collect();
        for edge in &edges {
            sql.insert(18, edge)?;
        }
        disk.insert(18, &edges)?;
        let limit = *dice.one(&[1, 2, 5, 100]);
        let theirs = turso::compaction::releasable(&sql.conn, flow, limit)?;
        // All of a Flow's windows' names up to the strength.
        let windows = heap::leasing_window(flow, &[]);
        let ours = leases::releases(&disk, windows.as_bytes(), &floor, bands, limit).map_err(thrown)?;
        let ours: Vec<_> = ours.iter().map(|(k, _)| {
            let k = codec::read_key(&k[1..]).unwrap();
            (k[1].text().to_owned(), k[0].text().to_owned())
        }).collect();
        ensure!(ours == theirs, "flow {flow} floor {floor:?} limit {limit}: {ours:?} but {theirs:?}");
        released += ours.len();
        kept += edges.len() - ours.len();
        full += (ours.len() == limit) as usize;
        sql.conn.execute("COMMIT")?;
    }
    println!("{}", json!({"leases": cases, "seed": seed, "released": released, "kept": kept, "cut_short": full, "same": true}));
    Ok(())
}

/// The statements themselves, out of the server's source.
fn statement(start: &str) -> &'static str {
    let source = include_str!("../turso/promotion.rs");
    let from = source.find(start).expect("no such statement");
    let text = &source[from..];
    &text[..text.find('"').unwrap()]
}
/// Rule b: what is ready, and what marking and promoting then do.
pub fn ready_agrees(cases: usize, seed: u64) -> Result<()> {
    let mut dice = Dice(seed);
    let sql = Sql::new(&turso::spike_schemas()[0])?;
    let mut disk = Disk::new()?;
    let (mark, promote) = (statement("UPDATE userspace_nodes SET marked="), statement("UPDATE userspace_nodes SET promoted="));
    let viewpoint = lexidecimal::Viewpoint::parse("1")?;
    let owner = heap::marker_retainer("f", &viewpoint);
    let task = promotion::Task { flow: "f".into(), revision: uuid::Uuid::nil(), viewpoint: "1".into(), upstream: 1u8.into() };
    let mut told = BTreeMap::<&str, usize>::new();
    for case in 0..cases {
        sql.conn.execute("BEGIN")?;
        for name in ["userspace_nodes", "userspace_edges"] {
            sql.run(&format!("DELETE FROM {name}"), &[])?;
        }
        disk.clear(&[11, 12, 13, 18, 19])?;
        // Now and then there are more children than are read at once.
        let many = case % 40 == 0;
        let count = if many { 250 + dice.below(300) } else { 1 + dice.below(9) };
        let name = |n: usize| format!("z{n:04}");
        let done = *dice.one(&[30, 60, 95, 100]);
        let (mut nodes, mut edges) = (vec![], vec![]);
        for n in 0..count {
            let missing = if many { dice.chance(1) && dice.chance(20) } else { dice.chance(6) };
            if !missing {
                let filled = |dice: &mut Dice, text: &str| t(if dice.chance(done) { text } else { "" });
                let row = vec![t(name(n)), Val::Int(dice.below(1 << 20) as i64), t("2026-01-01T00:00:00Z"), t(*dice.one(&["", "e", "e", "d"])),
                    filled(&mut dice, "2026-01-01T00:00:00Z"), t(*dice.one(&["r", "r", "r", "s"])), t(if dice.chance(10) { "2027-01-01T00:00:00Z" } else { "" }), filled(&mut dice, "2025-01-01T00:00:00Z"), t("{}")];
                nodes.push(row);
            }
            if many || dice.chance(40) {
                edges.push(vec![t(name(n)), t(owner.clone())]);
            }
            if !many {
                (0..n).filter(|_| dice.chance(30)).for_each(|m| edges.push(vec![t(name(n)), t(name(m))]));
            }
        }
        // Its neighbours' edges are not its own.
        edges.push(vec![t("zz"), t(format!("{owner}0"))]);
        nodes.iter().try_for_each(|row| sql.insert(11, row))?;
        edges.iter().try_for_each(|row| sql.insert(18, row))?;
        disk.insert(11, &nodes)?;
        disk.insert(18, &edges)?;
        let check = |disk: &Disk, told: &mut BTreeMap<&str, usize>| -> Result<()> {
            let theirs = promotion::promotion_ready(&sql.conn, &task)?;
            let ours = ready::is_ready(disk, owner.as_bytes(), ready::PROMOTED).map_err(thrown)?;
            ensure!(ours == theirs, "ready: {ours} but {theirs}");
            *told.entry(if ours { "ready" } else { "not ready" }).or_default() += 1;
            Ok(())
        };
        check(&disk, &mut told)?;
        for _ in 0..if many { 3 } else { 2 * count } {
            // From the last, as a postorder has it, or any.
            let id = name(dice.below(count));
            let revision = *dice.one(&["r", "r", "r", "s"]);
            let marking = dice.chance(50);
            let etag = *dice.one(&["e", "e", "d", ""]);
            let phase = if marking { ready::Phase::Mark } else { ready::Phase::Promote(etag.into()) };
            let ours = ready::advance(&mut disk, id.as_bytes(), revision.as_bytes(), phase, b"2028-01-01T00:00:00Z").map_err(thrown)?;
            let mut values = vec![t(id), t(revision), t("2028-01-01T00:00:00Z")];
            if !marking {
                values.push(t(etag));
            }
            let before = sql.conn.total_changes();
            sql.run(if marking { mark } else { promote }, &values)?;
            let theirs = sql.conn.total_changes() - before == 1;
            ensure!(ours == theirs, "advance {values:?}: {ours} but {theirs}");
            *told.entry(if ours { "advanced" } else { "refused" }).or_default() += 1;
            check(&disk, &mut told)?;
        }
        let (ours, theirs) = (disk.table(11)?, sql.table(11)?);
        for (k, v) in &ours {
            let row = |v: &Vec<u8>| codec::row(table(11), k, v);
            let other = theirs.get(k).map(row).transpose()?;
            ensure!(Some(row(v)?) == other, "case {case}: {:?} but {other:?}", row(v)?);
        }
        ensure!(ours.len() == theirs.len(), "case {case}: {} nodes but {}", ours.len(), theirs.len());
        sql.conn.execute("COMMIT")?;
    }
    println!("{}", json!({"ready": cases, "seed": seed, "told": told, "same": true}));
    Ok(())
}

fn column(v: &Val) -> Column {
    match v {
        Val::Null => Column::Null,
        Val::Int(i) => Column::Int(*i as u64),
        Val::Text(t) => Column::Text(t.clone().into()),
        Val::Blob(b) => Column::Blob(b.clone()),
    }
}
/// Rule c: changing keys and grants.
pub fn auth_agrees(cases: usize, seed: u64) -> Result<()> {
    let mut dice = Dice(seed);
    let sql = Sql::new(auth::SCHEMA)?;
    let mut disk = Disk::new()?;
    let ids: Vec<_> = (0..4).map(|n| format!("{n:016x}")).collect();
    let verifiers: Vec<_> = (0..5).map(|n| format!("{n:096x}")).collect();
    let mut told = BTreeMap::<String, usize>::new();
    let (mut swaps, mut ours_us, mut theirs_us) = (0, 0.0, 0.0);
    for case in 0..cases {
        let directory = auth::Directory::open(sql.conn.clone())?;
        let present = directory.grants()?;
        let held = directory.keys()?;
        let grant = |dice: &mut Dice| auth::Grant {
            object: (*dice.one(&["flow:a", "flow:a-b", auth::DATASHED])).into(),
            relation: (*dice.one(&["reader", "writer"])).into(),
            user: format!("key:{}", dice.one(&ids)),
        };
        let mut change = auth::Change::default();
        for _ in 0..*dice.one(&[0, 0, 1, 1, 2, 3]) {
            let old = if !present.is_empty() && dice.chance(90) { dice.one(&present).clone() } else { grant(&mut dice) };
            change.deletes.push(old);
        }
        for _ in 0..*dice.one(&[0, 1, 1, 2, 3]) {
            let id = dice.one(&ids).clone();
            let row = dice.chance(70).then(|| auth::AuthKey {
                attributes: if dice.chance(50) { BTreeMap::new() } else { [("a".to_owned(), "\"é".to_owned())].into() },
                disabled: dice.chance(20),
                expires: dice.chance(30).then(|| "2027-01-01T00:00:00Z".into()),
                name: (*dice.one(&["one", "two"])).into(),
                verifier: dice.one(&verifiers).clone(),
            });
            if row.is_none() && dice.chance(60) {
                // Let it go: all of its grants do too.
                let user = format!("key:{id}");
                change.deletes.retain(|g| g.user != user);
                change.deletes.extend(present.iter().filter(|g| g.user == user).cloned());
            }
            change.keys.insert(id, row);
        }
        for _ in 0..*dice.one(&[0, 0, 1, 1, 2]) {
            change.writes.push(if !present.is_empty() && dice.chance(15) { dice.one(&present).clone() } else { grant(&mut dice) });
        }
        if held.len() > 1 && dice.chance(10) {
            // Two keys that take each other's verifier.
            change = auth::Change::default();
            let (mut a, mut b) = (held[0].clone(), held[1].clone());
            std::mem::swap(&mut a.1.verifier, &mut b.1.verifier);
            change.keys = [(a.0, Some(a.1)), (b.0, Some(b.1))].into();
            swaps += 1;
        }
        if change.is_empty() {
            continue;
        }
        let bytes = |g: &auth::Grant| rule_auth::Grant { object: g.object.clone().into(), relation: g.relation.clone().into(), user: g.user.clone().into() };
        let mut keys = vec![];
        for (id, key) in &change.keys {
            let row = match key {
                None => None,
                Some(key) => Some([t(&*key.verifier), t(&*key.name), t(serde_json::to_string(&key.attributes)?),
                    key.expires.as_deref().map_or(Val::Null, |e| t(e)), Val::Int(key.disabled as i64)].iter().map(column).collect()),
            };
            keys.push(rule_auth::KeyChange { id: id.clone().into(), row });
        }
        let request = rule_auth::Request { keys, deletes: change.deletes.iter().map(bytes).collect(), writes: change.writes.iter().map(bytes).collect() };
        let start = Instant::now();
        let ours = rule_auth::change(&mut disk, &request).map_err(thrown)?;
        let mid = Instant::now();
        let theirs = directory.accepts(&change).map(drop);
        if theirs.is_ok() {
            sql.conn.execute("BEGIN")?;
            auth::store(&sql.conn, &change)?;
            sql.conn.execute("COMMIT")?;
        }
        theirs_us += us(mid);
        ours_us += (mid - start).as_secs_f64() * 1e6;
        ensure!(ours == theirs.is_ok(), "case {case}: {ours} but {theirs:?} of {change:?}");
        let why = theirs.err().map_or("made".into(), |e| e.to_string().split([':', '0']).next().unwrap().trim().to_owned());
        *told.entry(why).or_default() += 1;
        for t in [61, 63] {
            ensure!(disk.table(t)? == sql.table(t)?, "case {case}: table {t} differs after {change:?}");
            disk.exact(t)?;
        }
    }
    println!("{}", json!({"auth": cases, "seed": seed, "told": told, "swaps": swaps, "ours_us": ours_us / cases as f64, "sql_us": theirs_us / cases as f64, "same": true}));
    Ok(())
}
/// Replay an event in which two keys take each other's verifier, by `kv::apply`.
pub fn swap() -> Result<()> {
    let mut disk = Disk::new()?;
    let row = |id: &str, v: &str| vec![t(id), t(v), t("n"), t("{}"), Val::Null, Val::Int(0)];
    disk.insert(61, &[row("a", "1"), row("b", "2")])?;
    disk.insert(61, &[row("a", "2"), row("b", "1")])?;
    println!("{}", json!({"swap": disk.exact(61).map_or_else(|e| e.to_string(), |()| "exact".into())}));
    Ok(())
}
pub fn main(what: &str, cases: usize, seed: u64) -> Result<()> {
    match what {
        "contract" => contract(cases, seed),
        "leases" => leases_agree(cases, seed),
        "ready" => ready_agrees(cases, seed),
        "auth" => auth_agrees(cases, seed),
        "swap" => swap(),
        other => anyhow::bail!("no rule {other}"),
    }
    .with_context(|| format!("{what} {seed}"))
}
