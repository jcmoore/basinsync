/**
 * Compacting a Flow: the Basin decides, the Jet refuses what is to go and lets go of its
 * BulkOrders, and the Basin then deletes objects and retires markers.
 *
 * Docs: compaction-protocol.md; diy/0zgd/261226-flow-compaction.
 *
 * There is one Flow. Each object operation and each published event is an action, so a
 * server may stop between any two. What it had asked of S3 then may still land, late and
 * more than once: a server that lost the lead wrote it, or a retry did. leases.qnt has
 * what a compaction releases, and heap.qnt what becomes of a freed node.
 */
module compaction {
  pure val LONGEST = 5   // Events at most
  pure val MARKERS = 3
  type Order = { lo: int, hi: int }  // its first and last event

  // Observable.
  var events: int              // published
  var orders: Set[Order]       // the Jet's index
  var stored: Set[Order]       // of those, the ones it has an ETag for
  var objects: Set[Order]      // in the bucket
  var compacted: int           // the Jet refuses reads that start before it
  var covers: List[int]        // of each marker
  var threshold: int           // the Viewpoint asked for
  var target: int              // the Viewpoint compacted to, in `flow_compactions`
  var finished: int            // the last one whose round is over
  var recheck: bool            // the bucket is to be listed once more
  var kept: int                // the first marker that the Basin still has a row for
  var markers: Set[int]        // in the Epilogue
  var tombstones: Set[int]
  var signs: Set[int]
  var marking: Set[int]        // tasks
  // Private.
  var uploads: Set[Order]      // PUTs ever sent, each of which may land again
  var deletes: Set[Order]      // DELETEs ever sent, likewise
  var pushed: Set[int]         // Milestones ever sent to the Jet, likewise
  var cleared: bool            // the Basin's leader has found nothing left to delete
  var strays: Set[Order]       // came back after that Milestone was compacted
  var happened: Set[str]

  // ----------------------------------------------------------------- helpers
  pure def most(ms: Set[int]): int = ms.fold(0, (a, m) => if (m > a) m else a)
  pure def coversAt(cs: List[int], vp: int): int = if (vp == 0) 0 else cs[vp - 1]
  pure def between(after: int, through: int): Set[int] = 1.to(LONGEST).filter(m => m > after and m <= through)
  pure def holds(o: Order, m: int): bool = o.lo <= m and m <= o.hi
  // Where the next BulkOrder starts, less one: the index may be empty by now.
  def planned: int = most(orders.map(o => o.hi).union(Set(compacted)))
  def goal: int = coversAt(covers, target)
  // Through where every BulkOrder is there.
  def archived: int = most(0.to(LONGEST).filter(m =>
    m >= compacted and between(compacted, m).forall(n => stored.exists(o => holds(o, n)))))
  // What whoever has only the bucket finds: the last BulkOrder that starts no later.
  def found(m: int): bool = {
    val before = objects.filter(o => o.lo <= m)
    before.exists(o => holds(o, m) and before.forall(p => p.lo <= o.lo))
  }

