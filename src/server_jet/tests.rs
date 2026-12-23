//! The Jet end to end: RSocket clients over TCP, and servers that share an
//! in-process S3 whose every request on a Jet or Flow key the test decides.
//!
//! Each server runs its Basin and Jet in a runtime of its own, so that a crash
//! drops every task.
use super::*;
use crate::fake_s3::{Fake, Gate, Held, Kind};
use basinsync::{
    analogue, checksum,
    deltaflow::{Append, Position, encode},
    envbuf,
};
use basinsync_rsocket::{Error as RSocketError, socket::NoResponder};
use std::sync::Mutex;
use tokio::runtime::Runtime;

const PATIENCE: Duration = Duration::from_secs(20);
const FLOWS: &str = "userspace/flows/";

/// What to do with a request that reached S3.
enum Action {
    Serve,
    Fail {
        store: bool,
    },
    /// Leave it with the test, in `Server::held`.
    Hold,
}
type Policy = Box<dyn FnMut(&Held) -> Action + Send>;

struct Server {
    bucket: Bucket,
    policy: Arc<Mutex<Policy>>,
    /// Client events that `commitkernel` covered before their copies existed.
    uncopied: Arc<Mutex<Vec<String>>>,
    held: mpsc::UnboundedReceiver<Held>,
    process: Option<Process>,
}
struct Process {
    runtime: Runtime,
    address: SocketAddr,
    basin: mpsc::Sender<super::super::Message>,
    stop: watch::Sender<bool>,
    jet: tokio::task::JoinHandle<()>,
    _basin_stop: watch::Sender<bool>,
}

fn is_event(held: &Held) -> bool {
    held.kind == Kind::PutNew && held.key.starts_with(&Reservoir::Jet.timeline())
}

fn settings() -> Settings {
    Settings {
        cleanup: server_pipeline::CleanupConfig {
            interval: Duration::ZERO,
            tasks: 16,
            edges: 256,
            nodes: 32,
            concurrency: 4,
            marking: 16,
        },
        batch_max: 4,
        batch_wait: Duration::from_millis(2),
        backup_interval: Duration::ZERO,
        backup_on_shutdown: false,
        backup_bytes: 0u8.into(),
        backup_gets: 0u8.into(),
        analogue: analogue::Config {
            target_bytes: 1 << 20,
            max_age: Duration::ZERO,
        },
        status_probe_max_age: Duration::from_secs(3600),
    }
}

impl Server {
    fn new(fake: &Arc<Fake>, (name, mut gate): Gate) -> Self {
        let policy: Arc<Mutex<Policy>> = Arc::new(Mutex::new(Box::new(|_| Action::Serve)));
        let (hold, held) = mpsc::unbounded_channel();
        let decide = policy.clone();
        let uncopied = Arc::<Mutex<Vec<String>>>::default();
        let (store, found) = (fake.clone(), uncopied.clone());
        tokio::spawn(async move {
            while let Some(request) = gate.recv().await {
                if is_event(&request) {
                    let missing = uncopied_by(&store, &request.body);
                    found.lock().unwrap().extend(missing.unwrap());
                }
                let action = (decide.lock().unwrap())(&request);
                match action {
                    Action::Serve => drop(request.serve()),
                    Action::Fail { store } => drop(request.fail(store)),
                    Action::Hold => drop(hold.send(request)),
                }
            }
        });
        Self {
            bucket: fake.bucket(&name),
            policy,
            uncopied,
            held,
            process: None,
        }
    }
    fn when(&self, policy: impl FnMut(&Held) -> Action + Send + 'static) {
        *self.policy.lock().unwrap() = Box::new(policy);
    }
    async fn held(&mut self) -> Held {
        let held = timeout(PATIENCE, self.held.recv()).await;
        held.expect("no request to hold").unwrap()
    }

