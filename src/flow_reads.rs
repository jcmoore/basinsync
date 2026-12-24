//! Reading Flows from a Jet: the `readflow` command, what one version of the Jet's
//! databases has for it, and replies. Nothing here reads S3.
use crate::{
    auth::{Auth, Refusal},
    deltaflow::{Position, positive},
    event::{self, NAMESPACE},
    feeds::{self, Touched},
    flexbuffer::{self, Extension},
    flow_orders, lexidecimal,
    range_get::Access,
    spool::Spool,
    timeline::Snapshot,
    turso::{self, Rows, cow},
};
use anyhow::{Context, Result, ensure};
use flexbuffers::{FlexBufferType, Reader};
use num_bigint::BigUint;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex, OnceLock},
};
use turso_core::Value;
use uuid::Uuid;

pub const COMMAND: &str = "sts/0/databasin/readflow";
/// Bytes of events and update ids at which to end a reply that has them.
pub const SIZE: usize = 1 << 20;
/// Bytes of events that are kept for others who want them.
const SHORT: usize = 16 << 10;

/// What a client asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub flow: String,
    /// The last Milestone that the client has.
    pub after: BigUint,
    /// The last that it wants, or every one.
    pub through: Option<BigUint>,
    /// Whether it waits for events still to come.
    pub tail: bool,
}

fn milestone(reader: Reader<&[u8]>) -> Result<BigUint> {
    lexidecimal::decode(reader.get_str()?)?
        .to_biguint()
        .context("a Milestone cannot be negative")
}

impl Request {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let tuple = flexbuffer::root(bytes)?.get_vector()?;
        ensure!(
            tuple.len() == 4
                && flexbuffer::read(tuple.index(0)?)?
                    == Extension::WellKnownSymbol("species".into())
                && tuple.index(1)?.get_str()? == NAMESPACE
                && tuple.index(2)?.get_str()? == COMMAND,
            "expected a readflow tuple"
        );
        let query = tuple.index(3)?.get_map()?;
        let fields = ["after", "flow", "tail", "through"];
        ensure!(
            query.iter_keys().eq(fields),
            "expected only the fields {fields:?}"
        );
        let through = query.index("through")?;
        let request = Self {
            flow: query.index("flow")?.get_str()?.into(),
            after: milestone(query.index("after")?)?,
            through: match through.flexbuffer_type() {
                FlexBufferType::Null => None,
                _ => Some(milestone(through)?),
            },
            tail: query.index("tail")?.get_bool()?,
        };
        event::valid_flow(&request.flow)?;
        ensure!(
            (request.through.as_ref()).is_none_or(|through| *through >= request.after),
            "`through` is before `after`"
        );
        Ok(request)
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        struct Query<'a> {
            after: String,
            flow: &'a str,
            tail: bool,
            through: Option<String>,
        }
        let species = Extension::WellKnownSymbol("species".into()).payload()?;
        let query = Query {
            after: positive(&self.after),
            flow: &self.flow,
            tail: self.tail,
            through: self.through.as_ref().map(positive),
        };
        Ok(flexbuffers::to_vec((species, NAMESPACE, COMMAND, query))?)
    }
}

/// Consecutive events of one Flow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feed {
    pub updates: Vec<Vec<u8>>,
    pub events: Vec<u8>,
}

/// Consecutive events, or where they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Feed(Feed),
    Link(flow_orders::Part),
}
impl Part {
    fn is_short(&self) -> bool {
        matches!(self, Self::Feed(feed) if feed.events.len() <= SHORT)
    }
    pub fn updates(&self) -> &[Vec<u8>] {
        match self {
            Self::Feed(feed) => &feed.updates,
            Self::Link(part) => &part.updates,
        }
    }
}

/// What a Jet has of a Flow for a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The Flow's last event, or Milestone zero.
    pub last: Position,
    /// The next events, or none if it has no more that are wanted.
    pub part: Option<Part>,
}

/// A Flow, and the bounds of what is wanted of it.
type Range = (String, BigUint, Option<BigUint>);
/// Filled by whoever looks for it first, while others wait.
type Shared = Arc<Mutex<Option<Arc<Found>>>>;

