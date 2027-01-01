//! Tests of what the rules do to the Basin's rows together, and replays of their specs.
use crate::{
    collections::{self, Rows},
    commits,
    lexidecimal::Viewpoint,
    rows::Value,
    store::{Draft, Read, Record, Scan},
};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

mod cleanup;
mod compaction;
pub(crate) mod deep;
mod heap;
mod mbt;

/// Rows that a test has rules change, without events.
pub(crate) struct Table(Mutex<Rows>);
impl Table {
    /// Those that the first events add, whatever else they do.
    pub(crate) fn new() -> Result<Self> {
        let mut rows = Rows::default();
        for group in collections::groups(true) {
            let changes = collections::genesis(group)?;
            let edits = collections::edits(&rows, &1u8.into(), &changes)?;
            rows = rows.with(Arc::new(edits));
        }
        Ok(Self::of(rows))
    }
    pub(crate) fn of(rows: Rows) -> Self {
        Self(Mutex::new(rows))
    }
    /// Those that it has now.
    pub(crate) fn rows(&self) -> Rows {
        self.0.lock().unwrap().clone()
    }
    /// Make what a rule changes, or if it fails nothing.
    pub(crate) fn decide(&self, rule: impl FnOnce(&mut Draft<Rows>) -> Result<()>) -> Result<()> {
        let rows = self.rows();
        let mut draft = Draft::over(&rows);
        rule(&mut draft)?;
        let edits = collections::edits(&rows, &1u8.into(), &draft.finish())?;
        *self.0.lock().unwrap() = rows.with(Arc::new(edits));
        Ok(())
    }
    /// Change every row of a collection.
    pub(crate) fn each(&self, of: &str, change: impl Fn(&mut Record) -> Result<()>) -> Result<()> {
        self.decide(|draft| {
            for mut record in all(draft, of)? {
                change(&mut record)?;
                draft.put(record)?;
            }
            Ok(())
        })
    }
}
impl Read for Table {
    fn get(&self, of: &str, key: &[Value]) -> Result<Option<Record>> {
        self.rows().get(of, key)
    }
    fn first(&self, scan: &Scan, limit: usize) -> Result<Vec<Record>> {
        self.rows().first(scan, limit)
    }
}
/// Every row of a collection, in order.
pub(crate) fn all(rows: &impl Read, of: &str) -> Result<Vec<Record>> {
    let it = collections::collection(of)?;
    let key = it.key.iter().map(|id| Ok(it.field(*id)?.name.as_str()));
    let key = key.collect::<Result<Vec<_>>>()?.join(" ");
    rows.first(&Scan::of(of, &key)?, usize::MAX)
}
impl Rows {
    pub(crate) fn latest(&self, flow: &str) -> Result<Option<Viewpoint>> {
        commits::latest(self, flow)
    }
    pub(crate) fn flow_revision(&self, flow: &str) -> Result<Option<uuid::Uuid>> {
        commits::revision(self, flow)
    }
    pub(crate) fn floor(&self, flow: &str) -> Result<Option<Vec<u8>>> {
        crate::erasure::floor(self, flow)
    }
    pub(crate) fn location(
        &self,
        flow: &str,
        viewpoint: &Viewpoint,
    ) -> Result<Option<commits::Location>> {
        commits::location(self, flow, viewpoint)
    }
}
