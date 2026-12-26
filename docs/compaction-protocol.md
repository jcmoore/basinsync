[analogue]: <glossary/analogue.md>
[auth-protocol]: <auth-protocol.md>
[basin]: <glossary/basin.md>
[basin-backup]: <basin-backup.md>
[branch-lock]: <glossary/branch-lock.md>
[branching-protocol]: <branching-protocol.md>
[bulk-manifest]: <glossary/bulk-manifest.md>
[bulk-order]: <glossary/bulk-order.md>
[byte-coordinate]: <glossary/byte-coordinate.md>
[commit-marker]: <glossary/commit-marker.md>
[compaction-task]: <glossary/compaction-task.md>
[conditional-write]: <glossary/conditional-write.md>
[crc32c]: <glossary/crc32c.md>
[delta-event]: <glossary/delta-event.md>
[epilogue]: <glossary/epilogue.md>
[epilogue-compaction]: <glossary/epilogue-compaction.md>
[epilogue-protocol]: <epilogue-protocol.md>
[etag]: <glossary/etag.md>
[flow]: <glossary/flow.md>
[flow-compaction]: <glossary/flow-compaction.md>
[flow-reads]: <flow-reads.md>
[follower-protocol]: <follower-protocol.md>
[jet]: <glossary/jet.md>
[jet-timeline]: <jet-timeline.md>
[json0]: <glossary/json0.md>
[kernel-compaction-protocol]: <kernel-compaction-protocol.md>
[leader]: <glossary/leader.md>
[lease-protocol]: <lease-protocol.md>
[leasing-window]: <glossary/leasing-window.md>
[marking-task]: <glossary/marking-task.md>
[message-schemas]: <message-schemas.md>
[milestone]: <glossary/milestone.md>
[node]: <glossary/node.md>
[old-generation]: <glossary/old-generation.md>
[promotion-sign]: <glossary/promotion-sign.md>
[publication]: <glossary/publication.md>
[strength]: <glossary/strength.md>
[sweeping-task]: <glossary/sweeping-task.md>
[timeline]: <glossary/timeline.md>
[tombstone]: <glossary/tombstone.md>
[update-id]: <glossary/update-id.md>
[viewpoint]: <glossary/viewpoint.md>
[young-generation]: <glossary/young-generation.md>

# Compaction protocol

*Compacting a Flow*[~][flow-compaction] to a *Viewpoint*[~][viewpoint] discards what only
an earlier start would need: the *markers*[~][commit-marker] before it, the
*events*[~][delta-event] that its *marker*[~][commit-marker]
*covers*[~][lease-protocol], and the *nodes*[~][node] that nothing else retains. The
*Flow*[~][flow] then begins at that *marker*[~][commit-marker].

## Asking

`POST /api/v0/compactions` takes `{ flow: string, viewpoint: bigint }` as
*JSON0*[~][json0], and `GET /api/v0/compactions?flow=<id>` says how far it has come. Both
need `admin` on the *Flow*[~][flow], and use the
*common responses*[~][epilogue-protocol] with `timelines`:

```ts
{ compaction: {
  requested: bigint;  // the Viewpoint last asked for, or `viewpoint` if nothing is left to do
  viewpoint: bigint;  // the one that rounds have begun for, or 0
  finished: bigint;   // the one that the last finished round was for, or 0
  locked: bigint | null;  // no round may go past this one, for a branch's sake
} }
```

`POST` answers 202 once the request is *published*[~][publication], decided as a commit is.
It answers 404 `flow_not_found`, 422 `viewpoint_too_high` with the *Flow's*[~][flow]
`latest` *Viewpoint*[~][viewpoint] for one past that, and 400 for one below one. A later
request replaces one that no round has begun for, so a lower
*Viewpoint*[~][viewpoint] takes it back. What a round has begun is always finished.

## Rounds

The *Basin's*[~][basin] *leader*[~][leader] works through the
*compaction tasks*[~][compaction-task] in rounds, each for one *Viewpoint*[~][viewpoint] `V`:
the one asked for, or a lower one that a *branch lock*[~][branch-lock] *holds it to*[~][branching-protocol].
Let `C` be the *Milestone*[~][milestone] that its *marker*[~][commit-marker] covers. A server that takes a
round up knows only what is *published*[~][publication] or stored, so every step may be
repeated.

1. Wait until all of this is so, and look again every few seconds:
   - no *sweeping*[~][sweeping-task] or *marking task*[~][marking-task] is left for `V` or
     before. Later ones don't matter, or a busy *Flow*[~][flow] would never be compacted;
   - the *marker*[~][commit-marker] at `V` is in the *Flow's*[~][flow]
     *Epilogue*[~][epilogue]. Copy it there *as a backup would*[~][basin-backup], since a
     quiet *Basin*[~][basin] may not make one for long;
   - *the strength at `C`*[~][lease-protocol] is known, from the *BulkOrder*[~][bulk-order] that
     has its event, unless `C` is no higher than for the last round.
2. *Publish*[~][publication] `V` in `flow_compactions`, unless a *branch lock*[~][branch-lock] is
   below it by then, and with it that *strength*[~][strength]
   as the *Flow's*[~][flow]. Delete nothing before this.
3. Have the *Jet*[~][jet] *let go*[~][jet-timeline] of all through `C`, and wait until
   it has.
4. LIST the *Flow's*[~][flow] *Analogue*[~][analogue] from the position of `C` on, and DELETE
   the *BulkOrders*[~][bulk-order] there, until none is left. Each begins at or before `C`.
