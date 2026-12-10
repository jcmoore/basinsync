//! Model-based tests: replay traces of `specs/timeline_server.qnt` against this
//! server's commit pipeline and compare state after every step.
//!
//! Each simulated server runs the real `Worker`, with backups, cleanup and
//! BulkOrders off, in a runtime of its own, so that a crash drops every task.
//! Commits enter its queue as the HTTP handler queues them. The servers share
//! an in-process S3 that holds each PUT on a Timeline key until `publish` or
//! `publishFail`, and the preparer waits, holding a batch slot, until `prepare`
//! or `probeFail` lets it close a batch. Progress reports from the pipeline
//! tell when a server can go no further.
//! Replies wait, as if in the network, until `ack` delivers them, and a crash
//! loses them.
//!
//! `BASINSYNC_MBT_TRACES` (default 40) deepens a run; `QUINT_SEED` reproduces one.
use super::*;
#[path = "../fake_s3.rs"]
mod fake_s3;
use anyhow::ensure;
use fake_s3::{Fake, Held, Kind};
use progress::Phase;
use quint_connect::{Driver, Result, State as SpecState, Step, switch};
use serde::Deserialize;
use std::{collections::BTreeSet, time::Instant};

const SERVERS: [&str; 2] = ["s1", "s2"];
const REQUESTS: [(&str, &str, u8); 4] = [
    ("r1", "f1", 0),
    ("r2", "f1", 1),
    ("r3", "f2", 0),
    ("r4", "f1", 0),
];

/// A live server process.
struct Process {
    runtime: tokio::runtime::Runtime,
    queue: mpsc::Sender<Message>,
    worker: tokio::task::JoinHandle<Result<()>>,
    _shutdown: watch::Sender<bool>,
}

struct Server {
    name: String,
    bucket: Bucket,
    gate: mpsc::UnboundedReceiver<Held>,
    /// A write's probe and a PUT, at most one of each.
    held: Vec<Held>,
    process: Option<Process>,
    /// Requests sent and not yet answered.
    open: BTreeMap<String, oneshot::Receiver<ApiReply<Position>>>,
    submitted: usize,
    /// Batches whose replies `ack` delivered.
    acked: usize,
}

