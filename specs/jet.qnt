/**
 * The Jet Timeline: atomic appends to several Flows, optimistic pipelining,
 * racing servers, and copies into Flow Timelines before a backup.
 *
 * Docs: jet-timeline.md; diy/0zg8/261223-jet-deltaflow.
 *
 * The pipeline is timeline.qnt's, reduced: what a Jet shares with the Basin
 * (predecessor digests, publishing and repairing anchors, recovery from them)
 * is checked there, and a restart here replays the whole Timeline. The Flows
 * already exist. Channels are left out: requests reach a server in any order,
 * which allows more than a channel does.
 *
 * An update id is a positive number, and 0 the empty id of Milestone zero.
 */
module jet {
  pure val SERVERS = Set("s1", "s2")
  pure val FLOWS = Set("f1", "f2")
  pure val BATCH_MAX = 2
  pure val PIPELINE = 2
  pure val MILESTONES = 1.to(5)

  type Position = { milestone: int, id: int }
  // `at` is the last event the client saw, and `ids` name the events it adds;
  // none for a null feed.
  type Delta = { at: Position, ids: List[int] }
  type Append = { req: str, flow: str, milestone: int, id: int }

  pure val ZERO: Position = { milestone: 0, id: 0 }
  // "both" appends to two Flows; "next" builds on it unanswered, and "third" on
  // that. "rival"
  // wants the same start, so that "next" finds its Milestone under another id.
  // "mixed" appends to one Flow if the other still ends with the rival's event;
  // "confirm" appends nothing.
  pure val REQUESTS: str -> (str -> Delta) = Map(
    "both" -> Map("f1" -> { at: ZERO, ids: [11] }, "f2" -> { at: ZERO, ids: [21, 22] }),
    "next" -> Map("f1" -> { at: { milestone: 1, id: 11 }, ids: [12] }),
    "third" -> Map("f1" -> { at: { milestone: 2, id: 12 }, ids: [13] }),
    "rival" -> Map("f1" -> { at: ZERO, ids: [31] }),
    "mixed" -> Map("f1" -> { at: { milestone: 1, id: 31 }, ids: [] }, "f2" -> { at: ZERO, ids: [41] }),
    "confirm" -> Map("f1" -> { at: { milestone: 1, id: 11 }, ids: [] })
  )
  pure val NAMES = REQUESTS.keys()

  // status: "" while unanswered, "success", "conflict", "stopped", or "lost" when
  // the connection ends first. `latest` is a conflict's.
  type Reply = { status: str, milestone: int, latest: str -> Position }
  // `covered`: the Milestone a backup's event covers, or -1.
  type Event = { writer: str, appends: Set[Append], covered: int }
  // `landed`: the event is written, though its server may not know. `durable`:
  // it knows, or the batch has none.
  type Batch = { n: int, milestone: int, appends: Set[Append], accepted: Set[str],
    rejected: str -> (str -> Position), landed: bool, durable: bool, covered: int }

  pure val NO_REPLY: Reply = { status: "", milestone: 0, latest: Map() }

  // Observable. `copies`: each Flow's own Timeline, by Milestone.
  var timeline: int -> Event
  var copies: str -> (int -> int)
  var up: str -> bool
  var applied: str -> int
  var replies: str -> Reply
  // Private. `arrived`: each Flow's published position when a request arrived.
  var pipeline: str -> List[Batch]
  var queue: str -> List[str]
  var holder: str -> str
  var arrived: str -> (str -> Position)
  var batches: int
  var happened: Set[str]

  // ----------------------------------------------------------------- helpers
  pure def isEvent(tl: int -> Event, m: int): bool = tl.keys().contains(m)
  pure def tailOf(tl: int -> Event): int = MILESTONES.fold(0, (a, m) => if (isEvent(tl, m) and m > a) m else a)
  pure def last(ids: List[int]): int = ids[ids.length() - 1]
  pure def appendsOf(r: str): Set[Append] = REQUESTS.get(r).keys().map(f => {
    val d = REQUESTS.get(r).get(f)
    d.ids.indices().map(i => { req: r, flow: f, milestone: d.at.milestone + 1 + i, id: d.ids[i] })
  }).flatten()
  // Every named Flow must be where the request expects it.
  pure def matches(flows: str -> Position, r: str): bool =
    REQUESTS.get(r).keys().forall(f => flows.get(f) == REQUESTS.get(r).get(f).at)
  pure def advance(flows: str -> Position, cs: Set[Append]): str -> Position =
    FLOWS.mapBy(f => cs.filter(c => c.flow == f).fold(flows.get(f), (p, c) =>
      if (c.milestone > p.milestone) { milestone: c.milestone, id: c.id } else p))
  pure def replay(tl: int -> Event, upto: int): str -> Position =
    advance(FLOWS.mapBy(_ => ZERO), MILESTONES.filter(m => m <= upto and isEvent(tl, m)).map(m => tl.get(m).appends).flatten())
  pure def writes(b: Batch): bool = b.appends != Set() or b.covered >= 0

