//! Engines on plain files, with no file system of ours: undo, pinned versions, refusals and syncs.
//! The copy-on-write ones are here too, to compare with.
use super::{
    codec::{self, TABLES, Val, table},
    kv::{self, Engine, Plain, Reading, Redb, Txn},
    run::{Events, Sql, Times, old_row, scratch, us, vals},
    zset::{self, Changes, SetHash, Sum},
};
use crate::turso::{self, cow};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

/// Changes to make in one transaction.
pub trait Tx {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, t: u8, k: &[u8], old: Option<&[u8]>, new: Option<&[u8]>) -> Result<()>;
}
pub type Row<'a> = &'a mut dyn FnMut(u8, &[u8], &[u8]) -> Result<()>;
/// A version that stays as it was.
pub trait Snap {
    /// Every row, in a fixed order.
    fn rows(&self, each: Row) -> Result<()>;
    /// Every index entry, if they are ours to keep.
    fn entries(&self, _: Row) -> Result<()> {
        Ok(())
    }
    fn get(&self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>>;
    /// How many nodes a retainer holds, having read each in order.
    fn held(&self, retainer: &str) -> Result<usize>;
    /// A reader to keep, if this is only a pin.
    fn opened(&self) -> Result<Option<Box<dyn Snap>>> {
        Ok(None)
    }
}
pub trait Store {
    fn paths(&self) -> Vec<PathBuf>;
    /// All of it, or nothing if `f` fails.
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Tx) -> Result<()>) -> Result<()>;
    fn snap(&self) -> Result<Box<dyn Snap>>;
    /// Its files and their bytes.
    fn files(&self) -> Result<BTreeMap<&'static str, u64>>;
    /// The upkeep that its engine wants after each event, and what came of it.
    fn upkeep(&mut self) -> Result<&'static str> {
        Ok("none")
    }
    /// The upkeep that makes files small again.
    fn shrink(&mut self) -> Result<String> {
        Ok("none".into())
    }
    /// Row versions in memory.
    fn versions(&self) -> usize {
        0
    }
    /// Go back to a version by the engine's own means, if it has any.
    fn point(&mut self) -> Result<Option<Box<dyn std::any::Any>>> {
        Ok(None)
    }
    fn back(&mut self, _: Box<dyn std::any::Any>) -> Result<()> {
        bail!("cannot go back")
    }
    fn sound(&self) -> Result<String> {
        Ok("not asked".into())
    }
    fn views(&self) -> Option<Result<[Arc<cow::View>; 2]>> {
        None
    }
}
pub static SYNCS: AtomicU64 = AtomicU64::new(0);

