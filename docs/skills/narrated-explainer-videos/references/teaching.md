# Teaching and review guidance

Read this when authoring or revising narration and slides. The audience can know
the product while being entirely new to the notation or formal methods. Terse
engineering tutorial prose is source material, not the video's teaching level.

## Couple each spoken concept to a visible example

Give each unfamiliar independent concept its own teaching slide. Display its
exact name, a short plain-language definition, and a concrete value, calculation,
request, or before/after state. A title or glossary entry alone does not explain
it. Do not keep one generic “actual source / review question” diagram on screen
while the voice introduces several collections, operators, and proof concepts.

Introduce notation just before the actual expression that needs it. Omit language
features absent from the lesson. First-use coverage includes titles, diagrams,
code, callouts, and the voiceover. A prerequisite cannot excuse an opening that
names several new terms before reconnecting them to a familiar operation.

For example, these are separate teaching moments:

- **Map:** show positions `0 → "x"` and `1 → "y"` as a lookup table.
- **get:** keep that table visible beside `store.get(0) → "x"`.
- **Set:** show `store.keys() → Set(0, 1)`; the messages are omitted.
- **contains:** evaluate membership for one present and one missing position.
- **Prime:** compare current `store` and next `store'` for one saved marker.
- **all / any:** show a group of simultaneous requirements, then a separate
  branching example of allowed alternatives.
- **forall:** evaluate the predicate for each member before showing the full
  invariant. Give implication its own true/false examples when needed.
- **Witness:** show the actual path that makes the deliberately restrictive claim
  false, separately from the safety promise that should remain true.

These examples demonstrate the teaching method; adapt the values to the actual
lesson. Reused examples must respect its prerequisite boundary too: an incidental
comparison naming a later feature can still introduce it too early. Use the
current lesson’s values or neutral labels. Keep identities and spatial meaning stable. Name the running position,
message, node, or writer aloud so the viewer can find it. When an example needs a
new state, show the change explicitly. Connect source expressions to the
calculation, rather than merely reading operators aloud.

After the simplified example, show the genuine definition with readable layout
and its provenance. Split a long definition across numbered continuation slides
without changing its tokens. Retain the conditions, domains, bounds, and awkward
historical details; do not silently repair the source to make the lesson easier.
Avoid repetitive generic commentary about guards or assertions on unrelated
source slides. Explain the particular definition and what its actual formula
observes, even if its name suggests a stronger claim.

For a large collection, first iterate on one representative finished video when
the user requests that workflow. After the user approves the teaching pattern,
apply it to the rest while preserving the approved reference. Re-render all
changed narration and slide numbers, and remap source/slide/video links. A longer
video is acceptable when each extra scene supplies a needed example; repeated
boilerplate is not a substitute for explanation.

## Keep the product execution visible

Whenever a storage scheme changes, include a dedicated slide that connects
concrete object keys and their contents to the running execution. Show old and
new states and the exact operation responsible. Explain actual PUT/GET/LIST calls,
conditional headers, replies, and what the process may do after confirmation.
Distinguish local state from durable objects, a map operation from HTTP PUT, and
an abstract model step from real request/response boundaries.

For client/server APIs, display request and response schemas beside concrete
examples and explain the data transfer expectations, including success, conflict,
nullable results, and per-item outcomes. Preserve actual binary or multipart
wire formats. Pretty-print CDDL, explain each newly used notation construct, and
label teaching projections separately from authoritative schemas.

For requested exhaustive formal-methods coverage, inventory all active CDDL
schemas and adaptations, Kani harnesses/helpers, and Quint definitions/tests in
the pinned repositories and branches. Group related mechanisms together and put
unrelated mechanisms in separate lessons. Teach CDDL as allowed message shapes,
Kani as checks of selected Rust programs, and Quint as possible protocol steps;
then work through every genuine specification, not just a miniature introduction.
Keep archived checker evidence distinct from new type checks or media checks.

## Basinsync series requirements

These are specific requirements from the basinsync video series, not universal
properties of other projects:

- Derive the lesson boundary from its prerequisites and introduction history.
  Keep later tutorial concepts out of earlier lessons. Pin forward-looking PR #5
  schemas and cleanroom branch examples and make them easy to review. Formal
  walkthroughs belong in the PR stacked on PR #5, separate from DIY media.
- At the first use of **Lexidecimal**, explain the encoding with small worked
  values, component meanings, and boundary examples; naming order preservation is
  insufficient.
- Around the introduction of **JSON0** in shallow-epilogue-commits, briefly list
  its actual prefixes from the canonical source and show their meaning. Preserve
  that listing when reworking later lessons.
- Preserve shallow-epilogue's exact `0xdeaddead` tombstone examples as raw bytes,
  the distinction between zero-length margins and an eight-byte zero counter,
  empty saved-blob framing, and standalone margin/filler examples. Show the
  relevant PUT/GET behavior; avoid confusing hex notation with uploaded text.
- Number every slide with its total, including code/schema scenes, for progress
  tracking. Put closed captions at the top of every video in a reserved lane
  clear of titles, slide numbers, source text, and diagrams.

## Review the teaching as well as the encoding

Review each new term against the exact slide where the voice first uses it. Ask:
can the viewer point to the value, operation, or change being described? Does the
same slide switch to another independent concept without a matching example?
Review the first couple of minutes especially carefully. A complete source map,
valid schema, passing layout check, or fluent narration does not establish clear
teaching. Inspect the real encoded output and verify that captions and examples
remain readable while that concept is spoken.

The approved basinsync voice is local Zonos3 Mini with the bundled Savannah
speaker embedding. Keep complete slide passages together during synthesis and
create caption timings afterward by word alignment. The earlier caption-sized
macOS synthesis sounded rough even when its timings passed. When comparing a new
voice, use identical script/slides, approximately matched loudness, and a player
that switches at the same slide. After approval, replace the primary media and
retime captions, chapter metadata, players, and library durations throughout.
