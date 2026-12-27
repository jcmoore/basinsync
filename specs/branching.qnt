/**
 * Branching a Flow: a new Flow goes on from a point in another's history, which it reads
 * there until it has a marker of its own. Until then a lock holds compactions back.
 *
 * Docs: branching-protocol.md; diy/0zge/261226-flow-branching.
 *
 * All of this is decided in the Basin's one order of events, and each action that changes
 * its state is one of them. What a server looked at before asking for one may be out of
 * date by then. compaction.qnt has what a round does: as it publishes its Viewpoint before it
 * deletes anything, here all that is before that is gone at once.
 */
module branching {
  pure val FLOWS = Set("a", "b", "c")  // "a" is no branch
  pure val LONGEST = 2                 // Events of a Flow at most
  pure val MARKERS = 3
  type Event = (str, int)
  type Marker = { covers: int, state: Set[Event] }  // the events that its state includes
  type Origin = { source: str, viewpoint: int, milestone: int }
  type Asked = { destination: str, source: str, milestone: int }
  pure val NOWHERE: Origin = { source: "", viewpoint: 0, milestone: 0 }

  var flows: Set[str]                // that exist
  var events: str -> int             // published
  var stored: str -> int             // of those, how many BulkOrders have
  var markers: str -> List[Marker]
  var origins: str -> Origin
  var locks: Set[str]                // branches whose origin is locked
  var threshold: str -> int          // the Viewpoint asked for
  var target: str -> int             // that a round has begun for
  var finished: str -> int
  var parked: Set[str]               // Flows whose task waits for a lock to go
  // Private.
  var requests: Set[Asked]           // whose Milestones were found in S3
  var blocked: Set[str]              // Flows that the Basin's leader has seen a lock hold back
  var inherited: str -> Set[Event]   // what each branch was made from
  var happened: Set[str]

  // ----------------------------------------------------------------- helpers
  pure def within(f: str, after: int, through: int): Set[Event] =
    1.to(LONGEST).filter(m => m > after and m <= through).map(m => (f, m))
  pure def most(ms: Set[int]): int = ms.fold(0, (a, m) => if (m > a) m else a)
  def count(f: str): int = markers.get(f).length()
  def covers(f: str, vp: int): int = if (vp == 0 or vp > count(f)) 0 else markers.get(f)[vp - 1].covers
  def isBranch(f: str): bool = origins.get(f).source != ""
  def on(f: str): Set[str] = locks.filter(d => origins.get(d).source == f)
  // The Viewpoint that a round may begin for.
  def least(f: str, limit: int): int =
    on(f).fold(limit, (a, d) => if (origins.get(d).viewpoint < a) origins.get(d).viewpoint else a)
  def goal(f: str): int = least(f, threshold.get(f))
  // The last marker that covers no more than a Milestone. A branch without any will have
  // one that covers nothing.
  def base(f: str, milestone: int): int =
    if (count(f) == 0 and isBranch(f)) 1
    else most(1.to(MARKERS).filter(vp => vp <= count(f) and covers(f, vp) <= milestone))

  // What a reader finds for a branch without a marker, going from Flow to Flow.
  type Found = { ok: bool, state: Set[Event] }
  def follow(d: str, before: Found): Found = {
    val o = origins.get(d)
    val s = o.source
    val rest = within(s, covers(s, o.viewpoint), o.milestone)
    if (o.viewpoint == 0) { ok: target.get(s) == 0, state: rest }
    else if (o.viewpoint <= count(s))
      { ok: o.viewpoint >= target.get(s), state: markers.get(s)[o.viewpoint - 1].state.union(rest) }
    else { ok: before.ok, state: before.state.union(rest) }
  }
  // Two branches at most follow each other here.
  def read(d: str): Found = {
    val s = origins.get(d).source
    follow(d, if (locks.contains(s)) follow(s, { ok: false, state: Set() }) else { ok: false, state: Set() })
  }