5. Release the *leases*[~][leasing-window] below the *strength*[~][strength], in
   bounded transactions.
6. Take the *markers*[~][commit-marker] before `V`, oldest first. *Replace each with a
   tombstone*[~][epilogue-compaction] and DELETE its *PromotionSign*[~][promotion-sign].
   Only then release its `_m_` edges, and delete its row in `marker_ranges` once it has none.
7. *Publish*[~][publication] that the round is finished.

A *node*[~][node] that loses its last edge is reclaimed as *any other*[~][sweeping-task],
but it may have been promoted. If so, DELETE its *old-generation*[~][old-generation] object as
well as its *young*[~][young-generation] one before removing its row.

## The Jet's part

The *Basin's*[~][basin] *leader*[~][leader] hands `C` to the *Jet's*[~][jet]
*as it does authintents*[~][auth-protocol], again each second until its own server's
*Jet*[~][jet] state has it, and over the *same stream*[~][follower-protocol]. After each time but the
first it also has that *leader*[~][leader] probe the *Jet's Timeline*[~][jet-timeline]. One that has
been replaced may lack the *events*[~][delta-event] to let go of, and would never write, and so
never *learn that it lost*[~][follower-protocol].

```ts
type CompactflowCommand = Command<"sync.memoremix.com", "sts/0/databasin/compactflow", {
  flow: string; milestone: Decimal;
}>;
```

```cddl
compactflow-command = command<"sync.memoremix.com", "sts/0/databasin/compactflow", {
  flow: tstr, milestone: decimal,
}>
```

Shared definitions such as `command` are in the *message schemas*[~][message-schemas].

Ignore a *Milestone*[~][milestone] that is no higher than the *Flow's*[~][flow] `compacted`, or for as
long as a *BulkOrder*[~][bulk-order] that begins at or before it has no
*ETag*[~][etag]. Otherwise:

1. If it falls inside a *BulkOrder*[~][bulk-order], upload the rest of that one, from the
   next event on, as *any other*[~][conditional-write]: the same event bytes, last
   *update id*[~][update-id], and *strengths*[~][bulk-manifest], with the
   *coordinate*[~][byte-coordinate] and *CRC32C*[~][crc32c] at its new start. It has a key of
   its own.
2. *Publish*[~][publication] one event that raises `compacted`, deletes the rows that begin
   at or before it, and inserts the row of the shorter *BulkOrder*[~][bulk-order], with
   its *ETag*[~][etag].

From then on a *read*[~][flow-reads] that starts before `compacted` is refused.
*Followers*[~][follower-protocol] learn that from the event like any other.

## Readers

A URL that a *read*[~][flow-reads] gave out may find its object gone. Read again from the last
event received.

Whoever *reads the bucket*[~][jet-timeline] alone starts from the *Flow's*[~][flow] latest
*marker*[~][commit-marker] that is not a *tombstone*[~][tombstone], after the
*Milestone*[~][milestone] in its `x-amz-meta-covers`. If a *BulkOrder*[~][bulk-order] it needs
is gone, it starts again. Two *BulkOrders*[~][bulk-order] may have the same events for a while,
and either will do.

## Late uploads

An upload that a stopped or replaced *Jet*[~][jet] had begun can still bring a deleted
*BulkOrder*[~][bulk-order] back. So repeat step 4, once, without retrying:

- after each *sweeping task*[~][sweeping-task] of a *Flow*[~][flow] that has been compacted;
- `BASINSYNC_COMPACTION_RECHECK_MS` (3600000) after a round, for a *Flow*[~][flow] that has
  gone quiet.

Go by the *Jet's*[~][jet] `compacted`, never by what is still being asked of it: until it
has let go, one of those may hold later events that no other has.

## State

```sql
CREATE TABLE flow_compactions (       -- in the Basin's default.turso
  flow TEXT PRIMARY KEY NOT NULL,
  viewpoint TEXT NOT NULL,            -- of the last round begun
  finished TEXT NOT NULL              -- and of the last one finished, or 0
);
CREATE TABLE compaction_tasks (
  flow TEXT PRIMARY KEY NOT NULL,
  viewpoint TEXT NOT NULL,            -- the one asked for
  prioritized DATETIME                -- null while a branch lock is waited for
);
CREATE INDEX compaction_tasks_prioritized ON compaction_tasks (prioritized, flow);
```

*Viewpoints*[~][viewpoint] here are decimal. Work on no task before its `prioritized` time.
When a round is finished and none can follow it yet, set that to when the last LIST is due.
After that, delete the task, or if a later *Viewpoint*[~][viewpoint] is asked for, have it
*wait for a lock*[~][branching-protocol].

The *Jet*[~][jet] keeps `compacted`, and where the *Flow's*[~][flow]
*coordinate run*[~][byte-coordinate] and its *CRC32C*[~][crc32c] were there, in
*its own row*[~][jet-timeline] of the *Flow*[~][flow]. The *Flow's*[~][flow] next
*BulkOrder*[~][bulk-order] starts there if none is left.

## What is still there

Compacted *events*[~][delta-event] and *markers*[~][commit-marker] stay in the
*Basin's*[~][basin] and the *Jet's*[~][jet] own *Timelines*[~][timeline] and
*Analogues*[~][analogue] until *those are compacted*[~][kernel-compaction-protocol] too, and a
bucket that keeps old versions keeps every object. Don't rely on this alone to erase something.
