[.docs/diy/0zg9/261121-durable-test-suites]: <.docs/diy/0zg9/261121-durable-test-suites/README.md>
[AGENTS]: <docs/AGENTS.md>
[README]: <.docs/README.md>
[development]: <.docs/development.md>

# Agent guidance

Write `docs/` by its own *guidance*[~][AGENTS]; repository-specific material
belongs in `.docs/`, as its *README*[~][README] explains. Build and check with
the *development notes*[~][development].

## Test suites

Keep the test suites tight, focused, and durable; the reasons are in
*Durable test suites*[~][.docs/diy/0zg9/261121-durable-test-suites].

- Assert what `docs/` requires, as contracts, not incidental structure such as
  frame counts, initial counter bytes, or log shapes.
- Prefer a few property-based invariants (round-trips, replay at every prefix,
  recovery equal to genesis replay, atomic rejection) over many examples, but
  keep tests written for specific regressions.
- Keep codec vectors and key prefixes in shared tables that the Rust and
  TypeScript tests both read; each must accept and reject exactly those cases.
- Never count or fetch listed objects while uploads may be in flight: VersityGW
  lists incomplete PUTs. List completed keys, poll, or stop the server first.
- Keep prototype experiments out of the default suite.
- Don't weaken properties for speed; `PROPTEST_CASES` deepens a run.
- Show that a new test fails when the behavior it guards breaks.