    async fn start(&mut self, jet: Settings) -> Result<()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (stop, stop_rx) = watch::channel(false);
        let (basin_stop, basin_stop_rx) = watch::channel(false);
        let bucket = self.bucket.clone();
        let started = runtime.spawn(async move {
            let site = Site::basin(&bucket);
            let state = timeline::recover(&site).await?;
            let (published, _) = watch::channel(state.prefix());
            let (queue, receiver) = mpsc::channel(32);
            let snapshots = watch::Sender::new(None);
            let basin = Basin {
                queue: queue.clone(),
                published: snapshots.subscribe(),
            };
            let worker = Worker {
                maintenance: queue.clone(),
                context: (),
                snapshots,
                bucket: site,
                state,
                settings: settings(),
            };
            tokio::spawn(worker.run(receiver, published, basin_stop_rx));
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let address = listener.local_addr()?;
            let site = Site::new(&bucket, Reservoir::Jet);
            let jet = super::start(listener, site, jet, basin, stop_rx).await?;
            Ok::<_, anyhow::Error>((address, queue, jet))
        });
        let (address, basin, jet) = timeout(PATIENCE, started).await???;
        self.process = Some(Process {
            runtime,
            address,
            basin,
            stop,
            jet,
            _basin_stop: basin_stop,
        });
        Ok(())
    }
    fn process(&mut self) -> &mut Process {
        self.process.as_mut().expect("server not running")
    }
    /// Lose the process and whatever it had not finished.
    fn crash(&mut self) {
        if let Some(process) = self.process.take() {
            process.runtime.shutdown_background();
        }
        while self.held.try_recv().is_ok() {}
    }
    /// Wait for the Jet to end by itself.
    async fn ended(&mut self) -> Result<()> {
        timeout(PATIENCE, &mut self.process().jet).await??;
        Ok(())
    }
    async fn client(&mut self) -> Result<Client, RSocketError> {
        let url = format!("ws://{}", self.process().address);
        let limits = Limits::default();
        let socket = websocket::connect(&url, &Setup::default(), limits, NoResponder).await?;
        Ok(Client {
            socket,
            channel: None,
        })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.crash();
    }
}

#[derive(Debug, Deserialize)]
struct Problem {
    code: String,
}
#[derive(Debug, Deserialize)]
struct Latest {
    milestone: String,
    update: serde_bytes::ByteBuf,
}
#[derive(Debug, Deserialize)]
struct Observed {
    milestone: String,
}
#[derive(Debug, Deserialize)]
struct Answer {
    error: Option<Problem>,
    latest: Option<BTreeMap<String, Latest>>,
    timelines: BTreeMap<String, Observed>,
}
impl Answer {
    /// The error's code, or "ok".
    fn code(&self) -> &str {
        self.error.as_ref().map_or("ok", |error| &error.code)
    }
    /// Every named Flow's latest position, for a conflict.
    fn latest(&self) -> BTreeMap<&str, Position> {
        let latest = self.latest.iter().flatten();
        latest
            .map(|(flow, at)| {
                let position = Position {
                    milestone: positive(&at.milestone),
                    update: at.update.to_vec(),
                };
                (flow.as_str(), position)
            })
            .collect()
    }
    fn milestone(&self) -> BigUint {
        positive(&self.timelines["jet"].milestone)
    }
}

fn positive(lexidecimal: &str) -> BigUint {
    let decoded = basinsync::lexidecimal::decode(lexidecimal).unwrap();
    decoded.to_biguint().unwrap()
}

struct Client {
    socket: RSocket,
    channel: Option<(Sender, Receiver)>,
}
impl Client {
    async fn send(&mut self, request: Vec<u8>) -> Result<()> {
        let payload = Payload::new(request);
        match &mut self.channel {
            Some((sender, _)) => timeout(PATIENCE, sender.send(payload)).await??,
            None => self.channel = Some(self.socket.request_channel(payload, 1 << 20)?),
        }
        Ok(())
    }
    async fn answer(&mut self) -> Result<Option<Answer>> {
        let (_, receiver) = self.channel.as_mut().context("nothing sent")?;
        let payload = timeout(PATIENCE, receiver.recv()).await?.transpose()?;
        payload
            .map(|payload| Ok(flexbuffers::from_slice(&payload.data)?))
            .transpose()
    }
    async fn ask(&mut self, request: Vec<u8>) -> Result<Answer> {
        self.send(request).await?;
        self.answer().await?.context("channel ended")
    }
}