  action init = all {
    events' = 0, orders' = Set(), stored' = Set(), objects' = Set(), compacted' = 0, covers' = [],
    threshold' = 0, target' = 0, finished' = 0, recheck' = false, kept' = 1, markers' = Set(),
    tombstones' = Set(), signs' = Set(), marking' = Set(), uploads' = Set(), deletes' = Set(),
    pushed' = Set(), cleared' = false, strays' = Set(), happened' = Set(),
  }
  action sameFlow = all { events' = events, covers' = covers }
  action sameIndex = all { orders' = orders, stored' = stored, compacted' = compacted }
  action sameTask = all { threshold' = threshold, target' = target, finished' = finished, recheck' = recheck }
  action sameEpilogue = all {
    kept' = kept, markers' = markers, tombstones' = tombstones, signs' = signs, marking' = marking,
  }
  action sameBucket = all { objects' = objects, strays' = strays }
  action sameSent = all { uploads' = uploads, deletes' = deletes, pushed' = pushed }
  action sameWorker = all { cleared' = cleared, happened' = happened }

  // ----------------------------------------------------------------- clients
  action deliver(count: int): bool = all {
    events + count <= LONGEST,
    events' = events + count,
    covers' = covers, sameIndex, sameTask, sameEpilogue, sameBucket, sameSent, sameWorker,
  }
  action commit(milestone: int): bool = all {
    covers.length() < MARKERS,
    milestone >= coversAt(covers, covers.length()),
    // Some BulkOrder has that event, or it covers no more than the one before.
    milestone == coversAt(covers, covers.length()) or found(milestone),
    covers' = covers.append(milestone),
    marking' = marking.union(Set(covers.length() + 1)),
    events' = events, kept' = kept, markers' = markers, tombstones' = tombstones, signs' = signs,
    sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  // The last request counts, for as long as no round has begun for it.
  action request(vp: int): bool = all {
    vp <= covers.length(),
    vp > target,
    threshold' = vp,
    target' = target, finished' = finished, recheck' = recheck,
    sameFlow, sameIndex, sameEpilogue, sameBucket, sameSent, sameWorker,
  }

  // ----------------------------------------------- what goes on all the while
  action promote(vp: int): bool = all {
    marking.contains(vp),
    marking' = marking.exclude(Set(vp)),
    signs' = signs.union(Set(vp)),
    kept' = kept, markers' = markers, tombstones' = tombstones,
    sameFlow, sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  // A backup's copy, or a compaction's own. It never replaces a tombstone.
  action replicate(vp: int): bool = all {
    vp <= covers.length(), vp >= kept,
    not(tombstones.contains(vp)),
    markers' = markers.union(Set(vp)),
    kept' = kept, tombstones' = tombstones, signs' = signs, marking' = marking,
    sameFlow, sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  action plan(through: int): bool = all {
    through > planned, through <= events,
    orders' = orders.union(Set({ lo: planned + 1, hi: through })),
    uploads' = uploads.union(Set({ lo: planned + 1, hi: through })),
    happened' = if (orders == Set() and compacted > 0) happened.union(Set("emptied")) else happened,
    stored' = stored, compacted' = compacted, deletes' = deletes, pushed' = pushed, cleared' = cleared,
    sameFlow, sameTask, sameEpilogue, sameBucket,
  }
  action land(o: Order): bool = all {
    uploads.contains(o),
    not(objects.contains(o)),
    objects' = objects.union(Set(o)),
    strays' = if (o.lo <= compacted) strays.union(Set(o)) else strays,
    happened' = if (o.lo <= compacted and recheck) happened.union(Set("late")) else happened,
    cleared' = cleared, sameFlow, sameIndex, sameTask, sameEpilogue, sameSent,
  }
  action complete(o: Order): bool = all {
    orders.contains(o), objects.contains(o),
    stored' = stored.union(Set(o)),
    orders' = orders, compacted' = compacted,
    sameFlow, sameTask, sameEpilogue, sameBucket, sameSent, sameWorker,
  }

  // ------------------------------------------------------------------- a round
  // Nothing is promoted any more for a marker that is to go, nor for the one that stays,
  // which is in the Epilogue. It stops short of what was asked for where a branch has a lock,
  // as branching.qnt says.
  action begin(through: int): bool = all {
    target == finished,
    through > target, through <= threshold,
    marking.forall(vp => vp > through),
    markers.contains(through),
    target' = through,
    cleared' = false,
    threshold' = threshold, finished' = finished, recheck' = recheck, happened' = happened,
    sameFlow, sameIndex, sameEpilogue, sameBucket, sameSent,
  }
  action push: bool = all {
    target > finished, compacted < goal,
    pushed' = pushed.union(Set(goal)),
    uploads' = uploads, deletes' = deletes,
    sameFlow, sameIndex, sameTask, sameEpilogue, sameBucket, sameWorker,
  }
  // The Jet uploads what will be left of the BulkOrder that a Milestone is inside.
  action trim(milestone: int, o: Order): bool = all {
    pushed.contains(milestone), milestone > compacted,
    stored.contains(o), holds(o, milestone), o.hi > milestone,
    uploads' = uploads.union(Set({ lo: milestone + 1, hi: o.hi })),
    deletes' = deletes, pushed' = pushed,
    sameFlow, sameIndex, sameTask, sameEpilogue, sameBucket, sameWorker,
  }
  // One event of the Jet's.
  action compact(milestone: int): bool = {
    val gone = orders.filter(o => o.lo <= milestone)
    val left = gone.filter(o => o.hi > milestone).map(o => { lo: milestone + 1, hi: o.hi })
    all {
      pushed.contains(milestone), milestone > compacted,
      gone.subseteq(stored),
      gone.exists(o => holds(o, milestone)),
      left.subseteq(objects),
      orders' = orders.exclude(gone).union(left),
      stored' = stored.exclude(gone).union(left),
      compacted' = milestone,
      // Whatever of it is still there waits for the round, not for a later LIST.
      happened' = if (left != Set()) happened.union(Set("trimmed")) else happened,
      cleared' = cleared, sameFlow, sameTask, sameEpilogue, sameBucket, sameSent,
    }
  }
  // LIST, and DELETE what the Jet has let go of: in a round, after a sweep, or once more
  // after a round.
  action list: bool = all {
    compacted > 0,
    deletes' = deletes.union(objects.filter(o => o.lo <= compacted)),
    cleared' = (target > finished and compacted >= goal and objects.forall(o => o.lo > compacted)),
    recheck' = if (target == finished) false else recheck,
    threshold' = threshold, target' = target, finished' = finished, uploads' = uploads, pushed' = pushed,
    happened' = happened, sameFlow, sameIndex, sameEpilogue, sameBucket,
  }
  action erase(o: Order): bool = all {
    deletes.contains(o), objects.contains(o),
    objects' = objects.exclude(Set(o)),
    strays' = strays.exclude(Set(o)),
    sameFlow, sameIndex, sameTask, sameEpilogue, sameSent, sameWorker,
  }
  def retiring: bool = target > finished and (cleared or goal == 0)
  action retire(vp: int): bool = all {
    retiring,
    vp >= kept, vp < target, not(tombstones.contains(vp)),
    tombstones' = tombstones.union(Set(vp)),
    markers' = markers.exclude(Set(vp)),
    kept' = kept, signs' = signs, marking' = marking,
    sameFlow, sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  action unsign(vp: int): bool = all {
    tombstones.contains(vp), signs.contains(vp),
    signs' = signs.exclude(Set(vp)),
    kept' = kept, markers' = markers, tombstones' = tombstones, marking' = marking,
    sameFlow, sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  // Release its edges and forget it.
  action drop: bool = all {
    retiring, kept < target,
    tombstones.contains(kept), not(signs.contains(kept)),
    kept' = kept + 1,
    markers' = markers, tombstones' = tombstones, signs' = signs, marking' = marking,
    sameFlow, sameIndex, sameTask, sameBucket, sameSent, sameWorker,
  }
  action finish: bool = all {
    retiring, kept == target,
    finished' = target,
    recheck' = true,
    cleared' = false,
    happened' = if (finished > 0) happened.union(Set("again")) else happened,
    threshold' = threshold, target' = target,
    sameFlow, sameIndex, sameEpilogue, sameBucket, sameSent,
  }
  // Another server takes the round up, and knows only what is published or stored.
  action crash: bool = all {
    cleared,
    cleared' = false,
    happened' = happened,
    sameFlow, sameIndex, sameTask, sameEpilogue, sameBucket, sameSent,
  }

  pure val ORDERS = tuples(1.to(LONGEST), 1.to(LONGEST)).map(p => { lo: p._1, hi: p._2 }).filter(o => o.lo <= o.hi)
  action step = any {
    nondet count = 1.to(3).oneOf()
    deliver(count),
    nondet milestone = 0.to(LONGEST).oneOf()
    commit(milestone),
    nondet vp = 1.to(MARKERS).oneOf()
    request(vp),
    nondet vp = 1.to(MARKERS).oneOf()
    promote(vp),
    nondet vp = 1.to(MARKERS).oneOf()
    replicate(vp),
    nondet through = 1.to(LONGEST).oneOf()
    plan(through),
    nondet o = ORDERS.oneOf()
    land(o),
    nondet o = ORDERS.oneOf()
    complete(o),
    nondet vp = 1.to(MARKERS).oneOf()
    begin(vp),
    push,
    nondet milestone = 1.to(LONGEST).oneOf()
    nondet o = ORDERS.oneOf()
    trim(milestone, o),
    nondet milestone = 1.to(LONGEST).oneOf()
    compact(milestone),
    list,
    nondet o = ORDERS.oneOf()
    erase(o),
    nondet vp = 1.to(MARKERS).oneOf()
    retire(vp),
    nondet vp = 1.to(MARKERS).oneOf()
    unsign(vp),
    drop,
    finish,
    crash,
  }

  // ------------------------------------------------------------- invariants
  // A link that the Jet gives works.
  val linksWork = stored.subseteq(objects) and stored.subseteq(orders)
  // Its BulkOrders follow each other from where it refuses reads.
  val gapless = and {
    between(compacted, planned).forall(m => orders.filter(o => holds(o, m)).size() == 1),
    orders.forall(o => o.lo > compacted),
  }
  // Whoever has only the bucket can start from any marker that no round is retiring.
  val bucketReads = markers.filter(vp => vp >= target).forall(vp =>
    between(coversAt(covers, vp), archived).forall(m => found(m)))
  // The event that any marker covers has a BulkOrder, for a round to read the strength there,
  // unless an earlier round has begun to compact it.
  val coveredFound = covers.indices().forall(i => covers[i] <= goal or found(covers[i]))
  // The one to start from is always there, promoted, once anything goes.
  val markerLeft = target > 0 implies (markers.contains(target) and signs.contains(target))
  // A sign means that its whole graph is there.
  val signsHeld = signs.forall(vp => vp >= kept)
  val nothingPromoting = marking.forall(vp => vp > target)
  // The Basin never retires what a reader of the Jet may start from.
  val refusedFirst = and {
    compacted <= goal,
    (tombstones != Set() and target == finished) implies compacted == goal,
    tombstones.forall(vp => vp < target),
  }
  // Once a round is over, only an upload that lands afterwards brings any of it back.
  val gone = objects.forall(o => o.lo > coversAt(covers, finished) or strays.contains(o))
  val nothingKept = kept >= finished

  val safety = and {
    linksWork, gapless, bucketReads, coveredFound, markerLeft, signsHeld, nothingPromoting, refusedFirst, gone, nothingKept,
  }

  // ------------------------------------------- witnesses, each reachable
  val witness_finished = not(finished > 1 and compacted > 0)
  val witness_trimmed = not(finished > 0 and happened.contains("trimmed"))
  // Everything went, and the next BulkOrder starts where that ended.
  val witness_emptied = not(happened.contains("emptied") and stored != Set())
  val witness_late = not(happened.contains("late") and strays == Set() and not(recheck))
  val witness_again = not(happened.contains("again"))
  // Later markers may cover no more events than the one before.
  val witness_sameEvents = not(happened.contains("again") and goal > 0 and coversAt(covers, 1) == goal)
  val witness_noEvents = not(finished > 1 and goal == 0)
  // The bucket has both for a while.
  val witness_overlap = not(objects.exists(o => objects.exists(p => p.lo > o.lo and p.hi == o.hi)))
}
