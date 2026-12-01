/**
 * One sequence of conditionally written objects: an Epilogue shared by racing
 * servers. The Basin Timeline writes its events by the same rules.
 *
 * Docs: epilogue-protocol.md; glossary/conditional-write.md,
 * conditional-read.md, empty-sentinel.md, margin.md, tombstone.md,
 * epilogue-compaction.md; diy/0zg0.
 *
 * Positions are Viewpoints. An ETag is an integer, EMPTY for the bucket's
 * empty-reference ETag. A PUT returns a fresh ETag, or `collide`s with EMPTY
 * while its margin is below MAX_MARGIN; the docs set no retry limit, so the
 * bound only keeps the model finite. `store` holds what S3 holds; `bucket`,
 * `up`, `expected` and `reply` are the observable state of spec-interface.md.
 */
module epilogue {
  pure val SERVERS = Set("s1", "s2")
  pure val BODIES = Set("x", "y")
  pure val VIEWPOINTS = 0.to(2)
  pure val END = 3
  pure val MAX_MARGIN = 2
  pure val EMPTY = 0
  // true: a recovering server completes a publication in progress before
  // counting it as published. false: the docs' present rule (see
  // `open_recoveredNeverReplaced`).
  pure val COMPLETE_ON_RECOVERY = false

  type Object = { kind: str, body: str, etag: int }
  type Write = { phase: str, vp: int, body: str, margin: int }
  type Entry = { kind: str, body: str, pending: bool }
  type Reply = { server: str, status: int, viewpoint: int }

  pure val ABSENT: Object = { kind: "absent", body: "", etag: -1 }
  pure val NONE: Write = { phase: "idle", vp: -1, body: "", margin: 0 }

  // Observable.
  var bucket: int -> Entry
  var up: str -> bool
  var expected: str -> int
  var reply: Reply
  // Private: exact objects, each server's write, the ETag supply, every 201
  // sent, entries a recovering server has materialized, and counters.
  var store: int -> Object
  var write: str -> Write
  var etags: int
  var acks: Set[{ vp: int, body: str, server: str }]
  var recovered: Set[{ vp: int, body: str }]
  var events: Set[str]

  pure def published(o: Object): bool = o.kind == "data" or o.kind == "tombstone"
  pure def tailOf(st: int -> Object): int =
    VIEWPOINTS.fold(0, (a, v) => if (published(st.get(v)) and v + 1 > a) v + 1 else a)
  pure def entry(o: Object): Entry =
    { kind: o.kind, body: o.body, pending: o.kind == "data" and o.etag == EMPTY }

  action stores(st: int -> Object): bool = all {
    store' = st,
    bucket' = VIEWPOINTS.mapBy(v => entry(st.get(v))),
  }

  action init = all {
    stores(VIEWPOINTS.mapBy(_ => ABSENT)),
    up' = SERVERS.mapBy(_ => true),
    expected' = SERVERS.mapBy(_ => 0),
    reply' = { server: "", status: 0, viewpoint: 0 },
    write' = SERVERS.mapBy(_ => NONE),
    etags' = 1,
    acks' = Set(),
    recovered' = Set(),
    events' = Set(),
  }