/// Event `n`, whose update id the next request names.
fn event(n: u64) -> (Vec<u8>, Vec<u8>) {
    let id = format!("update {n}").into_bytes();
    let bytes = envbuf::nest(&envbuf::wrap(&vec![n as u8; n as usize % 90]).unwrap()).unwrap();
    (id, bytes)
}
fn at(milestone: u64, last: u64) -> Position {
    Position {
        milestone: milestone.into(),
        update: if milestone == 0 {
            vec![]
        } else {
            event(last).0
        },
    }
}
/// Per Flow, its Milestone, the number of its last event, and those to append.
fn request(flows: &[(&str, u64, u64, &[u64])]) -> Vec<u8> {
    let appends = flows
        .iter()
        .map(|&(flow, milestone, last, events)| {
            let append = Append {
                at: at(milestone, last),
                events: events.iter().map(|&n| event(n)).collect(),
            };
            (flow.to_owned(), append)
        })
        .collect();
    encode(&appends).unwrap()
}

/// Commit to a Flow as some other server.
async fn commit(bucket: &Bucket, flow: &str) -> Result<()> {
    let site = Site::basin(bucket);
    let state = timeline::recover(&site).await?;
    let prefix = state.prefix();
    let marker = Marker {
        context: Default::default(),
        edges: Default::default(),
        verified: Default::default(),
        viewpoint: "0".into(),
        sha384: format!("{:x}", Sha384::digest([])),
        blob: vec![],
    };
    let commands = vec![event::FlowCommand {
        markers: BTreeMap::from([(flow.into(), marker)]),
    }];
    let prepared = state.into_stager().prepare(commands)?;
    prepared.publish(&site, &prefix).await?;
    Ok(())
}

/// Two servers and one S3 that has Flows `a` and `b`.
fn with_servers<F: Future<Output = Result<()>>>(
    test: impl FnOnce(Arc<Fake>, Server, Server) -> F,
) -> Result<()> {
    let runtime = Runtime::new()?;
    let prefixes = ["kernelspace/jet/", FLOWS];
    let (fake, mut gates) = Fake::start(&runtime, &prefixes, &["one", "two"]);
    let fake = Arc::new(fake);
    let result = runtime.block_on(async {
        let mut server = |name| Server::new(&fake, gates.remove(name).unwrap());
        let (one, two) = (server("one"), server("two"));
        let uncopied = [one.uncopied.clone(), two.uncopied.clone()];
        for flow in ["a", "b"] {
            commit(&one.bucket, flow).await?;
        }
        test(fake.clone(), one, two).await?;
        for uncopied in uncopied {
            assert_eq!(*uncopied.lock().unwrap(), Vec::<String>::new());
        }
        Ok(())
    });
    runtime.shutdown_background();
    result
}

/// A client need not await replies: each request sees those before it, whether
/// accepted or not, and one that fails changes nothing and leaves the channel open.
#[test]
fn pipelined_requests_are_answered_in_order() -> Result<()> {
    with_servers(async |_, mut one, _two| {
        one.start(settings()).await?;
        let mut client = one.client().await?;
        // Request n appends event n to `a`, whose Milestone n - 1 holds event n - 1.
        for n in 1..=50u64 {
            client.send(request(&[("a", n - 1, n - 1, &[n])])).await?;
        }
        let cases: [(_, &str); 9] = [
            // Built on an event that `a` does not have, so `b` stays as it was.
            (
                request(&[("a", 50, 49, &[51]), ("b", 0, 0, &[100])]),
                "conflict",
            ),
            // Built on the one that failed.
            (request(&[("a", 51, 51, &[52])]), "conflict"),
            (b"not a request".to_vec(), "malformed"),
            (request(&[("nowhere", 0, 0, &[53])]), "flow_not_found"),
            (
                request(&[("a", 50, 50, &[]), ("nowhere", 0, 0, &[53])]),
                "flow_not_found",
            ),
            (request(&[("a", 50, 50, &[51, 52]), ("b", 0, 0, &[])]), "ok"),
            (request(&[("b", 0, 0, &[]), ("a", 52, 52, &[])]), "ok"),
            (request(&[("b", 0, 0, &[101]), ("a", 52, 52, &[53])]), "ok"),
            (request(&[("a", 52, 52, &[])]), "conflict"),
        ];
        for (bytes, _) in &cases {
            client.send(bytes.clone()).await?;
        }
        let mut published = BigUint::ZERO;
        let mut answers = vec![];
        for n in 0..50 + cases.len() {
            let answer = client.answer().await?.context("channel ended")?;
            let expected = n.checked_sub(50).map_or("ok", |n| cases[n].1);
            assert_eq!(answer.code(), expected, "request {n}: {answer:?}");
            assert_eq!(answer.latest.is_some(), expected == "conflict");
            let milestone = answer.milestone();
            assert!(milestone >= published, "a reply went back in time");
            published = milestone;
            answers.push(answer);
        }
        assert!(published < 50u8.into(), "no requests shared an event");
        assert_eq!(
            answers[50].latest(),
            BTreeMap::from([("a", at(50, 50)), ("b", at(0, 0))])
        );
        assert_eq!(answers[58].latest()["a"], at(53, 53));
        Ok(())
    })
}

