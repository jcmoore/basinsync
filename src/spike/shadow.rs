//! In tests: what an event's neutral edits make of the rows before it is what replay made.
use super::{codec::{self, Edits, TABLES, Val}, kv::{self, Engine, Redb, Txn}, run::vals, zset::{self, Both, SetHash}};
use crate::{event, timeline::State, turso};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, io::Write, sync::Arc};
use turso_core::Connection;

type Conns = [Option<Arc<Connection>>; 3];
pub struct Shadow {
    engine: Redb,
    touched: BTreeMap<&'static str, [usize; 2]>,
    digest: Both,
}
fn conns(state: &State) -> Conns {
    [
        state.database.as_ref().map(|s| s.connection().clone()),
        state.kernel_database.as_ref().map(|s| s.connection().clone()),
        state.auth.spike_connection(),
    ]
}
fn each(conns: &Conns, f: &mut dyn FnMut(&'static codec::Table, Vec<Val>) -> Result<()>) -> Result<()> {
    for t in TABLES {
        let Some(conn) = &conns[t.db as usize] else { continue };
        let sql = format!("SELECT {} FROM {}", t.cols.join(","), t.name);
        turso::Rows::of(conn.clone()).each(&sql, [], |row| f(t, vals(row, t.cols.len())).map(|()| true))?;
    }
    Ok(())
}
/// The rows before an event, after its edits, or `None` for one with no Turso edits.
pub fn before(state: &State, bytes: &[u8]) -> Result<Option<Shadow>> {
    let event::Entry::Wal { edit, kernel, change, .. } = event::decode_entry(bytes)? else { return Ok(None) };
    let mut conns = conns(state);
    // One that led has its databases in its writers.
    let mut led = vec![];
    if state.milestone != 0u8.into() {
        for (n, writer) in [&state.writer, &state.kernel_writer].into_iter().enumerate() {
            if let (None, Some(writer)) = (&conns[n], writer) {
                led.push(turso::State::at(writer.snapshot()?)?);
                conns[n] = Some(led.last().unwrap().connection().clone());
            }
        }
    }
    let edits = [Some(edit), kernel, change.map(|c| c.1)];
    // What a history starts from is in its first event.
    let mut bases = vec![];
    for (n, edit) in edits.iter().enumerate() {
        if let (None, Some(edit)) = (&conns[n], edit) {
            let base = edit.logical.base.as_ref().context("no base")?;
            let name = [turso::ID, crate::kernel::ID, crate::auth::ID][n];
            bases.push(turso::State::named(name, &base.0)?);
            conns[n] = Some(bases.last().unwrap().connection().clone());
        }
    }
    let mut engine = Redb::over(kv::Plain(crate::scratch::file()?), true)?;
    engine.write(&mut |tx| {
        each(&conns, &mut |t, row| kv::apply(tx, t.id, &codec::row_key(t, &row), Some(&codec::value(t, &row))))
    })?;
    let mut all = Edits::new();
    for (n, edit) in edits.iter().enumerate() {
        for frame in edit.iter().flat_map(|e| &e.logical.frames) {
            // Each frame is a transaction, and a later one wins.
            let mut one = Edits::new();
            codec::extract(n as u8, &frame.0, &mut one)?;
            all.extend(one);
        }
    }
    if std::env::var("SPIKE_BREAK").is_ok() {
        // To see that the check can fail.
        all.retain(|_, v| v.is_some());
    }
    let mut touched = BTreeMap::<_, [usize; 2]>::new();
    for ((id, _), v) in &all {
        let t = codec::table(*id);
        let name = [["default", "kernel", "auth"][t.db as usize], t.name].join(".").leak();
        touched.entry(&*name).or_default()[v.is_none() as usize] += 1;
    }
    // The event as a Z-set, in both forms, takes the digests from the rows before to those after,
    // and its negative takes the rows back.
    let was: Both = zset::from_rows(&engine)?;
    let mut old = engine.db_snapshot()?;
    let made = zset::changes(&all, |t, k| Txn::get(&mut old, t, k))?;
    drop(old);
    let z = zset::zset(&made);
    ensure!(zset::read_full(&zset::full(&made))? == z, "the full form differs");
    let packed = zset::unpacked(&zset::pack(&made)?)?;
    ensure!(packed == made, "the packed form differs");
    let mut digest = was.clone();
    digest.all(&z);
    kv::replay(&mut engine, &codec::encode(&all))?;
    let undo = packed.iter().map(|(k, (old, _))| (k.clone(), old.clone())).collect();
    kv::replay(&mut engine, &codec::encode(&undo))?;
    ensure!(zset::from_rows::<Both>(&engine)? == was, "not undone");
    kv::replay(&mut engine, &codec::encode(&all))?;
    touched.entry("unchanged edits").or_default()[0] = all.len() - made.len();
    Ok(Some(Shadow { engine, touched, digest }))
}
impl Shadow {
    pub fn check(self, state: &State) -> Result<()> {
        let mut count = BTreeMap::<u8, usize>::new();
        self.engine.read(&mut |tx: &mut dyn Txn| {
            each(&conns(state), &mut |t, row| {
                let k = codec::row_key(t, &row);
                let has = tx.get(t.id, &k)?;
                ensure!(has.as_deref() == Some(&codec::value(t, &row)[..]), "{} differs: {row:?}, not {has:?}", t.name);
                for (index, cols) in t.idx {
                    let k = codec::key(cols.iter().map(|c| &row[*c]));
                    ensure!(tx.get(*index, &k)?.is_some(), "{} lacks an index entry", t.name);
                }
                *count.entry(t.id).or_default() += 1;
                Ok(())
            })?;
            for t in TABLES {
                for id in std::iter::once(t.id).chain(t.idx.iter().map(|i| i.0)) {
                    let mut n = 0;
                    tx.scan(id, &[], &[0xff], &mut |_, _| { n += 1; Ok(true) })?;
                    let rows = count.get(&t.id).copied().unwrap_or(0);
                    ensure!(n == rows, "{} has {rows} rows, and {n} in {id}", t.name);
                }
            }
            Ok(())
        })?;
        // These rows were just found to be the ones that Turso has.
        ensure!(zset::from_rows::<Both>(&self.engine)? == self.digest, "the digest differs");
        if let Ok(path) = std::env::var("SPIKE_SHADOW") {
            let mut line = serde_json::to_vec(&self.touched)?;
            line.push(b'\n');
            std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(&line)?;
        }
        Ok(())
    }
}
