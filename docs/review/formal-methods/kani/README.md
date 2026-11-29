[README]: <../README.md>
[json0]: <../../../glossary/json0.md>
[json0-literal]: <../examples/json0-literal.rs>
[kani-guide]: <https://model-checking.github.io/kani/tutorial.html>
[kani-proof-source]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/470717377de796dc81c185ef45e5f7bb3827f998/crates/codec/src/kani_proofs.rs>
[kani-report]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/470717377de796dc81c185ef45e5f7bb3827f998/crates/codec/KANI.md>
[lex-roundtrip]: <../examples/lex-roundtrip.rs>
[lexidecimal]: <../../../glossary/lexidecimal.md>
[narration]: <video/narration.json>
[pr5]: <https://github.com/memoremix-ing/basinsync/pull/5>
[slides]: <video/slides.html>
[watch]: <video/watch.html>

# Kani: reading codec proof claims

Use the *numbered slide deck*[~][slides] or its *narrated video*[~][watch].
The *editable source*[~][narration] includes per-slide source links.
Return to the *review route and evidence boundaries*[~][README].

The lesson begins with the *Lexidecimal*[~][lexidecimal]
*round-trip harness excerpt*[~][lex-roundtrip]. It introduces symbolic inputs,
assumptions, assertions, solver counterexamples, input bounds, and loop unwinding
before interpreting the *archived harnesses*[~][kani-proof-source] and their
*report*[~][kani-report]. The *Kani tutorial*[~][kani-guide] explains the general
verification mechanism.

## Read a result as a scoped claim

For `lex_roundtrip_i64`, the selected allocation-free encode/decode core must
recover every admitted `i64`. That claim does not alone establish ordering,
canonical spellings, or the arbitrary-precision interface. Other harnesses check
those questions over their own domains. No-panic checks allow clean rejection;
they do not establish useful acceptance or correct output by themselves.

The `kani::assume` preconditions and `#[kani::unwind]` annotations belong beside
the assertion in a review. An insufficient unwind leaves the check incomplete.
A timeout or out-of-memory result is neither a successful proof nor automatically
a property counterexample.

## Review the import changes

The codec-only report belongs to its pinned branch revision. *PR #5*[~][pr5]
imports the kit and records later changes in
`scripts/cleanroom/kit/codec/crates/codec/KANI.md`. Its import section records
follow-up FlexBuffers checks, a new *JSON0*[~][json0]
*literal round-trip harness*[~][json0-literal], and the removal of the SHA-384
harness after switching to a library implementation. Do not transfer a result
across changed code without examining that evidence.

The excerpts are not standalone crates. With the documented Kani toolchain,
run a focused check **inside the kit codec project** in the PR checkout:

```sh
cd scripts/cleanroom/kit/codec
cargo kani --harness lex_roundtrip_i64
```

The archived report records Kani 0.68.0 and its backend/toolchain. Kani was not
installed or rerun for this explainer. The lesson teaches how to review that
recorded evidence and the code it applies to; it does not certify the entire
server or its live storage behavior.

## Teaching pace

New notation is introduced beside a small concrete example before the genuine
source that uses it. Source text and historical assumptions remain unchanged.
The slide viewer shows the matching spoken explanation and exact source links.
