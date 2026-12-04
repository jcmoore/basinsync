[coverage]: <../coverage.md>
[narration]: <video/narration.json>
[slides]: <video/slides.html>
[watch]: <video/watch.html>

# CDDL: the tutorial API projections

Every authored request and response projection, distinguished from PR #5 stored-message schemas.

Open the *86 numbered source slides*[~][slides] or the *narrated video*[~][watch].
Each actual definition is identified by branch and source line. Use the
*coverage index*[~][coverage] to locate an occurrence or compare variants.

The *editable narration*[~][narration] includes explanations and provenance.
Narration is locally synthesized. Captions occupy a reserved top lane.
Kani and Apalache evidence remains archived; these recordings claim no new
proof or unbounded verification result.

The API rules describe decoded JSON0 values. The endpoints retain their documented JSON0 and multipart wire forms; a `bstr` in these projections means bytes in the decoded data model. It does not introduce a CBOR transport or turn a raw multipart blob into FlexBuffers.

## Teaching pace

New notation is introduced beside a small concrete example before the genuine
source that uses it. Source text and historical assumptions remain unchanged.
The slide viewer shows the matching spoken explanation and exact source links.
