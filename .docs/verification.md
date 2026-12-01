[epilogue-compaction]: <../docs/glossary/epilogue-compaction.md>
[promotion-sign]: <../docs/glossary/promotion-sign.md>
[retainer]: <../docs/glossary/retainer.md>
[tombstone]: <../docs/glossary/tombstone.md>
[verus]: <https://github.com/verus-lang/verus>
[young-generation]: <../docs/glossary/young-generation.md>

# Verification notes

Tests and Quint models check behavior; neither proves the Rust implementation.
Keep these options in mind as the riskiest pieces arrive.

## Verus for destructive Heap and Epilogue operations

Two operations delete data, and their safety rests on interleavings that
tests sample poorly: sweeping the *young generation*[~][young-generation]
once CommitMarkers publish, and *Epilogue compaction*[~][epilogue-compaction].
When hardening either, consider *Verus*[~][verus] to prove the implementation
refines a small state machine, in the IronFleet style, rather than only
testing it. Candidate invariants:

- a young-generation object is never deleted while any *retainer*[~][retainer]
  edge or retained CommitMarker graph still reaches it, and never before its
  own outgoing edges are durably removed;
- compaction never replaces a CommitMarker at or after the retained Viewpoint;
- a *PromotionSign*[~][promotion-sign] whose marker became a
  *tombstone*[~][tombstone] is always removed, whether compaction or publication
  wins the race;
- LISTers never select a snapshot whose marker was compacted.

Verus requires writing the verified core in its Rust dialect with proof
annotations, so scope it to the sweeper or compaction planner behind a narrow
interface to the rest of the server. Model the same protocol in Quint first;
the Quint invariants become the Verus specification.

## Kani: converged

Five clean rooms wrote codec proofs independently, from different docs rounds
(r1 22 harnesses, r2 18, r3 26, r4 13, and the codec-only room 23). They settled
on the same properties for the same reasons:

| Property | r1 | r2 | r3 | r4 | codec room | kit |
| --- | --- | --- | --- | --- | --- | --- |
| Lexidecimal: no panic, round trip, accepted text is canonical | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| Lexidecimal: order of encodings is numeric order | ✓ | | | ✓ | ✓ | ✓ |
| Lexidecimal: size prefixes | | ✓ | ✓ | | ✓ | ✓ |
| Diffuse16: no panic, round trip, canonical | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| EnvBuf: no panic, round trip, canonical | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| EnvBuf: counter margins | | | ✓ | | ✓ | ✓ |
| FlexBuffers extensions: no panic, round trip, minimal magnitudes | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| FlexBuffers extensions: the minimal layout is unique | | ✓ | ✓ | | | ✓ |
| CRC32C: appending is incremental | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| CRC32C: the table equals the bitwise definition | | | ✓ | | ✓ | ✓ |
| CRC32C and SHA-384 hex text | ✓ | | ✓ | | | ✓ |
| JSON0: literals, reserved prefixes | ✓ | | ✓ | | | ✓ |
| JSON0: base64 | | | | ✓ | ✓ | ✓ |
| Flow ids | | | ✓ | | ✓ | ✓ |

A room's row may cover only part of a property, or a smaller bound. The kit
(`scripts/cleanroom/kit/codec`, 28 harnesses) proves every row; `KANI.md` there
records bounds, times, memory, and what Kani found. The whole-document
FlexBuffers reader is the one thing no room could prove: r1's 5-byte harness ran
out of memory, and r3's 3-byte and r4's 4-byte ones never finished.

What Kani found: r3, an EnvBuf backward-parse bug; r2, that FlexBuffers
values can overlap the slot referring to them, which became a docs rule. The
codec room found no violations, only code shapes that CBMC cannot
handle (recursion, division by a symbolic width, allocation). Rebuilds
therefore receive the kit instead of proving codecs again.

These proofs cover the kit's codecs, not `src/`. The server's codecs agree with
the kit's on every vector in `tests/vectors/`, but nothing proves them. The next
step is for the server to use the kit's codecs.

The rooms' own proofs are on their branches of the private
[basinsync-cleanrooms](https://github.com/memoremix-ing/basinsync-cleanrooms)
repository.