// redb.
#[derive(Debug)]
struct Counted(redb::backends::FileBackend);
impl redb::StorageBackend for Counted {
    fn len(&self) -> Result<u64, redb::BackendError> {
        self.0.len()
    }
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
        self.0.read(at, out)
    }
    fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
        self.0.set_len(len)
    }
    fn sync_data(&self) -> Result<(), redb::BackendError> {
        SYNCS.fetch_add(1, Relaxed);
        self.0.sync_data()
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), redb::BackendError> {
        self.0.write(at, data)
    }
}
struct RedbStore {
    store: Redb,
    files: Vec<(&'static str, PathBuf)>,
    /// How many commits are not durable for each one that is.
    loose: u64,
    commits: u64,
}
struct RedbTx<'a>(&'a mut dyn Txn);
impl Tx for RedbTx<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        self.0.get(t, k)
    }
    fn put(&mut self, t: u8, k: &[u8], old: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
        zset::apply_known(self.0, t, k, old, new)
    }
}
struct RedbSnap(std::cell::RefCell<Reading>);
impl Snap for RedbSnap {
    fn rows(&self, each: Row) -> Result<()> {
        let mut tx = self.0.borrow_mut();
        for t in TABLES {
            tx.scan(t.id, &[], &[0xff], &mut |k, v| each(t.id, k, v).map(|()| true))?;
        }
        Ok(())
    }
    fn entries(&self, each: Row) -> Result<()> {
        let mut tx = self.0.borrow_mut();
        for (index, _) in TABLES.iter().flat_map(|t| t.idx) {
            tx.scan(*index, &[], &[0xff], &mut |k, v| each(*index, k, v).map(|()| true))?;
        }
        Ok(())
    }
    fn get(&self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        self.0.borrow_mut().get(t, k)
    }
    fn held(&self, retainer: &str) -> Result<usize> {
        let k = codec::text_key(&[retainer]);
        let mut n = 0;
        // With `SPIKE_RAW`, without making strings of the key.
        let raw = std::env::var_os("SPIKE_RAW").is_some();
        self.0.borrow_mut().scan(19, &k, &kv::after(&k), &mut |k, _| {
            match raw {
                true => { std::hint::black_box(k[k.len() - 1]); }
                false => { std::hint::black_box(codec::read_key(k)?); }
            }
            n += 1;
            Ok(true)
        })?;
        Ok(n)
    }
}
impl Store for RedbStore {
    fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.1.clone()).collect()
    }
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Tx) -> Result<()>) -> Result<()> {
        let mut txn = self.store.db.begin_write()?;
        self.commits += 1;
        if self.loose > 0 && self.commits % self.loose != 0 {
            txn.set_durability(redb::Durability::None)?;
        }
        txn.set_quick_repair(self.store.quick);
        // Dropping it without a commit aborts it.
        kv::within(&txn, self.store.single, &mut |tx| f(&mut RedbTx(tx)))?;
        txn.commit()?;
        Ok(())
    }
    fn snap(&self) -> Result<Box<dyn Snap>> {
        Ok(Box::new(RedbSnap(self.store.db_snapshot()?.into())))
    }
    fn files(&self) -> Result<BTreeMap<&'static str, u64>> {
        sizes(&self.files)
    }
    fn shrink(&mut self) -> Result<String> {
        // Not `compact`, which wants no readers and moves pages; what is free is used again.
        Ok(format!("{} bytes in use", self.store.size()?))
    }
    fn point(&mut self) -> Result<Option<Box<dyn std::any::Any>>> {
        let txn = self.store.db.begin_write()?;
        let point = txn.ephemeral_savepoint()?;
        txn.abort()?;
        Ok(Some(Box::new(point)))
    }
    fn back(&mut self, point: Box<dyn std::any::Any>) -> Result<()> {
        let mut txn = self.store.db.begin_write()?;
        txn.restore_savepoint(point.downcast_ref::<redb::Savepoint>().unwrap())?;
        txn.commit()?;
        Ok(())
    }
}
fn sizes(files: &[(&'static str, PathBuf)]) -> Result<BTreeMap<&'static str, u64>> {
    let mut out = BTreeMap::new();
    for (what, path) in files {
        // Blocks, as copy-on-write files are sparse.
        use std::os::unix::fs::MetadataExt;
        *out.entry(*what).or_default() += std::fs::metadata(path).map_or(0, |m| m.blocks() * 512);
    }
    Ok(out)
}

// Turso.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Wal,
    Mvcc,
}
struct TursoStore {
    mode: Mode,
    dbs: [Arc<turso_core::Database>; 2],
    rows: [turso::Rows; 2],
    files: Vec<(&'static str, PathBuf)>,
    count: usize,
    auto: bool,
}
fn value(v: Val) -> turso_core::Value {
    match v {
        Val::Null => turso_core::Value::Null,
        Val::Int(i) => turso_core::Value::from_i64(i),
        Val::Text(t) => turso_core::Value::build_text(t),
        Val::Blob(b) => turso_core::Value::from_blob(b),
    }
}
struct TursoTx<'a>([&'a turso::Rows; 2]);
impl Tx for TursoTx<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        old_row(self.0[table(t).db as usize], table(t), k)
    }
    fn put(&mut self, t: u8, k: &[u8], _: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
        let t = table(t);
        let rows = self.0[t.db as usize];
        match new {
            Some(v) => rows.each(super::run::upsert(t), codec::row(t, k, v)?.into_iter().map(value), |_| Ok(true)),
            None => rows.each(super::run::delete(t), codec::read_key(k)?.into_iter().map(value), |_| Ok(true)),
        }
    }
}
fn select(t: &codec::Table) -> String {
    let pk: Vec<_> = t.pk.iter().map(|n| t.cols[*n]).collect();
    format!("SELECT {} FROM {} ORDER BY {}", t.cols.join(","), t.name, pk.join(","))
}
struct TursoSnap {
    rows: [turso::Rows; 2],
    /// Whether they are in a transaction to end.
    pinned: bool,
}
impl Snap for TursoSnap {
    fn rows(&self, each: Row) -> Result<()> {
        for t in TABLES.iter().filter(|t| t.db < 2) {
            self.rows[t.db as usize].each(&select(t), [], |row| {
                let row = vals(row, t.cols.len());
                each(t.id, &codec::row_key(t, &row), &codec::value(t, &row)).map(|()| true)
            })?;
        }
        Ok(())
    }
    fn get(&self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        old_row(&self.rows[table(t).db as usize], table(t), k)
    }
    fn held(&self, retainer: &str) -> Result<usize> {
        Ok(self.rows[0].select(HELD, [turso_core::Value::build_text(retainer.to_owned())], |r| Ok(r.get::<String>(0)?))?.len())
    }
}
const HELD: &str = "SELECT node FROM userspace_edges WHERE retainer=?1 ORDER BY node";
impl Drop for TursoSnap {
    fn drop(&mut self) {
        if self.pinned {
            self.rows.iter().for_each(|r| r.spike_connection().execute("ROLLBACK").unwrap());
        }
    }
}
impl TursoStore {
    fn new(mode: Mode, name: &str, sync: &str, auto: bool, quiet: bool) -> Result<Self> {
        let mut files = vec![];
        let mut open = |n: usize| -> Result<_> {
            let path = scratch(&format!("{name}-{}-{}", ["default", "kernel"][n], nonce()));
            let text = path.to_str().unwrap().to_owned();
            files.push(("database", path.clone()));
            files.push((["wal", "log"][(mode == Mode::Mvcc) as usize], format!("{text}{}", ["-wal", "-log"][(mode == Mode::Mvcc) as usize]).into()));
            if mode == Mode::Mvcc {
                files.push(("wal", format!("{text}-wal").into()));
            }
            let db = turso::spike_plain(&text, quiet)?;
            let conn = db.connect(turso_core::ConnectOpts::new())?;
            conn.pragma_update("page_size", if mode == Mode::Mvcc { 16384 } else { 4096 })?;
            conn.pragma_update("journal_mode", if mode == Mode::Mvcc { "'mvcc'" } else { "'wal'" })?;
            conn.pragma_update("synchronous", sync)?;
            conn.pragma_update("cache_size", -((kv::cache() / 1024) as i64))?;
            if mode == Mode::Mvcc {
                conn.pragma_update("mvcc_checkpoint_threshold", -1)?;
            }
            if !auto {
                conn.pragma_update("wal_autocheckpoint", 0)?;
            }
            conn.execute(&turso::spike_schemas()[n])?;
            Ok((db, turso::Rows::of(conn)))
        };
        let ((a, b), (c, d)) = (open(0)?, open(1)?);
        Ok(Self { mode, dbs: [a, c], rows: [b, d], files, count: 0, auto })
    }
    fn each(&self, sql: &str) -> Result<()> {
        self.rows.iter().try_for_each(|r| Ok(r.spike_connection().execute(sql)?))
    }
    fn checkpoint(&self, mode: impl Fn() -> turso_core::CheckpointMode) -> Vec<String> {
        let one = |r: &turso::Rows| match r.spike_connection().checkpoint(mode()) {
            Ok(_) => "done".into(),
            Err(e) => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| eprintln!("a checkpoint said {e:?}"));
                e.to_string()
            }
        };
        self.rows.iter().map(one).collect()
    }
}
impl Store for TursoStore {
    fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.1.clone()).collect()
    }
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Tx) -> Result<()>) -> Result<()> {
        self.each(if self.mode == Mode::Mvcc { "BEGIN CONCURRENT" } else { "BEGIN IMMEDIATE" })?;
        if let Err(error) = f(&mut TursoTx([&self.rows[0], &self.rows[1]])) {
            self.each("ROLLBACK")?;
            return Err(error);
        }
        self.each("COMMIT")
    }
    fn snap(&self) -> Result<Box<dyn Snap>> {
        let open = |n: usize| -> Result<_> {
            let conn = self.dbs[n].connect(turso_core::ConnectOpts::new())?;
            conn.pragma_update("cache_size", -((kv::cache() / 1024) as i64))?;
            conn.execute(if self.mode == Mode::Mvcc { "BEGIN CONCURRENT" } else { "BEGIN" })?;
            let rows = turso::Rows::of(conn);
            // A transaction has its version from its first read.
            rows.each("SELECT milestone FROM basin", [], |_| Ok(true))?;
            Ok(rows)
        };
        Ok(Box::new(TursoSnap { rows: [open(0)?, open(1)?], pinned: true }))
    }
    fn files(&self) -> Result<BTreeMap<&'static str, u64>> {
        sizes(&self.files)
    }
    fn upkeep(&mut self) -> Result<&'static str> {
        self.count += 1;
        if self.auto {
            // Its own, after each commit once its log has 1,000 pages.
            return Ok("its own");
        }
        if self.count % 100 == 0 {
            let done = self.shrink()?;
            if done == "done, done" {
                return Ok("log emptied");
            }
        } else if self.mode == Mode::Wal {
            return Ok("none");
        }
        let passive = || turso_core::CheckpointMode::Passive { upper_bound_inclusive: None };
        Ok(if self.checkpoint(passive).iter().all(|r| r == "done") { "passive done" } else { "passive refused" })
    }
    fn shrink(&mut self) -> Result<String> {
        Ok(self.checkpoint(|| turso_core::CheckpointMode::Truncate { upper_bound_inclusive: None }).join(", "))
    }
    fn versions(&self) -> usize {
        self.rows.iter().map(|r| r.spike_connection().mv_store().as_ref().map_or(0, |s| s.live_version_count_approx())).sum()
    }
    fn sound(&self) -> Result<String> {
        let mut out = vec![];
        for rows in &self.rows {
            out.extend(rows.select("PRAGMA integrity_check", [], |r| Ok(r.get::<String>(0)?))?);
        }
        Ok(out.join(", "))
    }
}

