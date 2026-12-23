//! A Jet's copies of client events in each Flow's Timeline, which its backups wait
//! for, and in its Analogue, which nothing waits for.
use crate::{
    analogue,
    checksum::{self, Run},
    deltaflow::{Event, Request, Row},
    epilogue, event,
    object_read::Retrying,
    reservoir::Site,
    sequence, timeline,
    timeline::Snapshot,
};
use anyhow::{Context, Result, ensure};
use axum::http::HeaderMap;
use num_bigint::BigUint;
use s3::Bucket;
use std::{collections::BTreeMap, time::Duration};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};
use uuid::Uuid;

/// Flows copied at once; within one, each event waits for the one before it.
const FLOWS: usize = 16;
/// Bytes of the Jet's events to read ahead of their copies.
const READ_AHEAD: usize = 8 << 20;
/// BulkOrders waiting for the archiver, and how long it has when backups end.
const ARCHIVE_QUEUE: usize = 64;
const FINISH: Duration = Duration::from_secs(5);
/// Bytes of unfinished BulkOrders to buffer for all Flows.
const BUFFERED: usize = 32 << 20;

fn prefix(flow: &str, revision: &Uuid, sequence: &str) -> String {
    format!("userspace/flows/{flow}/{revision}/{sequence}/")
}
pub fn key(flow: &str, revision: &Uuid, milestone: &BigUint) -> Result<String> {
    event::valid_flow(flow)?;
    timeline::key_in(&prefix(flow, revision, "timeline"), milestone)
}
/// Whether S3 has room for the key of every event a request appends.
pub fn check_keys(request: &Request) -> Result<()> {
    for (flow, at, events) in request.appends() {
        key(flow, &Uuid::nil(), &(&at.milestone + events.count() + 1u8))?;
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The metadata of an event that takes its Flow from `before` to `after`.
fn metadata(before: &Row, after: &Row, event: &Event) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert("x-amz-meta-update-id", hex(event.update).parse()?);
    headers.insert("x-amz-meta-sha384", event::digest(event.bytes).parse()?);
    headers.insert(
        "x-amz-meta-coordinate",
        before.coordinate.to_string().parse()?,
    );
    Run {
        before: before.crc32c,
        after: after.crc32c,
    }
    .headers(&mut headers)?;
    Ok(headers)
}

async fn put(bucket: &Bucket, key: &str, event: &Event<'_>, metadata: HeaderMap) -> Result<()> {
    let mut headers = epilogue::conditional_headers();
    headers.extend(metadata.clone());
    let result = sequence::put_feed(bucket, key, event.bytes, headers).await;
    if matches!(&result, Ok(response) if (200..300).contains(&response.status_code())) {
        return Ok(());
    }
    // An earlier attempt, or another server, may have written it.
    ensure!(
        sequence::present(bucket, key).await?,
        "Flow event not copied: {result:?}"
    );
    let existing = crate::object_read::if_present(bucket)?
        .get_retrying(key)
        .await?;
    ensure!(
        existing.status_code() == 200 && existing.as_slice() == event.bytes,
        "conflicting Flow event at {key}"
    );
    let actual = existing.headers();
    for (name, value) in &metadata {
        ensure!(
            actual
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case(name.as_str())
                    && v.as_bytes() == value.as_bytes()),
            "conflicting {name} on the Flow event at {key}"
        );
    }
    Ok(())
}

/// Where a Flow was after `at`, from the copy an earlier backup made.
async fn resume(bucket: &Bucket, flow: &str, revision: Uuid, first: &Request) -> Result<Row> {
    let (_, at, _) = first
        .appends()
        .find(|(name, _, _)| *name == flow)
        .context("Flow missing from its request")?;
    if at.milestone == BigUint::ZERO {
        return Ok(Row::new(revision));
    }
    let key = key(flow, &revision, &at.milestone)?;
    let (head, status) = crate::object_read::if_present(bucket)?
        .head_retrying(&key)
        .await?;
    ensure!(status == 200, "Flow event HEAD returned HTTP {status}");
    let length = head.content_length.context("missing Flow event length")?;
    let headers = head
        .metadata
        .context("missing Flow event metadata")?
        .into_iter()
        .map(|(name, value)| (format!("x-amz-meta-{name}"), value))
        .collect();
    let run = Run::from_headers(&headers)?.context("missing Flow event CRC32C")?;
    let field = |name: &str| headers.get(name).with_context(|| format!("missing {name}"));
    ensure!(
        *field("x-amz-meta-update-id")? == hex(&at.update),
        "the Flow Timeline holds another event at {key}"
    );
    let start: BigUint = field("x-amz-meta-coordinate")?.parse()?;
    Ok(Row {
        revision,
        at: at.clone(),
        coordinate: start + u64::try_from(length)?,
        crc32c: run.after,
    })
}

