[commit-marker]: <commit-marker.md>
[empty-sentinel]: <empty-sentinel.md>
[epilogue-compaction]: <epilogue-compaction.md>
[etag]: <etag.md>
[margin]: <margin.md>
[tombstone]: <tombstone.md>

# Conditional write

S3 `PutObject` with `If-None-Match: *` creates an object only when its key is
absent. A zero-byte *sentinel*[~][empty-sentinel] can instead be replaced using
its observed *ETag*[~][etag] in `If-Match`: try `If-None-Match: *` first, and on
412 read the key; if it holds the empty sentinel, retry with `If-Match` on that
validator, otherwise another writer won, unless it holds a *publication in
progress*[~][empty-sentinel] that this server spent the *margin's*[~][margin] retry
limit republishing, which it replaces the same way. If that `If-Match` also fails, another
writer won; if it or the read finds the key absent, start again with
`If-None-Match: *`. Replacing a sentinel sends the same bytes: only a failed
postcondition changes the *margin*[~][margin]. Entries with a distinct *ETag*[~][etag],
including *tombstones*[~][tombstone], are first-writer-wins; a
*publication in progress*[~][empty-sentinel] is not yet one, and is never acknowledged
until it is. The one exception is *Epilogue compaction*[~][epilogue-compaction], which replaces a
retired *CommitMarker*[~][commit-marker] with a *tombstone*[~][tombstone] using
`If-Match` on the marker's observed *ETag*[~][etag]. A successful
sequence write must also satisfy its *ETag postcondition*[~][empty-sentinel].
