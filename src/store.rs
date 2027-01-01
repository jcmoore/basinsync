//! How rules read rows and change them, whatever engine has them.
//!
//! A rule reads one version through `Read`, and makes its changes in a `Draft` of the next. It does no I/O
//! of its own, and what it decides is what the event has.
use crate::rows::{Changes, Collection, Key, Row, Value};
use anyhow::{Context, Result, ensure};

/// One version of the rows.
pub trait Read {
    fn get(&self, of: &str, key: &[Value]) -> Result<Option<Record>>;
    /// The first rows of a scan, in its order.
    fn first(&self, scan: &Scan, limit: usize) -> Result<Vec<Record>>;
}

/// The values of a key or an index whose fields are all text.
pub fn texts<const N: usize>(values: [&str; N]) -> Key {
    values.map(|value| Value::Text(value.into())).into()
}

/// A row and its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub of: &'static Collection,
    pub key: Key,
    pub row: Row,
}
impl Record {
    fn value(&self, id: u32) -> Result<&Value> {
        if let Some(at) = self.of.key.iter().position(|key| *key == id) {
            return self.key.get(at).context("a short key");
        }
        let default = &self.of.field(id)?.default;
        Ok(self.row.get(&id).unwrap_or(default))
    }
    pub fn text(&self, field: &str) -> Result<&str> {
        match self.value(self.of.named(field)?.id)? {
            Value::Text(text) => Ok(text),
            other => anyhow::bail!("{}.{field} is {other:?}", self.of.name),
        }
    }
    pub fn int(&self, field: &str) -> Result<i64> {
        match self.value(self.of.named(field)?.id)? {
            Value::Int(n) => Ok(*n),
            other => anyhow::bail!("{}.{field} is {other:?}", self.of.name),
        }
    }
    pub fn set(&mut self, field: &str, text: &str) -> Result<()> {
        let field = self.of.named(field)?;
        ensure!(
            field.kind == "text" && !self.of.key.contains(&field.id),
            "{}.{} can't be set to a text",
            self.of.name,
            field.name
        );
        let value = Value::Text(text.into());
        // A row leaves out what is its default.
        if value == field.default {
            self.row.remove(&field.id);
        } else {
            self.row.insert(field.id, value);
        }
        Ok(())
    }
    fn is_in(&self, scan: &Scan) -> Result<bool> {
        let (with, rest) = scan.by.split_at(scan.with.len());
        for (id, value) in with.iter().zip(&scan.with) {
            if self.value(*id)? != value {
                return Ok(false);
            }
        }
        for (id, value) in rest.iter().zip(&scan.after) {
            match self.value(*id)?.cmp(value) {
                std::cmp::Ordering::Equal => {}
                other => return Ok(other.is_gt()),
            }
        }
        // It begins with all that the scan is to be after.
        Ok(scan.after.is_empty())
    }
    fn place(&self, scan: &Scan) -> Result<Vec<Value>> {
        scan.by.iter().map(|id| self.value(*id).cloned()).collect()
    }
}

/// Rows in the order of their key, or of an index and then their key.
#[derive(Clone, Debug)]
pub struct Scan {
    pub of: &'static Collection,
    /// The fields that it is ordered by.
    pub by: Vec<u32>,
    /// What the first of those are in every row of it.
    pub with: Vec<Value>,
    /// It begins after all rows whose next fields are these.
    pub after: Vec<Value>,
}
impl Scan {
    /// Of a collection, by the fields of its key or of an index that it has.
    pub fn of(name: &str, by: &str) -> Result<Self> {
        let of = crate::turso::rows::collection(name)?;
        let fields = by.split(' ').map(|name| Ok(of.named(name)?.id));
        let mut by: Vec<_> = fields.collect::<Result<_>>()?;
        ensure!(
            by == of.key || of.indexes.iter().any(|index| index.fields == by),
            "{name} has no such index"
        );
        let more = of.key.iter().filter(|id| !by.contains(id)).copied();
        by.extend(more.collect::<Vec<_>>());
        let (with, after) = (vec![], vec![]);
        Ok(Self {
            of,
            by,
            with,
            after,
        })
    }
    pub fn with(self, with: Vec<Value>) -> Self {
        Self { with, ..self }
    }
    pub fn after(self, after: Vec<Value>) -> Self {
        Self { after, ..self }
    }
}

/// A version, and changes to it that nobody else sees yet.
pub struct Draft<'a, R> {
    base: &'a R,
    changes: Changes,
}
impl<'a, R: Read> Draft<'a, R> {
    pub fn over(base: &'a R) -> Self {
        Self {
            base,
            changes: Changes::default(),
        }
    }
    pub fn put(&mut self, record: Record) -> Result<()> {
        self.change(record.of, record.key, Some(record.row))
    }
    pub fn delete(&mut self, record: &Record) -> Result<()> {
        self.change(record.of, record.key.clone(), None)
    }
    fn change(&mut self, of: &Collection, key: Key, after: Option<Row>) -> Result<()> {
        let at = (of.id, key);
        let before = match self.changes.rows.remove(&at) {
            Some((before, _)) => before,
            None => self.base.get(&of.name, &at.1)?.map(|found| found.row),
        };
        if before != after {
            self.changes.rows.insert(at, (before, after));
        }
        Ok(())
    }
    /// All of its changes, net.
    pub fn finish(self) -> Changes {
        self.changes
    }
}
impl<R: Read> Read for Draft<'_, R> {
    fn get(&self, of: &str, key: &[Value]) -> Result<Option<Record>> {
        let of = crate::turso::rows::collection(of)?;
        let key = key.to_vec();
        let at = (of.id, key);
        match self.changes.rows.get(&at) {
            Some((_, after)) => Ok(after.clone().map(|row| Record { of, key: at.1, row })),
            None => self.base.get(&of.name, &at.1),
        }
    }
    fn first(&self, scan: &Scan, limit: usize) -> Result<Vec<Record>> {
        let of = scan.of;
        // Those with one beginning of their key are together.
        let with = match scan.by == of.key {
            true => scan.with.as_slice(),
            false => &[],
        };
        let changed = (self.changes.rows.range((of.id, with.to_vec())..))
            .take_while(|((id, key), _)| *id == of.id && key.starts_with(with));
        let (mut gone, mut new) = (0, vec![]);
        for ((_, key), (before, after)) in changed {
            let record = |row: &Row| Record {
                of,
                key: key.clone(),
                row: row.clone(),
            };
            if let Some(before) = before {
                gone += usize::from(record(before).is_in(scan)?);
            }
            if let Some(after) = after.as_ref().map(record)
                && after.is_in(scan)?
            {
                new.push((after.place(scan)?, after));
            }
        }
        // As many more as may be gone.
        for record in self.base.first(scan, limit.saturating_add(gone))? {
            let at = (of.id, record.key);
            if !self.changes.rows.contains_key(&at) {
                let record = Record {
                    key: at.1,
                    ..record
                };
                new.push((record.place(scan)?, record));
            }
        }
        new.sort_by(|a, b| a.0.cmp(&b.0));
        new.truncate(limit);
        Ok(new.into_iter().map(|(_, record)| record).collect())
    }
}
