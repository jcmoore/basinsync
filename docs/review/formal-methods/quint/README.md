[README]: <../README.md>
[coverage]: <../coverage.html>
[epilogue]: <../../../glossary/epilogue.md>
[epilogue-model]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/specs/epilogue.qnt>
[gaps]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/specs/GAPS-specs.md>
[heap-model]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/specs/heap.qnt>
[mbt]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/crates/mbt/tests/epilogue.rs>
[narration]: <video/narration.json>
[publication]: <../examples/publication.qnt>
[quint-guide]: <https://quint.sh/docs/what-does-quint-do>
[results]: <../examples/results.json>
[slides]: <video/slides.html>
[spec-results]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/specs/README.md>
[timeline-model]: <https://github.com/memoremix-ing/basinsync-cleanrooms/blob/936affd1ed6c616cc0124fc124500d9c186e3756/specs/timeline.qnt>
[watch]: <video/watch.html>

# Quint: exploring protocol steps

Use the *numbered slide deck*[~][slides] or its *narrated video*[~][watch].
The *editable source*[~][narration] includes per-slide source links.
Return to the *review route and evidence boundaries*[~][README].

The *small executable model*[~][publication] starts from one
*Epilogue*[~][epilogue] position and two writers. It teaches state variables,
initialization, next-state primes, guards, unchanged-state assignments,
nondeterministic choices, traces, invariants, witnesses, and deliberate mutations.
The *Quint introduction*[~][quint-guide] explains the general tool roles.

`owner` abstracts one atomic conditional publication. `acked` records confirmed
writers. The invariant requires each acknowledged writer to equal the stored
owner. `badAck` deliberately removes the publication guard, yielding the broken
trace: empty position, then acknowledged A while owner is still `none`.

This abstraction omits sentinels, ETags, margins, retries, crashes, compaction,
and recovery. A disabled `publish` does not record a failed network response.
The actual *r6 Epilogue model*[~][epilogue-model] restores those selected details;
its *gap log*[~][gaps] records assumptions and the SG-E1 in-progress-overwrite
witness. That witness is an archived observation, not a new result from this PR.

## Reproduce the small example

From this guide's folder, with Node/npm available, use the same pinned Quint
version as the archive. These checks use the TypeScript backend:

```sh
npx --yes @informalsystems/quint@0.33.1 typecheck ../examples/publication.qnt
npx --yes @informalsystems/quint@0.33.1 test ../examples/publication.qnt --backend=typescript --match='success|mutation' --seed=4242
npx --yes @informalsystems/quint@0.33.1 run ../examples/publication.qnt --backend=typescript --invariant=durable --max-steps=12 --max-samples=1000 --seed=4242
npx --yes @informalsystems/quint@0.33.1 run ../examples/publication.qnt --backend=typescript --step=unsafeStep --invariant=durable --max-steps=4 --max-samples=100 --seed=4242
```

The last command **must report an invariant violation and exit nonzero**: it is
the intentional mutation. The *recorded local results*[~][results] distinguish
that expected failure from the safe simulation and passing trace tests.

## Follow the full review trail

The *archived results*[~][spec-results] record Quint 0.33.1 and Apalache 0.62.4,
with bounded no-violation horizons of six steps for the
*Epilogue model*[~][epilogue-model], five for the
*Timeline model*[~][timeline-model], and six for the
*Heap model*[~][heap-model]. Longer simulations and inverted witness predicates
are separate evidence. These archived model-checking runs were not rerun here.

Simulation samples paths; bounded verification checks the stated model within
its finite domains and horizon. Neither automatically proves that the
implementation refines the model. Inspect the
*Epilogue trace adapter*[~][mbt]: it drives the Rust sequence machine using
simulated bucket responses and compares state after each step. Its mapping and
simulation boundary are part of the review. It is not a live S3 test.

The complete runnable teaching model now appears at the end of the slide deck.
Use the *source coverage map*[~][coverage] for every full cleanroom model edition.

## Teaching pace

New notation is introduced beside a small concrete example before the genuine
source that uses it. Source text and historical assumptions remain unchanged.
The slide viewer shows the matching spoken explanation and exact source links.
