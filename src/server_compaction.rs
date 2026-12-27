//! Compacting Flows: the API, and the rounds that the Basin's leader works through.
use crate::{
    server_auth::{Caller, Half, Seat},
    server_role::Role,
    *,
};
use basinsync::{
    auth::Gate,
    compaction::{self, Command, Progress, Step, Task},
    flow_orders,
    follower::Message as Tuple,
};
use num_bigint::BigUint;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};
use tokio::{
    sync::Notify,
    task::JoinSet,
    time::{Instant, timeout},
};

#[cfg(test)]
pub(crate) mod tests;

/// How often to look whether a round can begin.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 3000 });
/// How often to tell the Jet again what to let go of, and to look whether it has.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 1000 });
const GLANCE: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 100 });
/// How long to stay with one Flow for the Jet's sake.
const PATIENCE: Duration = Duration::from_secs(30);
/// Markers to replace before what they retain is released.
const MARKERS: usize = 64;

// The API.

/// A request to compact a Flow, or if it gives no Viewpoint, to say how far that has come.
pub struct Queued {
    key: Option<Presented>,
    flow: String,
    viewpoint: Option<Viewpoint>,
    reply: oneshot::Sender<ApiReply<Compacting>>,
    trace: obs::Submission,
}
impl Queued {
    pub fn writes(&self) -> bool {
        self.viewpoint.is_some()
    }
    pub fn span(&self) -> tracing::Span {
        self.trace.span.clone()
    }
    pub fn reject(self, prefix: &timeline::Prefix) {
        let open = !self.reply.is_closed();
        self.trace.finish("failed", prefix.milestone(), open);
        let _ = self.reply.send(observed(Err(stopped()), prefix));
    }
}

#[derive(Serialize)]
pub struct Compacting {
    compaction: Shown,
}
#[derive(Serialize)]
struct Shown {
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    requested: Viewpoint,
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    viewpoint: Viewpoint,
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    finished: Viewpoint,
    #[serde(serialize_with = "basinsync::json0::serialize_optional_viewpoint")]
    locked: Option<Viewpoint>,
}
impl From<Progress> for Compacting {
    fn from(progress: Progress) -> Self {
        let Progress {
            requested,
            viewpoint,
            finished,
            locked,
        } = progress;
        Self {
            compaction: Shown {
                requested,
                viewpoint,
                finished,
                locked,
            },
        }
    }
}

/// Refuses a Viewpoint after the Flow's latest.
#[derive(Clone, Serialize)]
pub struct ViewpointTooHigh {
    #[serde(flatten)]
    error: ApiError,
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    latest: Viewpoint,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    #[serde(deserialize_with = "basinsync::json0::deserialize_text")]
    flow: String,
    #[serde(deserialize_with = "basinsync::json0::deserialize_viewpoint")]
    viewpoint: Viewpoint,
}

async fn ask(
    term: &server_role::Term<Message>,
    Caller(key): Caller,
    (flow, viewpoint): (&str, Option<Viewpoint>),
) -> Result<ApiReply<Compacting>, Failure> {
    let flow = event::normalize_flow(flow).map_err(Failure::bad)?;
    let shown = viewpoint.clone().unwrap_or_else(Viewpoint::first);
    basinsync::epilogue::check_flow_key(&flow, &shown).map_err(Failure::bad)?;
    tracing::Span::current().record("flow", &flow);
    if let Some(viewpoint) = &viewpoint {
        if viewpoint.is_none() {
            return Err(Failure::bad("Viewpoints begin at one"));
        }
        tracing::Span::current().record("viewpoint", viewpoint.decimal());
    }
    let (reply, answer) = oneshot::channel();
    let queued = Queued {
        key,
        flow,
        viewpoint,
        reply,
        trace: obs::Submission::new("compaction"),
    };
    let sent = term.queue()?.send(Message::Compactions(queued)).await;
    sent.map_err(|_| stopped())?;
    answer.await.map_err(|_| stopped())
}

pub async fn request(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    body: axum::extract::Request,
) -> Response {
    let result = async {
        let body = Bytes::from_request(body, &app)
            .await
            .map_err(|e| Failure::new(e.status(), "invalid_request", "invalid request body"))?;
        let asked: Asked = serde_json::from_slice(&body)
            .map_err(|_| Failure::bad("invalid compaction request"))?;
        ask(&term, caller, (&asked.flow, Some(asked.viewpoint))).await
    };
    app.respond(StatusCode::ACCEPTED, result.await)
}

