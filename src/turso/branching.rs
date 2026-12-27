//! What the Basin keeps of branches: where each came from, and the locks on their sources.
use super::cleanup::{execute, strings};
use super::*;
use crate::{
    branching::{Command, Lock, Origin, Page, Refusal},
    lexidecimal::{decode, encode},
};
use anyhow::Context;
use num_bigint::BigUint;

#[cfg(test)]
mod tests;

fn text(value: impl Into<String>) -> Value {
    Value::build_text(value.into())
}
fn milestone(text: &str) -> Result<BigUint> {
    decode(text)?.to_biguint().context("negative Milestone")
}

/// Where a Flow came from, if it is a branch.
pub(crate) fn origin(conn: &Arc<Connection>, flow: &str) -> Result<Option<Origin>> {
    let sql = "SELECT source,source_viewpoint,source_milestone FROM flows WHERE id=?1 AND source IS NOT NULL";
    let found = Rows::of(conn.clone()).select(sql, [text(flow)], |row| {
        Ok(Origin {
            source: row.get(0)?,
            viewpoint: Viewpoint::from_lexidecimal(row.get(1)?)?,
            milestone: milestone(row.get(2)?)?,
            locked: false,
        })
    })?;
    let Some(origin) = found.into_iter().next() else {
        return Ok(None);
    };
    let locked = lock(conn, flow)?.is_some();
    Ok(Some(Origin { locked, ..origin }))
}
/// The source that a branch has a lock on, and the Viewpoint it is at.
fn lock(conn: &Arc<Connection>, destination: &str) -> Result<Option<(String, Viewpoint)>> {
    let sql = "SELECT source,viewpoint FROM branch_locks WHERE destination=?1";
    let found = Rows::of(conn.clone()).select(sql, [text(destination)], |row| {
        Ok((row.get(0)?, Viewpoint::from_lexidecimal(row.get(1)?)?))
    })?;
    Ok(found.into_iter().next())
}
/// The lowest Viewpoint of a Flow's that a branch has a lock on.
pub(crate) fn lowest(conn: &Arc<Connection>, source: &str) -> Result<Option<Viewpoint>> {
    let sql = "SELECT viewpoint FROM branch_locks WHERE source=?1 ORDER BY viewpoint LIMIT 1";
    let found = strings(conn, sql, &[source])?;
    found
        .first()
        .map(|v| Viewpoint::from_lexidecimal(v))
        .transpose()
}

/// The last marker that covers no more than `through`, or zero without one, by what markers
/// a Flow with `latest` has left.
fn base(
    conn: &Arc<Connection>,
    flow: &str,
    latest: &Viewpoint,
    through: &BigUint,
) -> Result<(Viewpoint, BigUint)> {
    let sql = "SELECT downstream FROM marker_ranges WHERE flow=?1 ORDER BY downstream LIMIT 1";
    let oldest = strings(conn, sql, &[flow])?;
    let oldest = oldest.first().context("a marker without its place")?;
    let oldest = Viewpoint::from_lexidecimal(oldest)?;
    let covers = |viewpoint: &Viewpoint| {
        let place = location(conn, flow, viewpoint)?;
        anyhow::Ok(place.context("a gap in a Flow's markers")?.covers)
    };
    // `found` covers no more than that, if any does, and what is after `last` covers more.
    let mut found = (Viewpoint::default(), BigUint::ZERO);
    let (mut first, mut last) = (oldest, latest.clone());
    while first <= last {
        let middle = first.between(&last);
        let covered = covers(&middle)?;
        if covered <= *through {
            first = middle.next();
            found = (middle, covered);
        } else {
            last = middle.before();
        }
    }
    Ok(found)
}

/// Decide a request to make a branch.
pub(crate) fn decide(
    conn: &Arc<Connection>,
    command: &Command,
) -> Result<std::result::Result<Origin, Refusal>> {
    let source = command.source.as_str();
    if flow_revision(conn, &command.destination)?.is_some() {
        return Ok(Err(Refusal::Exists));
    }
    let latest = strings(conn, "SELECT viewpoint FROM flows WHERE id=?1", &[source])?;
    let Some(latest) = latest.first() else {
        return Ok(Err(Refusal::NoSource));
    };
    let latest = Viewpoint::parse(latest)?;
    // Its own source keeps what it was made from until it has a marker.
    let unmarked = latest.is_none() && origin(conn, source)?.is_some();
    let milestone = match &command.milestone {
        Some(milestone) => milestone.clone(),
        None => {
            let covers = location(conn, source, &latest)?.map(|marker| marker.covers);
            covers.max(command.found.clone()).unwrap_or_default()
        }
    };
    let (viewpoint, covers) = if unmarked {
        // It will have one that covers nothing.
        (Viewpoint::first(), BigUint::ZERO)
    } else if latest.is_none() {
        Default::default()
    } else {
        base(conn, source, &latest, &milestone)?
    };
    if viewpoint < compaction::progress(conn, source)?.viewpoint {
        return Ok(Err(Refusal::Compacted));
    }
    if covers != milestone && command.found.as_ref() != Some(&milestone) {
        return Ok(Err(Refusal::NoMilestone));
    }
    Ok(Ok(Origin {
        source: source.into(),
        viewpoint,
        milestone,
        locked: true,
    }))
}
/// Make the branch that was decided on.
pub(crate) fn insert(
    conn: &Arc<Connection>,
    destination: &str,
    origin: &Origin,
    at: &str,
) -> Result<()> {
    let (source, viewpoint) = (origin.source.as_str(), origin.viewpoint.lexidecimal());
    let milestone = encode(&origin.milestone.clone().into());
    execute(
        conn,
        "INSERT INTO flows(id,viewpoint,source,source_viewpoint,source_milestone) VALUES(?1,'0',?2,?3,?4)",
        &[destination, source, &viewpoint, &milestone],
    )?;
    execute(
        conn,
        "INSERT INTO branch_locks(destination,source,viewpoint,created) VALUES(?1,?2,?3,?4)",
        &[destination, source, &viewpoint, at],
    )
}