/// A run of one Flow's events for its Analogue.
struct Archive {
    flow: String,
    start: Row,
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Archive {
    fn new(flow: &str, start: Row) -> Self {
        Self {
            flow: flow.into(),
            start,
            bytes: vec![],
            ends: vec![],
        }
    }
    async fn publish(self, bucket: &Bucket) -> Result<()> {
        let coordinate = self.start.coordinate.clone();
        let (order, bytes, footer) = analogue::seal(
            analogue::Index {
                lowest: &self.start.at.milestone + 1u8,
                coordinate: coordinate.clone(),
                ends: self.ends,
            },
            self.bytes,
        )?;
        let run = Run {
            before: self.start.crc32c,
            after: checksum::append(self.start.crc32c, &bytes[..footer.start]),
        };
        let key = order.key(
            &prefix(&self.flow, &self.start.revision, "analogue"),
            footer.start,
            &coordinate,
        )?;
        let headers = analogue::headers(&footer, &coordinate, run)?;
        let response = sequence::put_feed(bucket, &key, &bytes, headers).await?;
        // The key names the same interval of the same events.
        ensure!(
            (200..300).contains(&response.status_code()) || response.status_code() == 412,
            "Flow BulkOrder PUT returned HTTP {}",
            response.status_code()
        );
        Ok(())
    }
}

/// Publishes BulkOrders of copied events behind the backups that hand them over.
pub struct Archiver {
    runs: mpsc::Sender<Archive>,
    /// Bytes at which to end a BulkOrder.
    target: usize,
    task: JoinHandle<()>,
}
impl Archiver {
    pub fn new(bucket: Site, target: usize) -> Self {
        let (runs, mut queued) = mpsc::channel::<Archive>(ARCHIVE_QUEUE);
        let task = tokio::spawn(async move {
            while let Some(run) = queued.recv().await {
                let flow = run.flow.clone();
                if let Err(error) = run.publish(&bucket).await {
                    tracing::warn!(%error, %flow, "Flow BulkOrder skipped");
                }
            }
        });
        Self { runs, target, task }
    }
    /// Give what is queued a moment to finish.
    pub async fn finish(mut self) {
        drop(self.runs);
        if tokio::time::timeout(FINISH, &mut self.task).await.is_err() {
            self.task.abort();
        }
    }
}

/// One backup's copies: events in Timeline order, through its snapshot's prefix.
pub struct Copies<'a> {
    bucket: &'a Bucket,
    snapshot: &'a Snapshot,
    archiver: Option<&'a Archiver>,
    /// Where each Flow is after its copied events.
    rows: BTreeMap<String, Row>,
    waiting: BTreeMap<String, Vec<Request>>,
    waiting_bytes: usize,
    runs: BTreeMap<String, Archive>,
}

impl<'a> Copies<'a> {
    pub fn new(bucket: &'a Bucket, snapshot: &'a Snapshot, archiver: Option<&'a Archiver>) -> Self {
        Self {
            bucket,
            snapshot,
            archiver,
            rows: BTreeMap::new(),
            waiting: BTreeMap::new(),
            waiting_bytes: 0,
            runs: BTreeMap::new(),
        }
    }

    /// Copy the events of these requests, now or by `finish`.
    pub async fn push(&mut self, requests: Vec<Request>) -> Result<()> {
        for request in requests {
            self.waiting_bytes += request.bytes().len();
            for flow in request.flows() {
                self.waiting
                    .entry(flow.clone())
                    .or_default()
                    .push(request.clone());
            }
        }
        if self.waiting_bytes >= READ_AHEAD {
            self.copy().await?;
        }
        Ok(())
    }

