//! Model-based tests: replay traces of `specs/epilogue.qnt` against the
//! sequence writer and compare state after every step.
//!
//! Two simulated servers, each its own `Bucket`, share one in-process S3. A
//! commit runs `put_feed`; recovery settles each position from the top down,
//! as the Timeline's listing scan does. The fake S3 holds every request on a
//! sequence key until a spec step releases it, and the step's `collide` makes
//! a stored object take the empty-reference ETag. Reads the spec folds into a
//! step are released with it. Requests, ETags and margins are real; the server
//! around them (validation, the expected Viewpoint, the reply) is thin glue.
//!
//! `BASINSYNC_MBT_TRACES` (default 40) deepens a run; `QUINT_SEED` reproduces one.
use super::*;
use crate::fake_s3::{EMPTY, Fake, Held, Kind};
use quint_connect::{Driver, Result, State as SpecState, Step, switch};
use serde::Deserialize;
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinHandle};

const SERVERS: [&str; 2] = ["s1", "s2"];
const VIEWPOINTS: i64 = 3;
const PREFIX: &str = "mbt/epilogue/";
/// The tombstone `initialize` chooses: the shortest probe with its own ETag.
const TOMBSTONE: [u8; 2] = [0xde, 0xad];

fn key(vp: i64) -> String {
    format!("{PREFIX}{vp}")
}

