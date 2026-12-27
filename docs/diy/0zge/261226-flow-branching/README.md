---
prerequisites:
  - 0zgd/261226-flow-compaction
---

[auth-protocol]: <../../../auth-protocol.md>
[branch-lock]: <../../../glossary/branch-lock.md>
[branching-protocol]: <../../../branching-protocol.md>
[bulk-order]: <../../../glossary/bulk-order.md>
[commit-marker]: <../../../glossary/commit-marker.md>
[compaction-protocol]: <../../../compaction-protocol.md>
[development]: <../../../development.md>
[epilogue-protocol]: <../../../epilogue-protocol.md>
[flow]: <../../../glossary/flow.md>
[flow-branching]: <../../../glossary/flow-branching.md>
[flow-compaction]: <../../../glossary/flow-compaction.md>
[jet]: <../../../glossary/jet.md>
[leader]: <../../../glossary/leader.md>
[milestone]: <../../../glossary/milestone.md>
[viewpoint]: <../../../glossary/viewpoint.md>

# Flow branching

Let a client *go on from any point*[~][flow-branching] that a *Flow*[~][flow] still has, in a
*Flow*[~][flow] of its own, at once and however long the history is. Follow the
*branching protocol*[~][branching-protocol].

1. Specify the protocol in Quint, with branches of branches, and a *leader*[~][leader] whose
   knowledge of a *lock*[~][branch-lock] may be out of date when it acts on it. A branch without
   a *marker*[~][commit-marker] has its *lock*[~][branch-lock], and can always be read, and says what its source did at that point;
   its first *marker*[~][commit-marker] says the same; and no
   *compaction*[~][flow-compaction] waits for a *lock*[~][branch-lock] that is gone.
2. Add `brancher` to the *authorization model*[~][auth-protocol]. Being a writer doesn't
   imply it, as a branch can hold up *compaction*[~][flow-compaction].
3. Serve the *marker*[~][epilogue-protocol] at any *Viewpoint*[~][viewpoint] that is left, and
   show a branch's origin in its status.
4. Make branches, and end each *lock*[~][branch-lock] with its branch's first
   *marker*[~][commit-marker].
5. Hold *rounds*[~][compaction-protocol] back at the lowest *lock*[~][branch-lock], and wake
   them when it goes.
6. List *locks*[~][branch-lock] and peers. Let nothing but a *marker*[~][commit-marker] end a
   *lock*[~][branch-lock].

Test a *Milestone*[~][milestone] at, between, and before *markers*[~][commit-marker], inside a
*BulkOrder*[~][bulk-order], and not yet in one; a source without *markers*[~][commit-marker],
one compacted before, during, and after, and one that is a branch with and without a
*marker*[~][commit-marker]; a branch of a branch whose *markers*[~][commit-marker] come in either
order; a *compaction*[~][flow-compaction] asked for before a *lock*[~][branch-lock] and after,
which goes part of the way and then the rest; more *locks*[~][branch-lock] than fit one page;
every grant that is needed, missing; and restart, replay, and a change of
*leader*[~][leader] at every step. Check that the *Jet*[~][jet] learns nothing of it.
Run the *development checks*[~][development].

Branching more than one *Flow*[~][flow] at once, at one point of the *Jet's*[~][jet], is left
for later.