/// Which requests on Timeline keys go through while a server settles; others
/// are held.
#[derive(Clone)]
enum Release {
    None,
    /// Reads: a write's probe and catch-up.
    Reads,
    /// Fail the next read, a write's probe.
    FailProbe,
    /// The rest of the write on this key: replacing a sentinel takes a HEAD
    /// and a PUT with `If-Match`, which fails if `fail` says whether it lands.
    Writing {
        key: String,
        fail: Option<bool>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Commit {
    req: String,
    flow: String,
    viewpoint: i64,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Event {
    kind: String,
    writer: String,
    commits: BTreeSet<Commit>,
    parent: BTreeSet<Commit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
struct Answer {
    status: i64,
    milestone: i64,
}

const NO_REPLY: Answer = Answer {
    status: 0,
    milestone: 0,
};

#[derive(Deserialize)]
struct SpecBatch {
    accepted: BTreeSet<String>,
    rejected: BTreeSet<String>,
}

#[derive(Deserialize)]
struct SpecVars {
    timeline: BTreeMap<i64, Event>,
    up: BTreeMap<String, bool>,
    replies: BTreeMap<String, Answer>,
    pipeline: BTreeMap<String, Vec<SpecBatch>>,
}

/// The spec's observable variables, but `applied`, which the server reports
/// only in replies, and the requests of each batch prepared and not answered.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(from = "SpecVars")]
struct TimelineState {
    timeline: BTreeMap<i64, Event>,
    up: BTreeMap<String, bool>,
    replies: BTreeMap<String, Answer>,
    batches: BTreeMap<String, Vec<BTreeSet<String>>>,
}

impl From<SpecVars> for TimelineState {
    fn from(vars: SpecVars) -> Self {
        let batches = vars
            .pipeline
            .into_iter()
            .map(|(s, pipeline)| {
                let batches = pipeline
                    .into_iter()
                    .map(|b| b.accepted.union(&b.rejected).cloned().collect())
                    .collect();
                (s, batches)
            })
            .collect();
        Self {
            timeline: vars.timeline,
            up: vars.up,
            replies: vars.replies,
            batches,
        }
    }
}

struct PipelineDriver {
    /// Serves the fake S3.
    _runtime: tokio::runtime::Runtime,
    fake: Fake,
    servers: BTreeMap<String, Server>,
    replies: BTreeMap<String, Answer>,
    admission: Arc<Semaphore>,
    /// The remaining steps of an initial run, whose traces carry no arguments.
    script: std::collections::VecDeque<(&'static str, &'static str, &'static str)>,
}

/// `start_racing`, after its `init`: action, server, request.
const RACING: [(&str, &str, &str); 4] = [
    ("submit", "s1", "r1"),
    ("prepare", "s1", ""),
    ("submit", "s2", "r3"),
    ("prepare", "s2", ""),
];

fn answer(reply: ApiReply<Position>) -> Result<Answer> {
    Ok(match reply {
        Ok(response) => Answer {
            status: 201,
            milestone: u64::try_from(&response.timelines.basin.milestone)?.try_into()?,
        },
        Err(ApiFailure {
            failure: Failure::Mismatch(_),
            ..
        }) => Answer {
            status: 409,
            milestone: 0,
        },
        Err(ApiFailure {
            failure: Failure::Error(status, _),
            ..
        }) => Answer {
            status: status.as_u16().into(),
            milestone: 0,
        },
    })
}

fn is_read(held: &Held) -> bool {
    matches!(held.kind, Kind::Head | Kind::Get)
}

impl PipelineDriver {
    fn new() -> Self {
        // A failed probe stops the server at once.
        basinsync::object_read::set_read_retry_limit(0);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (fake, gates) = Fake::start(&runtime, timeline::PREFIX, &SERVERS);
        let servers = gates
            .into_iter()
            .map(|(s, (name, gate))| {
                let server = Server {
                    bucket: fake.bucket(&name),
                    name,
                    gate,
                    held: vec![],
                    process: None,
                    open: BTreeMap::new(),
                    submitted: 0,
                    acked: 0,
                };
                (s, server)
            })
            .collect();
        Self {
            _runtime: runtime,
            fake,
            servers,
            replies: BTreeMap::new(),
            admission: Arc::new(Semaphore::new(Semaphore::MAX_PERMITS)),
            script: Default::default(),
        }
    }

    fn server(&mut self, s: &str) -> Result<&mut Server> {
        self.servers.get_mut(s).context("unknown server")
    }

    fn init(&mut self) -> Result {
        for s in SERVERS {
            self.crash(s)?;
        }
        *self.fake.store() = Default::default();
        self.replies = REQUESTS
            .iter()
            .map(|(r, ..)| (r.to_string(), NO_REPLY))
            .collect();
        for s in SERVERS {
            self.restart(s)?;
        }
        Ok(())
    }

    /// End the process: every task, and every request it holds.
    fn kill(server: &mut Server) {
        if let Some(process) = server.process.take() {
            // Join its threads, so that no report of the old process lands later.
            process.runtime.shutdown_timeout(Duration::from_secs(1));
        }
        server.held.clear();
        while server.gate.try_recv().is_ok() {}
        server.submitted = 0;
        server.acked = 0;
        progress::reset(&server.name);
    }

    fn crash(&mut self, s: &str) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        Self::kill(server);
        for (r, _) in std::mem::take(&mut server.open) {
            self.replies.insert(
                r,
                Answer {
                    status: -1,
                    milestone: 0,
                },
            );
        }
        Ok(())
    }

    fn restart(&mut self, s: &str) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        ensure!(server.process.is_none(), "{s} is running");
        progress::reset(&server.name);
        progress::gate(&server.name);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let bucket = server.bucket.clone();
        let config = basinsync::recovery::Config {
            mode: basinsync::recovery::Mode::Sequential,
            ..Default::default()
        };
        let recovery = runtime.spawn(async move { timeline::recover_with(&bucket, config).await });
        // Recovery is one step: every read goes through.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !recovery.is_finished() {
            while let Ok(held) = server.gate.try_recv() {
                ensure!(is_read(&held), "{s} wrote {} while recovering", held.key);
                held.serve(false);
            }
            ensure!(Instant::now() < deadline, "{s} did not recover");
            std::thread::sleep(Duration::from_millis(1));
        }
        let state = runtime.block_on(recovery)??;
        let (published, _) = watch::channel(state.prefix());
        let (shutdown, shutdown_rx) = watch::channel(false);
        let (queue, receiver) = mpsc::channel(32);
        let worker = Worker {
            maintenance: queue.clone(),
            cleanup: CleanupConfig {
                interval: Duration::ZERO,
                tasks: 16,
                edges: 256,
                nodes: 32,
                concurrency: 4,
                marking: 256,
            },
            bucket: Box::new(server.bucket.clone()),
            state,
            batch_max: 2,
            batch_wait: Duration::ZERO,
            backup_interval: Duration::ZERO,
            backup_on_shutdown: false,
            backup_bytes: 0u8.into(),
            backup_gets: 0u8.into(),
            analogue: basinsync::analogue::Config {
                target_bytes: 1 << 20,
                max_age: Duration::ZERO,
            },
            status_probe_max_age: Duration::from_secs(3),
        };
        let worker = runtime.spawn(worker.run(receiver, published, shutdown_rx));
        server.process = Some(Process {
            runtime,
            queue,
            worker,
            _shutdown: shutdown,
        });
        self.settle(s, Release::None)
    }

    /// Wait until the server can go no further without the test: its preparer
    /// waits for a message it has not had, for a batch slot, or on a held read,
    /// and its publisher waits for a publication or on a held PUT. A server
    /// whose worker ends has stopped.
    fn settle(&mut self, s: &str, release: Release) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            while let Ok(held) = server.gate.try_recv() {
                match &release {
                    Release::Reads if is_read(&held) => {
                        held.serve(false);
                    }
                    Release::FailProbe if is_read(&held) => {
                        held.fail(false);
                    }
                    Release::Writing { key, fail } if held.key == *key => match (held.kind, fail) {
                        (Kind::Head, _) | (Kind::PutMatch, None) => {
                            held.serve(false);
                        }
                        (Kind::PutMatch, Some(written)) => {
                            held.fail(*written);
                        }
                        _ => server.held.push(held),
                    },
                    _ => server.held.push(held),
                }
            }
            let process = server
                .process
                .as_ref()
                .context("settling a stopped server")?;
            if process.worker.is_finished() {
                return self.stopped(s);
            }
            let p = progress::read(&server.name);
            ensure!(!server.held.iter().any(is_read), "{s} holds a read");
            let put = server.held.iter().any(|held| !is_read(held));
            let preparer = match p.preparer {
                Phase::Waiting => p.taken == server.submitted,
                Phase::Slot | Phase::Gate => true,
                Phase::Working => false,
            };
            let publisher = match p.publisher {
                Phase::Waiting => p.received == p.sent,
                Phase::Working => put,
                Phase::Slot | Phase::Gate => false,
            };
            if preparer && publisher {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "{s} did not settle: {p:?}, holding {:?}",
                server
                    .held
                    .iter()
                    .map(|h| (h.kind, &h.key))
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The worker ended: replies already sent stand, the rest are 503.
    fn stopped(&mut self, s: &str) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        let process = server.process.as_mut().context("no process")?;
        let ended = process.runtime.block_on(&mut process.worker)?;
        ensure!(ended.is_err(), "{s}'s worker ended without an error");
        for (r, mut reply) in std::mem::take(&mut server.open) {
            let reply = match reply.try_recv() {
                Ok(reply) => answer(reply)?,
                Err(_) => Answer {
                    status: 503,
                    milestone: 0,
                },
            };
            self.replies.insert(r, reply);
        }
        Self::kill(server);
        Ok(())
    }

    fn submit(&mut self, s: &str, r: &str) -> Result {
        let (_, flow, viewpoint) = *REQUESTS
            .iter()
            .find(|(name, ..)| *name == r)
            .context("unknown request")?;
        let blob = r.as_bytes().to_vec();
        let (reply, answer) = oneshot::channel();
        let message = Message::Commit(QueuedCommit {
            trace: obs::Submission::new("commit"),
            request: crate::Commit {
                proofs: Default::default(),
                flow: flow.into(),
                marker: Marker {
                    context: Default::default(),
                    edges: Default::default(),
                    verified: Default::default(),
                    viewpoint: viewpoint.to_string(),
                    sha384: format!("{:x}", Sha384::digest(&blob)),
                    blob,
                },
                viewpoint: Viewpoint::parse(&viewpoint.to_string())?,
            },
            admission: self.admission.clone().try_acquire_owned()?,
            reply,
        });
        let server = self.server(s)?;
        let process = server
            .process
            .as_ref()
            .context("submitting to a stopped server")?;
        process
            .queue
            .try_send(message)
            .map_err(|_| anyhow::anyhow!("{s}'s queue refused {r}"))?;
        server.submitted += 1;
        server.open.insert(r.into(), answer);
        self.replies.insert(r.into(), NO_REPLY);
        self.settle(s, Release::None)
    }

    fn take_put(&mut self, s: &str) -> Result<Held> {
        let server = self.server(s)?;
        ensure!(server.held.len() == 1, "{s} holds no PUT");
        Ok(server.held.remove(0))
    }

    /// Let the preparer close a batch: from a drained pipeline, it probes first.
    fn prepare(&mut self, s: &str) -> Result {
        progress::open(&self.server(s)?.name);
        self.settle(s, Release::Reads)
    }

    fn publish(&mut self, s: &str) -> Result {
        let put = self.take_put(s)?;
        let key = put.key.clone();
        put.serve(false);
        self.settle(s, Release::Writing { key, fail: None })
    }

    /// The PUT that would store the event fails: over a sentinel, the one that
    /// replaces it.
    fn publish_fail(&mut self, s: &str, written: bool) -> Result {
        let put = self.take_put(s)?;
        let key = put.key.clone();
        let sentinel = self
            .fake
            .store()
            .objects
            .get(&key)
            .is_some_and(|object| object.bytes.is_empty());
        if sentinel {
            put.serve(false);
        } else {
            put.fail(written);
        }
        let fail = Some(written);
        self.settle(s, Release::Writing { key, fail })
    }

    fn probe_fail(&mut self, s: &str) -> Result {
        progress::open(&self.server(s)?.name);
        self.settle(s, Release::FailProbe)
    }

    /// Deliver the replies of the oldest batch.
    fn ack(&mut self, s: &str) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        let batches = progress::read(&server.name).batches;
        let batch = batches.get(server.acked).context("no batch to answer")?;
        server.acked += 1;
        for blob in batch {
            let r = String::from_utf8(blob.clone())?;
            let mut reply = server.open.remove(&r).context("answered twice")?;
            let reply = reply
                .try_recv()
                .map_err(|_| anyhow::anyhow!("{r} has no reply yet"))?;
            self.replies.insert(r, answer(reply)?);
        }
        Ok(())
    }

    fn place_sentinel(&mut self, m: i64) -> Result {
        let key = timeline::key(&u64::try_from(m)?.into())?;
        self.fake.store().place(key, vec![]);
        Ok(())
    }
}

impl Driver for PipelineDriver {
    type State = TimelineState;