/// As now: Turso over copy-on-write files.
struct TursoCow {
    dbs: [Sql; 2],
}
impl TursoCow {
    fn new() -> Result<Self> {
        let main = Sql::new(&turso::State::genesis()?, turso::ID)?;
        let kern = Sql::new(&turso::State::kernel_genesis(&num_bigint::BigUint::ZERO)?, crate::kernel::ID)?;
        Ok(Self { dbs: [main, kern] })
    }
    fn views(&self) -> Result<[Arc<cow::View>; 2]> {
        Ok([self.dbs[0].branch.snapshot()?, self.dbs[1].branch.snapshot()?])
    }
    fn at(views: &[Arc<cow::View>; 2]) -> Result<Self> {
        Ok(Self { dbs: [Sql::over(views[0].clone(), turso::ID)?, Sql::over(views[1].clone(), crate::kernel::ID)?] })
    }
}
/// A pin alone, which each reader opens for itself.
struct CowSnap([Arc<cow::View>; 2]);
impl CowSnap {
    fn open(&self) -> Result<TursoSnap> {
        Ok(TursoSnap { rows: [turso::Rows::of(self.0[0].connect()?), turso::Rows::of(self.0[1].connect()?)], pinned: false })
    }
}
impl Snap for CowSnap {
    fn rows(&self, each: Row) -> Result<()> {
        self.open()?.rows(each)
    }
    fn get(&self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        self.open()?.get(t, k)
    }
    fn held(&self, retainer: &str) -> Result<usize> {
        self.open()?.held(retainer)
    }
    fn opened(&self) -> Result<Option<Box<dyn Snap>>> {
        Ok(Some(Box::new(self.open()?)))
    }
}
impl Store for TursoCow {
    fn paths(&self) -> Vec<PathBuf> {
        let base = self.dbs.iter().map(|sql| PathBuf::from(sql.branch.spike_path()));
        base.flat_map(|p| [p.with_file_name("history.pages"), p]).collect()
    }
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Tx) -> Result<()>) -> Result<()> {
        // Refusing one is here a new branch of the version before, as the server does.
        let before = TursoCow::views(self)?;
        for sql in &self.dbs {
            sql.rows.spike_connection().execute("BEGIN CONCURRENT")?;
        }
        if let Err(error) = f(&mut TursoTx([&self.dbs[0].rows, &self.dbs[1].rows])) {
            *self = Self::at(&before)?;
            return Err(error);
        }
        self.dbs.iter().try_for_each(|sql| {
            sql.rows.spike_connection().execute("COMMIT")?;
            sql.branch.spike_seal()
        })
    }
    fn snap(&self) -> Result<Box<dyn Snap>> {
        Ok(Box::new(CowSnap(TursoCow::views(self)?)))
    }
    fn files(&self) -> Result<BTreeMap<&'static str, u64>> {
        let mut files = vec![];
        for sql in &self.dbs {
            let path = PathBuf::from(sql.branch.spike_path());
            files.push(("history", path.with_file_name("history.pages")));
            files.push(("database", path));
        }
        sizes(&files)
    }
    fn views(&self) -> Option<Result<[Arc<cow::View>; 2]>> {
        Some(TursoCow::views(self))
    }
    fn point(&mut self) -> Result<Option<Box<dyn std::any::Any>>> {
        Ok(Some(Box::new(TursoCow::views(self)?)))
    }
    fn back(&mut self, point: Box<dyn std::any::Any>) -> Result<()> {
        *self = Self::at(point.downcast_ref::<[Arc<cow::View>; 2]>().unwrap())?;
        Ok(())
    }
}

