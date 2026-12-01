[commit-marker]: <commit-marker.md>
[empty-sentinel]: <empty-sentinel.md>
[envbuf]: <envbuf.md>
[epilogue]: <epilogue.md>
[etag]: <etag.md>
[promotion-sign]: <promotion-sign.md>
[tombstone]: <tombstone.md>
[viewpoint]: <viewpoint.md>

# Epilogue compaction

Reclaim *CommitMarker*[~][commit-marker] payloads in an *Epilogue*[~][epilogue]
up to, but not through, a retained *Viewpoint*[~][viewpoint]: one whose marker stays
readable, at or before the latest published. Compact oldest first, so *tombstones*[~][tombstone]
stay contiguous, and never a *publication in progress*[~][empty-sentinel]. Choosing the
retained *Viewpoint*[~][viewpoint] remains for a later tutorial.

Plan for a contiguous available prefix of stored *CommitMarker*[~][commit-marker]/
*PromotionSign*[~][promotion-sign] pairs. Replace compacted *markers*[~][commit-marker]
with bucket-proven *tombstones*[~][tombstone], using `If-Match` on each marker's
observed *ETag*[~][etag], and explicit metadata, such as
`x-amz-meta-compacted-at`; valid empty *markers*[~][commit-marker] retain their
*EnvBuf*[~][envbuf] framing. Then DELETE their signs.

Sign publishers check for *tombstones*[~][tombstone] before and after PUT, removing their sign
if compaction overtook publication. LISTers validate the corresponding
*markers*[~][commit-marker], deleting and skipping signs for *tombstones*[~][tombstone] on demand
before selecting the oldest available snapshot.
