//! What the rules are compared with, until it goes.
use super::{
    compaction::{Progress, Step},
    orders::{Planned, milestone},
    *,
};
use crate::{
    analogue::{End, Order},
    checksum::{self, Run},
    deltaflow::positive,
    epilogue::Checkpoint,
    rows::Changes,
};
use std::sync::Arc;
use turso_core::Connection;

fn same<T: PartialEq + std::fmt::Debug>(
    what: &str,
    ported: Result<T>,
    found: Result<T>,
) -> Result<()> {
    let (ported, found) = (ported?, found?);
    ensure!(
        ported == found,
        "{what}: the rule has {ported:?}, and SQL {found:?}"
    );
    Ok(())
}
/// Compare all that is read of one version.
pub(crate) fn same_reads(conn: &Arc<Connection>) -> Result<()> {
    let rows = &turso::Rows::of(conn.clone());
    same("next", super::next(rows), next(conn))?;
    same("activity", super::activity(rows), activity(conn))?;
    same("covered", super::covered(rows), covered(conn))?;
    same("progress", compaction::progress(rows), progress(conn))?;
    let all = rows.first(&Scan::of("kernel_commits", "viewpoint")?, usize::MAX)?;
    let all = all.iter().map(roots::Index::of).collect();
    same("committed", all, committed(conn))?;
    same("unfinished", orders::unfinished(rows), unfinished(conn))?;
    same("start", orders::start(rows, None), start(conn, None))?;
    let all = select(conn, "ORDER BY lowest")?;
    let ends = all
        .iter()
        .flat_map(|one| [one.order.lowest.clone(), one.order.highest.clone()]);
    for event in ends
        .chain([0u8.into()])
        .collect::<std::collections::BTreeSet<_>>()
    {
        for event in [
            (event > 0u8.into()).then(|| &event - 1u8),
            Some(event.clone()),
        ]
        .into_iter()
        .flatten()
        {
            same("after", orders::after(rows, &event), after(conn, &event))?;
        }
    }
    let next = next(conn)?;
    for viewpoint in before(conn, &next, usize::MAX)?.into_iter().chain([next]) {
        same(
            "get",
            roots::Index::get(rows, &viewpoint),
            get(conn, &viewpoint),
        )?;
        same(
            "unmarked",
            compaction::unmarked(rows, &viewpoint),
            unmarked(conn, &viewpoint),
        )?;
        for limit in [1, usize::MAX] {
            same(
                "before",
                compaction::before(rows, &viewpoint, limit),
                before(conn, &viewpoint, limit),
            )?;
        }
    }
    Ok(())
}
/// But for when they were made, by each one's own clock.
fn undated(changes: &Changes) -> Result<crate::rows::Changes> {
    let mut changes = changes.clone();
    for (name, field) in [
        ("kernelspace_nodes", "reserved"),
        ("kernel_marking_tasks", "prioritized"),
    ] {
        let of = turso::rows::collection(name)?;
        let field = of.named(field)?.id;
        for ((id, _), (before, after)) in &mut changes.rows {
            if *id == of.id {
                for row in [before, after].into_iter().flatten() {
                    row.remove(&field);
                }
            }
        }
    }
    Ok(changes)
}
pub(crate) fn same_changes(ported: &Result<Changes>, found: &Result<Changes>) -> Result<()> {
    match (ported, found) {
        (Ok(ported), Ok(found)) => {
            let (ported, mut found) = (undated(ported)?.rows, undated(found)?.rows);
            // The first event also has the rows that a new database begins with.
            found.retain(|at, (before, _)| {
                ported.contains_key(at) || before.is_some() || at.1 != [Value::Int(1)]
            });
            same("change", Ok(ported), Ok(found))
        }
        (Err(_), Err(_)) => Ok(()),
        _ => {
            anyhow::bail!("the rule has {ported:?}, and SQL {found:?}")
        }
    }
}
/// What the event does to the Basin's own rows, by SQL.
pub(crate) fn make(
    conn: &Arc<Connection>,
    operation: &Operation,
    durable: &BigUint,
    viewpoint: &Viewpoint,
) -> Result<()> {
    let upstream = durable + 1u8;
    match operation {
        Operation::Promote(change) => {
            turso::rows::decide(ID, conn, |draft| promotion::decide(draft, change))
        }
        Operation::Compact(step) => apply(conn, step, &upstream),
        Operation::Reserve(graph) => {
            ensure!(
                graph.milestone.parse::<BigUint>()? <= *durable,
                "backup prefix is not durable"
            );
            reserve(conn, graph, viewpoint)
        }
        Operation::Orders(change) => apply_orders(conn, change, &upstream),
        Operation::Commit { command, etags } => {
            ensure!(
                command.graph.milestone.parse::<BigUint>()? < upstream,
                "invalid backup prefix"
            );
            commit(conn, command, etags, &upstream)
        }
    }
}

