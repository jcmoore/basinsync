//! Reads of Flows: ranges and tails, from what this server has published.
//!
//! Each published state becomes an `Edition`, shared by every reader. A reader takes a
//! reply's events and the grants for it from one edition, and says that there is no
//! more, or refuses, only from one that has caught up since it was asked.
use super::{
    server_jet::{Endpoint, stopped_by},
    *,
};
use basinsync::{
    deltaflow::Position,
    flow_reads::{Code, Edition, Found, Part, Reply, Request, SIZE},
    range_get,
};
use basinsync_rsocket::{Error as SocketError, Failure as Refusal, Payload, socket::Sender};
use num_bigint::BigUint;
use std::{collections::HashMap, sync::Mutex};
use tokio::time::timeout;

#[cfg(test)]
mod tests;

/// Reads open at once, on all connections.
const READS: usize = 4096;
/// Bytes of replies held at once, until their connections take them.
const HELD_REPLIES: usize = 256 << 20;
/// Replies that one connection has yet to take.
pub const UNTAKEN_REPLIES: usize = 4;
/// How long a stopping server waits to say so.
const PARTING: Duration = Duration::from_millis(500);

/// The current edition, and who waits for which Flow.
#[derive(Default)]
pub struct Hub {
    current: watch::Sender<Arc<Edition>>,
    bells: Mutex<HashMap<String, watch::Sender<()>>>,
}
impl Hub {
    /// Keep up with what is published.
    pub async fn follow(
        self: Arc<Self>,
        mut snapshots: watch::Receiver<Option<timeline::Snapshot>>,
    ) {
        loop {
            let snapshot = snapshots.borrow_and_update().clone();
            if let Some(snapshot) = snapshot {
                let edition = Arc::new(Edition::of(&snapshot));
                let before = self.current.send_replace(edition.clone());
                self.ring(&before, &edition);
            }
            if snapshots.changed().await.is_err() {
                return;
            }
        }
    }
    /// Wake the tails that may have something to say. One that begins to wait after this
    /// looks for them has read the new edition.
    fn ring(&self, before: &Edition, edition: &Edition) {
        if self.bells.lock().unwrap().is_empty() {
            return;
        }
        // A change of who may read concerns them all.
        let touched = (before.auth == edition.auth)
            .then(|| edition.touched(before))
            .flatten();
        let bells = self.bells.lock().unwrap();
        match touched {
            Some(flows) => {
                for bell in flows.iter().filter_map(|flow| bells.get(flow)) {
                    bell.send_replace(());
                }
            }
            None => bells.values().for_each(|bell| bell.send_replace(())),
        }
    }
    fn listen(self: &Arc<Self>, flow: &str) -> Bell {
        let mut bells = self.bells.lock().unwrap();
        Bell {
            hub: self.clone(),
            flow: flow.into(),
            rung: Some(bells.entry(flow.into()).or_default().subscribe()),
        }
    }
    /// The first edition with everything through `milestone`.
    async fn edition(&self, milestone: &BigUint) -> Arc<Edition> {
        let mut current = self.current.subscribe();
        let found = current.wait_for(|edition| edition.milestone >= *milestone);
        // It cannot close: `self` has the sender.
        found.await.expect("the hub is here").clone()
    }
}

struct Bell {
    hub: Arc<Hub>,
    flow: String,
    rung: Option<watch::Receiver<()>>,
}
impl Bell {
    /// Hear only what comes after this.
    fn hush(&mut self) {
        if let Some(rung) = &mut self.rung {
            rung.mark_unchanged();
        }
    }
    async fn heard(&mut self) {
        if let Some(rung) = &mut self.rung {
            let _ = rung.changed().await;
        }
    }
}
impl Drop for Bell {
    fn drop(&mut self) {
        let mut bells = self.hub.bells.lock().unwrap();
        self.rung = None;
        if (bells.get(&self.flow)).is_some_and(|bell| bell.receiver_count() == 0) {
            bells.remove(&self.flow);
        }
    }
}

/// What all reads of a Jet share.
pub struct Reads {
    pub hub: Arc<Hub>,
    places: Semaphore,
    held: Arc<Semaphore>,
}
impl Default for Reads {
    fn default() -> Self {
        Self {
            hub: Arc::default(),
            places: Semaphore::new(READS),
            held: Arc::new(Semaphore::new(HELD_REPLIES)),
        }
    }
}

