//! The API for branches of Flows, and the locks that they have on their sources.
use crate::{
    server_auth::Caller,
    server_compaction::{Decided, not_found},
    *,
};
use basinsync::{
    auth::Gate,
    branching::{self, Command, Lock, Page, Refusal},
};
use num_bigint::BigUint;

#[cfg(test)]
mod tests;

/// Locks and peers that one answer has, and branches to look through for the latter.
const PAGE: usize = if cfg!(test) { 3 } else { 100 };

pub enum Asked {
    Branch(Command),
    Locks {
        source: String,
        after: Option<String>,
    },
    Peers {
        flow: String,
        after: Option<String>,
    },
}
impl Asked {
    fn needs(&self) -> Vec<(&'static str, String)> {
        let flow = |flow: &str| format!("flow:{flow}");
        match self {
            Self::Branch(command) => vec![
                ("reader", flow(&command.source)),
                ("brancher", flow(&command.source)),
                ("writer", flow(&command.destination)),
            ],
            Self::Locks { source, .. } => vec![("admin", flow(source))],
            Self::Peers { flow: id, .. } => vec![("reader", flow(id))],
        }
    }
    fn allowed(
        &self,
        gate: &Gate,
        auth: &basinsync::auth::Auth,
        key: Option<&Presented>,
    ) -> Result<(), Failure> {
        let needs = self.needs();
        let needs = needs
            .iter()
            .map(|(relation, object)| (*relation, object.as_str()));
        Ok(gate.decide(auth, key, needs)?)
    }
}
pub struct Queued {
    key: Option<Presented>,
    asked: Asked,
    reply: oneshot::Sender<ApiReply<Answer>>,
    trace: obs::Submission,
}

/// Text as JSON0 has it.
#[derive(Serialize)]
pub struct Text(#[serde(serialize_with = "basinsync::json0::serialize_text")] String);
fn texts(found: Vec<String>) -> Vec<Text> {
    found.into_iter().map(Text).collect()
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Answer {
    Branched {
        origin: Origin,
    },
    Locks {
        locks: Vec<Shown>,
        next: Option<Text>,
    },
    Peers {
        peers: Vec<Text>,
        next: Option<Text>,
    },
}
/// Where a branch came from.
#[derive(Serialize)]
pub struct Origin {
    #[serde(serialize_with = "basinsync::json0::serialize_text")]
    source: String,
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    viewpoint: Viewpoint,
    #[serde(serialize_with = "basinsync::json0::serialize_biguint")]
    milestone: BigUint,
    locked: bool,
}
impl From<branching::Origin> for Origin {
    fn from(origin: branching::Origin) -> Self {
        let branching::Origin {
            source,
            viewpoint,
            milestone,
            locked,
        } = origin;
        Self {
            source,
            viewpoint,
            milestone,
            locked,
        }
    }
}
#[derive(Serialize)]
pub struct Shown {
    #[serde(serialize_with = "basinsync::json0::serialize_text")]
    destination: String,
    #[serde(serialize_with = "basinsync::json0::serialize_viewpoint")]
    viewpoint: Viewpoint,
    #[serde(serialize_with = "basinsync::json0::serialize_biguint")]
    milestone: BigUint,
    #[serde(serialize_with = "basinsync::json0::serialize_text")]
    created: String,
}
impl From<Lock> for Shown {
    fn from(lock: Lock) -> Self {
        Self {
            destination: lock.destination,
            viewpoint: lock.viewpoint,
            milestone: lock.milestone,
            created: lock.created,
        }
    }
}

// Requests.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    #[serde(deserialize_with = "basinsync::json0::deserialize_text")]
    destination: String,
    #[serde(deserialize_with = "basinsync::json0::deserialize_text")]
    source: String,
    #[serde(deserialize_with = "basinsync::json0::deserialize_optional_milestone")]
    milestone: Option<BigUint>,
}
#[derive(Deserialize)]
pub struct Paged {
    flow: String,
    after: Option<String>,
}
type Queried<T> = Result<Query<T>, QueryRejection>;

fn known(flow: &str) -> Result<String, Failure> {
    let flow = event::normalize_flow(flow).map_err(Failure::bad)?;
    basinsync::epilogue::check_flow_key(&flow, &Viewpoint::first()).map_err(Failure::bad)?;
    Ok(flow)
}
async fn ask(
    term: &server_role::Term<Message>,
    Caller(key): Caller,
    asked: Asked,
) -> Result<ApiReply<Answer>, Failure> {
    let (reply, answer) = oneshot::channel();
    let queued = Queued {
        key,
        asked,
        reply,
        trace: obs::Submission::new("branching"),
    };
    let sent = term.queue()?.send(Message::Branches(queued)).await;
    sent.map_err(|_| stopped())?;
    answer.await.map_err(|_| stopped())
}

pub async fn branch(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    body: axum::extract::Request,
) -> Response {
    let result = async {
        let body = Bytes::from_request(body, &app)
            .await
            .map_err(|e| Failure::new(e.status(), "invalid_request", "invalid request body"))?;
        let asked: Branch =
            serde_json::from_slice(&body).map_err(|_| Failure::bad("invalid branch request"))?;
        let (destination, source) = (known(&asked.destination)?, known(&asked.source)?);
        tracing::Span::current().record("flow", &destination);
        let command = Command {
            found: found(&app, &source, asked.milestone.as_ref()).await?,
            at: cleanup::now().map_err(Failure::bad)?,
            destination,
            source,
            milestone: asked.milestone,
        };
        ask(&term, caller, Asked::Branch(command)).await
    };
    app.respond(StatusCode::CREATED, result.await)
}
/// What the source's BulkOrders have of what is asked for. That stays true.
async fn found(
    app: &App,
    source: &str,
    milestone: Option<&BigUint>,
) -> Result<Option<BigUint>, Failure> {
    if milestone == Some(&BigUint::ZERO) {
        return Ok(milestone.cloned());
    }
    let revisions = app.route.look_up(vec![source.into()]).await;
    let revisions = revisions.map_err(|_| stopped())?;
    let Some(revision) = revisions.get(source) else {
        return Ok(None);
    };
    let found = branching::find(&app.bucket, (source, revision), milestone).await;
    found.map_err(|error| {
        tracing::warn!(
            error = format!("{error:#}"),
            "unable to look for BulkOrders"
        );
        let message = "unable to tell which events have a BulkOrder; try again";
        Failure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "bucket_unavailable",
            message,
        )
    })
}