fn text(conn: &std::sync::Arc<Connection>, sql: &str) -> Result<String> {
    let mut result = None;
    turso::rows(conn, sql, |row| {
        ensure!(result.is_none(), "expected scalar");
        result = Some(row.get::<String>(0)?);
        Ok(())
    })?;
    result.context("missing kernel state")
}
fn next(conn: &std::sync::Arc<Connection>) -> Result<Viewpoint> {
    Viewpoint::parse(&text(
        conn,
        "SELECT next_viewpoint FROM kernel_state WHERE id=1",
    )?)
}
fn activity(conn: &std::sync::Arc<Connection>) -> Result<BigUint> {
    Ok(text(conn, "SELECT activity FROM kernel_state WHERE id=1")?.parse()?)
}
fn q(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}
/// What the latest backup covers.
fn covered(conn: &std::sync::Arc<Connection>) -> Result<Option<BigUint>> {
    let mut covered = None;
    turso::rows(
        conn,
        "SELECT covered FROM kernel_commits ORDER BY viewpoint DESC LIMIT 1",
        |row| {
            covered = Some(
                crate::lexidecimal::decode(&row.get::<String>(0)?)?
                    .to_biguint()
                    .context("negative backup prefix")?,
            );
            Ok(())
        },
    )?;
    Ok(covered)
}
fn advancing(conn: &std::sync::Arc<Connection>, graph: &Graph) -> Result<()> {
    if let Some(previous) = covered(conn)? {
        ensure!(
            graph.milestone.parse::<BigUint>()? > previous,
            "backup prefix must advance"
        );
    }
    Ok(())
}
fn reserve(conn: &std::sync::Arc<Connection>, graph: &Graph, viewpoint: &Viewpoint) -> Result<()> {
    graph.validate()?;
    advancing(conn, graph)?;
    for node in graph.databases.values() {
        let mut existing = None;
        turso::rows(
            conn,
            &format!(
                "SELECT content_length,revision,sha384 FROM kernelspace_nodes WHERE id={}",
                q(&node.id)
            ),
            |r| {
                existing = Some((r.get::<i64>(0)?, r.get::<String>(1)?, r.get::<String>(2)?));
                Ok(())
            },
        )?;
        if let Some(row) = existing {
            ensure!(
                row == (
                    i64::try_from(node.length)?,
                    node.revision.to_string(),
                    node.sha384.clone()
                ),
                "conflicting kernel reservation"
            );
        } else {
            conn.execute(format!("INSERT INTO kernelspace_nodes(id,content_length,revision,sha384) VALUES({},{},{},{})",q(&node.id),node.length,q(&node.revision.to_string()),q(&node.sha384)))?;
        }
        conn.execute(format!(
            "INSERT OR IGNORE INTO kernelspace_edges VALUES({},{})",
            q(&node.id),
            q(&retainer("a", viewpoint))
        ))?;
    }
    Ok(())
}
fn commit(
    conn: &std::sync::Arc<Connection>,
    command: &Commit,
    etags: &BTreeMap<String, String>,
    upstream: &BigUint,
) -> Result<()> {
    let viewpoint = Viewpoint::parse(&command.viewpoint)?;
    ensure!(next(conn)? == viewpoint, "Kernel Viewpoint mismatch");
    command.graph.validate()?;
    advancing(conn, &command.graph)?;
    settled(conn, &command.graph.milestone.parse()?)?;
    for node in command.graph.databases.values() {
        let mut matched = false;
        turso::rows(
            conn,
            &format!(
                "SELECT content_length,revision,sha384 FROM kernelspace_nodes WHERE id={} AND EXISTS(SELECT 1 FROM kernelspace_edges WHERE node={} AND retainer={})",
                q(&node.id),
                q(&node.id),
                q(&retainer("a", &viewpoint))
            ),
            |r| {
                matched = r.get::<i64>(0)? == i64::try_from(node.length)?
                    && r.get::<String>(1)? == node.revision
                    && r.get::<String>(2)? == node.sha384;
                Ok(())
            },
        )?;
        ensure!(matched, "missing or changed kernel reservation");
        let etag = etags
            .get(&node.id)
            .filter(|s| !s.is_empty())
            .context("unverified kernel edge")?;
        conn.execute(format!(
            "UPDATE kernelspace_nodes SET etag={} WHERE id={}",
            q(etag),
            q(&node.id)
        ))?;
        conn.execute(format!(
            "INSERT INTO kernelspace_edges VALUES({},{})",
            q(&node.id),
            q(&retainer("m", &viewpoint))
        ))?;
    }
    conn.execute(format!(
        "DELETE FROM kernelspace_edges WHERE retainer={}",
        q(&retainer("a", &viewpoint))
    ))?;
    let index = roots::Index::from_command(command, upstream)?;
    conn.execute(format!(
        "INSERT INTO kernel_commits(viewpoint,upstream,covered,sha384) VALUES({},{},{},{})",
        q(&viewpoint.lexidecimal()),
        q(&crate::promotion::upstream_key(upstream)),
        q(&crate::promotion::upstream_key(&index.covered)),
        q(&index.sha384)
    ))?;
    conn.execute(format!(
        "INSERT INTO marking_tasks(flow,viewpoint,upstream) VALUES({},{},{})",
        q("basin"),
        q(&viewpoint.lexidecimal()),
        q(&crate::promotion::upstream_key(upstream))
    ))?;
    conn.execute(format!(
        "UPDATE kernel_state SET next_viewpoint={} WHERE id=1",
        q(&viewpoint.next().decimal())
    ))?;
    Ok(())
}
fn committed(conn: &Arc<Connection>) -> Result<Vec<roots::Index>> {
    let mut result = vec![];
    turso::rows(
        conn,
        "SELECT viewpoint,upstream,covered,sha384 FROM kernel_commits ORDER BY viewpoint",
        |row| {
            result.push(from_row(row)?);
            Ok(())
        },
    )?;
    Ok(result)
}