// SQLite.
struct Sqlite {
    conns: [rusqlite::Connection; 2],
    files: Vec<(&'static str, PathBuf)>,
}
fn bound(v: Val) -> rusqlite::types::Value {
    match v {
        Val::Null => rusqlite::types::Value::Null,
        Val::Int(i) => i.into(),
        Val::Text(t) => t.into(),
        Val::Blob(b) => b.into(),
    }
}
fn unbound(row: &rusqlite::Row, n: usize) -> Result<Vec<Val>> {
    (0..n)
        .map(|i| {
            Ok(match row.get::<_, rusqlite::types::Value>(i)? {
                rusqlite::types::Value::Null => Val::Null,
                rusqlite::types::Value::Integer(i) => Val::Int(i),
                rusqlite::types::Value::Text(t) => Val::Text(t),
                rusqlite::types::Value::Blob(b) => Val::Blob(b),
                other => bail!("unexpected {other:?}"),
            })
        })
        .collect()
}
fn sqlite_row(conn: &rusqlite::Connection, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
    let t = table(t);
    let pk: Vec<_> = t.pk.iter().enumerate().map(|(n, c)| format!("{}=?{}", t.cols[*c], n + 1)).collect();
    let mut query = conn.prepare_cached(&format!("SELECT {} FROM {} WHERE {}", t.cols.join(","), t.name, pk.join(" AND ")))?;
    let mut rows = query.query(rusqlite::params_from_iter(codec::read_key(k)?.into_iter().map(bound)))?;
    rows.next()?.map(|row| Ok(codec::value(t, &unbound(row, t.cols.len())?))).transpose()
}
struct SqliteTx<'a>(&'a [rusqlite::Connection; 2]);
impl Tx for SqliteTx<'_> {
    fn get(&mut self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        sqlite_row(&self.0[table(t).db as usize], t, k)
    }
    fn put(&mut self, t: u8, k: &[u8], _: Option<&[u8]>, new: Option<&[u8]>) -> Result<()> {
        let t = table(t);
        let (sql, values) = match new {
            Some(v) => (super::run::upsert(t), codec::row(t, k, v)?),
            None => (super::run::delete(t), codec::read_key(k)?),
        };
        self.0[t.db as usize].prepare_cached(sql)?.execute(rusqlite::params_from_iter(values.into_iter().map(bound)))?;
        Ok(())
    }
}
struct SqliteSnap([rusqlite::Connection; 2]);
impl Snap for SqliteSnap {
    fn rows(&self, each: Row) -> Result<()> {
        for t in TABLES.iter().filter(|t| t.db < 2) {
            let mut query = self.0[t.db as usize].prepare_cached(&select(t))?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let row = unbound(row, t.cols.len())?;
                each(t.id, &codec::row_key(t, &row), &codec::value(t, &row))?;
            }
        }
        Ok(())
    }
    fn get(&self, t: u8, k: &[u8]) -> Result<Option<Vec<u8>>> {
        sqlite_row(&self.0[table(t).db as usize], t, k)
    }
    fn held(&self, retainer: &str) -> Result<usize> {
        let mut query = self.0[0].prepare_cached(HELD)?;
        let mut rows = query.query([retainer])?;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            std::hint::black_box(row.get::<_, String>(0)?);
            n += 1;
        }
        Ok(n)
    }
}
impl Sqlite {
    fn new(name: &str, sync: &str) -> Result<Self> {
        let mut files = vec![];
        let mut open = |n: usize| -> Result<_> {
            let path = scratch(&format!("{name}-{}-{}", ["default", "kernel"][n], nonce()));
            for (what, end) in [("database", ""), ("wal", "-wal"), ("shm", "-shm")] {
                files.push((what, format!("{}{end}", path.display()).into()));
            }
            let conn = rusqlite::Connection::open(&path)?;
            conn.pragma_update(None, "page_size", kv::page() as i64)?;
            conn.pragma_update(None, "journal_mode", "wal")?;
            conn.pragma_update(None, "synchronous", sync)?;
            conn.pragma_update(None, "cache_size", -((kv::cache() / 1024) as i64))?;
            conn.set_prepared_statement_cache_capacity(200);
            // SQLite has no such function; rows here always name their revision.
            conn.execute_batch(&turso::spike_schemas()[n].replace("uuid4_str()", "hex(randomblob(16))"))?;
            Ok(conn)
        };
        let conns = [open(0)?, open(1)?];
        Ok(Self { conns, files })
    }
}
impl Store for Sqlite {
    fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.1.clone()).collect()
    }
    fn write(&mut self, f: &mut dyn FnMut(&mut dyn Tx) -> Result<()>) -> Result<()> {
        self.conns.iter().try_for_each(|c| c.execute_batch("BEGIN IMMEDIATE"))?;
        if let Err(error) = f(&mut SqliteTx(&self.conns)) {
            self.conns.iter().try_for_each(|c| c.execute_batch("ROLLBACK"))?;
            return Err(error);
        }
        self.conns.iter().try_for_each(|c| c.execute_batch("COMMIT"))?;
        Ok(())
    }
    fn snap(&self) -> Result<Box<dyn Snap>> {
        let open = |n: usize| -> Result<_> {
            let conn = rusqlite::Connection::open(self.conns[n].path().unwrap())?;
            conn.pragma_update(None, "cache_size", -((kv::cache() / 1024) as i64))?;
            conn.execute_batch("BEGIN")?;
            conn.query_row("SELECT milestone FROM basin", [], |_| Ok(()))?;
            Ok(conn)
        };
        Ok(Box::new(SqliteSnap([open(0)?, open(1)?])))
    }
    fn files(&self) -> Result<BTreeMap<&'static str, u64>> {
        sizes(&self.files)
    }
    fn shrink(&mut self) -> Result<String> {
        let mut out = vec![];
        for conn in &self.conns {
            let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
            out.push(if busy == 0 { "done" } else { "busy" });
        }
        Ok(out.join(", "))
    }
    fn sound(&self) -> Result<String> {
        let ask = |c: &rusqlite::Connection| c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0));
        Ok(format!("{}, {}", ask(&self.conns[0])?, ask(&self.conns[1])?))
    }
}

