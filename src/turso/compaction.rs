//! What compacting Flows changes in the Basin.
use super::cleanup::{execute, held, release, strings};
use super::*;
use crate::{
    compaction::{Command, Progress, Step, Task},
    heap,
};
use anyhow::Context;

/// Whether a table's Viewpoint, which is decimal, is at or before the second value.
const THROUGH: &str =
    "(length(viewpoint)<length(?2) OR (length(viewpoint)=length(?2) AND viewpoint<=?2))";

fn first<T>(found: Vec<T>) -> Option<T> {
    found.into_iter().next()
}
fn text(value: impl Into<String>) -> Value {
    Value::build_text(value.into())
}

/// The Viewpoint that a task asks for, and when it is due, or nothing while it waits for a
/// lock to go.
fn asked(conn: &Arc<Connection>, flow: &str) -> Result<Option<(Viewpoint, String)>> {
    let sql = "SELECT viewpoint,coalesce(prioritized,'') FROM compaction_tasks WHERE flow=?1";
    let found = Rows::of(conn.clone()).select(sql, [text(flow)], |row| {
        Ok((Viewpoint::parse(row.get(0)?)?, row.get(1)?))
    })?;
    Ok(first(found))
}
pub(crate) fn progress(conn: &Arc<Connection>, flow: &str) -> Result<Progress> {
    let sql = "SELECT viewpoint,finished FROM flow_compactions WHERE flow=?1";
    let found = Rows::of(conn.clone()).select(sql, [text(flow)], |row| {
        Ok((
            Viewpoint::parse(row.get(0)?)?,
            Viewpoint::parse(row.get(1)?)?,
        ))
    })?;
    let (viewpoint, finished) = first(found).unwrap_or_default();
    let requested = asked(conn, flow)?.map_or_else(|| viewpoint.clone(), |(asked, _)| asked);
    Ok(Progress {
        requested,
        viewpoint,
        finished,
        locked: branching::lowest(conn, flow)?,
    })
}
/// Have a task go on at once, now that a lock is gone, if no other holds it back. It may be
/// waiting for the lock, or have stopped at it so lately that it still is to look for late
/// uploads, which the next round does too.
pub(crate) fn wake(conn: &Arc<Connection>, flow: &str, at: &str) -> Result<()> {
    let progress = progress(conn, flow)?;
    if *progress.goal() <= progress.finished {
        return Ok(());
    }
    execute(
        conn,
        "UPDATE compaction_tasks SET prioritized=?2 WHERE flow=?1 AND (prioritized IS NULL OR prioritized>?2)",
        &[flow, at],
    )
}
/// Tasks that are due at `now`, oldest first, up to `limit` that are `wanted`.
pub(crate) fn due(
    conn: &Arc<Connection>,
    now: &str,
    limit: usize,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<Task>> {
    let mut due: Vec<(String, String)> = vec![];
    if limit == 0 {
        return Ok(vec![]);
    }
    let sql = "SELECT flow,prioritized FROM compaction_tasks WHERE prioritized<=?1 ORDER BY prioritized,flow";
    Rows::of(conn.clone()).each(sql, [text(now)], |row| {
        let flow: String = row.get(0)?;
        if wanted(&flow) {
            due.push((flow, row.get(1)?));
        }
        Ok(due.len() < limit)
    })?;
    let task = |(flow, prioritized): (String, String)| {
        Ok(Task {
            revision: flow_revision(conn, &flow)?.context("a compaction task of no Flow")?,
            progress: progress(conn, &flow)?,
            flow,
            prioritized,
        })
    };
    due.into_iter().map(task).collect()
}
/// Whether something at or before a Viewpoint is still to be swept or marked.
pub(crate) fn unsettled(conn: &Arc<Connection>, flow: &str, viewpoint: &Viewpoint) -> Result<bool> {
    let values = [flow, &viewpoint.decimal()];
    for table in ["sweeping_tasks", "marking_tasks"] {
        let sql = format!("SELECT viewpoint FROM {table} WHERE flow=?1 AND {THROUGH} LIMIT 1");
        if !strings(conn, &sql, &values)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}
/// Up to `limit` markers of a Flow's before `viewpoint`, oldest first.
pub(crate) fn markers(
    conn: &Arc<Connection>,
    flow: &str,
    viewpoint: &Viewpoint,
    limit: usize,
) -> Result<Vec<Viewpoint>> {
    let sql = format!(
        "SELECT downstream FROM marker_ranges WHERE flow=?1 AND downstream<?2 ORDER BY downstream LIMIT {limit}"
    );
    let found = strings(conn, &sql, &[flow, &viewpoint.lexidecimal()])?;
    let decoded = found.iter().map(|text| {
        let viewpoint = crate::lexidecimal::decode(text)?;
        Viewpoint::parse(&viewpoint.to_string())
    });
    decoded.collect()
}
/// Up to `limit` leases of a Flow's that are weaker than it, as nodes and retainers.
pub(crate) fn weaker(
    conn: &Arc<Connection>,
    flow: &str,
    limit: usize,
) -> Result<Vec<(String, String)>> {
    let strength = strength(conn, flow)?.context("a compaction of no Flow")?;
    let windows = heap::weaker_windows(flow, &strength);
    let sql = format!(
        "SELECT node,retainer FROM userspace_edges WHERE retainer>=?1 AND retainer<?2 ORDER BY retainer,node LIMIT {limit}"
    );
    let bounds = [text(windows.start), text(windows.end)];
    Rows::of(conn.clone()).select(&sql, bounds, |row| Ok((row.get(0)?, row.get(1)?)))
}

/// Whether a command has anything to do. Another may have come first.
pub(crate) fn applies(conn: &Arc<Connection>, command: &Command) -> Result<bool> {
    let flow = command.flow.as_str();
    let progress = progress(conn, flow)?;
    let asked = asked(conn, flow)?;
    let begun = progress.begun();
    Ok(match &command.step {
        Step::Ask { viewpoint, .. } => match asked {
            Some((asked, _)) => asked != *viewpoint,
            None => *viewpoint > progress.finished,
        },
        Step::Begin { viewpoint, .. } => {
            !begun
                && viewpoint == progress.goal()
                && *viewpoint > progress.viewpoint
                && !unsettled(conn, flow, viewpoint)?
        }
        Step::Leases => begun && !weaker(conn, flow, 1)?.is_empty(),
        Step::Markers { through } => {
            begun
                && *through < progress.viewpoint
                && !markers(conn, flow, &through.next(), 1)?.is_empty()
        }
        Step::Finish { .. } => {
            begun
                && markers(conn, flow, &progress.viewpoint, 1)?.is_empty()
                && weaker(conn, flow, 1)?.is_empty()
        }
        Step::Forget { prioritized } => {
            !begun
                && asked
                    .is_some_and(|(asked, due)| asked <= progress.finished && due == *prioritized)
        }
        Step::Wait { prioritized } => {
            let held =
                progress.requested > progress.finished && *progress.goal() <= progress.finished;
            !begun && held && asked.is_some_and(|(_, due)| due == *prioritized)
        }
    })
}

/// Apply a command that has something to do.
pub(crate) fn apply(conn: &Arc<Connection>, command: &Command) -> Result<()> {
    let Command {
        flow,
        step,
        at,
        edge_limit,
    } = command;
    let progress = progress(conn, flow)?;
    match step {
        Step::Ask { viewpoint, recheck } => {
            let latest = strings(conn, "SELECT viewpoint FROM flows WHERE id=?1", &[flow])?;
            let latest = first(latest).context("a compaction of no Flow")?;
            ensure!(
                !viewpoint.is_none() && *viewpoint <= Viewpoint::parse(&latest)?,
                "Flow {flow:?} has no Viewpoint {}",
                viewpoint.decimal()
            );
            let over = !progress.begun() && *viewpoint <= progress.finished;
            execute(
                conn,
                "INSERT INTO compaction_tasks(flow,viewpoint,prioritized) VALUES(?1,?2,?3) ON CONFLICT(flow) DO UPDATE SET viewpoint=excluded.viewpoint,prioritized=excluded.prioritized",
                &[flow, &viewpoint.decimal(), if over { recheck } else { at }],
            )
        }
        Step::Begin {
            viewpoint,
            strength,
        } => {
            execute(
                conn,
                "INSERT INTO flow_compactions(flow,viewpoint,finished) VALUES(?1,?2,'0') ON CONFLICT(flow) DO UPDATE SET viewpoint=excluded.viewpoint",
                &[flow, &viewpoint.decimal()],
            )?;
            if let Some(strength) = strength {
                let mut raise =
                    conn.prepare("UPDATE flows SET strength=?2 WHERE id=?1 AND strength<?2")?;
                let values = [text(flow.as_str()), Value::from_blob(strength.clone())];
                for (at, value) in values.into_iter().enumerate() {
                    raise.bind_at(NonZeroUsize::new(at + 1).unwrap(), value)?;
                }
                raise.run_ignore_rows()?;
            }
            Ok(())
        }
        Step::Leases => release(conn, &weaker(conn, flow, *edge_limit)?, at),
        Step::Markers { through } => {
            let mut budget = *edge_limit;
            for viewpoint in markers(conn, flow, &through.next(), budget)? {
                let owner = heap::marker_retainer(flow, &viewpoint);
                let edges = held(conn, &owner, budget)?;
                release(conn, &edges, at)?;
                // One without any takes something too.
                budget = budget.saturating_sub(edges.len().max(1));
                if held(conn, &owner, 1)?.is_empty() {
                    execute(
                        conn,
                        "DELETE FROM marker_ranges WHERE flow=?1 AND downstream=?2",
                        &[flow, &viewpoint.lexidecimal()],
                    )?;
                }
                if budget == 0 {
                    break;
                }
            }
            Ok(())
        }
        Step::Finish { recheck } => {
            execute(
                conn,
                "UPDATE flow_compactions SET finished=viewpoint WHERE flow=?1",
                &[flow],
            )?;
            // Otherwise another round can follow at once.
            if *progress.goal() <= progress.viewpoint {
                let sql = "UPDATE compaction_tasks SET prioritized=?2 WHERE flow=?1";
                execute(conn, sql, &[flow, recheck])?;
            }
            Ok(())
        }
        Step::Wait { .. } => {
            let sql = "UPDATE compaction_tasks SET prioritized=NULL WHERE flow=?1";
            execute(conn, sql, &[flow])
        }
        Step::Forget { .. } => execute(conn, "DELETE FROM compaction_tasks WHERE flow=?1", &[flow]),
    }
}
