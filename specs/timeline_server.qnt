/**
 * The Basin Timeline as this server schedules it, for model-based tests of the
 * server's pipeline (src/server_pipeline/mbt.rs). Same state and actions as
 * timeline.qnt, with the server's deterministic choices pinned:
 *
 * - a batch holds the oldest queued requests, up to BATCH_MAX;
 * - backups are left out: the driver runs the server with them disabled.
 *
 * `start_racing` is a second initial state for the driver to explore from.
 */
module timeline_server {
  import timeline.* from "./timeline"

  pure def oldest(q: List[str]): Set[str] =
    q.slice(0, if (q.length() < BATCH_MAX) q.length() else BATCH_MAX).foldl(Set(), (a, r) => a.union(Set(r)))

  action serverStep = any {
    nondet s = SERVERS.oneOf()
    nondet r = REQUESTS.oneOf()
    submit(s, r),
    nondet s = SERVERS.oneOf()
    prepare(s, oldest(queue.get(s))),
    nondet s = SERVERS.oneOf()
    publish(s),
    nondet s = SERVERS.oneOf()
    nondet written = Set(true, false).oneOf()
    publishFail(s, written),
    nondet s = SERVERS.oneOf()
    probeFail(s),
    nondet s = SERVERS.oneOf()
    ack(s),
    nondet s = SERVERS.oneOf()
    catchUp(s),
    nondet s = SERVERS.oneOf()
    crash(s),
    nondet s = SERVERS.oneOf()
    restart(s),
    nondet m = MILESTONES.oneOf()
    placeSentinel(m),
  }

  // Both servers have prepared Milestone 1 from a drained pipeline: one of
  // their PUTs will lose. Random traces rarely get here.
  action start_racing = init
    .then(submit("s1", "r1")).then(prepare("s1", Set("r1")))
    .then(submit("s2", "r3")).then(prepare("s2", Set("r3")))
}
