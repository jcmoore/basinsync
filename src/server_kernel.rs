//! The API for compacting the Reservoirs themselves.
use crate::{
    server_auth::{Caller, Half},
    server_compaction::Decided,
    server_role::Role,
    *,
};
use basinsync::{
    auth::{DATASHED, Gate},
    follower::Message as Tuple,
    kernel::{
        Operation,
        compaction::{Progress, Step, reached},
    },
};
use num_bigint::BigUint;
use tokio::time::{Instant, timeout};

#[cfg(test)]
mod tests;

/// How long the Jet may take to have a request.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often to tell it again, and to look whether it has.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 1000 });
const GLANCE: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 100 });

/// A request to compact the Basin, or to say how far that has come.
pub struct Queued {
    key: Option<Presented>,
    ask: Option<Through>,
    reply: oneshot::Sender<ApiReply<Compacting>>,
    trace: obs::Submission,
}
/// Through which Milestone, or all that is published.
type Through = Option<BigUint>;

#[derive(Serialize)]
pub struct Compacting {
    compaction: Shown,
}
#[derive(Serialize)]
struct Shown {
    #[serde(serialize_with = "basinsync::json0::serialize_biguint")]
    requested: BigUint,
    #[serde(serialize_with = "basinsync::json0::serialize_biguint")]
    through: BigUint,
    #[serde(serialize_with = "basinsync::json0::serialize_biguint")]
    finished: BigUint,
}
impl From<Progress> for Compacting {
    fn from(progress: Progress) -> Self {
        Self {
            compaction: Shown {
                requested: progress.requested,
                through: progress.through,
                finished: progress.finished,
            },
        }
    }
}
fn too_high(latest: &BigUint) -> Failure {
    Failure::Beyond(MilestoneTooHigh {
        error: ApiError {
            error: "milestone_too_high",
            message: "the Reservoir has no such event yet".into(),
        },
        latest: latest.clone(),
    })
}