fn select(conn: &Arc<Connection>, which: &str) -> Result<Vec<Planned>> {
    let sql = format!(
        "SELECT lowest,highest,coordinate,bulkmanifest_start,base_crc32c,crc32c,etag FROM bulk_orders {which}"
    );
    turso::Rows::of(conn.clone()).select(&sql, [], |row| {
        Ok(Planned {
            order: Order {
                lowest: milestone(row.get(0)?)?,
                highest: milestone(row.get(1)?)?,
            },
            coordinate: row.get::<&str>(2)?.parse()?,
            length: row.get::<i64>(3)?.try_into()?,
            run: Run {
                before: checksum::parse(row.get(4)?)?,
                after: checksum::parse(row.get(5)?)?,
            },
            etag: row.get(6)?,
        })
    })
}
/// Those that have any event after this one, in order.
fn after(conn: &Arc<Connection>, event: &BigUint) -> Result<Vec<Planned>> {
    let next = positive(&(event + 1u8));
    select(conn, &format!("WHERE highest>{} ORDER BY lowest", q(&next)))
}
/// Those whose objects are not known to be there.
fn unfinished(conn: &Arc<Connection>) -> Result<Vec<Planned>> {
    select(conn, "WHERE etag='' ORDER BY lowest")
}
/// Where the last one ends.
fn end(conn: &Arc<Connection>) -> Result<End> {
    let last = select(conn, "ORDER BY lowest DESC LIMIT 1")?;
    Ok(last.first().map(Planned::end).unwrap_or_default())
}
/// Where the next one starts, if this is the latest backup.
fn start(conn: &Arc<Connection>, latest: Option<&Checkpoint>) -> Result<End> {
    let last = end(conn)?;
    let backup = latest.filter(|latest| latest.milestone > last.milestone);
    Ok(backup.map_or(last, |backup| End {
        milestone: backup.milestone.clone(),
        coordinate: backup.coordinate.clone(),
        crc32c: backup.crc32c,
    }))
}