/// Room for a reply, until its connection takes it.
struct Room {
    _turn: OwnedSemaphorePermit,
    held: OwnedSemaphorePermit,
}
struct Held {
    bytes: Vec<u8>,
    _room: Room,
}
impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// What a request comes to by one edition.
enum Step {
    Refused(basinsync::auth::Refusal),
    /// The Jet has not recorded the Flow.
    Unrecorded,
    /// The Flow has no more that is wanted.
    Nothing(Arc<Found>),
    Next(Arc<Found>, Room),
}

struct Read<'a> {
    endpoint: &'a Endpoint,
    request: Request,
    /// The last Milestone that the client has been given.
    after: BigUint,
    /// Whether anything was said.
    begun: bool,
    /// What had been published once this server caught up after the request.
    fresh: Option<BigUint>,
    output: &'a mut Sender,
}

/// Answer one `readflow` request until it ends.
pub async fn serve(
    endpoint: &Endpoint,
    payload: Payload,
    output: &mut Sender,
) -> Result<(), Refusal> {
    let mut stop = endpoint.stop.clone();
    let Ok(_place) = endpoint.reads.places.try_acquire() else {
        return Err(Refusal::rejected("too many open reads"));
    };
    if *stop.borrow() {
        return Err(Refusal::rejected("the Jet is stopping"));
    }
    let request = match Request::decode(&payload.data) {
        Ok(request) => request,
        Err(error) => {
            let error = Some((Code::Malformed, format!("{error:#}")));
            let milestone = endpoint.published.borrow().milestone().clone();
            let reply = Reply {
                error,
                milestone,
                ..Reply::default()
            };
            if output.ready().await.is_ok() {
                let _ = send(output, reply, None).await;
            }
            return Ok(());
        }
    };
    drop(payload);
    metrics::gauge!("basinsync_reads").increment(1.);
    let _open = Open;
    let mut read = Read {
        endpoint,
        after: request.after.clone(),
        request,
        begun: false,
        fresh: None,
        output,
    };
    let ended = tokio::select! {
        ended = read.run() => ended,
        // What was not sent by now was not counted in `after`.
        () = stopped_by(&mut stop) => {
            let parting = read.fail(Code::Stopped, "the server stopped; ask again");
            match timeout(PARTING, parting).await {
                Ok(ended) => ended,
                Err(_) => return Err(Refusal::rejected("the Jet is stopping")),
            }
        }
    };
    // Otherwise the client wants no more.
    if let Err(error) = ended {
        tracing::debug!(%error, "read ended");
    }
    Ok(())
}

struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        metrics::gauge!("basinsync_reads").decrement(1.);
    }
}

async fn send(
    output: &mut Sender,
    reply: Reply<'_>,
    room: Option<Room>,
) -> Result<(), SocketError> {
    let outcome = match (&reply.error, reply.part) {
        (Some((code, _)), _) => code.name(),
        (None, Some(Part::Feed(_))) => "feed",
        (None, Some(Part::Link(_))) => "link",
        (None, None) => "empty",
    };
    metrics::counter!("basinsync_read_replies_total", "outcome" => outcome).increment(1);
    let bytes = reply
        .encode()
        .map_err(|error| SocketError::Closed(format!("encoding a reply: {error:#}")))?;
    let bytes = match room {
        Some(mut room) => {
            // Give back what it does not need, or take more if there is any.
            let had = room.held.num_permits();
            match had.checked_sub(bytes.len()) {
                Some(excess) => drop(room.held.split(excess)),
                None => {
                    let more = (bytes.len() - had) as u32;
                    if let Ok(more) = room.held.semaphore().clone().try_acquire_many_owned(more) {
                        room.held.merge(more);
                    }
                }
            }
            Bytes::from_owner(Held { bytes, _room: room })
        }
        None => bytes.into(),
    };
    output.send(Payload::new(bytes)).await
}

