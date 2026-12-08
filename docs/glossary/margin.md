[empty-sentinel]: <empty-sentinel.md>
[envbuf]: <envbuf.md>
[etag]: <etag.md>
[flexbuffers]: <flexbuffers.md>
[promotion-sign]: <promotion-sign.md>

# Margin

A skippable format `110` *EnvBuf*[~][envbuf], distinct from the `0xee` alignment
padding between an envelope's message and footer.

Feeds default to a trailing 24-byte margin with an eight-byte `u64` message,
in *FlexBuffers'*[~][flexbuffers] little-endian order, starting at zero.
If publication returns the *empty sentinel's*[~][empty-sentinel] *ETag*[~][etag],
increment and replace that same margin until distinct; never wrap the counter.
Preserve the feed prefix and retry with `If-Match` on the observed validator;
if that fails, another writer won. `BASINSYNC_MARGIN_RETRY_LIMIT` (15) bounds the
margin retries of one publication, not counting the PUT before them, and the PUTs
of one republication of another writer's entry, the first included, since each of
those advances the margin. A PUT that fails its precondition stores nothing and
does not count. With a limit of 1, a publication may retry its margin once, and a
republication makes a single PUT. A writer
whose own publication exhausts it has failed that publication, leaving the entry in
progress, and answers 503 `stopped` and terminates, as after a lost race; a server that exhausts it republishing another writer's entry treats that
position as unpublished and continues without stopping. Its own next publication
there, after 412, then replaces that entry, with `If-Match` on the empty reference as for a
sentinel, in case only that entry's bytes collide; other writers still lose to it.

Standalone margins instead contain one `u8`, counting from 1 through 7.
Probe these values at startup; terminate if none has a distinct *ETag*[~][etag].
Use the selected margin for *PromotionSigns*[~][promotion-sign], advancing its counter
within the same bounds if publication collides. All remain 24 bytes with default alignment.