/// What a server's task finished with.
enum Outcome {
    /// The commit's final PUT status, or the error that ended it.
    Written(std::result::Result<u16, String>),
    /// The recovered tail: the next Viewpoint.
    Recovered(i64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Write,
    Recover,
}

struct Server {
    bucket: Bucket,
    gate: mpsc::UnboundedReceiver<Held>,
    task: Option<JoinHandle<anyhow::Result<Outcome>>>,
    held: Option<Held>,
    mode: Mode,
    /// The last released request, with its status.
    last: Option<(Kind, u16)>,
    up: bool,
    expected: i64,
    phase: &'static str,
    vp: i64,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Entry {
    kind: String,
    body: String,
    pending: bool,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Margin {
    margin: i64,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Write {
    phase: String,
    vp: i64,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Reply {
    server: String,
    status: i64,
    viewpoint: i64,
}

/// The spec's observable variables, with each object's margin counter and each
/// server's write phase.
#[derive(Debug, PartialEq, Eq, Deserialize)]
struct EpilogueState {
    bucket: BTreeMap<i64, Entry>,
    store: BTreeMap<i64, Margin>,
    up: BTreeMap<String, bool>,
    expected: BTreeMap<String, i64>,
    reply: Reply,
    write: BTreeMap<String, Write>,
}

struct EpilogueDriver {
    runtime: tokio::runtime::Runtime,
    fake: Fake,
    servers: BTreeMap<String, Server>,
    reply: Reply,
    /// The remaining steps of an initial run, whose traces carry no arguments.
    script: std::collections::VecDeque<Call>,
}

/// An action with its arguments: name, server, Viewpoint, body, collide.
type Call = (&'static str, &'static str, i64, &'static str, bool);

/// `start_orphaned`, after its `init`.
const ORPHANED: [Call; 10] = [
    ("placeSentinel", "", 0, "", false),
    ("submit", "s1", 0, "x", false),
    ("putNew", "s1", 0, "", false),
    ("inspect", "s1", 0, "", false),
    ("submit", "s2", 0, "y", false),
    ("putNew", "s2", 0, "", false),
    ("inspect", "s2", 0, "", false),
    ("putOver", "s2", 0, "", true),
    ("crash", "s2", 0, "", false),
    ("restart", "s2", 0, "", false),
];

/// Recovery's listing scan: the tail follows the newest position that settles.
async fn recover(bucket: Bucket) -> anyhow::Result<Outcome> {
    if reference(&bucket).is_err() {
        initialize(&bucket).await?;
    }
    for vp in (0..VIEWPOINTS).rev() {
        if settle(&bucket, &key(vp)).await? {
            return Ok(Outcome::Recovered(vp + 1));
        }
    }
    Ok(Outcome::Recovered(0))
}

async fn commit(bucket: Bucket, vp: i64, body: String) -> anyhow::Result<Outcome> {
    let mut bytes = vec![];
    crate::envbuf::append(&mut bytes, body.as_bytes(), 0)?;
    let result = put_feed(
        &bucket,
        &key(vp),
        &bytes,
        crate::epilogue::conditional_headers(),
    )
    .await;
    Ok(Outcome::Written(
        result
            .map(|response| response.status_code())
            .map_err(|error| format!("{error:#}")),
    ))
}

impl EpilogueDriver {
    fn new() -> Self {
        set_margin_retry_limit(1);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (fake, gates) = Fake::start(&runtime, &[PREFIX], &SERVERS);
        let servers = gates
            .into_iter()
            .map(|(s, (name, gate))| {
                let server = Server {
                    bucket: fake.bucket(&name),
                    gate,
                    task: None,
                    held: None,
                    mode: Mode::Write,
                    last: None,
                    up: true,
                    expected: 0,
                    phase: "idle",
                    vp: -1,
                };
                (s, server)
            })
            .collect();
        Self {
            runtime,
            fake,
            servers,
            reply: Reply {
                server: String::new(),
                status: 0,
                viewpoint: 0,
            },
            script: Default::default(),
        }
    }

    fn init(&mut self) -> Result {
        for s in SERVERS {
            self.stop(s)?;
            self.forget(s)?;
            let server = self.server(s)?;
            server.up = true;
            server.expected = 0;
        }
        *self.fake.store() = Default::default();
        self.reply = Reply {
            server: String::new(),
            status: 0,
            viewpoint: 0,
        };
        Ok(())
    }

    fn server(&mut self, s: &str) -> Result<&mut Server> {
        self.servers.get_mut(s).context("unknown server")
    }

    /// End the server's task, dropping a request it is waiting on.
    fn stop(&mut self, s: &str) -> Result {
        let server = self.servers.get_mut(s).context("unknown server")?;
        if let Some(task) = server.task.take() {
            task.abort();
            let _ = self.runtime.block_on(task);
        }
        server.held = None;
        while server.gate.try_recv().is_ok() {}
        server.last = None;
        server.phase = "idle";
        server.vp = -1;
        Ok(())
    }

    /// Run the server until it waits on a request a spec step must release, or
    /// its task ends. Reads the spec folds into the previous step go through.
    fn advance(&mut self, s: &str) -> Result {
        loop {
            let server = self.servers.get_mut(s).context("unknown server")?;
            let task = server.task.as_mut().context("no task to advance")?;
            let gate = &mut server.gate;
            let event = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    tokio::select! {
                        held = gate.recv() => Ok(held),
                        outcome = task => Err(outcome),
                    }
                })
                .await
            })?;
            if let Some(last) = &mut server.last {
                last.1 = self.fake.store().last[&server.bucket.name()];
            }
            match event {
                Ok(held) => {
                    let held = held.context("gate closed")?;
                    let last = server.last;
                    let failed = matches!(last, Some((Kind::PutMatch, status)) if !(200..300).contains(&status));
                    let phase = match (server.mode, held.kind, last) {
                        // `replacement` reads after a write lost; a lost `If-Match`
                        // PUT already decides the step.
                        (Mode::Write, Kind::Head, Some((Kind::PutMatch, 412))) => None,
                        (Mode::Write, Kind::PutNew, _) => Some("new"),
                        (Mode::Write, Kind::Head, Some((Kind::PutNew, 412))) => Some("inspect"),
                        (Mode::Write, Kind::PutMatch, Some((Kind::Head, _))) => Some("over"),
                        (
                            Mode::Write,
                            Kind::PutMatch,
                            Some((Kind::PutNew | Kind::PutMatch, 200)),
                        ) => Some("rewrite"),
                        (Mode::Recover, Kind::PutMatch, _) => Some("settle"),
                        // A lost republication reads again, after `restart`.
                        (Mode::Recover, Kind::Head | Kind::Get, _) if failed => Some("reread"),
                        (Mode::Recover, Kind::Head | Kind::Get, _) => None,
                        (mode, kind, last) => anyhow::bail!(
                            "{s} sent {kind:?} {} after {last:?} while {}",
                            held.key,
                            if mode == Mode::Write {
                                "writing"
                            } else {
                                "recovering"
                            }
                        ),
                    };
                    match phase {
                        None => {
                            server.last = Some((held.kind, 0));
                            held.serve(false);
                        }
                        Some(phase) => {
                            server.phase = phase;
                            server.vp = if phase == "reread" {
                                -1
                            } else {
                                held.key.strip_prefix(PREFIX).context("held key")?.parse()?
                            };
                            server.held = Some(held);
                            return Ok(());
                        }
                    }
                }
                Err(outcome) => {
                    server.task = None;
                    server.last = None;
                    server.phase = "idle";
                    server.vp = -1;
                    match outcome?? {
                        Outcome::Written(result) => {
                            let vp = server.expected;
                            match result {
                                Ok(status) if (200..300).contains(&status) => {
                                    server.expected = vp + 1;
                                    self.reply = Reply {
                                        server: s.into(),
                                        status: 201,
                                        viewpoint: vp,
                                    };
                                }
                                Err(error) if !error.contains("margin retries") => {
                                    anyhow::bail!("{s}: {error}")
                                }
                                // Lost the race, or spent the margin retries: stop.
                                _ => {
                                    server.up = false;
                                    server.expected = 0;
                                    self.reply = Reply {
                                        server: s.into(),
                                        status: 503,
                                        viewpoint: 0,
                                    };
                                }
                            }
                        }
                        Outcome::Recovered(tail) => {
                            server.up = true;
                            server.expected = tail;
                        }
                    }
                    return Ok(());
                }
            }
        }
    }

    /// Release the held request of a step in `phase`.
    fn release(&mut self, s: &str, phase: &str, collide: bool) -> Result {
        let server = self.server(s)?;
        ensure!(
            server.phase == phase,
            "{s} is in phase {}, not {phase}",
            server.phase
        );
        let held = server.held.take().context("no held request")?;
        server.last = Some((held.kind, 0));
        ensure!(held.serve(collide), "request dropped");
        self.advance(s)
    }

    fn submit(&mut self, s: &str, vp: i64, body: String, valid: bool) -> Result {
        let server = self.server(s)?;
        let reply = if !valid {
            Some((422, 0))
        } else if vp != server.expected {
            Some((409, server.expected))
        } else {
            None
        };
        if let Some((status, viewpoint)) = reply {
            self.reply = Reply {
                server: s.into(),
                status,
                viewpoint,
            };
            return Ok(());
        }
        server.mode = Mode::Write;
        let bucket = server.bucket.clone();
        let task = self.runtime.spawn(commit(bucket, vp, body));
        self.server(s)?.task = Some(task);
        self.advance(s)
    }

    fn crash(&mut self, s: &str) -> Result {
        self.stop(s)?;
        let server = self.server(s)?;
        server.up = false;
        server.expected = 0;
        self.forget(s)
    }

    /// A new process starts with no sentinel proofs or abandoned positions.
    fn forget(&mut self, s: &str) -> Result {
        let server = self.server(s)?;
        let (name, url) = (server.bucket.name(), server.bucket.url());
        abandoned()
            .lock()
            .unwrap()
            .retain(|(bucket, _)| *bucket != name);
        references().lock().unwrap().remove(&url);
        Ok(())
    }

    /// Recover from scratch, also after losing a republication.
    fn restart(&mut self, s: &str) -> Result {
        self.stop(s)?;
        let server = self.server(s)?;
        server.mode = Mode::Recover;
        let bucket = server.bucket.clone();
        let task = self.runtime.spawn(recover(bucket));
        self.server(s)?.task = Some(task);
        self.advance(s)
    }

    fn place(&mut self, vp: i64, bytes: Vec<u8>) {
        self.fake.store().place(key(vp), bytes);
    }
}

impl Driver for EpilogueDriver {
    type State = EpilogueState;