  action sameServers = all { up' = up, expected' = expected, reply' = reply, write' = write, acks' = acks }

  // S3 accepted the bytes. Acknowledge only if the ETag postcondition holds.
  action accepted(s: str, w: Write, etag: int): bool =
    if (etag == EMPTY) all {
      write' = write.set(s, { ...w, phase: "rewrite" }),
      up' = up, expected' = expected, reply' = reply, acks' = acks,
    } else all {
      write' = write.set(s, NONE),
      expected' = expected.set(s, w.vp + 1),
      reply' = { server: s, status: 201, viewpoint: w.vp },
      acks' = acks.union(Set({ vp: w.vp, body: w.body, server: s })),
      up' = up,
    }

  // Another writer won: 503 `stopped`, then exit.
  action lost(s: str): bool = all {
    write' = write.set(s, NONE),
    up' = up.set(s, false),
    expected' = expected.set(s, 0),
    reply' = { server: s, status: 503, viewpoint: 0 },
    acks' = acks,
  }

  action submit(s: str, vp: int, body: str, valid: bool): bool = all {
    up.get(s),
    write.get(s).phase == "idle",
    // Content (422) precedes the Viewpoint (409); neither advances.
    if (not(valid)) all {
      reply' = { server: s, status: 422, viewpoint: 0 }, write' = write,
    } else if (vp != expected.get(s)) all {
      reply' = { server: s, status: 409, viewpoint: expected.get(s) }, write' = write,
    } else all {
      reply' = reply, write' = write.set(s, { phase: "new", vp: vp, body: body, margin: 0 }),
    },
    stores(store),
    up' = up, expected' = expected, etags' = etags, acks' = acks, recovered' = recovered,
    events' = if (valid and vp != expected.get(s)) events.union(Set("conflict")) else events,
  }

  // PUT If-None-Match: *
  action putNew(s: str, collide: bool): bool = {
    val w = write.get(s)
    val etag = if (collide) EMPTY else etags
    all {
      w.phase == "new",
      collide implies w.margin < MAX_MARGIN,
      if (store.get(w.vp).kind == "absent") all {
        stores(store.set(w.vp, { kind: "data", body: w.body, etag: etag })),
        etags' = etags + 1,
        accepted(s, w, etag),
      } else all {
        not(collide), // the PUT stored nothing, so `collide` means nothing
        stores(store),
        etags' = etags,
        write' = write.set(s, { ...w, phase: "inspect" }),
        up' = up, expected' = expected, reply' = reply, acks' = acks,
      },
      recovered' = recovered, events' = events,
    }
  }

  // Read the key after 412. Zero length is a sentinel; anything else won.
  action inspect(s: str): bool = {
    val w = write.get(s)
    all {
      w.phase == "inspect",
      if (store.get(w.vp).kind == "sentinel") all {
        write' = write.set(s, { ...w, phase: "over" }),
        up' = up, expected' = expected, reply' = reply, acks' = acks,
        events' = events,
      } else all {
        lost(s),
        events' = events.union(Set("raceLost")),
      },
      stores(store), etags' = etags, recovered' = recovered,
    }
  }

  // PUT If-Match: EMPTY. S3 compares ETags only, so any object whose ETag is
  // EMPTY satisfies it, including another writer's publication in progress.
  action replaceEmpty(s: str, w: Write, collide: bool): bool = {
    val o = store.get(w.vp)
    val etag = if (collide) EMPTY else etags
    all {
      collide implies w.margin < MAX_MARGIN,
      if (o.kind != "absent" and o.etag == EMPTY) all {
        stores(store.set(w.vp, { kind: "data", body: w.body, etag: etag })),
        etags' = etags + 1,
        accepted(s, w, etag),
        events' = events.union(if (o.kind == "sentinel") Set("sentinelReplaced")
          else if (o.body != w.body) Set("inProgressReplaced") else Set("marginBumped")),
      } else all {
        not(collide),
        stores(store), etags' = etags,
        lost(s),
        events' = events.union(Set("raceLost")),
      },
      recovered' = recovered,
    }
  }

  action putOver(s: str, collide: bool): bool = all {
    write.get(s).phase == "over",
    replaceEmpty(s, write.get(s), collide),
  }

  // ETag postcondition failed: bump the trailing margin and PUT If-Match.
  action rewrite(s: str, collide: bool): bool = all {
    write.get(s).phase == "rewrite",
    replaceEmpty(s, { ...write.get(s), margin: write.get(s).margin + 1 }, collide),
  }

  action crash(s: str): bool = all {
    up.get(s),
    up' = up.set(s, false), expected' = expected.set(s, 0), write' = write.set(s, NONE),
    reply' = reply, acks' = acks,
    stores(store), etags' = etags, recovered' = recovered, events' = events,
  }