fn nonce() -> u128 {
    std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
}
pub fn open(kind: &str) -> Result<Box<dyn Store>> {
    // A process may have the id of one before it.
    let path = scratch(&format!("plain-{kind}-{}", nonce()));
    let redb = |store, loose| -> Result<Box<dyn Store>> {
        Ok(Box::new(RedbStore { store, files: vec![("database", path.clone())], loose, commits: 0 }))
    };
    let file = || -> Result<Counted> {
        let file = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&path)?;
        Ok(Counted(redb::backends::FileBackend::new(file)))
    };
    match kind {
        // Its own file code, but no syncs.
        "redb" => redb(Redb::plain(&path, true)?, 0),
        "redb-synced" => redb(Redb::over(file()?, true)?, 0),
        "redb-loose" => redb(Redb::over(file()?, true)?, u64::MAX),
        "redb-loose-100" => redb(Redb::over(file()?, true)?, 100),
        "redb-cow" => {
            let store = cow::Store::temporary_named(&[], turso::ID)?;
            let base = PathBuf::from(store.path());
            let files = vec![("history", base.with_file_name("history.pages")), ("database", base)];
            Ok(Box::new(RedbStore { store: Redb::over(kv::Cow(store), true)?, files, loose: 0, commits: 0 }))
        }
        "turso-wal" => Ok(Box::new(TursoStore::new(Mode::Wal, "plain-turso-wal", "OFF", false, true)?)),
        "turso-wal-auto" => Ok(Box::new(TursoStore::new(Mode::Wal, "plain-turso-wal-auto", "OFF", true, true)?)),
        "turso-wal-off" => Ok(Box::new(TursoStore::new(Mode::Wal, "plain-turso-wal-off", "OFF", false, false)?)),
        "turso-mvcc-off" => Ok(Box::new(TursoStore::new(Mode::Mvcc, "plain-turso-mvcc-off", "OFF", false, false)?)),
        "turso-wal-synced" => Ok(Box::new(TursoStore::new(Mode::Wal, "plain-turso-wal-synced", "FULL", false, false)?)),
        "turso-mvcc" => Ok(Box::new(TursoStore::new(Mode::Mvcc, "plain-turso-mvcc", "OFF", false, true)?)),
        "turso-mvcc-synced" => Ok(Box::new(TursoStore::new(Mode::Mvcc, "plain-turso-mvcc-synced", "FULL", false, false)?)),
        "turso-cow" => Ok(Box::new(TursoCow::new()?)),
        "sqlite" => Ok(Box::new(Sqlite::new("plain-sqlite", "OFF")?)),
        "sqlite-synced" => Ok(Box::new(Sqlite::new("plain-sqlite-synced", "FULL")?)),
        _ => bail!("no store {kind}"),
    }
}