    fn step(&mut self, step: &Step) -> Result {
        if let Some((action, s, vp, body, collide)) = self.script.pop_front() {
            ensure!(
                step.action_taken == action,
                "{} is not {action}",
                step.action_taken
            );
            return match action {
                "placeSentinel" => {
                    self.place(vp, vec![]);
                    Ok(())
                }
                "submit" => self.submit(s, vp, body.into(), true),
                "putNew" => self.release(s, "new", collide),
                "inspect" => self.release(s, "inspect", collide),
                "putOver" => self.release(s, "over", collide),
                "crash" => self.crash(s),
                "restart" => self.restart(s),
                _ => anyhow::bail!("unscripted {action}"),
            };
        }
        switch!(step {
            init => self.init()?,
            start_orphaned => {
                self.init()?;
                self.script = ORPHANED.into();
            },
            submit(s: String, vp: i64, body: String, valid: bool) => self.submit(&s, vp, body, valid)?,
            putNew(s: String, collide: bool) => self.release(&s, "new", collide)?,
            inspect(s: String) => self.release(&s, "inspect", false)?,
            putOver(s: String, collide: bool) => self.release(&s, "over", collide)?,
            rewrite(s: String, collide: bool) => self.release(&s, "rewrite", collide)?,
            crash(s: String) => self.crash(&s)?,
            restart(s: String) => self.restart(&s)?,
            republish(s: String, collide: bool) => self.release(&s, "settle", collide)?,
            placeSentinel(vp: i64) => self.place(vp, vec![]),
            compact(vp: i64) => self.place(vp, TOMBSTONE.to_vec()),
        })
    }
}

impl SpecState<EpilogueDriver> for EpilogueState {
    fn from_driver(driver: &EpilogueDriver) -> Result<Self> {
        let mut bucket = BTreeMap::new();
        let mut store = BTreeMap::new();
        let guard = driver.fake.store();
        let objects = &guard.objects;
        for vp in 0..VIEWPOINTS {
            let (kind, body, pending, margin) = match objects.get(&key(vp)) {
                None => ("absent", String::new(), false, 0),
                Some(object) if object.bytes.is_empty() => ("sentinel", String::new(), false, 0),
                Some(object) if object.bytes == TOMBSTONE => ("tombstone", String::new(), false, 0),
                Some(object) => {
                    let body = crate::envbuf::at(&object.bytes, 0)?.content;
                    let margin = crate::envbuf::before(&object.bytes, object.bytes.len())?;
                    ensure!(
                        margin.format == crate::envbuf::MARGIN && margin.content.len() == 8,
                        "entry at {vp} lacks a counter margin"
                    );
                    (
                        "data",
                        String::from_utf8(body.to_vec())?,
                        object.etag == EMPTY,
                        i64::try_from(u64::from_le_bytes(margin.content.try_into()?))?,
                    )
                }
            };
            bucket.insert(
                vp,
                Entry {
                    kind: kind.into(),
                    body,
                    pending,
                },
            );
            store.insert(vp, Margin { margin });
        }
        let servers = &driver.servers;
        Ok(Self {
            bucket,
            store,
            up: servers
                .iter()
                .map(|(s, server)| (s.clone(), server.up))
                .collect(),
            expected: servers
                .iter()
                .map(|(s, server)| (s.clone(), server.expected))
                .collect(),
            reply: Reply {
                server: driver.reply.server.clone(),
                status: driver.reply.status,
                viewpoint: driver.reply.viewpoint,
            },
            write: servers
                .iter()
                .map(|(s, server)| {
                    let write = Write {
                        phase: server.phase.into(),
                        vp: server.vp,
                    };
                    (s.clone(), write)
                })
                .collect(),
        })
    }
}

fn traces(test_name: &str, init: Option<&str>, max_steps: usize) {
    // The runner directly rather than #[quint_run], whose seed is fixed at compile time.
    let env = |name: &str| std::env::var(name).ok();
    let config = quint_connect::runner::Config {
        test_name: test_name.into(),
        gen_config: quint_connect::runner::RunConfig {
            spec: concat!(env!("CARGO_MANIFEST_DIR"), "/specs/epilogue.qnt").into(),
            main: Some("epilogue".into()),
            init: init.map(Into::into),
            step: None,
            max_samples: Some(
                env("BASINSYNC_MBT_TRACES")
                    .map_or(Ok(40), |n| n.parse())
                    .unwrap(),
            ),
            max_steps: Some(max_steps),
            seed: env("QUINT_SEED").unwrap_or_else(quint_connect::runner::gen_random_seed),
        },
    };
    if let Err(error) = quint_connect::runner::run_test(EpilogueDriver::new(), config) {
        panic!("{error:#}");
    }
}

#[test]
fn epilogue_traces() {
    traces("epilogue_traces", None, 40);
}

/// From check.py's rare state: two servers racing for an entry in progress.
#[test]
fn orphaned_traces() {
    traces("orphaned_traces", Some("start_orphaned"), 20);
}