/// One version of a Jet, for any number of readers.
#[derive(Default)]
pub struct Edition {
    pub milestone: BigUint,
    pub auth: Auth,
    view: Option<Arc<cow::View>>,
    rows: OnceLock<Rows>,
    feeds: feeds::Index,
    spool: Spool,
    touched: Touched,
    /// What tails that wait for the same event find, which is short.
    found: Mutex<HashMap<Range, Shared>>,
}
impl Edition {
    pub fn of(snapshot: &Snapshot) -> Self {
        Self {
            milestone: snapshot.prefix.milestone().clone(),
            auth: snapshot.prefix.auth().clone(),
            view: Some(snapshot.view.clone()),
            rows: OnceLock::new(),
            feeds: snapshot.feeds.clone(),
            spool: snapshot.spool.clone(),
            touched: snapshot.touched.clone(),
            found: Mutex::default(),
        }
    }
    /// Find the events after `after` that `request` wants, or `None` if the Jet has not
    /// recorded its Flow.
    pub fn find(&self, request: &Request, after: &BigUint) -> Result<Option<Arc<Found>>> {
        if !request.tail {
            return Ok(self.look(request, after)?.map(Arc::new));
        }
        let range = (request.flow.clone(), after.clone(), request.through.clone());
        let shared = self.found.lock().unwrap().entry(range).or_default().clone();
        let mut shared = shared.lock().unwrap();
        if let Some(found) = &*shared {
            return Ok(Some(found.clone()));
        }
        let found = self.look(request, after)?.map(Arc::new);
        if let Some(found) = &found
            && found.part.as_ref().is_none_or(Part::is_short)
        {
            *shared = Some(found.clone());
        }
        Ok(found)
    }
    fn look(&self, request: &Request, after: &BigUint) -> Result<Option<Found>> {
        let Some(view) = &self.view else {
            return Ok(None);
        };
        if self.rows.get().is_none() {
            let _ = self.rows.set(Rows::of(view.connect()?));
        }
        let rows = self.rows.get().context("just set")?;
        let flow = request.flow.as_str();
        let sql = "SELECT revision, milestone, update_id FROM flows WHERE id = ?1";
        let found = rows.select(sql, [Value::build_text(flow.to_owned())], |row| {
            let Value::Blob(update) = row.get_value(2) else {
                anyhow::bail!("an update id must be a blob");
            };
            let milestone = lexidecimal::decode(row.get::<&str>(1)?)?;
            let last = Position {
                milestone: milestone.to_biguint().context("negative Milestone")?,
                update: update.clone(),
            };
            Ok((turso::revision(row.get::<&str>(0)?)?, last))
        })?;
        let Some((revision, last)) = found.into_iter().next() else {
            return Ok(None);
        };
        let part = self.part(request, &revision, after, &last)?;
        Ok(Some(Found { last, part }))
    }
    fn part(
        &self,
        request: &Request,
        revision: &Uuid,
        after: &BigUint,
        last: &Position,
    ) -> Result<Option<Part>> {
        let through = request.through.as_ref();
        if *after >= last.milestone || through.is_some_and(|through| after >= through) {
            return Ok(None);
        }
        let rows = self.rows.get().context("just set")?;
        let flow = request.flow.as_str();
        if let Some(part) = flow_orders::find(rows, (flow, revision), after, through)? {
            return Ok(Some(Part::Link(part)));
        }
        let last = through.map_or(&last.milestone, |through| through.min(&last.milestone));
        let (mut feed, mut length) = (Feed::default(), 0);
        self.feeds.walk(&self.spool, flow, after, |event| {
            feed.updates.push(event.update.to_vec());
            feed.events.extend_from_slice(event.bytes);
            length += event.update.len() + event.bytes.len();
            Ok(length < SIZE && event.milestone < last)
        })?;
        ensure!(
            !feed.updates.is_empty(),
            "event {} of Flow {flow:?} is neither in a BulkOrder nor on disk",
            after + 1u8
        );
        Ok(Some(Part::Feed(feed)))
    }
    /// The Flows that events since `edition` append to, or `None` if any may be.
    pub fn touched(&self, edition: &Self) -> Option<BTreeSet<String>> {
        self.touched.since(&edition.milestone)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Malformed,
    Refused(Refusal),
    FlowNotFound,
    Conflict,
    Internal,
    Stopped,
}
impl Code {
    pub fn name(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Refused(refusal) => refusal.code(),
            Self::FlowNotFound => "flow_not_found",
            Self::Conflict => "conflict",
            Self::Internal => "internal",
            Self::Stopped => "stopped",
        }
    }
}

/// One payload of a read.
#[derive(Default)]
pub struct Reply<'a> {
    pub error: Option<(Code, String)>,
    pub after: BigUint,
    pub part: Option<&'a Part>,
    /// Where `part` is, if it is a link.
    pub access: Option<Access>,
    /// The Flow's last event, if it has one.
    pub latest: Option<&'a Position>,
    pub milestone: BigUint,
}
impl Reply<'_> {
    pub fn encode(self) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        struct Problem {
            code: &'static str,
            message: String,
        }
        #[derive(Serialize)]
        struct Latest<'a> {
            milestone: String,
            update: &'a serde_bytes::Bytes,
        }
        #[derive(Serialize)]
        struct Link {
            headers: BTreeMap<String, String>,
            url: String,
        }
        #[derive(Serialize)]
        struct Observed {
            milestone: String,
        }
        #[derive(Serialize)]
        struct Fields<'a> {
            after: String,
            error: Option<Problem>,
            events: Option<&'a serde_bytes::Bytes>,
            latest: Option<Latest<'a>>,
            link: Option<Link>,
            timelines: BTreeMap<&'a str, Observed>,
            updates: Vec<&'a serde_bytes::Bytes>,
        }
        let updates = self.part.map(Part::updates).unwrap_or_default();
        let milestone = positive(&self.milestone);
        Ok(flexbuffers::to_vec(Fields {
            after: positive(&self.after),
            error: self.error.map(|(code, message)| Problem {
                code: code.name(),
                message,
            }),
            events: match self.part {
                Some(Part::Feed(feed)) => Some(serde_bytes::Bytes::new(&feed.events)),
                _ => None,
            },
            latest: (self.latest)
                .filter(|last| last.milestone > BigUint::ZERO)
                .map(|last| Latest {
                    milestone: positive(&last.milestone),
                    update: serde_bytes::Bytes::new(&last.update),
                }),
            link: self.access.map(|access| Link {
                headers: access.headers,
                url: access.url,
            }),
            timelines: BTreeMap::from([("jet", Observed { milestone })]),
            updates: updates
                .iter()
                .map(|id| serde_bytes::Bytes::new(id))
                .collect(),
        })?)
    }
}
