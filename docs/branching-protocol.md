[api-key]: <glossary/api-key.md>
[auth-protocol]: <auth-protocol.md>
[basin]: <glossary/basin.md>
[branch-lock]: <glossary/branch-lock.md>
[bulk-order]: <glossary/bulk-order.md>
[commit-marker]: <glossary/commit-marker.md>
[compaction-protocol]: <compaction-protocol.md>
[compaction-task]: <glossary/compaction-task.md>
[datashed]: <glossary/datashed.md>
[delta-event]: <glossary/delta-event.md>
[epilogue-protocol]: <epilogue-protocol.md>
[flow]: <glossary/flow.md>
[flow-branching]: <glossary/flow-branching.md>
[flow-reads]: <flow-reads.md>
[jet]: <glossary/jet.md>
[json0]: <glossary/json0.md>
[leader]: <glossary/leader.md>
[lease-protocol]: <lease-protocol.md>
[lexidecimal]: <glossary/lexidecimal.md>
[milestone]: <glossary/milestone.md>
[node]: <glossary/node.md>
[publication]: <glossary/publication.md>
[strength]: <glossary/strength.md>
[viewpoint]: <glossary/viewpoint.md>

# Branching protocol

*Branching*[~][flow-branching] makes a new *Flow*[~][flow], the *destination*, that goes on
from a point in the history of another, its *source*. Nothing is copied. Until the
destination has a *marker*[~][commit-marker] of its own, its readers read the source's
history, and a *branch lock*[~][branch-lock] keeps that from being
*compacted*[~][compaction-protocol].

The destination is otherwise a *Flow*[~][flow] like any other. Its
*Viewpoints*[~][viewpoint] and *Milestones*[~][milestone] both begin at one, its
*strength*[~][strength] is empty, and the *Jet*[~][jet] doesn't know that it is a branch.

## Making a branch

`POST /api/v0/branches` takes `{ destination: string, source: string, milestone: bigint | null }`
as *JSON0*[~][json0]. It *needs*[~][auth-protocol] `reader` and `brancher` on the source, and
`writer` on the destination. This and every request below uses the
*common responses*[~][epilogue-protocol] with `timelines`.

The *Milestone*[~][milestone] is that of the last of the source's *events*[~][delta-event] to
go on from, zero for none. A *BulkOrder*[~][bulk-order] must hold it, or a
*marker*[~][commit-marker] cover exactly that. Null takes whichever is later: the end of the
source's latest *BulkOrder*[~][bulk-order], the first in a LIST, or what its latest
*marker*[~][commit-marker] covers. Look in S3 before queuing the request; what is found stays
true.

The rest is decided when the request is prepared, in one transaction of the *Basin's*[~][basin]:

1. Find the *base*: the *Viewpoint*[~][viewpoint] of the source's last
   *marker*[~][commit-marker] that covers no more than the *Milestone*[~][milestone]. As
   `covers` never falls, a binary search of `marker_ranges` finds it. Without one the base is
   zero, except that a source which is itself a branch without a *marker*[~][commit-marker] has
   base one: its first *marker*[~][commit-marker] will cover nothing.
2. Refuse a base below the source's *Viewpoint*[~][viewpoint] in `flow_compactions`.
3. Insert the destination's row in `flows`, with its *origin*: the source, the base, and the
   *Milestone*[~][milestone]. Insert its *lock*[~][branch-lock].

Answer 201 with `{ origin: Origin }` once that is *published*[~][publication]. The
destination may be appended to at once.

| Refusal | |
| --- | --- |
| 409 `flow_exists` | The destination exists |
| 404 `flow_not_found` | The source does not |
| 422 `compacted` | The base is gone, or going |
| 422 `milestone_not_found` | No *BulkOrder*[~][bulk-order] has the event yet, and no *marker*[~][commit-marker] covers just that |

## Reading a branch

*Status*[~][epilogue-protocol] tells where a *Flow*[~][flow] came from:

```ts
type Origin = {
  source: string;
  viewpoint: bigint;  // the base, or 0
  milestone: bigint;
  locked: boolean;
};
```

If its `latest` is null, a client makes up its state:

1. Load the source's *marker*[~][commit-marker] at the base with
   `GET /api/v0/epilogue/marker`. Without a base, start from nothing. If the source has no
   such *marker*[~][commit-marker] yet, it is a branch too: make up its state in this way.
