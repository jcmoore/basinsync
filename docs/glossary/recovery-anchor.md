[basin]: <basin.md>
[basin-backup]: <../basin-backup.md>
[commit-marker]: <commit-marker.md>
[differential-event]: <differential-event.md>
[epilogue]: <epilogue.md>
[flow]: <flow.md>
[milestone]: <milestone.md>
[publication]: <publication.md>
[timeline]: <timeline.md>
[timeline-eviction]: <timeline-eviction.md>
[viewpoint]: <viewpoint.md>

# Recovery anchor

A *Basin backup*[~][basin-backup] root *published*[~][publication] as a
*CommitMarker*[~][commit-marker] in the *Basin's*[~][basin] *Epilogue*[~][epilogue],
naming both database images and the *Milestone*[~][milestone] `M` they cover. A
backup counts only once its root is published. Its `commitkernel`
*DifferentialEvent*[~][differential-event], published first, takes the next
*Basin*[~][basin] *Viewpoint*[~][viewpoint], where the root must then be published:
by the server that made the backup, or by repair after a restart: a
restarting server publishes every missing root that `kernel_commits` indexes,
whichever server made it. A server that stops before publishing its root leaves
it to that repair. Recovery loads
the latest anchor and replays the *Timeline*[~][timeline] from `M + 1`; an anchor
permits *Timeline eviction*[~][timeline-eviction] through `M` once *Flow*[~][flow]
*markers*[~][commit-marker] are replicated.
