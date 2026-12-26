//! Compacting Flows: what the Basin keeps of it, and what each round does to S3.
use crate::{
    analogue, backup, epilogue, flow_orders,
    lexidecimal::Viewpoint,
    object_read,
    reservoir::Site,
    timeline::Snapshot,
    turso::{self, Location, compaction as rows},
};
use anyhow::{Context, Result, ensure};
use num_bigint::BigUint;
use s3::Bucket;
use std::{collections::BTreeSet, time::Duration};
use tokio::task::JoinSet;
use uuid::Uuid;

/// How far a Flow's compaction has come. Zero stands for none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// What was last asked for, or `viewpoint` if nothing is left to do.
    pub requested: Viewpoint,
    /// What rounds have begun for.
    pub viewpoint: Viewpoint,
    /// What the last finished round was for.
    pub finished: Viewpoint,
    /// The lowest that a branch has a lock on, which no round may pass.
    pub locked: Option<Viewpoint>,
}
impl Progress {
    /// Whether a round has begun that is not finished.
    pub fn begun(&self) -> bool {
        self.viewpoint != self.finished
    }
    /// What the next round is for, unless that is no later than the last one's.
    pub fn goal(&self) -> &Viewpoint {
        match &self.locked {
            Some(locked) if *locked < self.requested => locked,
            _ => &self.requested,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub flow: String,
    pub revision: Uuid,
    pub progress: Progress,
    pub prioritized: String,
}

/// One change to a Flow's compaction, which has an event of its own.
#[derive(Clone, Debug)]
pub enum Step {
    Ask {
        viewpoint: Viewpoint,
        /// When to look for late uploads, if there is nothing else to do.
        recheck: String,
    },
    /// Begin a round, before anything is deleted.
    Begin {
        viewpoint: Viewpoint,
        /// What the last event that the marker covers left the Flow at, unless an earlier
        /// round has let go of that one already.
        strength: Option<Vec<u8>>,
    },
    /// Release some of the leases that are weaker than the Flow.
    Leases,
    /// Release some of what the markers through this one retain. They are tombstones.
    Markers {
        through: Viewpoint,
    },
    Finish {
        recheck: String,
    },
    /// Forget a task that was due when it says.
    Forget {
        prioritized: String,
    },
    /// Leave one that was due then until no lock holds it back.
    Wait {
        prioritized: String,
    },
}
#[derive(Clone, Debug)]
pub struct Command {
    pub flow: String,
    pub step: Step,
    pub at: String,
    pub edge_limit: usize,
}

/// A time as the Basin's tables have it, which is this long from now.
pub fn after(wait: Duration) -> Result<String> {
    let at = time::OffsetDateTime::now_utc() + wait;
    Ok(at.format(&time::format_description::well_known::Rfc3339)?)
}

/// Up to `limit` of the tasks that are due, of Flows that are `wanted`.
pub fn due(snapshot: &Snapshot, limit: usize, wanted: impl Fn(&str) -> bool) -> Result<Vec<Task>> {
    let now = after(Duration::ZERO)?;
    rows::due(&snapshot.view.connect()?, &now, limit, wanted)
}

/// Flows of these sweeping tasks that are over, if they have been compacted.
pub fn swept(snapshot: &Snapshot, tasks: &[crate::cleanup::Task]) -> Result<BTreeSet<String>> {
    let conn = snapshot.view.connect()?;
    let mut swept = BTreeSet::new();
    for task in tasks {
        if !rows::progress(&conn, &task.flow)?.viewpoint.is_none()
            && !turso::sweeping_task(&conn, task)?
        {
            swept.insert(task.flow.clone());
        }
    }
    Ok(swept)
}

fn marker(snapshot: &Snapshot, flow: &str, viewpoint: &Viewpoint) -> Result<Location> {
    turso::location(&snapshot.view.connect()?, flow, viewpoint)?
        .with_context(|| format!("no marker {} of Flow {flow:?}", viewpoint.decimal()))
}

/// Make ready for the round that a task asks for, and return its first step, or `None` if
/// that has to wait.
pub async fn prepare(bucket: &Site, snapshot: &Snapshot, task: &Task) -> Result<Option<Step>> {
    let (flow, viewpoint) = (&task.flow, task.progress.goal());
    if rows::unsettled(&snapshot.view.connect()?, flow, viewpoint)? {
        return Ok(None);
    }
    let location = marker(snapshot, flow, viewpoint)?;
    let there =
        epilogue::matches_marker(bucket, flow, &task.revision, viewpoint, &location).await?;
    if !there {
        backup::replicate_marker(bucket, (flow, &task.revision), viewpoint, &location).await?;
    }
    let last = &task.progress.viewpoint;
    let compacted = match last.is_none() {
        true => BigUint::ZERO,
        false => marker(snapshot, flow, last)?.covers,
    };
    let mut strength = None;
    if location.covers > compacted {
        strength = flow_orders::strength_at(bucket, flow, &task.revision, &location.covers).await?;
        ensure!(
            strength.is_some(),
            "no BulkOrder has the event that the marker covers"
        );
    }
    Ok(Some(Step::Begin {
        viewpoint: viewpoint.clone(),
        strength,
    }))
}

/// What is left of a round.
pub struct Left {
    /// The events to let go of, through this one.
    pub covers: BigUint,
    pub leases: bool,
    /// The oldest of the markers to go.
    pub markers: Vec<Viewpoint>,
}
/// What is left of a Flow's round, if one has begun.
pub fn left(snapshot: &Snapshot, flow: &str, markers: usize) -> Result<Option<Left>> {
    let conn = snapshot.view.connect()?;
    let progress = rows::progress(&conn, flow)?;
    if !progress.begun() {
        return Ok(None);
    }
    Ok(Some(Left {
        covers: marker(snapshot, flow, &progress.viewpoint)?.covers,
        leases: !rows::weaker(&conn, flow, 1)?.is_empty(),
        markers: rows::markers(&conn, flow, &progress.viewpoint, markers)?,
    }))
}

/// Replace a marker with a tombstone, and only then delete its sign.
pub async fn retire(
    bucket: &Bucket,
    flow: &str,
    revision: &Uuid,
    viewpoint: &Viewpoint,
) -> Result<()> {
    epilogue::retire(bucket, &epilogue::flow_key(flow, revision, viewpoint)?).await?;
    let sign = epilogue::flow_promotion_key(flow, revision, viewpoint)?;
    object_read::delete(bucket, &sign).await
}

/// DELETEs under way at once, and keys that a LIST gives.
const DELETES: usize = 16;
const LISTED: usize = 1000;

/// Delete the BulkOrders that begin at or before `through`, or if `once`, those that one LIST
/// finds. Returns how many there were.
pub async fn delete_orders(
    bucket: &Bucket,
    (flow, revision): (&str, &Uuid),
    through: &BigUint,
    once: bool,
) -> Result<usize> {
    delete_orders_in(bucket, &flow_orders::prefix(flow, revision), through, once).await
}
/// The same in any Analogue, whose keys start with `prefix`.
pub(crate) async fn delete_orders_in(
    bucket: &Bucket,
    prefix: &str,
    through: &BigUint,
    once: bool,
) -> Result<usize> {
    // Those that begin later sort before it.
    let mut after = analogue::seek(prefix, through);
    let mut deleted = 0;
    loop {
        let (page, status) = object_read::list(bucket, prefix, Some(after), LISTED).await?;
        ensure!(status == 200, "Analogue LIST returned HTTP {status}");
        let Some(last) = page.contents.last() else {
            return Ok(deleted);
        };
        after = last.key.clone();
        let mut deletes = JoinSet::new();
        for object in page.contents {
            // Some stores list what is still being uploaded under names of their own.
            let Ok(order) = analogue::Order::from_key(prefix, &object.key) else {
                continue;
            };
            ensure!(order.lowest <= *through, "a LIST out of order");
            if deletes.len() >= DELETES {
                deletes.join_next().await.context("missing DELETE")???;
            }
            let bucket = bucket.clone();
            deletes.spawn(async move { object_read::delete(&bucket, &object.key).await });
            deleted += 1;
        }
        while let Some(done) = deletes.join_next().await {
            done??;
        }
        if once {
            return Ok(deleted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{event, fake_s3::Fake, lexidecimal, sequence::TOMBSTONE};

    fn on_fake<T>(test: impl AsyncFnOnce(&Fake, Bucket) -> Result<T>) -> Result<T> {
        let runtime = tokio::runtime::Runtime::new()?;
        let (fake, gates) = Fake::start(&runtime, &[], &["s"]);
        let bucket = fake.bucket(&gates["s"].0);
        runtime.block_on(test(&fake, bucket))
    }

    /// Whatever backups and promotions still do, or do again, a marker that has been replaced
    /// stays so and has no sign.
    #[test]
    fn a_retired_marker_never_returns() -> Result<()> {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Do {
            Copy,
            Sign,
            Retire,
        }
        const ALL: [Do; 3] = [Do::Copy, Do::Sign, Do::Retire];
        let marker = event::Marker {
            covers: "7".into(),
            context: Default::default(),
            edges: Default::default(),
            verified: Default::default(),
            viewpoint: "1".into(),
            sha384: event::digest(b"marker"),
            blob: b"marker".into(),
        };
        let viewpoint = Viewpoint::first();
        on_fake(async |fake, bucket| {
            for n in 0..81usize {
                let steps: Vec<_> = (0..4).map(|at| ALL[n / 3usize.pow(at) % 3]).collect();
                let revision = Uuid::new_v4();
                let place = ("f", &revision);
                for step in &steps {
                    match step {
                        Do::Copy => epilogue::replicate(&bucket, "f", &revision, &marker).await?,
                        Do::Sign => {
                            let upstream = 3u8.into();
                            epilogue::confirm_flow_sign(&bucket, place, &viewpoint, &upstream)
                                .await?;
                        }
                        Do::Retire => retire(&bucket, "f", &revision, &viewpoint).await?,
                    }
                }
                let retired = steps.contains(&Do::Retire);
                let store = fake.store();
                let found = store
                    .objects
                    .get(&epilogue::flow_key("f", &revision, &viewpoint)?);
                let found = found.map(|object| object.bytes == TOMBSTONE);
                let expected = (retired || steps.contains(&Do::Copy)).then_some(retired);
                assert_eq!(found, expected, "{steps:?}");
                let sign = epilogue::flow_promotion_key("f", &revision, &viewpoint)?;
                let signed = store.objects.contains_key(&sign);
                assert_eq!(signed, !retired && steps.contains(&Do::Sign), "{steps:?}");
            }
            Ok(())
        })
    }

    /// Only BulkOrders that begin at or before an event go, whatever else a LIST shows.
    #[test]
    fn only_what_begins_before_a_cut_is_deleted() -> Result<()> {
        let revision = Uuid::nil();
        let prefix = flow_orders::prefix("f", &revision);
        let key = |lowest: u32, highest: u32| {
            let end = |n: u32| lexidecimal::encode(&!num_bigint::BigInt::from(n));
            format!(
                "{prefix}{}/{}/v0/16/{}",
                end(lowest),
                end(highest),
                lowest - 1
            )
        };
        // Some stores list an upload that has not ended.
        let partial = format!("{}.sgwtmp.1", key(1, 9));
        let orders = [(1, 3), (3, 6), (4, 6), (5, 6), (6, 7), (7, 20)];
        on_fake(async |fake, bucket| {
            for once in [false, true] {
                let keys = orders.iter().map(|(low, high)| key(*low, *high));
                for key in keys.chain([partial.clone()]) {
                    fake.store().place(key, vec![0]);
                }
                let deleted = delete_orders(&bucket, ("f", &revision), &5u8.into(), once).await?;
                let left: Vec<_> = fake.store().objects.keys().cloned().collect();
                assert_eq!(deleted, 4);
                assert_eq!(left, [key(7, 20), key(6, 7), partial.clone()]);
            }
            Ok(())
        })
    }
}
