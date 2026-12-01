# Spec kit

Quint specs of basinsync's protocols, following `../../spec-interface.md`:

- `epilogue.qnt`: one sequence of conditionally written objects, with sentinels,
  ETag postconditions, races, recovery, and compaction;
- `timeline.qnt`: the Basin Timeline's pipeline, races, catch-up, anchors, and
  recovery;
- `heap.qnt`: reservations, sweeping, reclamation, marking, promotion, and signs.

Kit v1 starts from clean room `261124-claude-r6` (docs round 9) and adds what r3–r5
modelled and r6 did not: the predecessor chain, failed probes, losing only later
races, in-flight and late DELETEs, and staging release. Agents outside a clean
room merged and extended it, so unlike the codec kit it is not a room's work;
protocol-only rooms are what test it.

`check.py` type checks the specs, runs the scripted tests, simulates the
invariants (from `init` and from each `start_…` state), reaches every witness, and requires the invariants to catch every
safety mutant in `mutants.json`. Mutants marked `trace` break behaviour that no
invariant sees; `../../compare-specs.py --mutants` requires another spec to
reject their traces.

`quint verify` (Apalache) finds no violation of `safety` in any behaviour of up to
5 steps of `epilogue` and `timeline` and 6 of `heap`; `timeline` at 6 steps
exceeds 15 minutes. Deeper behaviour is only simulated.

The kit found that a recovering server could materialize a publication in
progress that another writer then replaced. Docs round 13 makes recovery
republish it first: `republish`, `recoveredNeverReplaced`, and the scripted tests.