/// Every row after `n` events, in a file, and their digest. Made once.
pub fn base(dir: &Path, n: usize) -> Result<(PathBuf, Sum)> {
    let path = dir.join(format!("base-{n}.rows"));
    let mut hash = Sum::default();
    if !path.exists() {
        let mut store = Redb::plain(&scratch("base"), true)?;
        store.write(&mut |tx| super::run::genesis(tx))?;
        let mut events = Events::open_file(&dir.join("packed.bin"))?;
        for _ in 0..n {
            let (_, packed, _) = events.next()?.context("too few events")?;
            store.write(&mut |tx| zset::unpack(&packed, |t, k, old, new| zset::apply_known(tx, t, k, old, new)))?;
        }
        let new = path.with_extension("new");
        let mut out = BufWriter::new(std::fs::File::create(&new)?);
        kv::dump(&store, &mut |t, k, v| put_row(&mut out, t.id, k, v))?;
        out.flush()?;
        std::fs::rename(new, &path)?;
    }
    each_row(&path, &mut |t, k, v| {
        hash.add(t, k, v, 1);
        Ok(())
    })?;
    Ok((path, hash))
}
pub fn put_row(out: &mut dyn Write, t: u8, k: &[u8], v: &[u8]) -> Result<()> {
    out.write_all(&[t])?;
    for part in [k, v] {
        out.write_all(&(part.len() as u32).to_le_bytes())?;
        out.write_all(part)?;
    }
    Ok(())
}
pub fn read_row(input: &mut impl BufRead) -> Result<Option<(u8, Vec<u8>, Vec<u8>)>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut t = [0];
    input.read_exact(&mut t)?;
    let mut part = || -> Result<Vec<u8>> {
        let mut n = [0; 4];
        input.read_exact(&mut n)?;
        let mut out = vec![0; u32::from_le_bytes(n) as usize];
        input.read_exact(&mut out)?;
        Ok(out)
    };
    Ok(Some((t[0], part()?, part()?)))
}
pub fn each_row(path: &Path, each: Row) -> Result<()> {
    let mut input = BufReader::with_capacity(1 << 16, std::fs::File::open(path)?);
    while let Some((t, k, v)) = read_row(&mut input)? {
        each(t, &k, &v)?;
    }
    Ok(())
}
/// Put rows in an empty store, some thousands to a transaction.
pub fn load(store: &mut dyn Store, next: &mut dyn FnMut() -> Result<Option<(u8, Vec<u8>, Vec<u8>)>>) -> Result<u64> {
    let (mut n, mut done) = (0, false);
    while !done {
        store.write(&mut |tx| {
            for _ in 0..4096 {
                let Some((t, k, v)) = next()? else {
                    done = true;
                    break;
                };
                n += 1;
                tx.put(t, &k, None, Some(&v))?;
            }
            Ok(())
        })?;
    }
    Ok(n)
}
pub fn start(kind: &str, dir: &Path, n: usize) -> Result<(Box<dyn Store>, Events, Sum)> {
    let (path, hash) = base(dir, n)?;
    let mut store = open(kind)?;
    let mut input = BufReader::new(std::fs::File::open(path)?);
    load(&mut *store, &mut || read_row(&mut input))?;
    // So that loading leaves no log.
    store.shrink()?;
    let mut events = Events::open_file(&dir.join("packed.bin"))?;
    for _ in 0..n {
        events.next()?;
    }
    Ok((store, events, hash))
}
pub fn apply(tx: &mut dyn Tx, packed: &[u8]) -> Result<()> {
    zset::unpack(packed, |t, k, old, new| tx.put(t, k, old, new))
}
pub fn digest(snap: &dyn Snap) -> Result<Sum> {
    let mut hash = Sum::default();
    snap.rows(&mut |t, k, v| {
        hash.add(t, k, v, 1);
        Ok(())
    })?;
    Ok(hash)
}
/// Check that index entries are those of the rows.
pub fn indexed(snap: &dyn Snap) -> Result<bool> {
    let (mut want, mut have) = (Sum::default(), Sum::default());
    let mut any = false;
    snap.entries(&mut |t, k, v| {
        any = true;
        have.add(t, k, v, 1);
        Ok(())
    })?;
    snap.rows(&mut |id, k, v| {
        let t = table(id);
        if !t.idx.is_empty() {
            let row = codec::row(t, k, v)?;
            for (index, cols) in t.idx {
                want.add(*index, &codec::key(cols.iter().map(|c| &row[*c])), &[], 1);
            }
        }
        Ok(())
    })?;
    Ok(!any || want == have)
}
/// Compare two versions row by row, by way of a file.
fn same_rows(a: &dyn Snap, b: &dyn Snap, kind: &str) -> Result<bool> {
    let path = scratch(&format!("rows-{kind}"));
    let mut out = BufWriter::new(std::fs::File::create(&path)?);
    a.rows(&mut |t, k, v| put_row(&mut out, t, k, v))?;
    out.flush()?;
    let mut input = BufReader::new(std::fs::File::open(&path)?);
    let mut same = true;
    b.rows(&mut |t, k, v| {
        same = same && read_row(&mut input)? == Some((t, k.to_vec(), v.to_vec()));
        Ok(())
    })?;
    Ok(same && read_row(&mut input)?.is_none())
}
/// The net change of several.
pub fn compose(net: &mut Changes, next: Changes) -> Result<()> {
    use std::collections::btree_map::Entry::*;
    for (key, (old, new)) in next {
        match net.entry(key) {
            Vacant(e) => {
                e.insert((old, new));
            }
            Occupied(mut e) => {
                ensure!(e.get().1 == old, "a change does not follow the one before it");
                if e.get().0 == new {
                    e.remove();
                } else {
                    e.get_mut().1 = new;
                }
            }
        }
    }
    Ok(())
}
pub fn inverse(changes: Changes) -> Changes {
    changes.into_iter().map(|(k, (old, new))| (k, (new, old))).collect()
}