    fn row(&self, flow: &str) -> Result<Row> {
        let conn = self.snapshot.view.connect()?;
        Row::load(&conn, flow)?.with_context(|| format!("the Jet has not recorded {flow:?}"))
    }

    async fn copy(&mut self) -> Result<()> {
        let mut copying = JoinSet::new();
        let mut copied = vec![];
        self.waiting_bytes = 0;
        for (flow, pending) in std::mem::take(&mut self.waiting) {
            if copying.len() >= FLOWS {
                copied.push(copying.join_next().await.context("missing copy")???);
            }
            // Null feeds copy nothing, and may name a Flow without events.
            let pending: Vec<_> = pending
                .into_iter()
                .filter(|request| {
                    request
                        .appends()
                        .any(|(name, _, mut events)| *name == flow && events.next().is_some())
                })
                .collect();
            let Some(first) = pending.first() else {
                continue;
            };
            let start = match self.rows.get(&flow) {
                Some(row) => Ok(row.clone()),
                None => Err((self.row(&flow)?.revision, first.clone())),
            };
            let bucket = self.bucket.clone();
            copying.spawn(async move {
                let start = match start {
                    Ok(row) => row,
                    Err((revision, first)) => resume(&bucket, &flow, revision, &first).await?,
                };
                let mut row = start.clone();
                for request in &pending {
                    for (_, at, events) in request.appends().filter(|(name, _, _)| **name == flow) {
                        ensure!(
                            row.at == *at,
                            "Flow {flow:?} is not where its deltaflow was"
                        );
                        for event in events {
                            let before = row.clone();
                            row.append(event);
                            let key = key(&flow, &row.revision, &row.at.milestone)?;
                            let metadata = metadata(&before, &row, &event)?;
                            put(&bucket, &key, &event, metadata).await?;
                        }
                    }
                }
                Ok::<_, anyhow::Error>((flow, start, row, pending))
            });
        }
        while let Some(done) = copying.join_next().await {
            copied.push(done??);
        }
        for (flow, start, row, pending) in copied {
            self.rows.insert(flow.clone(), row);
            self.gather(flow, start, &pending);
        }
        Ok(())
    }

    /// Buffer copied events for the Flow's Analogue, if anything wants them.
    fn gather(&mut self, flow: String, mut row: Row, pending: &[Request]) {
        let Some(target) = self.archiver.map(|archiver| archiver.target) else {
            return;
        };
        for request in pending {
            for (_, _, events) in request.appends().filter(|(name, _, _)| **name == flow) {
                for event in events {
                    let run = self
                        .runs
                        .entry(flow.clone())
                        .or_insert_with(|| Archive::new(&flow, row.clone()));
                    run.bytes.extend_from_slice(event.bytes);
                    run.ends.push(run.bytes.len());
                    row.append(event);
                    if run.bytes.len() >= target
                        && let Some(run) = self.runs.remove(&flow)
                    {
                        self.hand_over(run);
                    }
                }
            }
        }
        if self.runs.values().map(|run| run.bytes.len()).sum::<usize>() >= BUFFERED {
            self.flush();
        }
    }
    /// Never wait: an archive that falls behind leaves a gap instead.
    fn hand_over(&self, run: Archive) {
        // One event is no cheaper to read from an archive.
        if run.ends.len() > 1
            && let Some(archiver) = self.archiver
            && let Err(error) = archiver.runs.try_send(run)
        {
            tracing::warn!(%error, "Flow BulkOrder skipped");
        }
    }
    fn flush(&mut self) {
        for (_, run) in std::mem::take(&mut self.runs) {
            self.hand_over(run);
        }
    }

    /// Finish copying, and check that every Flow ends where the snapshot has it.
    pub async fn finish(mut self) -> Result<()> {
        self.copy().await?;
        for (flow, row) in &self.rows {
            ensure!(
                self.row(flow)? == *row,
                "copies of Flow {flow:?} end elsewhere than the Jet records"
            );
        }
        self.flush();
        Ok(())
    }
}
