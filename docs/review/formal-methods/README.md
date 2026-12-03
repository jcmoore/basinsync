[cddl-standard]: <https://www.rfc-editor.org/rfc/rfc8610.html>
[cleanroom-codec]: <https://github.com/memoremix-ing/basinsync-cleanrooms/tree/261123-claude-codec1>
[cleanroom-r6]: <https://github.com/memoremix-ing/basinsync-cleanrooms/tree/261124-claude-r6>
[coverage]: <coverage.html>
[coverage-manifest]: <coverage.json>
[coverage-validation]: <production/coverage-checks.json>
[index]: <index.html>
[inventory-audit]: <production/inventory-audit.json>
[kani-reference]: <https://model-checking.github.io/kani/tutorial.html>
[model-typechecks]: <production/model-typechecks.json>
[pr5]: <https://github.com/memoremix-ing/basinsync/pull/5>
[quint-reference]: <https://quint.sh/docs/what-does-quint-do>
[results]: <examples/results.json>
[sources]: <sources.json>
[zonos3-model]: <https://huggingface.co/Zyphra/ZONOS3-Mini/tree/2921b8821772b0bd10a04456863d21abf9d2f283>

# Reviewing the formal-methods material in PR #5

Open the *slide decks and narrated videos*[~][index]. Start with the three introductions, then use the source walkthroughs. They assume familiarity
with basinsync and teach the notation and formal-methods vocabulary from the
beginning. Every slide has a number and total. The slide viewers provide keyboard
navigation, the spoken explanation, and links to the exact examples being discussed.
The videos use local *Zonos3 Mini*[~][zonos3-model] narration with the Savannah
voice, top-positioned burned captions, slide seeking, and chapter navigation.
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

The introductory examples come from the *codec-only branch*[~][cleanroom-codec] and the
*r6 rebuild branch*[~][cleanroom-r6]. The complete walkthroughs cover all six full-rebuild branch tips, the codec-only branch, and the imported PR #5 kit. The *source manifest*[~][sources] records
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

## Complete source walkthroughs

The *searchable coverage map*[~][coverage] links 58 pinned source files and 955
source units to exact slide numbers. The *manifest*[~][coverage-manifest] and
*coverage checks*[~][coverage-validation] verify that every executable line of
all 18 Quint models and every Kani source function is displayed, and that every
CDDL schema block and authored API projection is covered. Identical source text
shares an explanation. Complete snapshots retain source comments and provenance.

- CDDL groups publication and backup objects, Turso deltas, manifests, checker
  adaptations, and client request/response projections in separate lessons.
- Kani groups ordered integers, framing, typed values, and integrity properties.
  Every branch-specific harness retains its actual input and unwind bounds.
- Quint keeps each independent model edition together: state, helpers, actions,
  invariants, witnesses, and concrete trace tests. The r6 editions are the natural
  starting point; earlier rebuilds make abstraction differences visible.

The library contains 30 videos and 2,187 numbered slides. The source walkthroughs
are intended for selective review: search for the definition under review and
open its numbered slide or corresponding video position. A full sequential tour
is optional. All notation is introduced before the actual definitions rely on it.

The inventory concerns active source at the pinned branch tips. Git history and
quoted code inside transcripts are evidence records, rather than additional live
specifications. Validator support code is distinguished from the schema strings
and adaptations it applies. This avoids counting references to a specification as
new independent specifications.

All 18 archived models and the teaching model pass *fresh Quint 0.33.1 syntax, type, and effect checks*[~][model-typechecks]. These checks establish well-formed specifications; they do not rerun simulation, bounded verification, or Kani.

The *inventory audit*[~][inventory-audit] records all nine cleanroom branch tips, including the two with no active formal-source files. Source-unit counts include helpers and declarations; they are not counts of independent proofs.