/// Undo the last 1 to 4 events with readers on the versions before and after.
pub fn undo(dir: &Path, kind: &str, first: usize, tries: usize) -> Result<()> {
    let (mut store, mut events, mut hash) = start(kind, dir, first)?;
    let mut t = Times::default();
    let mut good = BTreeMap::<&str, [usize; 2]>::new();
    let mut note = |what: &'static str, ok: bool| {
        let e = good.entry(what).or_default();
        e[0] += 1;
        e[1] += ok as usize;
    };
    for n in 0..tries {
        // Go on by some events between, so that all kinds are met.
        for _ in 0..(2244 - first).saturating_sub(5 * tries) / tries {
            let Some((_, packed, _)) = events.next()? else { break };
            hash.all(&zset::zset(&zset::unpacked(&packed)?));
            store.write(&mut |tx| apply(tx, &packed))?;
            store.upkeep()?;
        }
        let k = 1 + n % 4;
        let start = Instant::now();
        let before = store.snap()?;
        t.add("snapshot", us(start));
        let start = Instant::now();
        before.get(1, &codec::key([&Val::Int(1)].into_iter()))?.context("no Milestone")?;
        t.add("first read of a snapshot", us(start));
        let start = Instant::now();
        let point = store.point()?;
        t.add("point", us(start));
        let mut net = Changes::new();
        let (mut packs, mut middle, mut after) = (vec![], vec![], hash.clone());
        for _ in 0..k {
            let Some((_, packed, _)) = events.next()? else { break };
            let start = Instant::now();
            store.write(&mut |tx| apply(tx, &packed))?;
            t.add("apply one", us(start));
            store.upkeep()?;
            let made = zset::unpacked(&packed)?;
            after.all(&zset::zset(&made));
            middle.push((store.snap()?, after.clone()));
            compose(&mut net, made)?;
            packs.push(packed);
        }
        let start = Instant::now();
        let packed = zset::pack(&inverse(net))?;
        t.add("make the inverse", us(start));
        let start = Instant::now();
        store.write(&mut |tx| apply(tx, &packed))?;
        t.add(&format!("undo {k}"), us(start));
        t.add("undo any", us(start));
        store.upkeep()?;
        let now = store.snap()?;
        note("every row is what it was", same_rows(&*before, &*now, kind)?);
        note("the digest is what it was", digest(&*now)? == hash);
        note("index entries are those of the rows", indexed(&*now)?);
        note("readers before kept their version", digest(&*before)? == hash);
        for (snap, want) in &middle {
            note("readers of what was undone kept theirs", digest(&**snap)? == *want);
        }
        drop((now, middle));
        // Again, and back by the engine's own means.
        for packed in &packs {
            store.write(&mut |tx| apply(tx, packed))?;
            store.upkeep()?;
        }
        note("done again, the digest is the same", digest(&*store.snap()?)? == after);
        if let Some(point) = point {
            let start = Instant::now();
            store.back(point)?;
            t.add("undo by the engine", us(start));
            let now = store.snap()?;
            note("undone by the engine, every row is what it was", same_rows(&*before, &*now, kind)? && indexed(&*now)?);
            for packed in &packs {
                store.write(&mut |tx| apply(tx, packed))?;
                store.upkeep()?;
            }
        }
        hash = after;

        // An event that is wrong in its last change is refused.
        if let Some((_, packed, _)) = events.next()? {
            let mut made = zset::unpacked(&packed)?;
            for checking in [false, true] {
                let start = Instant::now();
                store.write(&mut |tx| {
                    zset::unpack(&packed, |t, k, old, new| {
                        if checking {
                            ensure!(tx.get(t, k)?.as_deref() == old, "not the old row");
                        }
                        tx.put(t, k, old, new)
                    })?;
                    bail!("refused")
                })
                .unwrap_err();
                t.add(if checking { "refuse, having read old rows" } else { "refuse" }, us(start));
            }
            // The basin's own row is always changed. Here its old value is another.
            let last = made.iter_mut().rfind(|(_, c)| c.0.is_some()).unwrap();
            last.1.0 = Some(last.1.0.as_ref().map(|v| [&v[..], &[0]].concat()).unwrap());
            let mut done = 0;
            let refused = store.write(&mut |tx| {
                for ((t, k), (old, new)) in &made {
                    ensure!(tx.get(*t, k)? == *old, "not the old row");
                    tx.put(*t, k, old.as_deref(), new.as_deref())?;
                    done += 1;
                }
                Ok(())
            });
            note("a wrong old row is refused", refused.is_err() && done > 0);
            note("refusing changed nothing", digest(&*store.snap()?)? == hash);
            store.write(&mut |tx| apply(tx, &packed))?;
            store.upkeep()?;
            hash.all(&zset::zset(&zset::unpacked(&packed)?));
            note("the next event applies", digest(&*store.snap()?)? == hash);
        }
    }
    t.print(kind);
    println!("{}", json!({"engine": kind, "checks": good, "sound": store.sound()?}));
    ensure!(good.values().all(|g| g[0] == g[1]), "a check failed");
    Ok(())
}
unsafe extern "C" {
    fn posix_fadvise(file: i32, at: i64, length: i64, advice: i32) -> i32;
    fn malloc_trim(pad: usize) -> i32;
}
fn memory() -> Result<u64> {
    // Give back what is free, so that this is what is held.
    unsafe { malloc_trim(0) };
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status.lines().find(|l| l.starts_with("RssAnon")).context("no RssAnon")?;
    Ok(line.split_whitespace().nth(1).unwrap().parse::<u64>()? * 1024)
}
/// Keep one version for `events` more events, with or without a window of recent ones.
pub fn hold(dir: &Path, kind: &str, held: bool, window: usize) -> Result<()> {
    const FIRST: usize = 1200;
    let (mut store, mut events, mut hash) = start(kind, dir, FIRST)?;
    let what = format!("{}{}", if held { "held" } else { "free" }, if window > 0 { "+window" } else { "" });
    let mut t = Times::default();
    let mut recent = VecDeque::new();
    let (mut upkeep, mut spent) = (BTreeMap::<&str, usize>::new(), 0.0);
    let mut long = if held { Some(store.snap()?) } else { None };
    let first = hash.clone();
    let mut say = |n: usize, store: &dyn Store, note: String, ms: f64| -> Result<()> {
        println!("{}", json!({"engine": kind, "mode": what, "after": n, "files": store.files()?, "memory": memory()?,
            "versions": store.versions(), "note": note, "ms_for_these": ms}));
        Ok(())
    };
    say(0, &*store, "start".into(), 0.0)?;
    SYNCS.store(0, Relaxed);
    for n in 1..=1044 {
        let (_, packed, _) = events.next()?.context("too few events")?;
        hash.all(&zset::zset(&zset::unpacked(&packed)?));
        if n == 1001 {
            // It is let go, as when a slow backup ends.
            if let Some(long) = long.take() {
                ensure!(digest(&*long)? == first, "the version that was held changed");
            }
            say(n, &*store, "let go".into(), spent)?;
        }
        let start = Instant::now();
        store.write(&mut |tx| apply(tx, &packed))?;
        t.add("apply", us(start));
        spent += us(start) / 1e3;
        let start = Instant::now();
        *upkeep.entry(store.upkeep()?).or_default() += 1;
        t.add("upkeep", us(start));
        if window > 0 {
            let start = Instant::now();
            recent.push_back(store.snap()?);
            t.add("snapshot", us(start));
            if recent.len() > window {
                let start = Instant::now();
                recent.pop_front();
                t.add("let one go", us(start));
            }
        }
        if n % 200 == 0 || n == 1044 {
            // What a shrinking checkpoint says beside these readers.
            let note = if n == 1000 { store.shrink()? } else { String::new() };
            say(n, &*store, note, spent)?;
            spent = 0.0;
        }
    }
    for snap in recent.drain(..) {
        drop(snap);
    }
    let note = store.shrink()?;
    say(1045, &*store, format!("no readers: {note}"), 0.0)?;
    ensure!(digest(&*store.snap()?)? == hash, "rows differ");
    t.print(&format!("{kind} {what}"));
    println!("{}", json!({"engine": kind, "mode": what, "upkeep": upkeep, "syncs": SYNCS.load(Relaxed), "sound": store.sound()?}));
    Ok(())
}