pub async fn status(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    query: Result<Query<FlowQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let Query(query) =
            query.map_err(|error| Failure::new(error.status(), "invalid_query", error))?;
        ask(&term, caller, (&query.flow, None)).await
    };
    app.respond(StatusCode::OK, result.await)
}

pub fn not_found(flow: &str) -> Failure {
    let message = format!("nothing has created Flow {flow:?}");
    Failure::new(StatusCode::NOT_FOUND, "flow_not_found", message)
}

/// Say how far a Flow's compaction has come.
pub fn tell(state: &timeline::State, request: Queued) -> Result<()> {
    let flow = &request.flow;
    let result = match state.flow_revision(flow)? {
        None => Err(not_found(flow)),
        Some(_) => Ok(state.compaction(flow)?.into()),
    };
    request.answer(result, &state.prefix());
    Ok(())
}
impl Queued {
    pub fn needs(&self) -> (Option<Presented>, String) {
        (self.key.clone(), format!("flow:{}", self.flow))
    }
    pub fn answer(self, result: Result<Compacting, Failure>, prefix: &timeline::Prefix) {
        let outcome = if result.is_ok() { "ok" } else { "rejected" };
        let open = !self.reply.is_closed();
        self.trace.finish(outcome, prefix.milestone(), open);
        let _ = self.reply.send(observed(result, prefix));
    }
}

/// What a request comes to, and what answers it once that is published.
pub struct Decided<T> {
    pub prepared: Option<timeline::Prepared>,
    pub result: Result<T, Failure>,
    pub reply: oneshot::Sender<ApiReply<T>>,
    pub trace: obs::Submission,
}
/// Decide a request to compact a Flow, in its turn.
pub fn decide(
    stager: &mut timeline::Stager,
    gate: &Gate,
    request: Queued,
    recheck: Duration,
) -> Decided<Compacting> {
    let Queued {
        key,
        flow,
        viewpoint,
        reply,
        trace,
    } = request;
    let mut prepared = None;
    let failed = |error: anyhow::Error| {
        Failure::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "transaction_failed",
            format!("{error:#}"),
        )
    };
    let decide = || {
        let object = format!("flow:{flow}");
        gate.decide(stager.auth(), key.as_ref(), [("admin", object.as_str())])?;
        let latest = stager.known(&flow).map_err(failed)?;
        let latest = latest.ok_or_else(|| not_found(&flow))?;
        let viewpoint = viewpoint.ok_or_else(|| Failure::bad("no Viewpoint"))?;
        if viewpoint > latest {
            return Err(Failure::TooHigh(ViewpointTooHigh {
                error: ApiError {
                    error: "viewpoint_too_high",
                    message: "the Flow has no such marker yet".into(),
                },
                latest,
            }));
        }
        let command = compaction::after(recheck).and_then(|recheck| {
            Ok(Command {
                flow: flow.clone(),
                step: Step::Ask { viewpoint, recheck },
                at: cleanup::now()?,
                edge_limit: 1,
            })
        });
        prepared = command
            .and_then(|command| stager.prepare_compaction(&command))
            .map_err(failed)?;
        Ok(stager.compaction(&flow).map_err(failed)?.into())
    };
    let result = decide();
    Decided {
        prepared,
        result,
        reply,
        trace,
    }
}

// The rounds.

/// Flows of which a sweep ended, whose late uploads are to be looked for.
#[derive(Default)]
pub struct Swept {
    flows: Mutex<BTreeSet<String>>,
    bell: Notify,
}
impl Swept {
    pub fn add(&self, flows: BTreeSet<String>) {
        if !flows.is_empty() {
            self.flows.lock().unwrap().extend(flows);
            self.bell.notify_one();
        }
    }
}

/// What working through the rounds takes.
#[derive(Clone)]
pub struct Rounds {
    pub bucket: Site,
    pub seat: Seat,
    pub snapshots: watch::Receiver<Option<timeline::Snapshot>>,
    pub queue: mpsc::Sender<Message>,
    pub config: server_pipeline::CleanupConfig,
}
/// When to work on a Flow again, if there is more to do.
type Again = Option<Duration>;