  def published: Set[Append] = timeline.keys().map(m => timeline.get(m).appends).flatten()
  def open(s: str): List[Batch] = pipeline.get(s).select(b => not(b.durable))
  def drained(s: str): bool = open(s).length() == 0
  // The Flows after everything prepared so far, and the Milestone that takes.
  def prefix(s: str): str -> Position =
    open(s).foldl(replay(timeline, applied.get(s)), (v, b) => advance(v, b.appends))
  def reached(s: str): int = applied.get(s) + open(s).length()
  // A drained server probes the next Milestone before it prepares.
  def probes(s: str): bool = drained(s) implies not(isEvent(timeline, applied.get(s) + 1))

  action init = all {
    timeline' = Map(),
    copies' = FLOWS.mapBy(_ => Map()),
    up' = SERVERS.mapBy(_ => true),
    applied' = SERVERS.mapBy(_ => 0),
    replies' = NAMES.mapBy(_ => NO_REPLY),
    pipeline' = SERVERS.mapBy(_ => []),
    queue' = SERVERS.mapBy(_ => []),
    holder' = NAMES.mapBy(_ => ""),
    arrived' = NAMES.mapBy(_ => FLOWS.mapBy(_ => ZERO)),
    batches' = 0,
    happened' = Set(),
  }
  action sameServers = all { up' = up, applied' = applied }

  // ----------------------------------------------------------------- actions
  // A client sends a request, or resends one whose outcome it does not know.
  action submit(s: str, r: str): bool = all {
    up.get(s),
    holder.get(r) == "",
    replies.get(r).status.in(Set("", "stopped", "lost", "conflict")),
    queue.get(s).length() < PIPELINE * BATCH_MAX,
    queue' = queue.set(s, queue.get(s).append(r)),
    holder' = holder.set(r, s),
    replies' = replies.set(r, NO_REPLY),
    arrived' = arrived.set(r, replay(timeline, tailOf(timeline))),
    timeline' = timeline, copies' = copies, pipeline' = pipeline, batches' = batches, happened' = happened,
    sameServers,
  }

  // Close a batch of the `n` oldest requests, deciding each against the prefix
  // that includes earlier ones. A batch that appends nothing publishes nothing, so
  // it needs a drained pipeline: another server may have published after an open
  // batch landed, and only a probe would tell.
  action prepare(s: str, n: int): bool = {
    val taken = queue.get(s).slice(0, n)
    val r = taken.foldl({ flows: prefix(s), appends: Set(), accepted: Set(), rejected: Map() }, (st, q) =>
      if (matches(st.flows, q)) { ...st, flows: advance(st.flows, appendsOf(q)),
        appends: st.appends.union(appendsOf(q)), accepted: st.accepted.union(Set(q)) }
      else { ...st, rejected: st.rejected.put(q, REQUESTS.get(q).keys().mapBy(f => st.flows.get(f))) })
    val b: Batch = { n: batches, milestone: reached(s) + 1, appends: r.appends, accepted: r.accepted,
      rejected: r.rejected, landed: false, durable: r.appends == Set(), covered: -1 }
    all {
      up.get(s),
      n <= queue.get(s).length(),
      open(s).length() < PIPELINE,
      writes(b) implies MILESTONES.contains(b.milestone),
      probes(s),
      writes(b) or drained(s),
      pipeline' = pipeline.set(s, pipeline.get(s).append(b)),
      queue' = queue.set(s, queue.get(s).slice(n, queue.get(s).length())),
      batches' = batches + 1,
      happened' = if (writes(b) and open(s).length() == 1) happened.union(Set("twoInFlight")) else happened,
      timeline' = timeline, copies' = copies, replies' = replies, holder' = holder, arrived' = arrived,
      sameServers,
    }
  }

