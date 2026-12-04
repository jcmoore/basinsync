# Editable scene source

Use a JSON object with `id`, `title`, `description`, `voice`,
`words_per_minute`, `narration_type`, and `scenes`. Optional `strapline` supplies
the small on-screen series label; keep it understandable before new terms are
defined. Preserve source/prerequisite/history/scope metadata for later revisions.

Each scene has:

- `chapter_id`: stable grouping id; consecutive equal ids make one chapter.
- `chapter`: a readable chapter label, optionally prefixed `1 · `.
- `title`: one teaching point.
- `term`: newly introduced vocabulary, or an empty string for a recap.
- `definition`: one or two short lines explaining the term or current step.
- `items`: one to three `[label, value]` pairs for the dominant diagram.
- `call`: the actual operation or exact request, with relevant conditions.
- `takeaway`: one short consequence.
- `narration`: natural spoken explanation, not just a reading of the labels.
- `route` (optional): two endpoint labels for an animated directed transfer.
- `keys` (optional): up to three `{label, key, state}` rows replacing `items` in
  the diagram; `items` remains present for source-level semantic context.

The shipped template is designed for short text at 1080p. Split a crowded scene
rather than shrinking all text. Full key rows help when a three-column diagram
would wrap long addresses. The request band fits about two lines; split source,
destination, and conditional COPY explanations across scenes when necessary.
Plain text is assigned with `textContent`, so angle-bracketed placeholders remain
visible rather than becoming markup.

Zonos3 synthesizes complete slide passages, then maps separately aligned spoken
words back to the original caption text. Set `narration_backend: "zonos3"` and
the pinned `narrator.settings` described in `zonos3.md`. Its speaking-rate
condition controls pace; `words_per_minute` is the legacy voice's control.
The legacy macOS path still measures separately synthesized caption pieces and
is not the approved basinsync voice. Pronunciation replacements are a small local
dictionary; check new project names and acronyms. Make substantial narration
edits in the JSON, then regenerate audio, cue timings, and the MP4 together.

Schema scenes use `code`, an array of one or two blocks with `label`, `language`,
and either `text` or `schema_ref`. A top-level `schema_catalog` is a path relative
to the narration source to a JSON file shaped as `{"schemas": {"name": {"text": "…"}}}`.
Preparation resolves references into `resolved_code` in the timed plan, keeping
published schemas and rendered excerpts aligned. Keep full dependencies and
source provenance beside the catalog; an optional top-level `schema_notes` path
adds a source link to the player. A slide excerpt need not be standalone.
The template supports roughly thirteen lines at 25 pixels, with about fifty-two
characters per line in two-column scenes. Split objects across slides to preserve
readability. Code scenes hold still while the narrator explains them.

Optional `bytes` supplies `{parts: [{label, size, selected}], caption}` for a
proportional byte-layout strip. Optional top-level `video_file` preserves an
existing MP4 filename; `caption_alias` preserves existing SRT/VTT links.

Optional top-level `review_guide` supplies the player's relative guide link. During
preparation the engine otherwise chooses the nearest ancestor README beside the
lesson. Verify this link for nested `visualization/video` folders as well as
`lesson/video` layouts.