/// Index one where the last ends, or after what the latest backup covers.
fn insert(conn: &Arc<Connection>, planned: &Planned) -> Result<()> {
    let last = end(conn)?;
    let start = planned.start();
    ensure!(
        start == last
            || start.milestone > last.milestone && Some(start.milestone) == covered(conn)?,
        "a BulkOrder of the Basin does not follow the last"
    );
    ensure!(
        planned.order.highest > planned.order.lowest && planned.etag.is_empty(),
        "invalid BulkOrder of the Basin"
    );
    conn.execute(format!(
        "INSERT INTO bulk_orders(lowest,highest,coordinate,bulkmanifest_start,base_crc32c,crc32c) VALUES({},{},'{}',{},'{}','{}')",
        q(&positive(&planned.order.lowest)),
        q(&positive(&planned.order.highest)),
        planned.coordinate,
        planned.length,
        checksum::format(planned.run.before),
        checksum::format(planned.run.after),
    ))?;
    Ok(())
}
fn apply_orders(
    conn: &Arc<Connection>,
    change: &crate::archive::Change,
    upstream: &BigUint,
) -> Result<()> {
    use crate::archive::Change;
    match change {
        Change::Plan { basin, .. } => {
            for planned in basin {
                ensure!(
                    planned.order.highest <= *upstream,
                    "a BulkOrder of what is not published"
                );
                insert(conn, planned)?;
            }
        }
        Change::Complete { basin, .. } => {
            for (lowest, etag) in basin {
                ensure!(!etag.is_empty(), "a BulkOrder without an ETag");
                let mut query = conn.prepare(format!(
                    "UPDATE bulk_orders SET etag={} WHERE lowest={}",
                    q(etag),
                    q(&positive(lowest))
                ))?;
                query.run_ignore_rows()?;
                ensure!(query.n_change() == 1, "no BulkOrder to complete");
            }
        }
    }
    Ok(())
}
/// Whether a backup may cover `milestone`: all are there, and none goes past it.
fn settled(conn: &Arc<Connection>, milestone: &BigUint) -> Result<()> {
    ensure!(
        unfinished(conn)?.is_empty() && end(conn)?.milestone <= *milestone,
        "a backup before its BulkOrders"
    );
    Ok(())
}
/// Forget those that a round deletes.
fn forget(conn: &Arc<Connection>, through: &BigUint) -> Result<()> {
    conn.execute(format!(
        "DELETE FROM bulk_orders WHERE lowest<={}",
        q(&positive(through))
    ))?;
    Ok(())
}