impl Rounds {
    /// Work through what is due until dropped. Every step may be repeated.
    pub async fn run(self, swept: Arc<Swept>) {
        let rounds = Arc::new(self);
        let concurrency = rounds.config.concurrency;
        let mut running = JoinSet::<(String, Result<Again>)>::new();
        let mut busy = BTreeSet::new();
        let mut waits = BTreeMap::<String, Instant>::new();
        loop {
            tokio::select! {
                Some(ended) = running.join_next() => match ended {
                    Ok((flow, result)) => {
                        busy.remove(&flow);
                        let again = result.unwrap_or_else(|error| {
                            tracing::warn!(%flow, error = format!("{error:#}"), "compaction will retry");
                            Some(LOOK)
                        });
                        if let Some(again) = again {
                            waits.insert(flow, Instant::now() + again);
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, "compaction panicked");
                        return;
                    }
                },
                () = tokio::time::sleep(rounds.config.interval) => {}
                () = swept.bell.notified() => {}
            }
            let now = Instant::now();
            waits.retain(|_, until| *until > now);
            let room = concurrency.saturating_sub(busy.len());
            let late: Vec<_> = {
                let mut flows = swept.flows.lock().unwrap();
                // A round looks for itself, and once more after it.
                flows.retain(|flow| !busy.contains(flow));
                let some: Vec<_> = flows.iter().take(room).cloned().collect();
                flows.retain(|flow| !some.contains(flow));
                some
            };
            for flow in late {
                busy.insert(flow.clone());
                let rounds = rounds.clone();
                running.spawn(async move {
                    rounds.tidy(&flow, None).await;
                    (flow, Ok(None))
                });
            }
            let room = concurrency.saturating_sub(busy.len());
            let Some(snapshot) = rounds.snapshots.borrow().clone() else {
                continue;
            };
            let skip: BTreeSet<_> = busy.iter().chain(waits.keys()).cloned().collect();
            let due = tokio::task::spawn_blocking(move || {
                compaction::due(&snapshot, room, |flow| !skip.contains(flow))
            });
            let due = match due
                .await
                .context("compaction scan panicked")
                .and_then(|r| r)
            {
                Ok(due) => due,
                Err(error) => {
                    tracing::warn!(error = format!("{error:#}"), "no compaction tasks read");
                    continue;
                }
            };
            for task in due {
                busy.insert(task.flow.clone());
                let rounds = rounds.clone();
                running.spawn(async move {
                    let result = obs::measured("compaction", "userspace", rounds.work(&task)).await;
                    (task.flow, result)
                });
            }
        }
    }

    fn snapshot(&self) -> Result<timeline::Snapshot> {
        self.snapshots.borrow().clone().context("no Basin yet")
    }
    /// Publish one step.
    async fn take(&self, flow: &str, step: Step) -> Result<()> {
        let command = Command {
            flow: flow.into(),
            step,
            at: cleanup::now()?,
            edge_limit: self.config.edges,
        };
        let (reply, complete) = oneshot::channel();
        let message = Message::Compaction { command, reply };
        (self.queue.send(message).await)
            .ok()
            .context("the Basin stopped")?;
        complete.await.context("compaction publication stopped")?
    }

    async fn work(&self, task: &Task) -> Result<Again> {
        let flow = task.flow.as_str();
        if !task.progress.begun() {
            if task.progress.goal() <= &task.progress.finished {
                self.tidy(flow, Some(task)).await;
                let prioritized = task.prioritized.clone();
                let step = match task.progress.requested <= task.progress.finished {
                    true => Step::Forget { prioritized },
                    false => Step::Wait { prioritized },
                };
                self.take(flow, step).await?;
                return Ok(None);
            }
            match compaction::prepare(&self.bucket, &self.snapshot()?, task).await? {
                Some(begin) => self.take(flow, begin).await?,
                None => return Ok(Some(LOOK)),
            }
        }
        let place = (flow, &task.revision);
        // Unless another request came first.
        let Some(left) = compaction::left(&self.snapshot()?, flow, MARKERS)? else {
            return Ok(None);
        };
        if left.covers > BigUint::ZERO {
            if !self.let_go(flow, &left.covers).await? {
                return Ok(Some(LOOK));
            }
            compaction::delete_orders(&self.bucket, place, &left.covers, false).await?;
        }
        loop {
            let Some(left) = compaction::left(&self.snapshot()?, flow, MARKERS)? else {
                return Ok(None);
            };
            if left.leases {
                self.take(flow, Step::Leases).await?;
                continue;
            }
            let Some(last) = left.markers.last() else {
                break;
            };
            for viewpoint in &left.markers {
                compaction::retire(&self.bucket, flow, &task.revision, viewpoint).await?;
            }
            loop {
                let through = last.clone();
                self.take(flow, Step::Markers { through }).await?;
                let left = compaction::left(&self.snapshot()?, flow, 1)?;
                let next = left.and_then(|left| left.markers.into_iter().next());
                if next.is_none_or(|next| next > *last) {
                    break;
                }
            }
        }
        let recheck = compaction::after(self.config.recheck)?;
        self.take(flow, Step::Finish { recheck }).await?;
        Ok(None)
    }

