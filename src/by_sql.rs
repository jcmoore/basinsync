//! Compares what rules say with what SQL does, which still decides.
use crate::{
    rows::Changes,
    store::Draft,
    turso::{ID, Rows, rows},
};
use anyhow::{Result, ensure};
use std::{fmt::Debug, sync::Arc};
use turso_core::Connection;

/// Have what SQL found, if the rule found the same.
pub(crate) fn same<T: PartialEq + Debug>(what: &str, rule: Result<T>, sql: Result<T>) -> Result<T> {
    match (rule, sql) {
        (Ok(rule), Ok(sql)) => {
            ensure!(
                rule == sql,
                "{what}: the rule has {rule:?}, and SQL {sql:?}"
            );
            Ok(sql)
        }
        (Err(_), Err(sql)) => Err(sql),
        (rule, sql) => anyhow::bail!("{what}: the rule has {rule:?}, and SQL {sql:?}"),
    }
}
/// Have SQL change rows of `default.turso`, if the rule changes the same ones so.
pub(crate) fn same_change(
    what: &str,
    conn: &Arc<Connection>,
    rule: impl FnOnce(&mut Draft<Rows>) -> Result<()>,
    sql: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let base = Rows::of(conn.clone());
    let mut draft = Draft::over(&base);
    let rule = rule(&mut draft).map(|()| draft.finish().rows);
    let mut before = rows::all(ID, conn)?.rows;
    let sql = sql().and_then(|()| {
        let mut changes = Changes::default();
        for (at, (_, after)) in rows::all(ID, conn)?.rows {
            let before = before.remove(&at).and_then(|(_, before)| before);
            if before != after {
                changes.rows.insert(at, (before, after));
            }
        }
        let gone = std::mem::take(&mut before).into_iter();
        changes
            .rows
            .extend(gone.map(|(at, (_, before))| (at, (before, None))));
        Ok(changes.rows)
    });
    same(what, rule, sql).map(drop)
}
