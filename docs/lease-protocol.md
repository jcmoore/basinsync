[analogue]: <glossary/analogue.md>
[basin]: <glossary/basin.md>
[bulk-manifest]: <glossary/bulk-manifest.md>
[bulk-order]: <glossary/bulk-order.md>
[commit-marker]: <glossary/commit-marker.md>
[compaction-protocol]: <compaction-protocol.md>
[epilogue-protocol]: <epilogue-protocol.md>
[flow]: <glossary/flow.md>
[flow-compaction]: <glossary/flow-compaction.md>
[follower-protocol]: <follower-protocol.md>
[heap-protocol]: <heap-protocol.md>
[jet]: <glossary/jet.md>
[jet-timeline]: <jet-timeline.md>
[leasing-window]: <glossary/leasing-window.md>
[milestone]: <glossary/milestone.md>
[node]: <glossary/node.md>
[strength]: <glossary/strength.md>
[sweeping-task]: <glossary/sweeping-task.md>
[timeline]: <glossary/timeline.md>
[viewpoint]: <glossary/viewpoint.md>

# Lease protocol

An event that a *Jet*[~][jet] appends may refer to *Heap nodes*[~][node] before any
*CommitMarker*[~][commit-marker] does. A *leasing window*[~][leasing-window] retains
them until a *marker*[~][commit-marker] covers that event and those before it are
*compacted*[~][flow-compaction] away. No lease expires by the clock: the
*Flow's*[~][flow] *strength*[~][strength] passes it.

## Clients

1. *Reserve*[~][heap-protocol] the *nodes*[~][node] with a `lease` retainer of some
   *strength*[~][strength], and upload them. Nothing checks later that an event's
   *nodes*[~][node] are there.
2. Send the events that refer to them in a *deltaflow*[~][jet-timeline]. Its `weakness`
   is at most the *strength*[~][strength] of any lease it relies on. Its `strength`
   becomes the *Flow's*[~][flow].
3. *Commit*[~][epilogue-protocol] a *marker*[~][commit-marker] with edges to the
   *nodes*[~][node] its state still needs, and with the last event that its state
   includes in `covers`, or zero if it includes none. Cover only a
   *Milestone*[~][milestone] that the *Jet*[~][jet] confirmed to you or that you have read:
   the *Basin*[~][basin] checks only that it is no lower than what the
   *marker*[~][commit-marker] before covers. If another client's event took that
   *Milestone*[~][milestone] instead, covering it may release leases which that event still
   needs. One that is far too high can't be taken back: every later
   *marker*[~][commit-marker] must cover as much, and the *Flow*[~][flow] can't be
   *compacted*[~][flow-compaction] to any of them until it has that many events.

Every later delta needs a `weakness` no lower than the *Flow's*[~][flow]
*strength*[~][strength], so raising that ends the use of weaker leases, other clients'
too. Raise it no faster than the slowest upload: a time some grace period ago serves, or
the current *strength*[~][strength] again. A client whose lease was passed reserves the
same *nodes*[~][node] with a stronger one, and uploads again those that are gone.

A lease that no event relied on goes with the rest. One as strong as its
*Flow*[~][flow] stays until the *Flow*[~][flow] is stronger.

## Release

Only *compacting*[~][compaction-protocol] a *Flow*[~][flow] releases its leases, never a
commit or its *sweeping task*[~][sweeping-task]. Once every *marker*[~][commit-marker] before
some *Viewpoint*[~][viewpoint] is to go, no reader needs to start from an event that the
*marker*[~][commit-marker] there covers:

1. Find the *BulkOrder*[~][bulk-order] that holds the *Milestone*[~][milestone] which that
   *marker*[~][commit-marker] covers. The *Basin*[~][basin] learns of events only from these,
   never from the *Jet's*[~][jet] *Timeline*[~][timeline]. LIST one key of the
   *Flow's*[~][flow] *Analogue*[~][analogue], from the *Milestone's*[~][milestone] own
   position on, compare its `highest`, and fetch only its
   *BulkManifest*[~][bulk-manifest]. If there is none yet, wait.
2. Raise the *Basin's*[~][basin] *strength*[~][strength] for the *Flow*[~][flow] to the one
   at that *Milestone*[~][milestone], or leave it as it is if the
   *marker*[~][commit-marker] covers no event, or none that the last compaction didn't. No
   weaker lease can be reserved from then on.
3. Once the *Jet*[~][jet] refuses to read any event that the *marker*[~][commit-marker]
   covers, release the `_w_` edges below that *strength*[~][strength], in bounded
   transactions.

This is safe because every event after the covered one was accepted with a `weakness`
no lower than the *strength*[~][strength] there, and the *marker*[~][commit-marker] itself
retains what its state needs of the events before. So a reader can start from any
*marker*[~][commit-marker] that is left, and every *node*[~][node] that a later event refers
to is still retained, even if later *markers*[~][commit-marker] cover that event. The
*Basin's*[~][basin] *strength*[~][strength] is never above the *Jet's*[~][jet], so what the
*Basin*[~][basin] releases the *Jet*[~][jet] already refuses to rely on. As `covers` never
falls, neither does the *Basin's*[~][basin] *strength*[~][strength].

The *Basin*[~][basin] uploads no *BulkOrder*[~][bulk-order] itself. The
*Jet*[~][jet] *plans each event into one*[~][jet-timeline] in time, however quiet its
*Flow*[~][flow] is; if none leads, the *Jet*[~][jet] in the *Basin's*[~][basin] own
server *takes over*[~][follower-protocol] and does.