    /// What this server's Jet state has, once there is one.
    async fn jet(&self) -> Result<Half> {
        let mut jet = self.seat.jet.clone();
        let half = timeout(PATIENCE, jet.wait_for(Option::is_some)).await;
        let half = half.context("no Jet yet")?.context("no Jet")?;
        half.clone().context("no Jet")
    }
    /// Have the Jet let go of a Flow's events through `through`, and tell whether it has.
    async fn let_go(&self, flow: &str, through: &BigUint) -> Result<bool> {
        let jet = self.jet().await?;
        let deadline = Instant::now() + PATIENCE;
        let mut told = None::<Instant>;
        while Instant::now() < deadline {
            if compacted(&jet, flow)?.is_some_and(|compacted| compacted >= *through) {
                return Ok(true);
            }
            if told.is_none_or(|told| told.elapsed() >= AGAIN) {
                // One that has been replaced learns of it only when it writes or looks, and
                // may lack the very events that it is to let go of.
                let looks = told.replace(Instant::now()).is_some();
                let tell = async {
                    push(&jet, flow, through).await?;
                    if looks {
                        jet.route.look_up(vec![]).await?;
                    }
                    anyhow::Ok(())
                };
                match timeout(AGAIN, tell).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::debug!(%flow, error = format!("{error:#}"), "the Jet was not told what to compact");
                    }
                    Err(_) => tracing::debug!(%flow, "the Jet did not hear what to compact"),
                }
            }
            tokio::time::sleep(GLANCE).await;
        }
        Ok(false)
    }
    /// Look once for BulkOrders that came back after they were deleted.
    async fn tidy(&self, flow: &str, task: Option<&Task>) {
        let look = async {
            let revision = match task {
                Some(task) => task.revision,
                None => self.snapshot()?.flow_revision(flow)?.context("no Flow")?,
            };
            // What the Jet still has may be in one of them alone.
            let Some(through) = compacted(&self.jet().await?, flow)? else {
                return Ok(0);
            };
            if through == BigUint::ZERO {
                return Ok(0);
            }
            compaction::delete_orders(&self.bucket, (flow, &revision), &through, true).await
        };
        match look.await {
            Ok(0) => {}
            Ok(late) => tracing::info!(%flow, late, "deleted BulkOrders that had come back"),
            Err(error) => {
                let error: anyhow::Error = error;
                tracing::debug!(%flow, error = format!("{error:#}"), "no look for late BulkOrders");
            }
        }
    }
}

/// Through which event the Jet has let go of a Flow, by this server's state of it.
fn compacted(jet: &Half, flow: &str) -> Result<Option<BigUint>> {
    let snapshot = jet.snapshots.borrow().clone();
    match snapshot {
        Some(snapshot) => flow_orders::let_go(&snapshot, flow),
        None => Ok(None),
    }
}

/// Tell whoever leads the Jet what to let go of, which says nothing back.
async fn push(jet: &Half, flow: &str, milestone: &BigUint) -> Result<()> {
    let (flow, milestone) = (flow.to_owned(), milestone.clone());
    match &jet.route.current().role {
        Role::Leading(_) => jet.wanted.add(flow, milestone),
        Role::Following(link, _) => {
            let (mut send, _recv) = link.open().await?;
            let tuple = Tuple::Compactflow { flow, milestone };
            send.write_all(&tuple.encode()?).await?;
            send.finish()?;
        }
        Role::Seeking(_) | Role::Stopped => bail!("no Jet leader"),
    }
    Ok(())
}