impl Read<'_> {
    async fn run(&mut self) -> Result<(), SocketError> {
        let hub = self.endpoint.reads.hub.clone();
        let mut bell = hub.listen(&self.request.flow);
        loop {
            // Choose events only for a client that will take them now.
            self.output.ready().await?;
            bell.hush();
            let edition = match &self.fresh {
                Some(milestone) => hub.edition(milestone).await,
                None => hub.current.borrow().clone(),
            };
            let step = match self.look(edition.clone()).await {
                Ok(step) => step,
                Err(error) => {
                    tracing::error!(error = format!("{error:#}"), "read failed");
                    return self.fail(Code::Internal, "unable to read the Flow").await;
                }
            };
            let last = match step {
                Step::Next(found, room) => {
                    self.give(&edition, &found, room).await?;
                    if self.request.through.as_ref() == Some(&self.after) {
                        return Ok(());
                    }
                    continue;
                }
                // Another server may have more to say, or something else.
                _ if self.fresh.is_none() => match self.endpoint.door.caught_up().await {
                    Ok(milestone) => {
                        self.fresh = Some(milestone);
                        continue;
                    }
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), "unable to catch up");
                        let why = "unable to tell whether this is up to date; ask again";
                        return self.fail(Code::Stopped, why).await;
                    }
                },
                Step::Refused(refusal) => {
                    return self.fail(Code::Refused(refusal), refusal.message()).await;
                }
                Step::Unrecorded => {
                    let flow = self.request.flow.clone();
                    let known = self.endpoint.basin.revisions(vec![flow]).await;
                    match known.map(|known| known.into_values().any(|id| id.is_some())) {
                        Ok(true) => Position::default(),
                        Ok(false) => {
                            let why = "commit this Flow before reading it";
                            return self.fail(Code::FlowNotFound, why).await;
                        }
                        Err(error) => {
                            tracing::warn!(error = format!("{error:#}"), "Flow lookup failed");
                            let why = "unable to look the Flow up; ask again";
                            return self.fail(Code::Stopped, why).await;
                        }
                    }
                }
                Step::Nothing(found) => found.last.clone(),
            };
            let reply = Reply {
                after: self.after.clone(),
                latest: Some(&last),
                milestone: edition.milestone.clone(),
                ..Reply::default()
            };
            if last.milestone < self.after {
                let why = "the Flow has no such event".into();
                let error = Some((Code::Conflict, why));
                return send(self.output, Reply { error, ..reply }, None).await;
            }
            if !self.begun {
                self.begun = true;
                send(self.output, reply, None).await?;
            }
            if !self.request.tail || self.request.through.as_ref() == Some(&self.after) {
                return Ok(());
            }
            bell.heard().await;
        }
    }

    /// Decide by `edition` alone.
    async fn look(&self, edition: Arc<Edition>) -> Result<Step> {
        let turn = self.endpoint.untaken.clone().acquire_owned().await?;
        let held = self.endpoint.reads.held.clone();
        let held = held.acquire_many_owned(SIZE as u32).await?;
        let room = Room { _turn: turn, held };
        let (gate, key) = (self.endpoint.door.gate.clone(), self.endpoint.key.clone());
        let (request, after) = (self.request.clone(), self.after.clone());
        tokio::task::spawn_blocking(move || {
            let flow = format!("flow:{}", request.flow);
            if let Err(refusal) =
                gate.decide(&edition.auth, key.as_ref(), [("reader", flow.as_str())])
            {
                return Ok(Step::Refused(refusal));
            }
            Ok(match edition.find(&request, &after)? {
                None => Step::Unrecorded,
                Some(found) if found.part.is_none() => Step::Nothing(found),
                Some(found) => Step::Next(found, room),
            })
        })
        .await
        .context("reading panicked")?
    }

    async fn give(
        &mut self,
        edition: &Edition,
        found: &Found,
        room: Room,
    ) -> Result<(), SocketError> {
        let access = match &found.part {
            None | Some(Part::Feed(_)) => None,
            Some(Part::Link(link)) => {
                let bucket = &self.endpoint.bucket;
                let range = link.range.clone();
                match range_get::presign_exact(bucket, &link.key, &link.etag, range).await {
                    Ok(access) => Some(access),
                    Err(error) => {
                        tracing::error!(error = format!("{error:#}"), "presigning failed");
                        self.fail(Code::Internal, "unable to sign a URL").await?;
                        return Err(SocketError::Canceled);
                    }
                }
            }
        };
        let reply = Reply {
            error: None,
            after: self.after.clone(),
            part: found.part.as_ref(),
            access,
            latest: Some(&found.last),
            milestone: edition.milestone.clone(),
        };
        send(self.output, reply, Some(room)).await?;
        self.begun = true;
        self.after += found.part.as_ref().map_or(0, |part| part.updates().len());
        Ok(())
    }

    async fn fail(&mut self, code: Code, why: &str) -> Result<(), SocketError> {
        let reply = Reply {
            error: Some((code, why.into())),
            after: self.after.clone(),
            milestone: self.endpoint.published.borrow().milestone().clone(),
            ..Reply::default()
        };
        send(self.output, reply, None).await
    }
}