/// Check a Flow's first marker, and end the lock that it stands in for.
pub(super) fn first_marker(
    conn: &Arc<Connection>,
    flow: &str,
    covers: &BigUint,
    at: &str,
) -> Result<()> {
    if origin(conn, flow)?.is_some() {
        ensure!(
            *covers == BigUint::ZERO,
            "a branch's first marker covers its own events"
        );
        unlock(conn, flow, at)?;
    }
    Ok(())
}
/// Delete a branch's lock, if it still has it, and let a compaction go on that waits for it.
fn unlock(conn: &Arc<Connection>, destination: &str, at: &str) -> Result<()> {
    let Some((source, _)) = lock(conn, destination)? else {
        return Ok(());
    };
    let sql = "DELETE FROM branch_locks WHERE destination=?1";
    execute(conn, sql, &[destination])?;
    compaction::wake(conn, &source, at)
}

/// Up to `limit` locks on a Flow after one of them, by Viewpoint and destination.
fn locks_after(
    conn: &Arc<Connection>,
    source: &str,
    after: Option<&(String, String)>,
    limit: usize,
) -> Result<Vec<(String, String)>> {
    let (viewpoint, destination) = after.map_or(("", ""), |(v, d)| (v, d));
    let mut found = vec![];
    // Each is a range of the index.
    for (condition, values) in [
        (
            "viewpoint=?2 AND destination>?3",
            vec![source, viewpoint, destination],
        ),
        ("viewpoint>?2", vec![source, viewpoint]),
    ] {
        let left = limit - found.len();
        let sql = format!(
            "SELECT viewpoint,destination FROM branch_locks WHERE source=?1 AND {condition} ORDER BY viewpoint,destination LIMIT {left}"
        );
        let values = values.into_iter().map(text);
        found.extend(
            Rows::of(conn.clone()).select(&sql, values, |row| Ok((row.get(0)?, row.get(1)?)))?,
        );
        if found.len() == limit {
            break;
        }
    }
    Ok(found)
}
/// The locks on a Flow, lowest first.
pub(crate) fn locks(
    conn: &Arc<Connection>,
    source: &str,
    after: Option<&str>,
    limit: usize,
) -> Result<Page<Lock>> {
    let after = after.map(|after| {
        let (viewpoint, destination) = after.split_once('/').unwrap_or((after, ""));
        (viewpoint.to_owned(), destination.to_owned())
    });
    let mut found = locks_after(conn, source, after.as_ref(), limit + 1)?;
    let more = found.len() > limit;
    found.truncate(limit);
    let next = found.last().filter(|_| more);
    let next = next.map(|(viewpoint, destination)| format!("{viewpoint}/{destination}"));
    let found = found.into_iter().map(|(viewpoint, destination)| {
        let sql = "SELECT created FROM branch_locks WHERE destination=?1";
        let created = strings(conn, sql, &[&destination])?;
        let origin = origin(conn, &destination)?.context("a lock of no branch")?;
        Ok(Lock {
            viewpoint: Viewpoint::from_lexidecimal(&viewpoint)?,
            milestone: origin.milestone,
            created: created.into_iter().next().context("no lock")?,
            destination,
        })
    });
    Ok(Page {
        found: found.collect::<Result<_>>()?,
        next,
    })
}
/// Other branches from the same point as a Flow, by id, whose first marker is there and
/// which are `wanted`, among the next `limit`.
pub(crate) fn peers(
    conn: &Arc<Connection>,
    flow: &str,
    after: Option<&str>,
    limit: usize,
    wanted: impl Fn(&str) -> bool,
) -> Result<Page<String>> {
    let Some(origin) = origin(conn, flow)? else {
        return Ok(Page::default());
    };
    let sql = format!(
        "SELECT id,viewpoint FROM flows WHERE source=?1 AND source_milestone=?2 AND id>?3 ORDER BY id LIMIT {}",
        limit + 1
    );
    let milestone = encode(&origin.milestone.into());
    let values = [origin.source, milestone, after.unwrap_or_default().into()].map(text);
    let mut branches: Vec<(String, String)> =
        Rows::of(conn.clone()).select(&sql, values, |row| Ok((row.get(0)?, row.get(1)?)))?;
    let more = branches.len() > limit;
    branches.truncate(limit);
    let next = branches.last().filter(|_| more).map(|(id, _)| id.clone());
    let mut found = vec![];
    for (id, latest) in branches {
        if id != flow
            && !Viewpoint::parse(&latest)?.is_none()
            && compaction::progress(conn, &id)?.viewpoint <= Viewpoint::first()
            && wanted(&id)
        {
            found.push(id);
        }
    }
    Ok(Page { found, next })
}