  // Recover from the lowest non-sentinel key, materializing what it names.
  action restart(s: str): bool = {
    val t = tailOf(store)
    val st = if (COMPLETE_ON_RECOVERY)
        VIEWPOINTS.mapBy(v =>
          if (store.get(v).kind == "data" and store.get(v).etag == EMPTY) { ...store.get(v), etag: etags + v }
          else store.get(v))
      else store
    all {
      not(up.get(s)),
      stores(st),
      etags' = if (COMPLETE_ON_RECOVERY) etags + END else etags,
      up' = up.set(s, true), expected' = expected.set(s, t),
      recovered' = recovered.union(
        VIEWPOINTS.filter(v => st.get(v).kind == "data").map(v => { vp: v, body: st.get(v).body })),
      write' = write, reply' = reply, acks' = acks,
      events' = if (t > 0) events.union(Set("recovered")) else events,
    }
  }

  action placeSentinel(vp: int): bool = all {
    store.get(vp).kind == "absent",
    stores(store.set(vp, { kind: "sentinel", body: "", etag: EMPTY })),
    sameServers, etags' = etags, recovered' = recovered, events' = events,
  }

  // Epilogue compaction replaces a retired marker, below a retained one.
  action compact(vp: int): bool = all {
    store.get(vp).kind == "data", store.get(vp).etag != EMPTY,
    VIEWPOINTS.exists(v => v > vp and store.get(v).kind == "data" and store.get(v).etag != EMPTY),
    stores(store.set(vp, { kind: "tombstone", body: "", etag: etags })),
    etags' = etags + 1,
    sameServers, recovered' = recovered, events' = events.union(Set("compacted")),
  }

  action step = any {
    nondet s = SERVERS.oneOf()
    nondet vp = VIEWPOINTS.oneOf()
    nondet body = BODIES.oneOf()
    nondet valid = Set(true, false).oneOf()
    submit(s, vp, body, valid),
    nondet s = SERVERS.oneOf()
    nondet collide = Set(true, false).oneOf()
    putNew(s, collide),
    nondet s = SERVERS.oneOf()
    inspect(s),
    nondet s = SERVERS.oneOf()
    nondet collide = Set(true, false).oneOf()
    putOver(s, collide),
    nondet s = SERVERS.oneOf()
    nondet collide = Set(true, false).oneOf()
    rewrite(s, collide),
    nondet s = SERVERS.oneOf()
    crash(s),
    nondet s = SERVERS.oneOf()
    restart(s),
    nondet vp = VIEWPOINTS.oneOf()
    placeSentinel(vp),
    nondet vp = VIEWPOINTS.oneOf()
    compact(vp),
  }

  // ------------------------------------------------------------- invariants
  // An acknowledged commit stays durable with its own bytes, or a tombstone.
  val ackedDurable = acks.forall(a => {
    val o = store.get(a.vp)
    o.kind == "tombstone" or (o.kind == "data" and o.body == a.body and o.etag != EMPTY)
  })
  // First writer wins: one acknowledgement per position.
  val oneWinner = acks.forall(a => acks.forall(b => a.vp == b.vp implies a == b))
  val gapless = VIEWPOINTS.forall(v => v < tailOf(store) implies published(store.get(v)))
  val sentinelsTrail = VIEWPOINTS.forall(v => store.get(v).kind == "sentinel" implies v >= tailOf(store))
  // Compaction never replaces the latest entry.
  val latestRetained = VIEWPOINTS.forall(v => v == tailOf(store) - 1 implies store.get(v).kind == "data")
  // A running server never expects a Viewpoint past the published tail, and
  // writes only at the one it expects.
  val nextPublished = SERVERS.forall(s => up.get(s) implies expected.get(s) <= tailOf(store))
  val writesAtNext = SERVERS.forall(s => write.get(s).phase != "idle" implies write.get(s).vp == expected.get(s))
  val conflictNamesNext = reply.status == 409 implies reply.viewpoint <= tailOf(store)
  val downIdle = SERVERS.forall(s => not(up.get(s)) implies (write.get(s) == NONE and expected.get(s) == 0))

  val safety = and {
    ackedDurable, oneWinner, gapless, sentinelsTrail, latestRetained, nextPublished, writesAtNext,
    conflictNamesNext, downIdle,
  }

  // Open finding: bytes a recovering server materialized can be replaced
  // later. A publication in progress counts as published, but a writer that
  // saw the sentinel before it, or that also collided, can still overwrite it.
  // Violated under the present rule; holds with COMPLETE_ON_RECOVERY.
  val open_recoveredNeverReplaced = recovered.forall(r =>
    store.get(r.vp).kind == "tombstone" or store.get(r.vp).body == r.body)

  // ------------------------------------------- witnesses, each reachable
  val witness_conflict = not(events.contains("conflict"))
  val witness_raceLost = not(events.contains("raceLost"))
  val witness_sentinelReplaced = not(events.contains("sentinelReplaced"))
  val witness_marginBumped = not(events.contains("marginBumped"))
  val witness_inProgressReplaced = not(events.contains("inProgressReplaced"))
  val witness_recovered = not(events.contains("recovered"))
  val witness_compacted = not(events.contains("compacted"))
  val witness_twoWriters = not(acks.exists(a => acks.exists(b => a.server != b.server)))
  val witness_full = tailOf(store) < END

  // s1 saw a sentinel; s2 replaced it, collided with EMPTY, crashed, and on
  // recovery counted its own object as published. s1 then replaces it.
  // Under the present rule s2 has materialized bytes that no longer exist.
  run recoveredReplacedTest = init
    .then(placeSentinel(0))
    .then(submit("s1", 0, "x", true)).then(putNew("s1", false)).then(inspect("s1"))
    .then(submit("s2", 0, "y", true)).then(putNew("s2", false)).then(inspect("s2"))
    .then(putOver("s2", true))
    .then(crash("s2")).then(restart("s2"))
    .then(putOver("s1", false))
    .expect(and {
      safety,
      open_recoveredNeverReplaced == COMPLETE_ON_RECOVERY,
      up.get("s1") == not(COMPLETE_ON_RECOVERY),
      store.get(0).body == if (COMPLETE_ON_RECOVERY) "y" else "x",
    })
}