impl Queued {
    pub fn writes(&self) -> bool {
        self.ask.is_some()
    }
    pub fn span(&self) -> tracing::Span {
        self.trace.span.clone()
    }
    pub fn key(&self) -> Option<Presented> {
        self.key.clone()
    }
    pub fn reject(self, prefix: &timeline::Prefix) {
        let open = !self.reply.is_closed();
        self.trace.finish("failed", prefix.milestone(), open);
        let _ = self.reply.send(observed(Err(stopped()), prefix));
    }
    pub fn answer(self, result: Result<Progress, Failure>, prefix: &timeline::Prefix) {
        let outcome = if result.is_ok() { "ok" } else { "rejected" };
        let open = !self.reply.is_closed();
        self.trace.finish(outcome, prefix.milestone(), open);
        let _ = (self.reply).send(observed(result.map(Into::into), prefix));
    }
    /// Decide a request to compact the Basin, in its turn.
    pub fn decide(self, stager: &mut timeline::Stager, gate: &Gate) -> Decided<Compacting> {
        let mut prepared = None;
        let failed = |error: anyhow::Error| {
            let error = format!("{error:#}");
            Failure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transaction_failed",
                error,
            )
        };
        let decide = || {
            gate.decide(stager.auth(), self.key.as_ref(), [("admin", DATASHED)])?;
            let latest = stager.prefix().milestone().clone();
            let milestone = self.ask.flatten().unwrap_or_else(|| latest.clone());
            if milestone > latest {
                return Err(too_high(&latest));
            }
            let now = stager.compacted().map_err(failed)?;
            if milestone > now.requested {
                let ask = Operation::Compact(Step::Ask { milestone });
                prepared = Some(stager.prepare_kernel(ask).map_err(failed)?.0);
            }
            Ok(stager.compacted().map_err(failed)?.into())
        };
        let result = decide();
        Decided {
            prepared,
            result,
            reply: self.reply,
            trace: self.trace,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Which {
    Basin,
    Jet,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    reservoir: Which,
    #[serde(deserialize_with = "basinsync::json0::deserialize_optional_milestone")]
    milestone: Through,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Of {
    reservoir: Which,
}

async fn ask(
    app: &App,
    term: &server_role::Term<Message>,
    Caller(key): Caller,
    (which, ask): (Which, Option<Through>),
) -> Result<ApiReply<Compacting>, Failure> {
    let (reply, answer) = oneshot::channel();
    // For the Jet, this only says whether the caller may.
    let (ask, jet) = match which {
        Which::Basin => (ask, None),
        Which::Jet => (None, Some(ask)),
    };
    let queued = Queued {
        key,
        ask,
        reply,
        trace: obs::Submission::new("kernel_compaction"),
    };
    let sent = term.queue()?.send(Message::Kernels(queued)).await;
    sent.map_err(|_| stopped())?;
    let mut answer = answer.await.map_err(|_| stopped())?;
    if let (Ok(response), Some(ask)) = (&mut answer, jet) {
        response.body = ask_jet(app.jet.clone(), ask).await?.into();
    }
    Ok(answer)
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
            .map_err(|_| Failure::bad("invalid kernel compaction request"))?;
        let what = (asked.reservoir, Some(asked.milestone));
        ask(&app, &term, caller, what).await
    };
    app.respond(StatusCode::ACCEPTED, result.await)
}

pub async fn status(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    query: Result<Query<Of>, QueryRejection>,
) -> Response {
    let result = async {
        let Query(of) =
            query.map_err(|error| Failure::new(error.status(), "invalid_query", error))?;
        ask(&app, &term, caller, (of.reservoir, None)).await
    };
    app.respond(StatusCode::OK, result.await)
}

/// Have the Jet compacted, or only look, and say how far that has come by its own state.
async fn ask_jet(
    mut jet: watch::Receiver<Option<Half>>,
    ask: Option<Through>,
) -> Result<Progress, Failure> {
    let hand_over = async {
        let started = jet.wait_for(Option::is_some).await;
        let half = started.context("no Jet")?.clone();
        let jet = half.context("no Jet")?;
        let snapshot = jet.caught_up().await?;
        let latest = (snapshot.as_ref()).map_or(BigUint::ZERO, |s| s.prefix().milestone().clone());
        let now = |snapshot: Option<timeline::Snapshot>| match snapshot {
            Some(snapshot) => reached(&snapshot),
            None => Ok(Progress::default()),
        };
        let milestone = match ask {
            None => return Ok(Ok(now(snapshot)?)),
            Some(None) => latest,
            Some(Some(milestone)) if milestone > latest => return Ok(Err(too_high(&latest))),
            Some(Some(milestone)) => milestone,
        };
        let mut told = None::<Instant>;
        loop {
            let now = now(jet.snapshots.borrow().clone())?;
            if now.requested >= milestone {
                return Ok(Ok(now));
            }
            if told.is_none_or(|told| told.elapsed() >= AGAIN) {
                told = Some(Instant::now());
                if let Ok(Err(error)) = timeout(AGAIN, push(&jet, &milestone)).await {
                    tracing::debug!(
                        error = format!("{error:#}"),
                        "the Jet was not asked to compact"
                    );
                }
            }
            tokio::time::sleep(GLANCE).await;
        }
    };
    let failure = match timeout(PATIENCE, hand_over).await {
        Ok(Ok(result)) => return result,
        Ok(Err(error)) => {
            let error: anyhow::Error = error;
            format!("{error:#}")
        }
        Err(_) => "it takes too long".into(),
    };
    tracing::warn!(error = %failure, "the Jet did not answer about its compaction");
    let message = "the Jet did not answer; a request may still arrive";
    let status = StatusCode::SERVICE_UNAVAILABLE;
    Err(Failure::new(status, "jet_unavailable", message))
}

/// Ask whoever leads the Jet to compact it, which says nothing back.
async fn push(jet: &Half, milestone: &BigUint) -> Result<()> {
    let milestone = milestone.clone();
    match &jet.route.current().role {
        Role::Leading(reign) => hear(&reign.queue, milestone).await,
        Role::Following(link, _) => {
            let (mut send, _recv) = link.open().await?;
            let tuple = Tuple::Compactkernel { milestone };
            send.write_all(&tuple.encode()?).await?;
            send.finish()?;
        }
        Role::Seeking(_) | Role::Stopped => bail!("no Jet leader"),
    }
    Ok(())
}
/// Pass a request on to the Jet that this server leads.
pub async fn hear(queue: &mpsc::Sender<server_jet::Message>, milestone: BigUint) {
    let (reply, _) = oneshot::channel();
    let request = basinsync::kernel::Request {
        span: tracing::Span::current(),
        operation: Operation::Compact(Step::Ask { milestone }),
        reply,
    };
    let _ = queue
        .send(<server_jet::Message as server_pipeline::Work>::kernel(
            request,
        ))
        .await;
}
