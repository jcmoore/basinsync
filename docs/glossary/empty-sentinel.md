[commit-marker]: <commit-marker.md>
[conditional-write]: <conditional-write.md>
[etag]: <etag.md>
[margin]: <margin.md>
[object-keys]: <../object-keys.md>
[promotion-sign]: <promotion-sign.md>
[timeline]: <timeline.md>
[tombstone]: <tombstone.md>

# Empty sentinel

A zero-byte sequence object carrying only metadata. A trailing sentinel is an
exclusive upper search bound, not a published entry. Servers never create
trailing sentinels; operators or other tools may place them at absent
positions, and servers must tolerate them anywhere past the published tail, even
above absent positions; writers fill those with `If-None-Match: *` first. Retired leading positions
use immutable *tombstones*[~][tombstone] instead. Bootstrap the bucket's *reference object*[~][object-keys]
with `If-None-Match: *`, verify zero length, and retain its observed *ETag*[~][etag].
Do not hardcode a provider's empty-object validator.

Create absent entries *conditionally*[~][conditional-write]; replace a sentinel
only with `If-Match: <observed ETag>`. Entries whose *ETag*[~][etag] is distinct from the
empty reference are first-writer-wins.
Metadata-only rewrites may retain the same *ETag*[~][etag], so this does not fence
competing metadata revisions.

Require every successful write of a *sequence object*[~][object-keys], whether
an event, a *CommitMarker*[~][commit-marker] (a replicated one or a backup root
included), or a *PromotionSign*[~][promotion-sign], to return an *ETag*[~][etag] distinct
from the empty reference before acknowledging publication. A match fails the
postcondition: increment the object's trailing *counter margin*[~][margin] and retry with
`If-Match` on that observed validator. A success without an *ETag*[~][etag] proves
nothing and fails that publication; a *Timeline*[~][timeline] writer then stops as
after a lost race.

Identify sentinels by zero length, never by *ETag*[~][etag] alone. A nonempty
object whose *ETag*[~][etag] matches the empty reference is a publication in
progress: competing writers that read it lose to it, but its position is not yet
decided. Its writer may be gone, and since `If-Match` compares only *ETags*[~][etag], a
writer that read an earlier sentinel there, or that also collided, can still
replace it; a writer whose `If-Match` did so unknowingly has won if its own
*ETag*[~][etag] is distinct. Never materialize one as it stands. A running server's probes
and status treat its position as unpublished, and a running server whose create
finds one there, after 412, has lost the race, unless it spent its retry limit
republishing that entry, as below; a writer whose own PUT collided
keeps retrying its margin, within the *margin's*[~][margin] retry limit. A recovering server that finds one past the entries it
has recovered, whether by LIST or after a 304 probe, republishes it first: PUT the
same bytes and user metadata it read, with the trailing margin incremented, and
`If-Match` on that validator, reading again after each collision, until the
*ETag*[~][etag] is distinct or the *margin's*[~][margin] retry limit is spent; then
it treats the position as unpublished, as a running server does, but its own next
publication there, after 412, replaces the entry with `If-Match` on that
validator, as for a sentinel. If that *ETag*[~][etag] is distinct, it has won; if it
collides, it retries its own margin within the limit. Bytes that another collided writer stored after that read are
simply overwritten. That writer's retry is refused once the replacement's
*ETag*[~][etag] is distinct; while both have collided, whichever retry first
gets a distinct *ETag*[~][etag] wins. An entry should end in a
margin; if it does not, append a *counter margin*[~][margin] rather than change one
elsewhere in the object. If that PUT fails its
precondition, another writer won: read the position again and recover what is
there. The original writer, finding its own retry refused, has lost the race.
The same applies before relying on a stored *CommitMarker*[~][commit-marker] or
*PromotionSign*[~][promotion-sign]. Probe *standalone margins*[~][margin]
conditionally at startup. Opaque user blobs outside sequences may still be empty.
