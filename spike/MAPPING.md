# From tables to ordered keys

Read from the schemas in `src/turso.rs:33`, `src/kernel.rs:24`, `src/kernel/orders.rs:13`, `src/auth.rs:34` and `src/feeds.rs:22`, at commit 77937e1.

Every primary key becomes the key, as an order-preserving tuple: text is escaped and ended with a zero byte, so that byte order is SQLite's `BINARY` order. The other columns are the value. Every index becomes a second key range `(index columns, primary key) -> nothing`. Indexes are not in events: replay derives them from the old row and the new one.

"Ported" means that the spike has code for it, and that code gave the same rows as Turso for every recorded event. The rest is by reading. In the repo's own tests, every table's rows but `kernel_compactions` and the kernel's `bulk_orders` were also replayed from neutral edits and compared.

## default.turso

| Table | Key | Index ranges | Ported |
|---|---|---|---|
| basin | id | | writes |
| flows | id | (source, source_milestone, id) | commit, reserve |
| flow_tails | flow | | deltaflow |
| bulk_orders | flow, lowest | (etag, flow, lowest) | rows only |
| flow_locks | holder | (target, milestone, holder) | lookup only |
| marker_ranges | flow, downstream | (upstream, flow, downstream) | commit |
| userspace_nodes | id | (promoted, marked, id), (freed, id) | commit, reserve, sweep, erase |
| userspace_edges | node, retainer | (retainer, node) | commit, reserve, sweep, erase |
| sweeping_tasks | flow, viewpoint | (prioritized, flow, viewpoint) | commit, sweep |
| marking_tasks | flow, viewpoint | (prioritized, flow, viewpoint) | commit |
| staging_areas | flow | (heartbeat, flow) | reserve, commit |
| flow_compactions | flow | | floor only |
| compaction_tasks | flow | (prioritized, flow) | rows only |
| kept_ranges | flow, viewpoint | | rows only |
| erasure_tasks | flow, viewpoint | (prioritized, flow, viewpoint) | rows only |

"Rows only": the table is extracted, replayed and compared, but no transaction that decides its rows was ported.

## kernel.turso

| Table | Key | Index ranges | Ported |
|---|---|---|---|
| basin, kernel_state, kernel_compactions | id | | writes of the first two |
| kernelspace_nodes | id | (freed, id), (promoted, marked, id) | rows only |
| kernelspace_edges | node, retainer | (retainer, node) | rows only |
| marking_tasks | flow, viewpoint | (prioritized, flow, viewpoint) | rows only |
| kernel_commits | viewpoint | | rows only |
| bulk_orders | lowest | | rows only |

## auth.turso and recent.turso

The spike reads and replays `auth.turso` in the repo's tests. `recent.turso` is in no event.

| Table | Key | Index ranges |
|---|---|---|
| basin | id | |
| api_keys | id | (verifier, id). It is UNIQUE, so a writer has to look before it puts. Without the id, a swap of two verifiers in one event loses an entry |
| grants | object, relation, user | (user, object, relation) |
| feeds (`recent.turso`) | flow, highest | |

## Queries that are more than a lookup or a range

| Query | Where | As ordered keys | How hard |
|---|---|---|---|
| Freed nodes with no edge either way, by (freed, id) | `cleanup.rs:92,103` | Range over (freed, id) from the first non-empty `freed`; for each, two "is there any key with this prefix" probes; stop at the limit | Same plan as SQL. It skips nodes that fail the test, so its cost has no bound but the queue, as today |
| Nodes to promote: no child is unpromoted | `promotion.rs:208`, `turso/promotion.rs:115,124,137` | Range over (promoted='', marked>''); for each, range its children by (retainer, node) and look up each one, stopping at the first that fails. "Child row is missing" counts as unpromoted (the LEFT JOIN) | The hardest to get right: four copies of one rule, in slightly different words. One function would serve all four |
| Branches of a Flow that still need it | `turso/branching.rs:252` | Range over (source, source_milestone, id); then a lookup in flow_compactions, and in kept_ranges | A NOT EXISTS in a NOT EXISTS. Three lines of Rust, but easy to get backwards |
| Floor, and a Flow with its tail | `turso.rs:199`, `flow_reads.rs:226` | Two lookups. A Flow that is missing and one that has no second row are different results | Easy |
| Kernel marking tasks with their commits | `kernel/promotion.rs:122` | Range over the queue, a lookup for each, and compare `upstream` | Easy |
| Idle kernel nodes | `kernel/compaction.rs:155` | Two prefix probes | Easy |
| Latest order at or below a place (`ORDER BY lowest DESC LIMIT 1`), kept range at a Viewpoint | `flow_orders.rs`, `turso/compaction.rs` | A backward range, first entry | Needs backward iteration. redb has it. The proven tree does not |
| Viewpoints compared by length and then text | `turso/compaction.rs` (`unsettled`) | Task keys hold plain decimals, so key order is not number order. Filter one Flow's tasks as now, or store lexidecimal keys | A small decision about the format; best made before events are neutral |
| Counts and oldest entry of each queue | `observability.rs:341-389` | Oldest: first key of the index. Count: a full scan of the range, as in SQLite, or a counter kept beside it | Easy. A count costs what it does now |
| Grants by any of object, relation, user, in pages | `auth.rs:412` | Choose the primary or the user range by which filters there are; filter the rest | The SQL is built from the filters. By hand it is a choice of two ranges |
| `SELECT DISTINCT flow` | `feeds.rs:379` | Skip scan: first key, then the first key after that Flow | Easy. Local only, in no event |
| Bulk deletes and updates by a predicate | `turso/compaction.rs`, `feeds.rs` | Collect a range, then delete each key | Easy. The event then has every key, where SQL text would be shorter; Turso's logical frame has every row too |

No recursive query and no window function was found. Walks of the Heap are loops in Rust over single queries, and stay so.

## What SQL does that Rust would have to

- `CHECK (retainer < node)` keeps the Heap free of cycles. `CHECK` on lengths, offsets and non-empty revisions, `UNIQUE` on `verifier`, and `ON CONFLICT` choices.
- Defaults: `uuid4_str()` for revisions and `CURRENT_TIMESTAMP`. Once events are neutral these are values in the edit, so replay needs neither. Turso's logical frame has the values already.
- Statements find their rows by a predicate that includes the state expected (`WHERE id=? AND revision=? AND freed=''`), then check how many changed. Each becomes a lookup, a compare and a put.