pub async fn locks(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    query: Queried<Paged>,
) -> Response {
    let result = async {
        let Query(Paged { flow, after }) = queried(query)?;
        let source = known(&flow)?;
        ask(&term, caller, Asked::Locks { source, after }).await
    };
    app.respond(StatusCode::OK, result.await)
}
pub async fn peers(
    State(app): State<Shared>,
    Extension(term): Current,
    Extension(caller): Extension<Caller>,
    query: Queried<Paged>,
) -> Response {
    let result = async {
        let Query(Paged { flow, after }) = queried(query)?;
        let flow = known(&flow)?;
        ask(&term, caller, Asked::Peers { flow, after }).await
    };
    app.respond(StatusCode::OK, result.await)
}
fn queried<T>(query: Queried<T>) -> Result<Query<T>, Failure> {
    query.map_err(|error| Failure::new(error.status(), "invalid_query", error))
}

// Answers.

fn refused(refusal: Refusal, command: &Command) -> Failure {
    let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;
    let (status, error, message) = match refusal {
        Refusal::NoSource => return not_found(&command.source),
        Refusal::Exists => (
            StatusCode::CONFLICT,
            "flow_exists",
            "the destination exists",
        ),
        Refusal::Compacted => (
            unprocessable,
            "compacted",
            "the source is compacted past that Milestone",
        ),
        Refusal::NoMilestone => (
            unprocessable,
            "milestone_not_found",
            "no BulkOrder of the source has that Milestone, and no marker covers just that",
        ),
    };
    Failure::new(status, error, message)
}

impl Queued {
    pub fn writes(&self) -> bool {
        matches!(self.asked, Asked::Branch(_))
    }
    pub fn span(&self) -> tracing::Span {
        self.trace.span.clone()
    }
    pub fn reject(self, prefix: &timeline::Prefix) {
        let open = !self.reply.is_closed();
        self.trace.finish("failed", prefix.milestone(), open);
        let _ = self.reply.send(observed(Err(stopped()), prefix));
    }
    pub fn answer(self, result: Result<Answer, Failure>, prefix: &timeline::Prefix) {
        let outcome = if result.is_ok() { "ok" } else { "rejected" };
        let open = !self.reply.is_closed();
        self.trace.finish(outcome, prefix.milestone(), open);
        let _ = self.reply.send(observed(result, prefix));
    }
    /// What a published state has to say.
    pub fn look(&self, gate: &Gate, state: &timeline::State) -> Result<Result<Answer, Failure>> {
        let key = self.key.as_ref();
        if let Err(refusal) = self.asked.allowed(gate, &state.auth, key) {
            return Ok(Err(refusal));
        }
        Ok(match &self.asked {
            Asked::Locks { source, after } => {
                let page = state.branch_locks(source, after.as_deref(), PAGE)?;
                Ok(Answer::Locks {
                    locks: page.found.into_iter().map(Into::into).collect(),
                    next: page.next.map(Text),
                })
            }
            Asked::Peers { flow, after } => {
                let readable = |peer: &str| {
                    let object = format!("flow:{peer}");
                    let needs = [("reader", object.as_str())];
                    gate.decide(&state.auth, key, needs).is_ok()
                };
                let Page { found, next } = state.peers(flow, after.as_deref(), PAGE, readable)?;
                Ok(Answer::Peers {
                    peers: texts(found),
                    next: next.map(Text),
                })
            }
            Asked::Branch(_) => anyhow::bail!("not only a look"),
        })
    }
    /// Decide a request that changes something, in its turn.
    pub fn decide(self, stager: &mut timeline::Stager, gate: &Gate) -> Decided<Answer> {
        let failed = |error: anyhow::Error| {
            Failure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transaction_failed",
                format!("{error:#}"),
            )
        };
        let mut prepared = None;
        let mut decide = || {
            self.asked.allowed(gate, stager.auth(), self.key.as_ref())?;
            let (change, answer) = match &self.asked {
                Asked::Branch(command) => {
                    let decided = stager.prepare_branch(command).map_err(failed)?;
                    let (change, origin) = decided.map_err(|refusal| refused(refusal, command))?;
                    let origin = origin.into();
                    (change, Answer::Branched { origin })
                }
                _ => return Err(failed(anyhow::anyhow!("nothing to decide"))),
            };
            prepared = Some(change);
            Ok(answer)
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
