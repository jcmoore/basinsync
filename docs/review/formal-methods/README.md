[cddl-standard]: <https://www.rfc-editor.org/rfc/rfc8610.html>
[cleanroom-codec]: <https://github.com/memoremix-ing/basinsync-cleanrooms/tree/261123-claude-codec1>
[cleanroom-r6]: <https://github.com/memoremix-ing/basinsync-cleanrooms/tree/261124-claude-r6>
[index]: <index.html>
[kani-reference]: <https://model-checking.github.io/kani/tutorial.html>
[pr5]: <https://github.com/memoremix-ing/basinsync/pull/5>
[quint-reference]: <https://quint.sh/docs/what-does-quint-do>
[results]: <examples/results.json>
[sources]: <sources.json>

# Reviewing the formal-methods material in PR #5

Open the *three slide decks and narrated videos*[~][index]. They assume familiarity
with basinsync and teach the notation and formal-methods vocabulary from the
beginning. Every slide has a number and total. The slide viewers provide keyboard
navigation, the spoken explanation, and links to the exact examples being discussed.
The videos use local synthetic narration, burned captions, and chapter navigation.
Review the guides, editable narration sources, and examples first; generated
players, captions, transcripts, and lockfile are marked as generated for the PR diff.

| Lesson | Familiar question | What its evidence establishes |
| --- | --- | --- |
| CDDL | Does this stored message have the expected fields and types? | A decoded value satisfies the selected shape rules. |
| Kani | Can an admitted input break this Rust codec property? | A selected harness checks a property of the modeled code and domain. |
| Quint | Can an allowed sequence of protocol steps break this promise? | A trace or bounded check concerns the stated abstract model. |

This material accompanies *PR #5*[~][pr5], at
`a1c5027e2eb99673053595cd0efc13b3f12f9bb2`. Its review branch is based directly on
that commit and targets `cleanroom-rebuilds`. It does not include the separate
DIY tutorial visualization collection.

The examples come from the *codec-only branch*[~][cleanroom-codec] and the
*r6 rebuild branch*[~][cleanroom-r6]. The *source manifest*[~][sources] records
immutable commit ids; individual slide links use those commits so later branch
changes do not change the evidence. These repositories may require access to the
private cleanroom archive.

Read the *CDDL standard*[~][cddl-standard], *Kani tutorial*[~][kani-reference], and
*Quint introduction*[~][quint-reference] for their general language and tool rules.
The lessons distinguish those rules from basinsync's particular mappings and
modeling decisions.

## Review route

1. **CDDL:** read the shared definitions and stored marker rule, then inspect the
   validator bridge. Check the exact-one-frame workaround and the separate
   requirement to preserve a backup root's accepted bytes.
2. **Kani:** identify the harness's input domain, assumptions, assertion, and
   unwind bound. Compare the imported codec kit with the archived report; the
   import includes later changes and follow-up checks.
3. **Quint:** follow the local one-position model, its good trace, and its
   deliberately bad acknowledgement. Then open the full archived models,
   assumptions, bounds, and trace adapters.

## Evidence boundaries

The *new local checks*[~][results] validate six CDDL teaching cases, type-check the
miniature Quint model, run its two deterministic trace tests, sample 1,000 safe
traces, and obtain an expected counterexample from its deliberate mutation.
Simulation reports only the sampled executions. The mutation is a teaching error,
not a newly discovered basinsync defect.

Kani and Apalache results cited in the lessons are archived reports at the linked
revisions. This PR does not claim to have rerun those verifiers. A resource limit,
an insufficient unwind, a sampled no-violation result, a witness violation, and a
bounded proof are different outcomes. The lessons state which is being discussed.

The miniature Quint model represents one atomic publication and acknowledgement.
It omits sentinels, ETags, counter margins, retries, crashes, compaction, and
recovery. The full r6 models restore selected details and document additional
abstractions. Its model-based test adapter simulates bucket responses and drives
Rust protocol/core code; it is not a live storage integration test.
