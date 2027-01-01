//! Compares what rules say with what SQL does, which still decides.
use crate::{
    commits,
    heap::{Command, Outcome},
    rows::{Changes, Value},
    store::{Read, texts},
};
use anyhow::{Result, ensure};
use std::fmt::Debug;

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
type Plan = (Option<Command>, Outcome);
/// Each chooses its own revisions for what is new.
pub(crate) fn same_plan(rule: Result<Plan>, sql: Result<Plan>) -> Result<Plan> {
    let sql = sql?;
    let (rule, mut text) = (rule?, format!("{sql:?}"));
    if let (Some(one), Some(other)) = (&rule.0, &sql.0) {
        for (one, other) in one.nodes.iter().zip(&other.nodes) {
            text = text.replace(&other.revision, &one.revision);
        }
    }
    same("plan", Ok(format!("{rule:?}")), Ok(text))?;
    Ok(sql)
}
/// The same for the Flows that are new.
pub(crate) fn same_changes(
    what: &str,
    before: &impl Read,
    rule: Result<Changes>,
    sql: Result<Changes>,
) -> Result<Changes> {
    let flows = crate::turso::rows::collection("flows")?;
    let revision = flows.named("revision")?.id;
    let rule = rule.and_then(|mut rule| {
        let Ok(sql) = &sql else { return Ok(rule) };
        for ((of, key), (_, row)) in &mut rule.rows {
            let [Value::Text(flow)] = &key[..] else {
                continue;
            };
            if *of == flows.id
                && commits::revision(before, flow)?.is_none()
                && let Some(row) = row
                && let Some((_, Some(other))) = sql.rows.get(&(*of, texts([flow])))
            {
                row.insert(revision, other[&revision].clone());
            }
        }
        Ok(rule)
    });
    same(
        what,
        rule.map(|c| c.rows),
        sql.as_ref()
            .map(|c| c.rows.clone())
            .map_err(|e| anyhow::anyhow!("{e:#}")),
    )?;
    sql
}