  action init = all {
    flows' = Set("a"), events' = FLOWS.mapBy(_ => 0), stored' = FLOWS.mapBy(_ => 0),
    markers' = FLOWS.mapBy(_ => []), origins' = FLOWS.mapBy(_ => NOWHERE), locks' = Set(),
    threshold' = FLOWS.mapBy(_ => 0), target' = FLOWS.mapBy(_ => 0), finished' = FLOWS.mapBy(_ => 0),
    parked' = Set(), requests' = Set(), blocked' = Set(), inherited' = FLOWS.mapBy(_ => Set()),
    happened' = Set(),
  }
  action sameEvents = all { events' = events, stored' = stored }
  action sameFlows = all { flows' = flows, origins' = origins, inherited' = inherited }
  action sameTasks = all { threshold' = threshold, target' = target, finished' = finished }
  action sameLeader = all { requests' = requests, blocked' = blocked }

  // ----------------------------------------------------------------- clients
  action deliver(f: str): bool = all {
    flows.contains(f), events.get(f) < LONGEST,
    events' = events.setBy(f, n => n + 1),
    stored' = stored, markers' = markers, locks' = locks, parked' = parked,
    happened' = happened, sameFlows, sameTasks, sameLeader,
  }
  action archive(f: str): bool = all {
    stored.get(f) < events.get(f),
    stored' = stored.set(f, events.get(f)),
    events' = events, markers' = markers, locks' = locks, parked' = parked,
    happened' = happened, sameFlows, sameTasks, sameLeader,
  }
  // Tasks that no lock at or before the last round holds back any more.
  def woken(left: Set[str]): Set[str] =
    parked.filter(f => left.exists(d => origins.get(d).source == f and origins.get(d).viewpoint <= finished.get(f)))
  // A branch's first marker is what it was made from, and ends its lock.
  action commit(f: str, milestone: int): bool = {
    val first = count(f) == 0
    val left = if (first) locks.exclude(Set(f)) else locks
    val before = if (first) inherited.get(f) else markers.get(f)[count(f) - 1].state
    all {
      flows.contains(f), count(f) < MARKERS,
      milestone >= covers(f, count(f)), milestone <= stored.get(f),
      (first and isBranch(f)) implies milestone == 0,
      markers' = markers.setBy(f, l => l.append({
        covers: milestone, state: before.union(within(f, covers(f, count(f)), milestone)),
      })),
      locks' = left,
      parked' = woken(left),
      happened' = happened.union(if (first and on(f) != Set()) Set("parent") else Set())
        .union(if (woken(left) != parked) Set("woken") else Set()),
      sameEvents, sameFlows, sameTasks, sameLeader,
    }
  }

  // --------------------------------------------------------------- branching
  // The Milestone is what a marker covers, or some BulkOrder has it.
  action ask(asked: Asked): bool = all {
    flows.contains(asked.source),
    not(flows.contains(asked.destination)),
    asked.milestone <= stored.get(asked.source) or
      1.to(MARKERS).exists(vp => vp <= count(asked.source) and covers(asked.source, vp) == asked.milestone),
    requests' = requests.union(Set(asked)),
    blocked' = blocked, markers' = markers, locks' = locks, parked' = parked,
    happened' = happened, sameEvents, sameFlows, sameTasks,
  }
  action branch(asked: Asked): bool = {
    val d = asked.destination
    val s = asked.source
    val vp = base(s, asked.milestone)
    all {
      requests.contains(asked),
      not(flows.contains(d)),
      vp >= target.get(s),
      flows' = flows.union(Set(d)),
      origins' = origins.set(d, { source: s, viewpoint: vp, milestone: asked.milestone }),
      inherited' = inherited.set(d, inherited.get(s).union(within(s, 0, asked.milestone))),
      locks' = locks.union(Set(d)),
      requests' = requests.exclude(Set(asked)),
      happened' = happened.union(if (vp == 0) Set("unmarked") else Set()),
      blocked' = blocked, markers' = markers, parked' = parked, sameEvents, sameTasks,
    }
  }
  // -------------------------------------------------------------- compacting
  action request(f: str, vp: int): bool = all {
    vp <= count(f), vp > target.get(f), vp != threshold.get(f),
    threshold' = threshold.set(f, vp),
    parked' = parked.exclude(Set(f)),
    target' = target, finished' = finished, markers' = markers, locks' = locks,
    happened' = happened, sameEvents, sameFlows, sameLeader,
  }
  action begin(f: str): bool = all {
    target.get(f) == finished.get(f),
    goal(f) > target.get(f),
    target' = target.set(f, goal(f)),
    happened' = happened.union(if (goal(f) < threshold.get(f)) Set("partly") else Set())
      .union(if (finished.get(f) > 0 and happened.contains("partly") and goal(f) == threshold.get(f)) Set("rest") else Set()),
    threshold' = threshold, finished' = finished, markers' = markers, locks' = locks, parked' = parked,
    sameEvents, sameFlows, sameLeader,
  }
  action finish(f: str): bool = all {
    target.get(f) > finished.get(f),
    finished' = finished.set(f, target.get(f)),
    threshold' = threshold, target' = target, markers' = markers, locks' = locks, parked' = parked,
    happened' = happened, sameEvents, sameFlows, sameLeader,
  }
  // Nothing to begin for a lock's sake. By the time that is recorded, the lock may be gone.
  def held(f: str): bool =
    target.get(f) == finished.get(f) and threshold.get(f) > finished.get(f) and goal(f) <= finished.get(f)
  action notice(f: str): bool = all {
    held(f),
    blocked' = blocked.union(Set(f)),
    requests' = requests, markers' = markers, locks' = locks, parked' = parked,
    happened' = happened, sameEvents, sameFlows, sameTasks,
  }
  action park(f: str): bool = all {
    blocked.contains(f),
    blocked' = blocked.exclude(Set(f)),
    parked' = if (held(f)) parked.union(Set(f)) else parked,
    requests' = requests, markers' = markers, locks' = locks, happened' = happened,
    sameEvents, sameFlows, sameTasks,
  }

  action step = any {
    nondet f = FLOWS.oneOf()
    deliver(f),
    nondet f = FLOWS.oneOf()
    archive(f),
    nondet f = FLOWS.oneOf()
    nondet milestone = 0.to(LONGEST).oneOf()
    commit(f, milestone),
    nondet d = FLOWS.oneOf()
    nondet s = FLOWS.oneOf()
    nondet milestone = 0.to(LONGEST).oneOf()
    ask({ destination: d, source: s, milestone: milestone }),
    nondet d = FLOWS.oneOf()
    nondet s = FLOWS.oneOf()
    nondet milestone = 0.to(LONGEST).oneOf()
    branch({ destination: d, source: s, milestone: milestone }),
    nondet f = FLOWS.oneOf()
    nondet vp = 1.to(MARKERS).oneOf()
    request(f, vp),
    nondet f = FLOWS.oneOf()
    begin(f),
    nondet f = FLOWS.oneOf()
    finish(f),
    nondet f = FLOWS.oneOf()
    notice(f),
    nondet f = FLOWS.oneOf()
    park(f),
  }

  // ------------------------------------------------------------- invariants
  // A branch without a marker has its lock, and so can be read, wherever that leads, and is
  // what it was made from.
  val holding = flows.forall(d => (isBranch(d) and count(d) == 0) iff locks.contains(d))
  val locked = locks.forall(d => read(d) == { ok: true, state: inherited.get(d) })
  // A marker always says the same as the history before it.
  val faithful = flows.forall(f => markers.get(f).indices().forall(i => {
    val marker = markers.get(f)[i]
    marker.state == inherited.get(f).union(within(f, 0, marker.covers))
  }))
  // A lock only ever holds back its branch's own source.
  val parents = locks.forall(d => count(d) == 0 and target.get(origins.get(d).source) <= origins.get(d).viewpoint)
  // Whatever waits for a lock to go has one to wait for.
  val awake = parked.forall(f => held(f))

  val safety = and { holding, locked, faithful, parents, awake }

  // ------------------------------------------- witnesses, each reachable
  val witness_chain = not(locks == Set("b", "c") and origins.get("c").source == "b" and origins.get("c").milestone > 0)
  // The middle one has its marker and is compacted, and so is its source.
  val witness_parent = not(happened.contains("parent") and target.get("a") > origins.get("b").viewpoint and origins.get("b").source == "a")
  val witness_unmarked = not(happened.contains("unmarked") and threshold.get("a") > 0 and parked.contains("a"))
  val witness_rest = not(happened.contains("rest"))
  val witness_woken = not(happened.contains("woken") and finished.get("a") > 0 and parked == Set())
  val witness_peers = not(origins.get("b") == origins.get("c") and count("b") > 0 and locks.contains("c"))
}