  def answer(b: Batch, r: str): Reply =
    if (b.accepted.contains(r)) { status: "success", milestone: b.milestone, latest: Map() }
    else { status: "conflict", milestone: 0, latest: b.rejected.get(r) }
  def answers(b: Batch): Set[str] = b.accepted.union(b.rejected.keys())

  // The Jet stops: published batches keep their outcome, and everything else is
  // "stopped", its outcome unknown.
  action stopping(s: str): bool = {
    val settled = pipeline.get(s).select(b => b.durable)
    val said = settled.foldl(replies, (a, b) => NAMES.mapBy(r => if (answers(b).contains(r)) answer(b, r) else a.get(r)))
    val done = settled.foldl(Set(), (a, b) => a.union(answers(b)))
    all {
      replies' = NAMES.mapBy(r => if (holder.get(r) == s and not(done.contains(r)))
        { ...NO_REPLY, status: "stopped" } else said.get(r)),
      down(s),
    }
  }
  action down(s: str): bool = all {
    up' = up.set(s, false),
    applied' = applied.set(s, 0),
    pipeline' = pipeline.set(s, []),
    queue' = queue.set(s, []),
    holder' = NAMES.mapBy(r => if (holder.get(r) == s) "" else holder.get(r)),
    copies' = copies, arrived' = arrived, batches' = batches,
  }

  // Conditionally create the oldest open batch's event, or lose the race.
  action publish(s: str): bool = all {
    up.get(s),
    not(drained(s)),
    not(open(s)[0].landed),
    {
      val b = open(s)[0]
      if (not(isEvent(timeline, b.milestone))) all {
        timeline' = timeline.put(b.milestone, { writer: s, appends: b.appends, covered: b.covered }),
        pipeline' = pipeline.set(s, pipeline.get(s).foldl([], (a, x) =>
          a.append(if (x.n == b.n) { ...x, landed: true } else x))),
        up' = up, applied' = applied, copies' = copies, replies' = replies, queue' = queue, holder' = holder,
        arrived' = arrived, batches' = batches, happened' = happened,
      } else all {
        timeline' = timeline,
        stopping(s),
        happened' = happened.union(Set("raceLost")),
      }
    },
  }

  // The PUT's response arrives.
  action confirm(s: str): bool = all {
    up.get(s),
    not(drained(s)),
    open(s)[0].landed,
    {
      val b = open(s)[0]
      all {
        pipeline' = pipeline.set(s, pipeline.get(s).foldl([], (a, x) =>
          a.append(if (x.n == b.n) { ...x, durable: true } else x))),
        applied' = applied.set(s, b.milestone),
        up' = up, timeline' = timeline, copies' = copies, replies' = replies, queue' = queue, holder' = holder,
        arrived' = arrived, batches' = batches, happened' = happened,
      }
    },
  }

  // The PUT fails with an unknown outcome: it may have been written.
  action publishFail(s: str, written: bool): bool = all {
    up.get(s),
    not(drained(s)),
    {
      val b = open(s)[0]
      timeline' = if (written and not(b.landed) and not(isEvent(timeline, b.milestone)))
        timeline.put(b.milestone, { writer: s, appends: b.appends, covered: b.covered }) else timeline
    },
    stopping(s),
    happened' = happened,
  }

  // Answer the oldest batch once it and every earlier one are published.
  action ack(s: str): bool = all {
    up.get(s),
    pipeline.get(s).length() > 0,
    pipeline.get(s)[0].durable,
    {
      val b = pipeline.get(s)[0]
      all {
        replies' = NAMES.mapBy(r => if (answers(b).contains(r)) answer(b, r) else replies.get(r)),
        holder' = NAMES.mapBy(r => if (answers(b).contains(r)) "" else holder.get(r)),
      }
    },
    pipeline' = pipeline.set(s, pipeline.get(s).slice(1, pipeline.get(s).length())),
    timeline' = timeline, copies' = copies, queue' = queue, arrived' = arrived, batches' = batches,
    happened' = happened,
    sameServers,
  }

  // Ingest the next event, only from a drained pipeline.
  action catchUp(s: str): bool = all {
    up.get(s),
    drained(s),
    isEvent(timeline, applied.get(s) + 1),
    applied' = applied.set(s, applied.get(s) + 1),
    up' = up, timeline' = timeline, copies' = copies, replies' = replies, pipeline' = pipeline, queue' = queue,
    holder' = holder, arrived' = arrived, batches' = batches, happened' = happened,
  }

  // The process dies, and its connections with it.
  action crash(s: str): bool = all {
    up.get(s),
    replies' = NAMES.mapBy(r => if (holder.get(r) == s) { ...NO_REPLY, status: "lost" } else replies.get(r)),
    down(s),
    timeline' = timeline, happened' = happened,
  }

  action restart(s: str): bool = all {
    not(up.get(s)),
    up' = up.set(s, true),
    applied' = applied.set(s, tailOf(timeline)),
    timeline' = timeline, copies' = copies, replies' = replies, pipeline' = pipeline, queue' = queue,
    holder' = holder, arrived' = arrived, batches' = batches, happened' = happened,
  }

  // Appends that events through `m` carry and Flow Timelines lack.
  def uncopied(m: int): Set[Append] = MILESTONES.filter(k => k <= m and isEvent(timeline, k))
    .map(k => timeline.get(k).appends).flatten().filter(a => not(copies.get(a.flow).keys().contains(a.milestone)))

  // Copy a published event to its Flow, after every earlier one. A concurrent
  // server's copy is the same.
  action copy(s: str, f: str): bool = {
    val waiting = uncopied(applied.get(s)).filter(a => a.flow == f)
    all {
      up.get(s),
      waiting != Set(),
      nondet a = waiting.filter(a => waiting.forall(b => a.milestone <= b.milestone)).oneOf()
      copies' = copies.setBy(f, c => c.put(a.milestone, a.id)),
      timeline' = timeline, replies' = replies, pipeline' = pipeline, queue' = queue, holder' = holder,
      arrived' = arrived, batches' = batches, happened' = happened,
      sameServers,
    }
  }

  // Request `commitkernel` for the applied Milestone once its events are copied.
  // It must cover more appends than the last backup did.
  action backup(s: str): bool = {
    val b: Batch = { n: batches, milestone: reached(s) + 1, appends: Set(), accepted: Set(), rejected: Map(),
      landed: false, durable: false, covered: applied.get(s) }
    val prior = MILESTONES.filter(m => isEvent(timeline, m)).map(m => timeline.get(m).covered).fold(0, (a, m) => if (m > a) m else a)
    all {
      up.get(s),
      pipeline.get(s).foldl(true, (none, p) => none and p.covered < 0),
      MILESTONES.exists(m => m > prior and m <= applied.get(s) and timeline.get(m).appends != Set()),
      uncopied(applied.get(s)) == Set(),
      open(s).length() < PIPELINE,
      MILESTONES.contains(b.milestone),
      probes(s),
      pipeline' = pipeline.set(s, pipeline.get(s).append(b)),
      batches' = batches + 1,
      timeline' = timeline, copies' = copies, replies' = replies, queue' = queue, holder' = holder,
      arrived' = arrived, happened' = happened,
      sameServers,
    }
  }

  action step = {
    nondet s = SERVERS.oneOf()
    any {
      nondet r = NAMES.oneOf()
      submit(s, r),
      nondet n = 1.to(BATCH_MAX).oneOf()
      prepare(s, n),
      publish(s),
      confirm(s),
      nondet written = Set(true, false).oneOf()
      publishFail(s, written),
      ack(s),
      catchUp(s),
      crash(s),
      restart(s),
      nondet f = FLOWS.oneOf()
      copy(s, f),
      backup(s),
    }
  }

  // ------------------------------------------------------------- invariants
  val gapless = MILESTONES.forall(m => m <= tailOf(timeline) implies isEvent(timeline, m))
  val pipelineBound = SERVERS.forall(s => open(s).length() <= PIPELINE)
  // The next event a server publishes follows its applied prefix.
  val publishesNext = SERVERS.forall(s => not(drained(s)) implies open(s)[0].milestone == applied.get(s) + 1)
  // Each Flow's Milestones run from one without gaps or repeats.
  val flowsGapless = FLOWS.forall(f => {
    val cs = published.filter(c => c.flow == f)
    cs.forall(c => c.milestone >= 1 and c.milestone <= cs.size()
      and cs.forall(d => c.milestone == d.milestone implies c == d))
  })
  // A request appends to every Flow it names, in one event, or to none.
  val atomic = NAMES.forall(r => MILESTONES.forall(m => isEvent(timeline, m) implies {
    val own = timeline.get(m).appends.filter(c => c.req == r)
    own == Set() or own == appendsOf(r)
  }))
  // Null feeds alone journal nothing.
  val noEmptyEvents = timeline.keys().forall(m => timeline.get(m).appends != Set() or timeline.get(m).covered >= 0)
  val appendedOnce = NAMES.forall(r => timeline.keys().filter(m => timeline.get(m).appends.exists(c => c.req == r)).size() <= 1)
  // What a request built on is there, under the id it named, so a request built
  // on a failed one never succeeds.
  val buildsOnSeen = NAMES.forall(r =>
    (replies.get(r).status == "success" or published.exists(c => c.req == r)) implies
      REQUESTS.get(r).keys().forall(f => {
        val at = REQUESTS.get(r).get(f).at
        at == ZERO or published.exists(c => c.flow == f and c.milestone == at.milestone and c.id == at.id)
      }))
  // A success that appends names the event holding it.
  val successIsDurable = NAMES.forall(r => (replies.get(r).status == "success" and appendsOf(r) != Set()) implies
    (isEvent(timeline, replies.get(r).milestone) and
      appendsOf(r).subseteq(timeline.get(replies.get(r).milestone).appends)))
  // No Flow had progressed past what a successful request expected when it
  // arrived, null feeds included.
  val successIsFresh = NAMES.forall(r => replies.get(r).status == "success" implies
    REQUESTS.get(r).keys().forall(f => arrived.get(r).get(f).milestone <= REQUESTS.get(r).get(f).at.milestone))
  // A conflict tells only of published events, at least as new as any the client
  // could have seen, and one that names the request's own last id means
  // that the request had succeeded.
  val conflictIsTrue = NAMES.forall(r => replies.get(r).status == "conflict" implies
    replies.get(r).latest.keys().forall(f => {
      val p = replies.get(r).latest.get(f)
      val ids = REQUESTS.get(r).get(f).ids
      and {
        p == ZERO or published.exists(c => c.flow == f and c.milestone == p.milestone and c.id == p.id),
        p.milestone >= arrived.get(r).get(f).milestone,
        (ids.length() > 0 and p.id == last(ids)) implies appendsOf(r).subseteq(published),
      }
    }))
  // Flow Timelines hold a gapless prefix of what was published.
  val copiesAreTrue = FLOWS.forall(f => copies.get(f).keys().forall(m => and {
    published.exists(c => c.flow == f and c.milestone == m and c.id == copies.get(f).get(m)),
    1.to(m).forall(k => copies.get(f).keys().contains(k)),
  }))
  // `commitkernel` follows the copies of everything it covers.
  val coveredIsCopied = timeline.keys().forall(m =>
    timeline.get(m).covered >= 0 implies (timeline.get(m).covered < m and uncopied(timeline.get(m).covered) == Set()))

  val safety = and {
    gapless, pipelineBound, publishesNext, flowsGapless, atomic, noEmptyEvents, appendedOnce,
    buildsOnSeen, successIsDurable, successIsFresh, conflictIsTrue, copiesAreTrue, coveredIsCopied,
  }

  // ------------------------------------------- witnesses, each reachable
  def succeeded(r: str): bool = replies.get(r).status == "success"
  def refused(r: str): bool = replies.get(r).status == "conflict"
  val witness_pipelined = not(succeeded("both") and succeeded("next"))
  val witness_twoInFlight = not(happened.contains("twoInFlight"))
  val witness_batchOfTwo = not(timeline.keys().exists(m => timeline.get(m).appends.map(c => c.req).size() == 2))
  val witness_raceLost = not(happened.contains("raceLost"))
  // The Milestone matches, but another client's event holds it.
  val witness_wrongId = not(refused("next") and replies.get("next").latest.get("f1") == { milestone: 1, id: 31 })
  val witness_partialMatch = not(refused("both") and replies.get("both").latest.get("f2") == ZERO)
  val witness_mixed = not(succeeded("mixed"))
  val witness_confirmed = not(succeeded("confirm"))
  // Another server publishes after an event whose own server still awaits its response.
  val witness_landedUnknown = not(SERVERS.exists(s => not(drained(s)) and open(s)[0].landed
    and isEvent(timeline, open(s)[0].milestone + 1)))
  val witness_confirmRefused = not(refused("confirm") and replies.get("confirm").latest.get("f1").milestone == 2)
  // An unknown outcome that was a success, and a resent request that learns so.
  val witness_unknownSuccess = not(NAMES.exists(r => replies.get(r).status.in(Set("stopped", "lost"))
    and published.exists(c => c.req == r)))
  val witness_resolved = not(refused("both") and replies.get("both").latest.get("f1").id == 11)
  val witness_backedUp = not(timeline.keys().exists(m => timeline.get(m).covered >= 2))
}
