[branching-protocol]: <../branching-protocol.md>
[commit-marker]: <commit-marker.md>
[flow]: <flow.md>
[flow-branching]: <flow-branching.md>
[flow-compaction]: <flow-compaction.md>
[viewpoint]: <viewpoint.md>

# Branch lock

What stops *compactions*[~][flow-compaction] of a *Flow*[~][flow] from passing the
*Viewpoint*[~][viewpoint] that a *branch*[~][flow-branching] of it is read from. Only the
branch's first *marker*[~][commit-marker] *ends it*[~][branching-protocol]. Stored in `branch_locks`, one for each such branch.