2. *Read*[~][flow-reads] the source's events after what that *marker*[~][commit-marker]
   covers, through the origin's *Milestone*[~][milestone].
3. *Read*[~][flow-reads] the destination's own, from one.

That needs `reader` on each *Flow*[~][flow] it reads. If any of it is refused as compacted, or
the *marker*[~][commit-marker] is gone, ask for the status again: somewhere on the way there is
a *marker*[~][commit-marker] now.

The destination's first *marker*[~][commit-marker] says exactly what steps 1 and 2 give, with
a `covers` of zero, and edges to the *nodes*[~][node] that its state needs. The transaction
that commits it also deletes the *lock*[~][branch-lock], so what it retains never goes
unretained in between. Anyone who may write the destination can commit it, at any time; until
then the source keeps its history. As it is exact, a branch of a branch needs to lock only
its own source, whichever of the two gets its *marker*[~][commit-marker] first.

An event of the destination may rely only on *leases*[~][lease-protocol] of its own
*Flow*[~][flow].

### Peers

Branches with the same source and *Milestone*[~][milestone] have the same first
*marker*[~][commit-marker], so one can commit what another already has.
`GET /api/v0/branches/peers?flow=<id>` lists, 100 at a time and by id, those others whose first
*marker*[~][commit-marker] is there and no *compaction*[~][compaction-protocol] has begun to
remove, as `{ peers: string[], next: string | null }`. It needs `reader` on that
*Flow*[~][flow], and leaves out any other that the *key*[~][api-key] may not read. Give `next`
as `after` for more; a page may be empty and still have one.

## Locks

`GET /api/v0/branches/locks?flow=<source>` lists the *locks*[~][branch-lock] on a
*Flow*[~][flow], lowest base first, 100 at a time, with `next` and `after` as above:

```ts
{ locks: {
  destination: string; viewpoint: bigint; milestone: bigint;
  created: string;  // RFC 3339
}[]; next: string | null }
```

It needs `admin` on the source.

A branch that never gets a *marker*[~][commit-marker] holds its source's history for good, and
only that *marker*[~][commit-marker] ends its *lock*[~][branch-lock]. There is no request to
take a *lock*[~][branch-lock] away: the branch, and every branch of it without a
*marker*[~][commit-marker], could then no longer be recovered. An administrator who finds a
forgotten one here has it committed instead: make up its state as above and write its first
*marker*[~][commit-marker], with a *key*[~][api-key] that may read the source and write the
branch. An `admin` of the *Datashed*[~][datashed] may do both. If nobody can tell
what its state should be, all that is left is to delete the branch, after every branch of its
own; no request deletes a *Flow*[~][flow] yet.

## Compaction

A round for a *Flow*[~][flow] with *locks*[~][branch-lock] goes no further than the lowest base
among them. If that is short of what was asked for, the
*compaction task*[~][compaction-task] stays, and waits for as long as a *lock*[~][branch-lock]
allows nothing more: once it has had *its last LIST*[~][compaction-protocol], its `prioritized`
becomes null, and nobody looks at it.

Decide that in the transaction that sets it, by the *locks*[~][branch-lock] there then. One
that went since the *leader*[~][leader] looked would otherwise never wake the task. The
transaction that deletes a *lock*[~][branch-lock] makes such a task due at once if no other on
that *Flow*[~][flow] has a base as low, even if the task isn't null yet because its last LIST is
still to come: the next round has one too.

## State

```sql
-- More columns of flows, in the Basin's default.turso, all null unless it is a branch:
--   source TEXT, source_viewpoint TEXT, source_milestone TEXT
CREATE INDEX flows_source ON flows (source, source_milestone, id);
CREATE TABLE branch_locks (
  destination TEXT PRIMARY KEY NOT NULL,
  source TEXT NOT NULL,
  viewpoint TEXT NOT NULL,            -- the base
  created DATETIME NOT NULL
);
CREATE INDEX branch_locks_source ON branch_locks (source, viewpoint, destination);
```

*Viewpoints*[~][viewpoint] and *Milestones*[~][milestone] here are positive
*Lexidecimal*[~][lexidecimal], with zero as `0`. An origin is kept for good, though its source
may have been compacted long since.
