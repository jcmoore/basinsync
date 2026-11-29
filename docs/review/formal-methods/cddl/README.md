[Cargo]: <../examples/cddl-check/Cargo.toml>
[README]: <../README.md>
[cddl]: <https://www.rfc-editor.org/rfc/rfc8610.html>
[cddl-tests]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/crates/server/tests/cddl.rs>
[commit-marker]: <../../../glossary/commit-marker.md>
[flexbuffers]: <../../../glossary/flexbuffers.md>
[main]: <../examples/cddl-check/src/main.rs>
[message-schemas]: <../../../message-schemas.md>
[message-shape]: <../examples/message-shape.cddl>
[messages]: <../examples/messages.cddl>
[narration]: <video/narration.json>
[pr5]: <https://github.com/memoremix-ing/basinsync/pull/5>
[slides]: <video/slides.html>
[watch]: <video/watch.html>

# CDDL: reading message contracts

Use the *numbered slide deck*[~][slides] or its *narrated video*[~][watch].
The *editable source*[~][narration] includes per-slide source links.
Return to the *review route and evidence boundaries*[~][README].

The lesson teaches *CDDL*[~][cddl] through a *stored marker*[~][commit-marker]:
required fields, primitive types, optional versus nullable values, repeated maps,
arrays, aliases, generic rules, and constrained values. Its initial
*small teaching schema*[~][message-shape] is explicitly a projection. The
*full selected definitions*[~][messages] reproduce the shared rules and marker
from *PR #5*[~][pr5].

Read the *shared mapping*[~][message-schemas] beside the schemas. Stored
*FlexBuffers values*[~][flexbuffers] are converted into the validator's CBOR data
model. That conversion does not change the stored wire format. API digest bytes,
stored hexadecimal digest text, and a root's exact encoded bytes are distinct.

## What to inspect in the PR

- Check that required fields and value types agree with the intended stored
  representation, including typed symbols and arbitrary-size integers.
- Read `examples/schema-check.rs` in the PR checkout. It extracts schema blocks,
  decodes stored messages, maps values, and chooses the relevant rule. The
  *cleanroom's stored-object tests*[~][cddl-tests] provide another concrete entry.
- The published `frames: [bstr]` means exactly one item. The checker works around
  its library's issue by validating `[+ bstr]` and explicitly counting one frame.
  Both pieces are needed.
- `commitkernel.blob` preserves the exact accepted root encoding. A shape check
  cannot establish digest equality or authorize re-encoding those bytes.

The six local teaching checks include missing fields, wrong value types, an
extra named field, disallowed null context, and valid context labels. They are
small shape examples, not a complete validation of every PR schema or the server.

The *small validator package*[~][Cargo] contains the *six fixture cases*[~][main].
From this guide's folder, run:

```sh
cargo run --manifest-path ../examples/cddl-check/Cargo.toml -- ../examples/message-shape.cddl
```

## Teaching pace

New notation is introduced beside a small concrete example before the genuine
source that uses it. Source text and historical assumptions remain unchanged.
The slide viewer shows the matching spoken explanation and exact source links.