fn progress(conn: &Arc<Connection>) -> Result<Progress> {
    let mut found = None;
    turso::rows(
        conn,
        "SELECT requested,through,finished,viewpoint,recheck FROM kernel_compactions WHERE id=1",
        |row| {
            found = Some(Progress {
                requested: row.get::<String>(0)?.parse()?,
                through: row.get::<String>(1)?.parse()?,
                finished: row.get::<String>(2)?.parse()?,
                viewpoint: Viewpoint::parse(&row.get::<String>(3)?)?,
                recheck: row.get(4)?,
            });
            Ok(())
        },
    )?;
    found.context("missing kernel compaction")
}
fn apply(conn: &Arc<Connection>, step: &Step, upstream: &BigUint) -> Result<()> {
    let now = progress(conn)?;
    let set = |changes: String| -> Result<()> {
        conn.execute(format!(
            "UPDATE kernel_compactions SET {changes} WHERE id=1"
        ))?;
        Ok(())
    };
    match step {
        Step::Ask { milestone } => {
            ensure!(
                milestone < upstream,
                "a request to compact what is not published"
            );
            if *milestone > now.requested {
                set(format!("requested='{milestone}'"))?;
            }
        }
        Step::Begin { through, viewpoint } => {
            let backup = get(conn, viewpoint)?.context("no such backup")?;
            ensure!(
                !now.begun()
                    && now.requested > now.through
                    && *through >= now.requested
                    && backup.covered == *through
                    && !unmarked(conn, viewpoint)?,
                "a round that cannot begin"
            );
            set(format!(
                "through='{through}',viewpoint='{}'",
                viewpoint.decimal()
            ))?;
            forget(conn, through)?;
        }
        Step::Release { through } => {
            ensure!(
                now.begun() && *through < now.viewpoint,
                "a backup that is still needed"
            );
            for backup in before(conn, &through.next(), usize::MAX)? {
                conn.execute(format!(
                    "DELETE FROM kernelspace_edges WHERE retainer={}",
                    q(&retainer("m", &backup))
                ))?;
                conn.execute(format!(
                    "DELETE FROM kernel_commits WHERE viewpoint={}",
                    q(&backup.lexidecimal())
                ))?;
            }
        }
        Step::Forget { nodes } => {
            turso::rows::decide(ID, conn, |draft| KERNELSPACE.forget(draft, nodes))?;
        }
        Step::Finish { recheck } => {
            ensure!(now.begun(), "no round to finish");
            set(format!("finished=through,recheck={}", q(recheck)))?;
        }
        Step::Rechecked => set("recheck=''".into())?,
    }
    Ok(())
}

/// Whether a marking task is left for this backup or one before it.
fn unmarked(conn: &Arc<Connection>, viewpoint: &Viewpoint) -> Result<bool> {
    let mut found = false;
    turso::rows(
        conn,
        &format!(
            "SELECT 1 FROM marking_tasks WHERE viewpoint<={} LIMIT 1",
            q(&viewpoint.lexidecimal())
        ),
        |_| {
            found = true;
            Ok(())
        },
    )?;
    Ok(found)
}
/// The oldest of the backups before this one.
fn before(conn: &Arc<Connection>, viewpoint: &Viewpoint, limit: usize) -> Result<Vec<Viewpoint>> {
    let mut found = vec![];
    turso::rows(
        conn,
        &format!(
            "SELECT viewpoint,upstream,covered,sha384 FROM kernel_commits WHERE viewpoint<{} ORDER BY viewpoint LIMIT {}",
            q(&viewpoint.lexidecimal()),
            i64::try_from(limit).unwrap_or(i64::MAX)
        ),
        |row| {
            found.push(from_row(row)?.viewpoint);
            Ok(())
        },
    )?;
    Ok(found)
}
fn from_row(row: &turso_core::Row) -> Result<roots::Index> {
    let integer = |n| -> Result<BigUint> {
        crate::lexidecimal::decode(&row.get::<String>(n)?)?
            .to_biguint()
            .context("negative kernel index")
    };
    let result = roots::Index {
        viewpoint: Viewpoint::parse(&integer(0)?.to_string())?,
        upstream: integer(1)?,
        covered: integer(2)?,
        sha384: row.get::<String>(3)?,
    };
    result.validate()?;
    Ok(result)
}
fn get(conn: &Arc<Connection>, viewpoint: &Viewpoint) -> Result<Option<roots::Index>> {
    let mut result = None;
    turso::rows(
        conn,
        &format!(
            "SELECT viewpoint,upstream,covered,sha384 FROM kernel_commits WHERE viewpoint={}",
            q(&viewpoint.lexidecimal())
        ),
        |row| {
            result = Some(from_row(row)?);
            Ok(())
        },
    )?;
    Ok(result)
}
