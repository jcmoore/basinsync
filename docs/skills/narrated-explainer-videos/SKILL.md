---
name: narrated-explainer-videos
description: Create or revise narrated technical explainer videos from repository tutorials or slides, with beginner-oriented teaching, concrete execution diagrams, measured captions, and local MP4 delivery. Use for actual narrated video production, rather than a script alone.
---

[production]: <references/production.md>
[scenes]: <references/scenes.md>
[teaching]: <references/teaching.md>
[zonos3]: <references/zonos3.md>

# Narrated explainer videos

Turn the requested lesson into a finished, editable video. Preserve the user's
chosen medium, audience, voice preferences, and scope. The included renderer is
one proven local production path; use an established project pipeline when it
better fits the request.

Read the *teaching and review guidance*[~][teaching] before authoring or revising
scenes. It records the approved one-concept/one-example pacing and the basinsync
series requirements.

## Establish the teaching boundary

Read repository guidance, the lesson, and its prerequisites. For a series, build
a prerequisite map: a sibling branch is not assumed knowledge. Consult introduction
history to understand the original purpose, then use the current lesson's contract.
Shared reference pages can contain later features; do not pull those into an
earlier lesson. Record sources, prerequisite ids, and explicit exclusions in the
editable narration source.

For a beginner audience, recap the small amount of prerequisite knowledge needed
for this video. Introduce a concrete goal and one small running example. Explain
each technical term when first used, including in titles, diagrams, and callouts.
For an encoding name, show how a small value becomes its encoded form, including
component meanings and boundary examples; a definition alone is insufficient.
Pair the exact term with a plain-language definition and its purpose. Ordinary
analogies can help, but state where the actual mechanism matters. Do not teach
several independent mechanisms in one scene just to match a dense source paragraph.
Give each new independent term its own visible example; introduce notation where
it is first needed instead of front-loading a glossary over an unchanged visual.
Remove unused notation. Work from the small example to the genuine definition.
Audit the complete sequence after expanding dense prose: remove legacy recap
slides that now repeat the new teaching slides. Preserve a concept's first
definition and useful running examples; do not delete needed vocabulary just to
reduce the slide count. Keep an old-to-new slide map when revising numbered media.

Build from pieces, through one successful operation, to the failure and recovery
cases. Put byte formats and exceptional compatibility checks after the basic
model supports them. Chapter boundaries follow conceptual progress, not file
headings. Allow pauses and a slower voice for new concepts; the previous
basinsync example used about 150 words per minute, not a universal duration target.

## Keep execution tied to evidence

For storage tutorials, show concrete keys and what is stored at them. Derive
examples from the repository's canonical key reference or codec, rather than
copying an entire layout into another maintained table. Label placeholders and
aliases. Show what changes in process memory, durable storage, and the permission
to advance to the next step.

Keep actual requests visible: sender, receiver, method, target key, relevant
headers, and outcome. Distinguish sending a PUT from confirming its response.
Show a listing’s actual wire request: S3 LIST uses GET with listing query
parameters. Explain storage-side COPY
as a destination PUT with source headers, and keep source and destination clear.
Do not invent an object or namespace for a local database, task row, metric, or
relationship. Observe generation/revision identity, ordering, and retry rules.
If a lesson introduces no storage-layout change, say so and illustrate its work
against the existing keys.

For exhaustive specification coverage, inventory every active schema block, embedded
schema adaptation, proof harness, model action, invariant, witness, and trace test
in every requested repository or pinned branch. Preserve source snapshots and
hashes. Map each occurrence to exact numbered slides; share explanations only for
identical source. Group by the mechanism being specified and keep independent
model editions distinct. A notation introduction is not a substitute for reading
the actual definitions. Include the genuine complete executable specifications in
the slides after any simplified examples, and validate displayed text against the
pinned sources. Clearly scope supporting validator code and historical transcript
quotations. Provide searchable definition-to-slide and slide-to-video links for
selective review of long collections.

For structured objects and APIs, show readable schema excerpts beside the operation
that consumes or produces them. Explain schema notation before first use, then
walk through fields and a concrete value. Label authoritative schemas separately
from authored projections, pin forward-looking sources, and preserve the lesson
boundary. Distinguish decoded semantic types from wire encodings and bytes from
hexadecimal text. Show success, conflict, nullable, and per-item outcomes when
they affect what the client must do. Text or binary protocols should retain their
actual wire format rather than being presented as JSON.

Use one dominant diagram and short visible definitions. Keep identities and
spatial meaning stable across successive scenes. Motion should show a transfer,
state transition, or emphasis; it must settle during the spoken explanation.
Put captions at the top in a reserved lane, above the slide header. Keep them clear of titles, slide numbers, and diagrams. Keep a
visible slide number and total in every layout, including code and schema scenes.

## Produce the artifacts

Read *the production reference*[~][production] when using the included
local engine. Its *scene format*[~][scenes] is deliberately small.
Author the narration; do not substitute raw source paragraphs or dense slide
labels for spoken explanations.

Prefer Zonos3 Mini for new explainers when it is available and the user has not
selected another provider. For this basinsync series, use the approved *local Zonos3 Mini profile*[~][zonos3]
with the bundled Savannah voice. Synthesize each complete slide passage, then
align its words for captions. The user found this dramatically clearer than the
earlier macOS voice. Splitting synthesis at caption boundaries breaks the flow
of speech; caption length is a display constraint, not an audio-generation unit.
Preserve a different voice or provider when the user selects one for another task.
Treat visual capitalization separately from pronunciation. Ordinary labels such
as `DATA`, `APPLE`, and `BERRY`, and HTTP method names such as `GET`, should sound
like words; genuine acronyms may need spelled letters. Audit identifiers instead
of assuming every all-caps spelling is an acronym. Keep captions and genuine code
unchanged. Use “Envy Buff” for `EnvBuf`; name it once rather than narrating the
name and then repeating its pronunciation.

Deliver the MP4, local player, transcript, caption files, and editable scene
source inside the requested project. Put caches and recording frames in an
ignored work directory. Disclose synthetic narration. Avoid new external services
or accounts when an available local voice meets the request.

The engine in `scripts/build_video.py` uses templates in `assets/`. It emits
1080p H.264/AAC, measured caption cues, burned captions, and chapter metadata.
Capture its deterministic `videoShow(index)` / `videoFrame(milliseconds)` states
using the browser workflow permitted by the host. Do not start a web server just
to display or record a self-contained page.

## Verify before delivery

Check every scene for clipping and diagram/caption overlap. Check caption timing
against measured speech, including long holds and the last scene. Verify that
the encoded states match their intended source states and that chapter times are
ordered. Decode the complete final file, check browser playback, and measure audio
levels. Inspect representative encoded opening, request/response, dense-format,
and closing frames. Do not claim a listening pass that was not performed.
Measure loudness for each slide and within its speech, including the last
sentence. A whole-video LUFS number can hide both a quiet slide and a fading
ending. Level speech passages to a common target, retain pauses and natural
intonation, and validate the final encoded slides across the collection. Replace
an excessively weak take rather than amplifying quantization noise indefinitely.

Review the first-use vocabulary and prerequisite boundary again, especially in
the first couple of minutes. Check that a viewer can point to the concrete example
for each spoken term; media checks alone do not validate the teaching. For a series,
verify complete tutorial coverage and local links, not just the first video.
Show the actual video or video library using the client's supported media surface.
Do not report completion when only narration, slides, or a build command exists.