/// Have the system forget its cached pages of these files, which needs no privilege.
fn evict(store: &dyn Store) -> Result<()> {
    use std::os::fd::AsRawFd;
    for path in store.paths() {
        let Ok(file) = std::fs::File::open(&path) else { continue };
        // Only what is on the disk can go.
        file.sync_all()?;
        ensure!(unsafe { posix_fadvise(file.as_raw_fd(), 0, 0, 4) } == 0, "not evicted");
    }
    Ok(())
}
/// Bytes that this process has had read from the disk.
fn fetched() -> Result<u64> {
    let io = std::fs::read_to_string("/proc/self/io")?;
    let line = io.lines().find(|l| l.starts_with("read_bytes")).context("no read_bytes")?;
    Ok(line.split_whitespace().nth(1).unwrap().parse()?)
}
fn peak() -> Result<u64> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status.lines().find(|l| l.starts_with("VmHWM")).context("no VmHWM")?;
    Ok(line.split_whitespace().nth(1).unwrap().parse::<u64>()? * 1024)
}
/// Reads and events on a database of many copies of the rows, from the disk and then not.
pub fn disk(dir: &Path, kind: &str, copies: usize) -> Result<()> {
    const FIRST: usize = 834;
    const N: usize = 3000;
    let path = base(dir, FIRST)?.0;
    let mut store = open(kind)?;
    let mut input = BufReader::new(std::fs::File::open(&path)?);
    let mut current: Option<(u8, Vec<Val>)> = None;
    let mut copy = 0;
    // Each other copy has other text in its keys.
    let renamed = |row: &[Val], t: &codec::Table, copy: usize| -> Option<Vec<Val>> {
        let mut row = row.to_vec();
        for n in t.pk {
            match &mut row[*n] {
                Val::Text(text) => text.push_str(&format!("~{copy:03}")),
                _ => return None,
            }
        }
        Some(row)
    };
    let start = Instant::now();
    let rows = load(&mut *store, &mut || loop {
        if let Some((id, row)) = &current
            && copy + 1 < copies
        {
            copy += 1;
            let t = table(*id);
            if let Some(row) = renamed(row, t, copy) {
                return Ok(Some((*id, codec::row_key(t, &row), codec::value(t, &row))));
            }
        }
        copy = 0;
        let Some((id, k, v)) = read_row(&mut input)? else { return Ok(None) };
        current = Some((id, codec::row(table(id), &k, &v)?));
        return Ok(Some((id, k, v)));
    })?;
    store.shrink()?;
    let size: u64 = store.files()?.values().sum();
    println!("{}", json!({"engine": kind, "rows": rows, "bytes": size, "cache": kv::cache(), "load_s": us(start) / 1e6, "memory": memory()?, "peak": peak()?}));
    let (mut nodes, mut retainers) = (vec![], std::collections::BTreeSet::new());
    each_row(&path, &mut |t, k, _| {
        match t {
            11 => nodes.push(codec::read_key(k)?[0].text().to_owned()),
            18 => { retainers.insert(codec::read_key(k)?[1].text().to_owned()); }
            _ => {}
        }
        Ok(())
    })?;
    let retainers: Vec<_> = retainers.into_iter().collect();
    let any = |n: usize, i: usize, salt: u64| (spread(i as u64, salt) % n as u64) as usize;
    let named = |of: &[String], i: usize, salt: u64| {
        let (name, copy) = (&of[any(of.len(), i, salt)], any(copies, i, salt + 1));
        if copy == 0 { name.clone() } else { format!("{name}~{copy:03}") }
    };
    for (what, passes) in [("point", ["cold", "again", "again 2"]), ("range", ["cold", "again", "again 2"])] {
        evict(&*store)?;
        for pass in passes {
            // A new reader, whose own cache is empty.
            let pin = store.snap()?;
            let opened = pin.opened()?;
            let snap = opened.as_ref().unwrap_or(&pin);
            let before = fetched()?;
            let mut t = Times::default();
            let mut found = 0;
            for i in 0..N {
                if what == "point" {
                    let k = codec::text_key(&[&named(&nodes, i, 10)]);
                    let start = Instant::now();
                    snap.get(11, &k)?.context("no node")?;
                    t.add(&format!("{what} {pass}"), us(start));
                } else {
                    let name = named(&retainers, i, 20);
                    let start = Instant::now();
                    found += snap.held(&name)?;
                    t.add(&format!("{what} {pass}"), us(start));
                }
            }
            t.print(kind);
            println!("{}", json!({"engine": kind, "reads": format!("{what} {pass}"), "found": found, "from_disk": fetched()? - before, "memory": memory()?}));
        }
    }
    // A thousand events, and their net change, each on files that the system has forgotten.
    let mut packs = vec![];
    let mut events = Events::open_file(&dir.join("packed.bin"))?;
    for n in 0..FIRST + 1000 {
        let packed = events.next()?.context("too few")?.1;
        if n >= FIRST {
            packs.push(packed);
        }
    }
    let mut net = Changes::new();
    for packed in &packs {
        compose(&mut net, zset::unpacked(packed)?)?;
    }
    let (at_once, back) = (zset::pack(&net)?, zset::pack(&inverse(net))?);
    for pass in ["cold", "again"] {
        if pass == "cold" {
            evict(&*store)?;
        }
        let before = fetched()?;
        let mut t = Times::default();
        let start = Instant::now();
        for packed in &packs {
            let start = Instant::now();
            store.write(&mut |tx| apply(tx, packed))?;
            store.upkeep()?;
            t.add(&format!("event {pass}"), us(start));
        }
        let ms = us(start) / 1e3;
        t.print(kind);
        let (disk, held) = (fetched()? - before, memory()?);
        let undo = Instant::now();
        store.write(&mut |tx| apply(tx, &back))?;
        let undo = us(undo) / 1e3;
        store.upkeep()?;
        if pass == "cold" {
            evict(&*store)?;
        }
        let before = fetched()?;
        let start = Instant::now();
        store.write(&mut |tx| apply(tx, &at_once))?;
        let once = us(start) / 1e3;
        println!("{}", json!({"engine": kind, "events": pass, "one_by_one_ms": ms, "from_disk": disk, "undo_1000_ms": undo,
            "net_ms": once, "net_from_disk": fetched()? - before, "memory": held, "peak": peak()?}));
        store.upkeep()?;
        store.write(&mut |tx| apply(tx, &back))?;
        store.upkeep()?;
    }
    Ok(())
}
fn spread(i: u64, salt: u64) -> u64 {
    // SplitMix64.
    let mut z = (i + salt * 1_000_003).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