/// Another server may create a Flow, or append to it, at any time.
#[test]
fn answers_account_for_other_servers() -> Result<()> {
    with_servers(async |_, mut one, mut two| {
        one.start(settings()).await?;
        two.start(settings()).await?;
        let (mut first, mut second) = (one.client().await?, two.client().await?);
        let created = request(&[("c", 0, 0, &[1])]);
        assert_eq!(first.ask(created.clone()).await?.code(), "flow_not_found");
        commit(&two.bucket, "c").await?;
        assert_eq!(first.ask(created).await?.code(), "ok");

        // Nothing told the second server; null feeds alone create no event to prove it.
        let stale = second.ask(request(&[("c", 0, 0, &[])])).await?;
        assert_eq!(stale.code(), "conflict");
        assert_eq!(stale.latest()["c"], at(1, 1));
        assert_eq!(second.ask(request(&[("c", 1, 1, &[])])).await?.code(), "ok");

        // The first server's event lands, and before it hears so the second
        // appends another. A null feed that follows must see both.
        one.when(|held| {
            if is_event(held) {
                Action::Hold
            } else {
                Action::Serve
            }
        });
        first.send(request(&[("c", 1, 1, &[2])])).await?;
        let landed = one.held().await.land();
        assert_eq!(
            second.ask(request(&[("c", 2, 2, &[3])])).await?.code(),
            "ok"
        );
        first.send(request(&[("c", 2, 2, &[])])).await?;
        // Give a server that would answer early the time to.
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(landed);
        assert_eq!(first.answer().await?.unwrap().code(), "ok");
        let behind = first.answer().await?.unwrap();
        assert_eq!(behind.code(), "conflict");
        assert_eq!(behind.latest()["c"], at(3, 3));
        Ok(())
    })
}

/// A Jet that loses a race answers `stopped`, closes, and leaves its Basin running.
#[test]
fn a_jet_that_loses_a_race_stops_alone() -> Result<()> {
    with_servers(async |_, mut one, mut two| {
        one.start(settings()).await?;
        two.start(settings()).await?;
        let (mut first, mut second) = (one.client().await?, two.client().await?);
        let mut idle = one.client().await?;
        assert_eq!(idle.ask(request(&[("b", 0, 0, &[])])).await?.code(), "ok");

        one.when(|held| {
            if is_event(held) {
                Action::Hold
            } else {
                Action::Serve
            }
        });
        first.send(request(&[("a", 0, 0, &[1])])).await?;
        let lost = one.held().await;
        first.send(request(&[("a", 1, 1, &[2])])).await?;
        assert_eq!(
            second.ask(request(&[("a", 0, 0, &[3])])).await?.code(),
            "ok"
        );
        lost.serve();
        assert_eq!(first.answer().await?.unwrap().code(), "stopped");
        // The rest get the same, or nothing.
        while let Ok(Some(answer)) = first.answer().await {
            assert_eq!(answer.code(), "stopped");
        }
        one.ended().await?;
        timeout(PATIENCE, first.socket.closed()).await?.ok();
        timeout(PATIENCE, idle.socket.closed()).await?.ok();
        assert!(one.client().await.is_err(), "a stopped Jet took a client");

        let (reply, revisions) = oneshot::channel();
        let flows = vec!["a".into()];
        let lookup = super::super::Message::Revisions { flows, reply };
        assert!(one.process().basin.send(lookup).await.is_ok());
        assert_eq!(timeout(PATIENCE, revisions).await??.len(), 1);
        assert_eq!(
            second.ask(request(&[("a", 1, 3, &[4])])).await?.code(),
            "ok"
        );
        Ok(())
    })
}