    fn step(&mut self, step: &Step) -> Result {
        if let Some((action, s, r)) = self.script.pop_front() {
            ensure!(
                step.action_taken == action,
                "{} is not {action}",
                step.action_taken
            );
            return match action {
                "submit" => self.submit(s, r),
                "prepare" => self.prepare(s),
                _ => anyhow::bail!("unscripted {action}"),
            };
        }
        switch!(step {
            init => self.init()?,
            start_racing => {
                self.init()?;
                self.script = RACING.into();
            },
            submit(s: String, r: String) => self.submit(&s, &r)?,
            prepare(s: String) => self.prepare(&s)?,
            publish(s: String) => self.publish(&s)?,
            publishFail(s: String, written: bool) => self.publish_fail(&s, written)?,
            probeFail(s: String) => self.probe_fail(&s)?,
            ack(s: String) => self.ack(&s)?,
            // The server catches up when it next probes, before preparing.
            catchUp(s: String) => {
                let _ = s;
            },
            crash(s: String) => self.crash(&s)?,
            restart(s: String) => self.restart(&s)?,
            placeSentinel(m: i64) => self.place_sentinel(m)?,
        })
    }
}

impl SpecState<PipelineDriver> for TimelineState {
    fn from_driver(driver: &PipelineDriver) -> Result<Self> {
        let names: BTreeMap<_, _> = driver
            .servers
            .iter()
            .map(|(s, server)| (server.name.clone(), s.clone()))
            .collect();
        let store = driver.fake.store();
        let mut events = BTreeMap::new();
        let mut digests = BTreeMap::new();
        for (key, object) in store.objects.range(timeline::PREFIX.to_owned()..) {
            if !key.starts_with(timeline::PREFIX) {
                break;
            }
            let milestone = i64::try_from(u64::try_from(&timeline::from_key(key)?)?)?;
            if object.bytes.is_empty() {
                let sentinel = Event {
                    kind: "sentinel".into(),
                    writer: String::new(),
                    commits: BTreeSet::new(),
                    parent: BTreeSet::new(),
                };
                events.insert(milestone, (sentinel, None));
                continue;
            }
            let event::Entry::Wal {
                commands, delta, ..
            } = event::decode_entry(&object.bytes)?
            else {
                anyhow::bail!("legacy event at {milestone}");
            };
            let mut commits = BTreeSet::new();
            for command in commands {
                for (flow, marker) in command.markers {
                    commits.insert(Commit {
                        req: String::from_utf8(marker.blob)?,
                        flow,
                        viewpoint: marker.viewpoint.parse()?,
                    });
                }
            }
            digests.insert(event::entry_digest(&object.bytes)?, commits.clone());
            let writer = names.get(&object.writer).context("unknown writer")?.clone();
            let event = Event {
                kind: "event".into(),
                writer,
                commits,
                parent: BTreeSet::new(),
            };
            events.insert(milestone, (event, delta.physical.parent.clone()));
        }
        let mut timeline = BTreeMap::new();
        for (milestone, (mut event, parent)) in events {
            if let Some(parent) = parent {
                event.parent = digests
                    .get(&parent)
                    .context("unknown parent digest")?
                    .clone();
            }
            timeline.insert(milestone, event);
        }
        let mut up = BTreeMap::new();
        let mut batches = BTreeMap::new();
        for (s, server) in &driver.servers {
            up.insert(s.clone(), server.process.is_some());
            let closed = if server.process.is_some() {
                progress::read(&server.name).batches[server.acked..]
                    .iter()
                    .map(|batch| {
                        batch
                            .iter()
                            .map(|blob| String::from_utf8(blob.clone()))
                            .collect::<std::result::Result<_, _>>()
                    })
                    .collect::<std::result::Result<_, _>>()?
            } else {
                vec![]
            };
            batches.insert(s.clone(), closed);
        }
        Ok(Self {
            timeline,
            up,
            replies: driver.replies.clone(),
            batches,
        })
    }
}

fn traces(test_name: &str, init: Option<&str>, max_steps: usize) {
    // The runner directly rather than #[quint_run], whose seed is fixed at compile time.
    let env = |name: &str| std::env::var(name).ok();
    let config = quint_connect::runner::Config {
        test_name: test_name.into(),
        gen_config: quint_connect::runner::RunConfig {
            spec: concat!(env!("CARGO_MANIFEST_DIR"), "/specs/timeline_server.qnt").into(),
            main: Some("timeline_server".into()),
            init: init.map(Into::into),
            step: Some("serverStep".into()),
            max_samples: Some(
                env("BASINSYNC_MBT_TRACES")
                    .map_or(Ok(40), |n| n.parse())
                    .unwrap(),
            ),
            max_steps: Some(max_steps),
            seed: env("QUINT_SEED").unwrap_or_else(quint_connect::runner::gen_random_seed),
        },
    };
    if let Err(error) = quint_connect::runner::run_test(PipelineDriver::new(), config) {
        panic!("{error:#}");
    }
}

#[test]
fn timeline_traces() {
    traces("timeline_traces", None, 40);
}

/// From two servers racing for Milestone 1.
#[test]
fn racing_traces() {
    traces("racing_traces", Some("start_racing"), 20);
}