/// `stopped` leaves the outcome open; resending the request settles it.
#[test]
fn resending_a_request_settles_a_lost_reply() -> Result<()> {
    for store in [true, false] {
        with_servers(async |_, mut one, _two| {
            one.start(settings()).await?;
            let mut client = one.client().await?;
            one.when(move |held| {
                if is_event(held) {
                    Action::Fail { store }
                } else {
                    Action::Serve
                }
            });
            let sent = request(&[("a", 0, 0, &[1, 2])]);
            assert_eq!(client.ask(sent.clone()).await?.code(), "stopped");
            one.ended().await?;
            one.crash();
            one.when(|_| Action::Serve);
            one.start(settings()).await?;
            let again = one.client().await?.ask(sent).await?;
            if store {
                assert_eq!(again.code(), "conflict");
                assert_eq!(again.latest()["a"], at(2, 2));
            } else {
                assert_eq!(again.code(), "ok");
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Told to stop, a Jet answers what it had taken and ends its channels.
#[test]
fn a_jet_told_to_stop_finishes_what_it_took() -> Result<()> {
    with_servers(async |_, mut one, _two| {
        one.start(settings()).await?;
        let (mut client, mut idle) = (one.client().await?, one.client().await?);
        assert_eq!(idle.ask(request(&[("b", 0, 0, &[])])).await?.code(), "ok");
        one.when(|held| {
            if is_event(held) {
                Action::Hold
            } else {
                Action::Serve
            }
        });
        client.send(request(&[("a", 0, 0, &[1])])).await?;
        let last = one.held().await;
        one.process().stop.send_replace(true);
        assert!(
            idle.answer().await?.is_none(),
            "an idle channel stayed open"
        );
        last.serve();
        assert_eq!(client.answer().await?.unwrap().code(), "ok");
        assert!(client.answer().await?.is_none());
        one.ended().await
    })
}

/// Every object S3 holds of a Flow's sequence, by its Milestone order.
fn sequence(
    fake: &Fake,
    sequence: &str,
    flow: &str,
) -> Vec<(String, Vec<u8>, BTreeMap<String, String>)> {
    let store = fake.store();
    let mut found: Vec<_> = store
        .objects
        .iter()
        .filter(|(key, _)| {
            key.strip_prefix(FLOWS)
                .and_then(|key| key.strip_prefix(flow)?.strip_prefix('/'))
                .is_some_and(|key| key.split('/').nth(1) == Some(sequence))
        })
        .map(|(key, object)| {
            let meta = object.meta.iter().cloned().collect();
            (key.clone(), object.bytes.clone(), meta)
        })
        .collect();
    // Complemented Milestones sort latest first.
    found.reverse();
    found
}

/// Check that each Flow's Timeline holds exactly these events, as `docs/` has them.
fn check_copies(fake: &Fake, flows: &BTreeMap<&str, Vec<u64>>) -> Result<()> {
    for (flow, events) in flows {
        let copies = sequence(fake, "timeline", flow);
        assert_eq!(copies.len(), events.len(), "copies of {flow}");
        let (mut coordinate, mut crc32c) = (0, 0);
        for (index, ((key, bytes, meta), n)) in copies.iter().zip(events).enumerate() {
            let (id, expected) = event(*n);
            assert_eq!(bytes, &expected);
            let revision: Uuid = key.split('/').nth(3).context("no revision")?.parse()?;
            assert_eq!(
                key,
                &flow_copies::key(flow, &revision, &(index + 1).into())?
            );
            let after = checksum::append(crc32c, bytes);
            let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
            let expected = [
                ("update-id", hex),
                ("sha384", format!("{:x}", Sha384::digest(bytes))),
                ("coordinate", coordinate.to_string()),
                ("base-crc32c", checksum::format(crc32c)),
                ("crc32c", checksum::format(after)),
            ]
            .map(|(name, value)| (format!("x-amz-meta-{name}"), value));
            assert_eq!(meta, &BTreeMap::from(expected), "{key}");
            coordinate += bytes.len();
            crc32c = after;
        }
    }
    Ok(())
}

/// Client events that this event's `commitkernel` covers and no Flow holds yet.
fn uncopied_by(fake: &Fake, bytes: &[u8]) -> Result<Vec<String>> {
    let event::Entry::Wal { kernels, .. } = event::decode_entry(bytes)? else {
        bail!("not a journaled edit");
    };
    let mut events = BTreeMap::<String, usize>::new();
    for kernel in kernels {
        let covered: u64 = kernel.graph.milestone.parse()?;
        let store = fake.store();
        for milestone in 1..=covered {
            let key = timeline::key(Reservoir::Jet, &milestone.into())?;
            let event::Entry::Wal { deltas, .. } = event::decode_entry(&store.objects[&key].bytes)?
            else {
                bail!("not a journaled edit");
            };
            for (flow, _, appended) in deltas.iter().flat_map(Request::appends) {
                *events.entry(flow.clone()).or_default() += appended.count();
            }
        }
    }
    let missing = events.into_iter().filter_map(|(flow, count)| {
        let copied = sequence(fake, "timeline", &flow).len();
        (copied < count).then(|| format!("{flow}: {copied} of {count}"))
    });
    Ok(missing.collect())
}

fn anchors(fake: &Fake) -> usize {
    let prefix = Reservoir::Jet.epilogue();
    let store = fake.store();
    store
        .objects
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .count()
}
async fn until(what: &str, mut done: impl FnMut() -> bool) -> Result<()> {
    let waited = timeout(PATIENCE, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    waited.await.with_context(|| format!("no {what}"))
}
fn backing_up() -> Settings {
    Settings {
        backup_interval: Duration::from_millis(10),
        ..settings()
    }
}

/// Crash a backup at its write `step`, before it lands or after. The next server must
/// finish it. Returns whether the backup finished first.
fn crash_backup(step: usize, lands: bool) -> Result<bool> {
    let mut finished = false;
    with_servers(async |fake, mut one, _two| {
        one.start(settings()).await?;
        let mut client = one.client().await?;
        for sent in [
            request(&[("a", 0, 0, &[1, 2]), ("b", 0, 0, &[])]),
            request(&[("a", 2, 2, &[3]), ("b", 0, 0, &[10])]),
        ] {
            assert_eq!(client.ask(sent).await?.code(), "ok");
        }
        one.crash();

        let copied = BTreeMap::from([("a", vec![1, 2, 3]), ("b", vec![10])]);
        let mut writes = 0;
        one.when(move |held| {
            writes += usize::from(held.kind == Kind::PutNew);
            if held.kind == Kind::PutNew && writes == step + 1 {
                Action::Hold
            } else {
                Action::Serve
            }
        });
        one.start(backing_up()).await?;
        let crashed = tokio::select! {
            held = one.held.recv() => held,
            done = until("anchor", || anchors(&fake) > 0) => { done?; None }
        };
        match crashed {
            Some(held) if lands => drop(held.land()),
            Some(_) => {}
            None => finished = true,
        }
        one.crash();
        one.when(|_| Action::Serve);
        one.start(backing_up()).await?;
        until("anchor", || anchors(&fake) > 0).await?;
        check_copies(&fake, &copied)?;

        // Later backups continue each Flow's coordinates, also after a restart.
        let before = anchors(&fake);
        let more = request(&[("a", 3, 3, &[4, 5]), ("b", 1, 10, &[])]);
        assert_eq!(one.client().await?.ask(more).await?.code(), "ok");
        until("copies", || sequence(&fake, "timeline", "a").len() == 5).await?;
        until("later anchor", || anchors(&fake) > before).await?;
        check_copies(
            &fake,
            &BTreeMap::from([("a", vec![1, 2, 3, 4, 5]), ("b", vec![10])]),
        )
    })?;
    Ok(finished)
}

/// A backup survives a crash at any of its writes, and `commitkernel` never covers
/// events before their copies exist.
#[test]
fn backups_copy_events_before_they_commit() -> Result<()> {
    const WIDTH: usize = 4;
    for first in (0..).step_by(WIDTH) {
        let finished = std::thread::scope(|scope| {
            let cases = (first..first + WIDTH).flat_map(|step| [(step, false), (step, true)]);
            let cases: Vec<_> = cases
                .map(|(step, lands)| {
                    let case = scope.spawn(move || crash_backup(step, lands));
                    (step, lands, case)
                })
                .collect();
            let mut finished = None;
            for (step, lands, case) in cases {
                let case = case.join().expect("case panicked");
                if case.with_context(|| format!("write {step}, lands: {lands}"))? {
                    finished = finished.or(Some(step));
                }
            }
            Ok::<_, anyhow::Error>(finished)
        })?;
        if let Some(writes) = finished {
            assert!(writes > 4, "the backup made only {writes} writes");
            return Ok(());
        }
    }
    unreachable!()
}

/// A copy that exists already must be the same event, or the backup waits.
#[test]
fn backups_never_accept_another_event_as_their_copy() -> Result<()> {
    with_servers(async |fake, mut one, _two| {
        one.start(settings()).await?;
        let sent = request(&[("a", 0, 0, &[1, 2])]);
        assert_eq!(one.client().await?.ask(sent).await?.code(), "ok");
        one.crash();
        let basin = timeline::recover(&Site::basin(&one.bucket)).await?;
        let revision = basin.flow_revision("a")?.context("no revision")?;
        let key = flow_copies::key("a", &revision, &2u8.into())?;
        // The copy lands with its metadata, but holds something else when checked.
        let (tries, tried) = watch::channel(0);
        let store = fake.clone();
        one.when(move |held| {
            if held.key != key {
                return Action::Serve;
            }
            if held.kind == Kind::PutNew {
                tries.send_modify(|tries| *tries += 1);
                return Action::Fail { store: true };
            }
            store.store().objects.get_mut(&key).unwrap().bytes = event(9).1;
            Action::Serve
        });
        one.start(backing_up()).await?;
        until("retry", || *tried.borrow() > 2).await?;
        assert_eq!(anchors(&fake), 0);
        Ok(())
    })
}

/// BulkOrders of a Flow's events are best effort: without them backups still finish.
#[test]
fn flow_analogues_never_hold_up_a_backup() -> Result<()> {
    for fails in [false, true] {
        with_servers(async |fake, mut one, _two| {
            one.when(move |held| {
                let order = held.key.starts_with(FLOWS) && held.key.contains("/analogue/");
                if fails && order {
                    Action::Hold
                } else {
                    Action::Serve
                }
            });
            let analogue = analogue::Config {
                max_age: Duration::from_secs(3600),
                ..settings().analogue
            };
            one.start(settings()).await?;
            let sent = request(&[("a", 0, 0, &[1, 2, 3]), ("b", 0, 0, &[4])]);
            assert_eq!(one.client().await?.ask(sent).await?.code(), "ok");
            one.crash();
            one.start(Settings {
                analogue,
                ..backing_up()
            })
            .await?;
            until("anchor", || anchors(&fake) > 0).await?;
            check_copies(
                &fake,
                &BTreeMap::from([("a", vec![1, 2, 3]), ("b", vec![4])]),
            )?;
            if fails {
                assert!(sequence(&fake, "analogue", "a").is_empty());
                return Ok(());
            }
            until("BulkOrder", || !sequence(&fake, "analogue", "a").is_empty()).await?;
            let orders = sequence(&fake, "analogue", "a");
            let (key, bytes, meta) = &orders[0];
            let prefix = &key[..key.find("/analogue/").unwrap() + "/analogue/".len()];
            let order = analogue::Order::from_key(prefix, key)?;
            assert_eq!((order.lowest, order.highest), (1u8.into(), 4u8.into()));
            let (index, footer) = analogue::footer(bytes)?;
            let events: Vec<_> = [1, 2, 3].iter().flat_map(|&n| event(n).1).collect();
            assert_eq!(bytes[..footer.start], events);
            assert_eq!(index.coordinate, BigUint::ZERO);
            assert_eq!(meta["x-amz-meta-base-crc32c"], checksum::format(0));
            assert_eq!(
                meta["x-amz-meta-crc32c"],
                checksum::format(checksum::append(0, &events))
            );
            Ok(())
        })?;
    }
    Ok(())
}
