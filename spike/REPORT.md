# Would neutral events, and a store other than Turso, serve basinsync?

> **This branch is an experiment. It is not meant to be merged.** It holds measurements, proofs and this report, on top of commit 77937e1. The code under `src/spike/`, and the hooks for it elsewhere in `src/`, are not for the server.
>
> **To build it**, `Cargo.toml` needs two folders beside the clone, and the scripts expect all of it in `~/basinsync-spike`:
>
> ```
> mkdir -p ~/basinsync-spike/dl/verus/{src,x} && cd ~/basinsync-spike
> git clone --recurse-submodules -b storage-spike https://github.com/jcmoore/basinsync repo
> cp -r repo/spike/verus verus                  # the proofs, which the spike also runs
> cp repo/spike/*.sh repo/spike/*.py repo/spike/*.md . && cp -r repo/spike/results repo/spike/build-times .
> # From https://github.com/verus-lang/verus/releases, release 0.2026.12.27.fb52791:
> #   unpack the source archive so that dl/verus/src/source/vstd exists, and
> #   the x86-linux archive so that dl/verus/x/verus-x86-linux/verus exists.
> mkdir -p logs scratch data
> bash -l build-spike.sh && cp target/release/examples/spike spike-timed
> bash verus/check.sh                           # needs Rust toolchain 1.100.1
> ```
>
> The recorded events (`data/`) are not here. "To run it again", near the end, says how to make others.

A spike of 2026-12-30, at commit 77937e1. That is the branch `basin-compaction`.

**Measured**: a script here printed it. **Read**: from source or docs. **Inferred**: my judgment.

## Recommendation

1. **Go: make events engine-neutral, and keep Turso as the engine for now (option b).** The edits can be read from the logical frame that Turso already produces, so no transaction has to be rewritten first.
2. **Then decide between redb (c) and an own store (d), behind one small interface.** Neutral events make that a local choice: files are disposable, so an engine can change without touching the Timeline.
3. **Do not reimplement redb.** A small tree of our own was proven here in part, and is a better subject than redb's 43,600 lines. It is not ready: what it leaves unproven is where stores usually go wrong.

4. **Store full Z-sets in the events, packed (added later the same day; section 6).** They make all events 1.7% larger with zstd, and the leader can read the old rows in well under a tenth of the time that it spends on the event.
5. **Keep the copy-on-write files for as long as Turso is the engine; they can go with redb or SQLite.** Make backups from net changes. Keep replaying event by event in normal running (section 7).

6. **redb meets both conditions for being the default engine (section 8).** Its figures were for files on disk with a 2 MiB cache, and the three rules that were tried are proven. Set its cache size, as its default is 1 GiB for each database.

The next step is in "Next step" below.

## 1. Events

Measured. Full tables, with spreads: `results/TABLES.md`. Medium is 8,192 Flows, 18,590 nodes and a 49.8 MB `default.turso`. Events come from the server's own `Stager`; Flow names, blob contents and the mix are synthetic. Events are **not compressed today** (read: no compressor in `src` or `Cargo.toml`), so zstd level 3 is shown only for comparison.

| One event | Now | Neutral | Both with zstd | Replay now | Neutral over Turso | redb | Own tree |
|---|---:|---:|---:|---:|---:|---:|---:|
| commit, 1 KiB blob | 282,808 B | 2,384 B | 41,844 / 1,879 B | 4.99 ms | 0.97 ms | 0.11 ms | 0.24 ms |
| 256 commits in a batch | 2,562,320 | 473,640 | 773,646 / 308,486 | 83 | 48 | 8.9 | 37 |
| one delta | 133,648 | 1,272 | 6,359 / 939 | 4.51 | 0.50 | 0.06 | 0.07 |
| 256 deltas | 304,272 | 171,576 | 17,690 / 13,744 | 14 | 1.7 | 0.43 | 0.97 |
| upload of 64 leaves | 2,313,396 | 26,696 | 360,986 / 6,062 | 13 | 11 | 2.4 | 6.0 |
| parent with 64 edges | 1,427,980 | 34,336 | 242,219 / 7,404 | 9.7 | 11 | 1.5 | 4.0 |
| lease renewal, 64 nodes | 1,297,316 | 13,472 | 233,300 / 4,166 | 9.3 | 5.3 | 1.0 | 2.3 |
| sweep of 16 commits | 201,448 | 1,192 | 23,041 / 570 | 4.4 | 1.2 | 0.15 | 0.41 |
| compaction, 256 markers | 2,632,832 | 60,448 | 461,616 / 15,387 | 15 | 27 | 3.7 | 13 |

- All 1,410 workload events: 776 MB now, 26.7 MB neutral (29 times less). With zstd: 131 MB and 10.1 MB (13 times less).
- Replaying those events, one round: 10.3 s now, 5.5 s neutral over Turso, 0.9 s redb, 2.8 s own tree.
- The size is the physical pages. Turso's logical frame alone is small too: 1,171 B for one commit, of which 436 B are what the neutral edits say.
- Neutral edits over Turso are **slower than pages for big events** (compaction 27 ms against 15; `promote-256` 12 against 5.5), as pages skip index work. The seeding events, which are very large, are up to 25 times slower (254 ms against 10), so with them the totals are even: 21 s against 22.
- Replaying Turso's logical frames alone was the slowest of all (31 s). It opens and checkpoints for each event here; I did not try to make it faster.
- Making an event: 3.6 ms for one commit now, of which SQL is 0.9, checkpoint 1.1, and hashing and spooling the large event 1.0. Reading neutral edits from the frame adds 0.06 ms. The same transaction, ported to redb: 0.29 ms.

What makes "now" look worse than Turso itself is: each replayed event opens new connections and checks more than the other columns do. `Neutral over Turso` keeps one connection and its statements. So compare that column with redb for the engines, and "now" with it for the event format.

**Same result:** 2,156 ported transactions (commit, deltas, reserve, lease, sweep, erase) gave the same edits as Turso, apart from random revisions and times. After the recording, all 59,267 rows and their index entries were compared one by one and were the same. The own tree replayed to the same digest of all rows as redb.

**The repo's own tests agree too.** In test builds I made `State::apply_entry` shadow each event: load the rows before it into redb, apply the neutral edits read from the logical frames, and compare every row and index entry with Turso's. All 131 library tests passed with it, over 4,182 events. Those include branches, bulk orders, Flow compaction, erasure and `auth.turso`, and touch 24 of the 26 tables. The two that no such event touched are `kernel_compactions` and the kernel's `bulk_orders`. With deletes left out on purpose, 16 of 45 tests failed, so the check does look.

## 2. Mapping

`MAPPING.md` has every table, index and awkward query. In short: every table and index maps to one ordered range; no query is recursive or has a window. The hard ones:

- *Is a node ready to promote?* A NOT EXISTS over a LEFT JOIN, written four times in slightly different words, where a missing child counts as not ready.
- *Which branches still need a Flow?* A NOT EXISTS in a NOT EXISTS.
- *Freed nodes with no edges*, in order, with a limit.
- Backward ranges (`ORDER BY … DESC LIMIT 1`), in six places.
- `sweeping_tasks` and `marking_tasks` store decimal Viewpoints, whose byte order is not number order. Decide this before events are neutral, as it would be fixed in their format.
- Filters on grants, which are built when asked.
- `CHECK (retainer < node)`, `UNIQUE`, and updates that name the state they expect, would become Rust.

My search found SQL in 24 files, not 14; that count includes a few tests and local-only tables.

## 3. redb 5.0.1 against Turso

Measured on the medium database, median (range over three rounds where there were rounds):

| | Turso | redb | Own tree |
|---|---:|---:|---:|
| Point read, statement kept | 13.8 µs | 4.3 µs | 5.4 µs |
| Point read, statement prepared anew | 64 µs | – | – |
| Up to 64 edges of a retainer, median / mean | 33 / 25 µs | 20 / 42 µs | 139 / 88 µs |
| First 16 of a queue | 7.0 µs | 0.5 µs | 41 µs |
| Open a snapshot and read one row | 94 µs | 1.8 µs | 1.7 µs |
| One-row commits a second, alone | 3,247 (3,118–3,261) | 14,288 (13,826–16,428) | not measured |
| The same beside 4 snapshot readers | 1,429 (1,415–1,594) | 6,825 (6,698–6,944) | not measured |
| Reads a second by those 4 | 70,181 | 871,205 | not measured |
| Branch, open, and commit one row | 3.2 ms | 36 ms; 1.1 ms with quick repair | not built |
| Clean release build, 13 jobs | 97 s (97.0–97.4), 155 crates | 8.6 s (8.6–8.7), 3 crates | – |

- **Backup** (measured): exporting both Turso images is 50.1 MB in 108–135 ms; `default.turso` with zstd is 9.8 MB. Every row in order, without index entries, is 13.7 MB in 63–68 ms, or 4.3 MB with zstd in 120–129 ms; loading that into a new redb file takes 0.37–0.40 s. The redb file itself is 107 MB with 49 MB in use, so it should not be what is backed up.
- **"Today only changed pages are written"** holds for the local file. For S3 it does not (read, `backup.rs:259`): each backup exports and uploads the whole image.
- **Custom storage** (read and measured): `StorageBackend` is a public trait, and worked over the copy-on-write `cow::Store` with 44 lines more in `cow.rs`. redb's pages are 4 KiB and cannot be set outside its tests, so a 16 KiB copy-on-write page holds four.
- **Branches** need quick repair, or each open walks the whole file, as the file of a store that is open is marked as not closed. Quick repair doubles a one-row commit (71 to 139 µs).
- **Same bytes?** (measured) Yes, for the same edits in the same commits: the files were identical, twice. Not if commits are grouped otherwise, or a snapshot is held meanwhile. The rows were the same each time. So a digest should be of the rows, never of the file.
- **A snapshot that is held long is costly** (measured): held through about the last 1,240 of 2,244 events, the file grew to 428 MB from 106 MB. Turso's `cow.rs` keeps only the versions that a snapshot needs. A slow backup upload would hold one, unless it reads a sorted dump first.
- **Format** (read): the README says that the format is stable, with "a reasonable effort" at an upgrade path. In fact 2.0 and 3.0 changed it, and 5.0 changed how some `Option` values are stored. This matters little if files are disposable and nothing of redb's is in S3.

## 4. What was proven

Verus 0.2026.12.27, the official release. **93 checked, 0 errors, 5.2 s (5.1–5.8)** for all of it. About 500 lines run; about 320 are specification and 1,540 proof (my own count, `count.py`): three lines of proof for each that runs, or nearly four with the specification.

| File | What | Runs? |
|---|---|---|
| `replay.rs` | Replay of any prefix and then the rest is replay of the whole, for edits and for events from any backup. Only the last edit of each key matters. Replaying an event twice in a row is the same as once | Model in memory |
| `index.rs` | Index entries derived from the old row and the new one stay exactly those of the rows, through any replay | Model |
| `page.rs` | A sorted page: byte order, binary search, get, put, delete, replay | Yes |
| `tree.rs` | A copy-on-write B+tree: put, delete, get, next entry in order, splits, replay of a list. Every older version stays as it was | Yes |
| `format.rs` | Reading the bytes of a page gives back the page | Yes |
| `memory.rs` | Something can meet what the tree assumes of its store | Yes |

The tree replays the whole recorded Timeline to the right rows. To see that the proofs are not empty I broke the code in six ways (`mutate.sh`); each was refused.

**What it assumes**
- The store of pages: a page that was added is what is read back, and adding one changes no other (`trait Pages`).
- Verus, its Z3, `rustc`, and Verus's own stated specifications for `Vec`, `Arc`, slices and integer bytes. No `assume`, `admit` or `external_body` is in these files.

**What it does not cover**
- The file, the cache, which pages a commit writes, and **when a page's place is used again** (`own.rs`, 229 lines, not proven). The one bug that I hit was there: the first root was never written.
- That a page fits its size, that the tree is balanced, or anything about speed. Pages are never merged after deletes.
- Concurrency, crashes, disk errors, and backward ranges.
- That the key encoding keeps order and is one-to-one, that the encoder and decoder of events agree, and that the ported transactions do what their SQL does. These were only tested.

**Where I got stuck**, for about four rounds in all:
- Two definitions that use each other cannot be opened one step at a time. Written as one that uses itself, they can.
- A rule about child *i* that names child *i + 1* sends the solver round for ever. Hiding that name behind a small lemma took the check from 54 s and failing to 2.3 s and passing.

**Would redb itself be provable?** Inferred: not in a sensible time. It has 43,600 lines, its own allocator, caches with interior locks, and unsafe code. At the ratio here that would be well over 100,000 lines of proof, and much of it would be about crashes, which disposable files do not need. The guess in the task holds. One part of it does not: the small tree was easier than I expected, so (d) is not only a replay layer.

## 5. The options

| | Numbers say | Stays unproven | Code that changes (inferred) |
|---|---|---|---|
| (a) Turso as is | Largest events (29 times), slowest small replays | All of Turso; replay is tied to one build | None |
| (b) Turso, neutral events | Small events; small replays about 4–9 times faster, large ones about 2 times slower, and the very large seeding ones up to 25 | All of Turso. Replay's meaning can be proven, and here is | 1,000–1,500 lines: the event's edits, replay, recovery and its tests. Page capture in `wal.rs` can go |
| (c) redb, neutral events | Replay 4–18 times faster than (b); point and queue reads 3–14 times faster, 64-edge ranges mixed; 11 times shorter build | All of redb, and SQL's checks become ours | All SQL, in 24 files: 5,000–8,000 lines, over (b) |
| (d) own store | Replay 1–11 times faster than (b), 1–6 times slower than redb. Ranges 3–6 times slower than Turso, as each step starts again from the root | Files, cache, reuse of pages | As (c), and about 1,000 lines of store with 2,000–3,000 of proof |

The code sizes are estimates from the ports made here: `codec.rs` is 411 lines, `kv.rs` 695, and it has perhaps a third of the transactions.

## 6. Full Z-sets in events

A follow-up, on the same 1,410 workload events (medium). Tables of every event kind and of every table: `results/ZSETS.md`; timings with ranges: `results/OLD-ROWS.md`.

**Recommendation: put the old values in the event, packed (form c).** A follower would otherwise have to read them, an event could not be undone or added to another without the state it applies to, and nobody could check the state digest from events alone.

- **a**: neutral edits: the key and the new row, or the key for a delete.
- **b**: whole old rows at -1 and whole new rows at +1, without index entries.
- **c**: an update has the key, the new row, and the old values of the columns that changed; a delete has the whole old row.

| Median event, raw / zstd-3, bytes | a | b | c | c / a, zstd |
|---|---:|---:|---:|---:|
| commit, 1 KiB blob | 2,384 / 1,879 | 2,516 / 1,899 | 2,402 / 1,887 | 1.00 |
| 256 commits in a batch | 473,640 / 308,485 | 494,685 / 308,897 | 474,426 / 308,463 | 1.00 |
| one delta | 1,272 / 939 | 1,416 / 974 | 1,326 / 962 | 1.02 |
| parent with 64 edges | 34,336 / 7,403 | 48,380 / 8,237 | 34,514 / 7,388 | 1.00 |
| sweep of 16 commits | 1,192 / 570 | 1,757 / 614 | 1,722 / 607 | 1.06 |
| promote 256 | 11,040 / 2,501 | 18,261 / 2,858 | 18,226 / 2,854 | 1.14 |
| erase | 4,896 / 2,283 | 9,653 / 3,881 | 9,618 / 3,871 | 1.70 |
| compaction, 256 markers | 60,448 / 15,387 | 91,238 / 30,381 | 90,895 / 30,374 | 1.97 |
| **all 1,410 events** | 26.75 MB / 10.07 MB | 30.59 / 10.42 (+3.6%) | 27.61 / 10.24 (+1.7%) | 1.02 |

- **Growth in b**: `userspace_nodes` 69%, `flows` 11%, `flow_tails` 7%. **In c**: `userspace_nodes` 35%, `sweeping_tasks` 20%, `marking_tasks` 19%, `flow_tails` 12%, `marker_ranges` 7%. What is left in c is mostly deletes, whose old row has to be somewhere.
- No edit in the workloads left its row as it was. In the repo's tests 27 of 42,985 did; those have no weight, and are dropped.
- Sizes put the edits in place of a's in the same event, so they may be off by a few bytes of length prefixes.

**The wide columns.** The workloads never write `bulk_orders`, and every node there has an empty `context`, so I recorded 214 more events (`data/wide`): nodes with about 100 and 1,000 bytes of context (the limit is 1 KiB) through upload, parent, promotion, sweep and erase, and BulkOrders of 16, 256 and 4,096 events, planned and then given their ETag.

| Raw / zstd-3, bytes | a | b | c |
|---|---:|---:|---:|
| parent of 64 nodes, 1,000 B of context | 99,264 / 41,414 | 178,134 / 46,682 | 99,436 / 41,424 |
| promotion, 1,000 B of context | 86,268 / 45,852 | 169,969 / 43,522 | 86,420 / 45,864 |
| ETag of a BulkOrder of 256 events | 1,912 / 1,381 | 3,303 / 1,403 | 1,925 / 1,388 |
| ETag of a BulkOrder of 4,096 events | 17,280 / 11,964 | 34,035 / 11,982 | 17,293 / 11,976 |
| all 214 | 6.11 MB / 2.53 MB | 9.88 / 2.92 | 6.67 / 2.79 |

So both columns matter as expected in b before compression, zstd removes most of it, and c costs almost nothing. All of c's growth here is again in deletes. But **a already repeats the whole manifest to change an ETag**, and so do b and c. Sending only the changed columns' new values would avoid that, but a row in the event would then not be whole.

**Getting the old rows** (the machine was idle: 0–3% beforehand; three rounds):

| ms | Making the event today | Leader: two connections opened on the version before | Leader: the same, already open | Leader: redb | Follower over Turso, plain / reading first | Follower over redb, plain / reading first / given form c |
|---|---:|---:|---:|---:|---:|---:|
| commit | 3.5 | 4.3 | 0.06 | 0.03 | 0.97 / 1.01 | 0.11 / 0.12 / 0.10 |
| 256 commits | 156 | 14.8 | 8.9 | 2.5 | 48.4 / 55.1 | 9.1 / 9.4 / 8.5 |
| parent with 64 edges | 27 | 6.4 | 1.4 | 0.22 | 11.4 / 12.3 | 1.49 / 1.51 / 1.27 |
| promote 256 | 68 | 7.2 | 2.7 | 0.21 | 11.9 / 14.3 | 1.01 / 1.03 / 0.88 |
| all events | 23.0 s | 7.1 s | 0.77 s | 0.18 s | 5.52 / 6.05 s | 0.89 / 0.92 / 0.80 s |

- Opening connections is about 4 ms of each event, so the leader should read before it writes, on the connection that it has. "Already open" is a second read of the same rows, so it is a warm one.
- A follower that reads first is 10% slower over Turso and 3% over redb, which already reads old rows for the index entries. Given form c, redb is 10% faster than with plain edits.

**A digest of the whole state** from the events alone: add a hash of (table, key, value) for +1, subtract it for -1.

| | SHA-384 summed modulo 2^384 | LtHash16, 1,024 lanes, over BLAKE3 |
|---|---:|---:|
| Its size | 48 B | 2,048 B |
| A row | 0.59 µs | 2.06 µs |
| Commit / 256 commits | 3.9 µs / 0.46 ms | 21 µs / 2.55 ms |
| From scratch, 59,267 rows | 63 ms | 150 ms |
| Accidental divergence | Yes | Yes |
| Someone who can choose rows | **No**: Wagner's generalized birthday attack costs about 2^(2√384) = 2^39 | Its authors claim over 200 bits, with their hash; mine is 25 lines over the `blake3` crate, and not reviewed |

Use the SHA-384 sum to notice bugs. If the digest is ever to be signed or trusted from others, use LtHash and publish the SHA-384 of its 2,048 bytes.

**Checks.** Form b and form c were each written, read back and compared, and were the same Z-set at every event. Folding from the start, in a redb file of whole rows and weights:

- Rows the same as the plain replay's: at all 1,475 events of `small`, all 317 of `wide`, and 89 of the 2,244 of `medium` (seeding included; every 25th).
- Every changed weight ended at 0 or 1, at every event. Undoing an event by its negative gave back every row, wherever rows were compared.
- Ranges of 1 to 36 events, added together or in halves, gave what they give one at a time.
- Both digests equalled those from scratch, wherever rows were compared. In 75 rows, each changed, missing, extra or moved row was noticed by both, and so were 54 swaps of two values.
- The repo's own 131 tests passed with each event also checked for both forms, undo and both digests: 4,532 events over 24 tables, `auth.turso` included.

Four planted bugs, each found, on `small` and `wide`:

| Bug | Rows | Digest | b against c | Weights 0 or 1 | Undo, ranges |
|---|---|---|---|---|---|
| An update's old row is dropped | found | found | found | missed | missed |
| A delete's old row is dropped | found | found | found | missed | missed |
| c leaves out a changed column | found | found | found | found | missed |
| Old rows are read after the write | found | found | missed | missed | missed |

**So undo, ranges and weights are not enough by themselves.** They are true of any list of weights, right or wrong; a stale row keeps weight 1 beside the new one. Compare rows or digests, or also require one row for each key.

## 7. Without the copy-on-write files, and without replay

The question was: "could we avoid replays with the neutral format? Maybe even skip the custom vfs too (using zset inversion to retroactively "rollback")?" Same medium events, form c. Tables: `results/NO-VFS.md`; the runs with long pins: `results/hold-*.jsonl`.

**In short**
- **Undo by inverse Z-sets works on every engine**, and is never the reason to keep the files.
- **What decides it is versions that readers hold.** Turso's MVCC keeps them in memory and refuses to checkpoint, which breaks the repo's rule. Turso and SQLite in WAL mode keep them on disk, but their log cannot be emptied while any reader has a version pinned. redb does all of it by itself.
- **Backups as a base and net changes** are about 670 times smaller on average than whole images here, and need no pinned version.
- **Replay does not go away.** A net change is 1.2–1.6 times faster for 10 events and 2.7–5.3 times for 1,000, but it loses checks and event bytes that followers use.

### What `cow.rs` does

Your list is right, with four additions (read):
1. Any number of readers open **their own connection to one version**. The engines' own snapshots cannot do that in SQL: a version is a connection, and a second one cannot join it later. redb's can be shared.
2. **Branches**: an old version opened for writing in a new sparse file. A refused event uses it, and so does `recent.turso`, which followers and leaders both write.
3. **It keeps few old pages**: only the ones that a live pin needs, not every version in between.
4. **A version is an exact image**, which backups upload and whose digest events are checked against. Neutral events and row backups end that need.

### A. Engines on plain files

Median ms (range over three rounds, one at a time, machine idle). `cow` is as now. The two databases are two files, so SQL engines commit twice.

| | redb | redb, cow | Turso, WAL | Turso, MVCC | Turso, cow | SQLite, WAL |
|---|---:|---:|---:|---:|---:|---:|
| Apply one event, 8 versions kept | 0.14 | 0.19 | 0.25 | 0.79 | 1.29 | 0.25 |
| Pin a version | 0.001 | 0.001 | 0.19 | 0.30 | 0.002 | 0.40 |
| First read of it | 0.004 | 0.004 | 0.04 | 0.05 | 2.8 | 0.02 |
| Undo 1 event by its inverse | 0.12 | 0.16 | 0.26 | 0.34 | 1.34 | 0.10 |
| Undo 4 | 0.34 (0.33–0.36) | 0.43 | 0.87 (0.85–1.01) | 2.2 (2.2–2.3) | 3.4 (3.4–3.5) | 0.29 (0.27–0.37) |
| Undo by the engine's own means | 0.14 | 0.15 | – | – | 4.8 | – |
| Apply, then refuse | 0.09 | 0.09 | 0.26 | 0.45 | 4.9 | 0.11 |

**1. Undo.** At 20 places in the workload, the last 1 to 4 events were undone by one inverse of their sum. Every row was what it was before, row by row and by digest. Readers on the version before, and on each version that was undone, kept theirs. Applied again, the events gave the same digest. This held on all six in all rounds. redb's index entries were compared too, and both SQL engines passed `integrity_check`. redb's savepoints are as fast, but must be taken before the event; an inverse needs only the event.

**2. Pinned versions.** One was held during 1,000 more events, from event 1,200:

| | Before | After 1,000 events, held | Let go |
|---|---|---|---|
| Turso, cow | 34 MB, and 3 MB of old pages | 44 MB, and **10 MB** | the same, used again |
| redb | 49 MB | **308 MB** | file stays 309 MB; 50 MB in use, the rest is used again |
| Turso, WAL | 34 MB | 34 MB, and a log of **246 MB** | log 0, database 45 MB |
| SQLite, WAL | 34 MB | 34 MB, and a log of **242 MB** | log 0, database 44 MB |
| Turso, MVCC | 18 MB of memory, 0 versions | **100 MB of memory, 116,000 row versions** | 28 MB, 0 versions |

- **Turso MVCC**: every checkpoint, also the passive kind, says `Busy` while a reader is pinned. Until then all changed rows are in memory. A window of the 8 latest versions, with nothing held long, does the same (100 MB). So it cannot be used with pinned readers here.
- **WAL, in Turso and SQLite**: memory stays at 15 and 5–9 MB. But the log can only start again when nobody reads from it, and with a **sliding window there is always somebody**: 246 and 242 MB after 1,000 events with a window of 8 and nothing held. The server would have to let go of all versions now and then.
- **redb** with the window alone grows from 49 to 68 MB and stays there.
- Turso's default WAL setting is a trap: once the log has 1,000 pages, every commit ran a checkpoint, at about 33 ms each. I turned it off and checkpointed every 100 events.

**3. Refusing a bad event.** Aborting the engine's transaction left every row as it was, and the next event applied. In the test, the last old row in the event was wrong and the ones before it were already applied. Form c makes that check possible: comparing old rows notices an event that does not belong to this state.

**4. Not syncing**, for 1,044 events:

| | Syncs when durable | With the engine's setting | Is it enough? |
|---|---:|---:|---|
| redb, `Durability::None` | 1,044 | 0 | Yes. Pages were used again: the file was 68 MB either way |
| Turso, WAL, `synchronous=OFF` | 2,180 | 46, by checkpoints | Nearly |
| Turso, MVCC, `synchronous=OFF` | 14,624 | 4,180 | **No**: each checkpoint syncs, about 18–28 ms an event against 0.7 |
| SQLite, `synchronous=OFF` | not counted | not counted | By its documentation, yes. An event took 0.3 ms against 15 |

A backend that only ignores syncs is 5 lines for redb and about 50 for Turso. The timings above use it for both. The numbers in this table were taken with other runs beside them.

**Which jobs still need the files?**

| | redb | SQLite, WAL | Turso, WAL | Turso, MVCC |
|---|---|---|---|---|
| Undo | no | no | no | no |
| Refusing | no | no | no | no |
| Not syncing | no | no | a small backend | a small backend |
| Pinned versions | no, but the file grows while one is held | only with a time when nobody reads | the same | **yes** |
| Readers sharing a version | no | open them all when it is made | the same | the same |

And one more for Turso (read): the leader gets its edits from the logical frame of the **MVCC** log. In WAL mode there is none, so the transactions would have to be ported first, or their changes captured in some other way. **So plan (b) keeps `cow.rs`.** What neutral events remove from it now is page capture and installing.

**Unpublished events in memory instead** (described, not built). The engine would have only what is published; at most two batches of edits wait beside it, about 0.5 MB each for 256 commits. Undo is dropping them, a refused event never touches the engine, and leader and follower apply events in the same way. It needs:
- Reads by an interface of four calls: get, put, delete, and a range in order. A get looks in the overlay first; a range merges two sorted lists, where a delete hides a row. Index entries must be in the overlay as well, derived from the old and new rows, which form c has.
- **All SQL gone from what reads unpublished state**: SQL cannot see the overlay. That is the port to redb (24 files with SQL; about 30 places open a version), so it is not an option for (b).
- Snapshots for prepared batches: a pinned version and a shared reference to the overlay.
- I estimate 300–400 lines over such an interface. If redb is chosen, I would do this instead of undo: there is no state to restore, so none to restore wrongly.

### B. Net changes

Per range, sizes in bytes; time in ms on each engine, one event at a time → at once. The ranges are spread over the workload, whose events of one kind follow each other, so ranges that mix kinds are fewer than in real use.

| Events | Changes → net (median) | Form c → net (median) | zstd-3 for each event → net | redb | SQLite | Turso, WAL | Turso, cow |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 10 | 190 → 115 | 12,400 → 10,168 | 2,866 → 1,391 | 6.1 → 4.4 | 5.5 → 3.5 | 9.8 → 8.3 | 43 → 35 |
| 100 | 2,227 → 1,603 | 243,948 → 116,873 | 80,146 → 17,106 | 60 → 24 | 53 → 23 | 122 → 71 | 457 → 346 |
| 1,000 | 51,494 → 24,339 | 7.27 MB → 4.36 MB | 1.83 MB → 1.04 MB | 534 → 100 | 504 → 97 | 1,060 → 336 | 4,010 → 1,470 |

- Over all ranges together, the net change has 92%, 78% and 50% of the raw bytes, and 89%, 69% and 49% of the compressed ones. The medians above look better than that, as a few ranges with large events cancel little.
- Adding up 1,000 events takes 30 ms. It must be done by somebody, and then stored: a follower that has to fetch the events anyway saves only the difference in applying.

**Backups in levels.** From event 834 to 2,244, a backup after every 10 events writes the net change since the last one. Four files of a level are merged into one of the next, and a new base is made once the changes exceed half of it.

| | Backups | Mean each | Largest | All | Objects to read, at most | Bytes to read, at most |
|---|---:|---:|---:|---:|---:|---:|
| **Now**: both images, not compressed | 141 | 50.1 MB at the end | 50.1 MB | about 7 GB | 2 | 50.1 MB |
| All rows each time, zstd | 141 | 4.3 MB at the end | 4.3 MB | about 0.6 GB | 1 | 4.3 MB |
| **Levels, merged by 4** | 141 | 75 KB (median 2 KB) | 4.4 MB | 10.5 MB | 11 | 5.4 MB |
| Levels, merged by 8 | 141 | 69 KB | 4.4 MB | 9.7 MB | 16 | 5.4 MB |
| Never merged but into a base | 141 | 51 KB | 4.6 MB | 7.1 MB | 128 | 5.4 MB |
| By 4, after every 100 events | 15 | 496 KB | 4.3 MB | 7.4 MB | 6 | 5.3 MB |

The first two "All" figures are products, not measured: they take the last size for each backup.

| Recover, ms, from local files, checked by SHA-384 | redb | SQLite | Turso, WAL |
|---|---:|---:|---:|
| Base and levels (4.6 MB) | 378 (342–385) | 370 (359–373) | 995 (988–1,003) |
| All rows (4.3 MB) | 364 | 341 | 967 |
| Base, then 1,410 events one at a time | 1,070 | 1,020 | 2,350 |
| **Now**: write and open both images (35 MB here) | | | 83 (82–87), over cow |

- **Images are faster to open but larger to fetch.** At 1 Gbit/s, 50 MB takes 0.4 s and 4.6 MB 0.04 s, so it is about even for redb and SQLite, and Turso loses about half a second (computed). The images here were made by loading rows, so they are smaller than the server's.
- Files are merged as streams, one row of each in memory at a time, and loaded in order. Nothing is ever whole in memory but one range's net change.
- **The net change comes from events, not from the database**, so a backup needs no pinned version. A new base can be merged from the old one and the changes, also without the database. That removes the only reader that holds a version for long.

**Checks.** For each range the rows, the index entries (redb) and the digest were the same both ways, and undoing gave back the start. Levels were compared with the state's digest 7 or 8 times in each run. Wrong net changes over eight ranges of 100 events:

| In how many of 8 ranges was it noticed? | An event left out | Last old row kept, not the first | Deletes left out |
|---|---:|---:|---:|
| Each change follows the one before it | **8** | 0 | 0 |
| Old rows are those in the store | 2 | **8** | 0 |
| Digest from the net change against the published one | 7 | **8** | **5** |
| Digest of the rows afterwards | 6 | 0 | **5** |
| Index entries (redb) | 2 | 2 | 0 |

No check finds all three. Deletes were noticed in 5; I expect that the other three ranges had no net delete to lose, but did not check it. An event that is left out can also do no harm to the rows, if later ones overwrite it. So use the first three checks, and publish a digest of the state with each event or backup.

### What would really go away

| Work | With neutral events | With net changes as well |
|---|---|---|
| Page capture, installing pages, digests of files, one build of Turso for all | goes | – |
| Restoring from a savepoint on failure | can go (undo or overlay) | – |
| Exporting and uploading whole images | stays | goes |
| Fetching and applying each event since a backup | stays | only what is after the last backup, which can now be made much more often |
| Applying something on every follower | stays | stays, less of it |
| Fetching events | stays | stays for readers: see below |

**What is lost if a follower takes a net change instead of events** (read in `apply_event`):
- **That an edit is what its commands imply.** `Draft::replay` decides the commands again on the state before, and `draft.verify` compares. A net change has neither the commands nor the states in between.
- That each marker's place, length and SHA-384 are those of the blob in the event (`validate_locations`); that kernel and auth edits are what their commands say.
- The chain of Milestones, coordinates, CRC32C and digests, except its last link.
- **The events themselves.** A server puts each in its spool, and serves recent feeds from it and from `recent.turso`. A net change has no blobs and no deltas, so those would have to be read from the Timeline or from BulkOrders.
- States in between: no snapshot or reactive update for each event, just one for all of them.

A published digest of the state shows that the result is the publisher's. It does not show that the publisher was right. So: replay and check event by event in normal running; use net changes in backups and for servers that are far behind; and have some server still replay everything, so that a wrong edit is noticed.

### Not done

- Nothing was changed in the server itself; the leader's own transactions ran only over `cow.rs`. No crash tests, as the files are disposable.
- SQLite's syncs were not counted, and its API for sharing a snapshot (which needs a build option) was not tried.
- `auth.turso` has no events in this workload, so it is in none of this. No S3: network times are computed.
- Only one size of database (59,267 rows), and one mix of events.
- The overlay was not built. Where Turso's automatic checkpoint spends its 33 ms was not looked into.

## 8. Two conditions for redb as the default

1. **Were the figures for redb on disk? Yes.** All of them, with a 2 MiB cache on databases of 44–107 MB. They hold with 4 MiB, and on a database of 1.8 GB.
2. **Can Verus verify the logic that replaces SQL? Yes for the three rules tried.** They are proven, they run over redb, and they gave the same answers as the present SQL on about 60,000 generated cases each. redb itself, the 80 lines that adapt it, and concurrency stay trusted or tested.

### What each redb figure was (read from the code)

| Figures | Backend | File system | Durability | redb's cache |
|---|---|---|---|---|
| Replay, reads (`redb-single`, `redb-tables`; sections 1, 3) | One plain file | ext4 | Commits are `Immediate`, but the backend ignores syncs | 2 MiB |
| Forks, readers, replay of `redb-cow` (section 3), and `redb-cow` in section 7 | The server's copy-on-write files | ext4 | The same | 2 MiB |
| Undo, pins, net changes, levels, recovery (section 7) | One plain file | ext4 | The same | 2 MiB |
| `redb-loose` (section 7) | One plain file | ext4 | `None` | 2 MiB |
| `redb-synced` (section 7) | One plain file | ext4 | `Immediate`, with real syncs | 2 MiB |
| Digests kept beside rows (section 6) | One plain file | ext4 | Backend ignores syncs | 8 MiB |

- redb's memory backend is not used anywhere. Every scratch file was under `~/basinsync-spike/scratch`, on ext4. Nothing used the tmpfs in `/tmp` or `/dev/shm`.
- The recollection of a large default is right: 1 GiB (`db.rs:2379,2389` in 5.0.1). The spike never used it, because `Redb::over` sets 2 MiB. With the default, a 44 MB database does sit wholly in the process, which then uses 48 MB.
- redb never lets its read cache and write buffer exceed the limit together (`cached_file.rs:352`), apart from a page or so. It does not count what a transaction itself needs.
- **No sync is the setting that the server would use**, since the files are disposable. With real syncs, applying an event had a median of 3.3 ms against 0.40 for redb, and 15 against 0.28 for SQLite (1,044 events, one round, other runs beside them).
- Turso: files on ext4, 2 MiB for each connection and database, no syncs unless named `-synced`. Turso MVCC also keeps changed rows in memory, outside that limit. SQLite: files on ext4, 2 MiB, `synchronous=OFF` unless named `-synced`. The own tree: 2 MiB. So the engines had the same limit.

### With 4 MiB for every engine

Medians of three rounds (large: two; Turso over copy-on-write files, one). The spread was within about 10% unless given. Full table: `results/CACHE.md`. "Cold" is with an empty engine cache and with the system told to drop its pages of these files (`posix_fadvise`, which needs no root). `/proc/self/io` confirmed that it then read from the disk, and that the later passes read nothing. Windows may still have cached parts of the virtual disk.

| 44 MB in redb, 31 MB in the others | redb | redb, copy-on-write | Turso WAL | Turso, copy-on-write | SQLite |
|---|---:|---:|---:|---:|---:|
| Apply an event, median, µs | 154 (129–155) | 175 (173–197) | 226 (211–273) | 1,302 | 100 |
| 1,000 events one by one, ms | 435 (435–480) | 588 | 971 | 3,565 | 582 |
| 1,000 events as a net change, ms | 128 | 157 | 502 | 2,026 | 129 |
| Point read, mean, µs | 2.6 | 2.5 | 6.8 | 14.7 | 5.0 |
| Range of a retainer's edges, mean, µs | 34.5 | 34.3 | 10.7 | 19.6 | 7.5 |
| Pin, µs | 1.1 | 1.1 | 184 | 2.1 | 393 |
| Undo one event, median, µs | 116 | 166 | 258 (252–299) | 1,302 | 101 |
| Undo four, median, µs | 339 (337–1,160) | 437 | 842 | 3,467 | 291 |
| Process memory after the reads, MB | 8.4 | 8.4 | 16.8 | 25.4 | 8.8 |

| 1.8 GB in redb, 1.3 GB in the others | redb | redb, copy-on-write | Turso WAL | Turso, copy-on-write | SQLite |
|---|---:|---:|---:|---:|---:|
| Point read, cold, mean, µs | 349 | 337 | 494 | 427 | 433 |
| Point read, from the system's cache, mean, µs | 9.4 | 9.4 | 11.8 | 21.5 | 8.4 |
| Range, cold, mean, µs | 866 | 923 | 626 | 260 | 566 |
| Range, from the system's cache, mean, µs | 48.9 | 48.5 | 17.7 | 24.7 | 12.9 |
| 1,000 events, cold, s | 4.7 | 5.3 | 5.9 | 7.5 | 3.5 |
| The same as a net change, cold, s | 0.51 | 0.63 | 2.7 | 3.4 | 4.9 |
| 1,000 events, from the system's cache, s | 0.79 | 1.15 | 1.64 | 5.3 | 0.75 |
| Process memory after the reads, MB | 9.0 | 9.0 | 42 | 37 | 8.9 |

- The large database is 40 copies of the medium one's rows with other keys: 2.0 million rows. It is 450 times the cache.
- **The conclusions of section 7 stand.** redb and SQLite are close to each other and ahead of Turso. redb leads on pins and point reads. SQLite leads on ranges, single events, undo, and cold events one by one.
- redb's file is 1.4 times as large as the others'.
- **redb's range figures were mostly not redb.** Two thirds of the time went into my code that makes strings of each key: without it the mean is 12 µs, not 33–35 (`results/ranges.jsonl`). SQLite and Turso make one string of the two.
- **What redb's default cache would have changed**: point reads of the medium database 0.9 µs instead of 2.6, and 1,000 events 406 ms instead of 435. On the large one the process used 1.1 GB. With a cache for each open database and fork, set the size.
- The memory after the events is higher, 28 MB for redb and SQLite, as the test itself holds the 1,000 events.

### The rules, proven

The store is a trait, `verus/store.rs`: `get`, `first` (a range in order, up to a limit), `last` (the same from the end), and `apply` (a list of puts and deletes: all or none). The rules are generic over it. A small sorted page in memory, `verus/model.rs`, is proven to do all that the trait says, so the trait does not ask the impossible. It is a model for proofs and tests, not a database.

| | Present code | Port, code | Specification | Proof | Checked alone |
|---|---:|---:|---:|---:|---:|
| Trait, key encoding, row encoding | | 147 | 165 | 384 | 5.0 s |
| Model of a store | | 61 | 23 | 97 | 3.7 s |
| a. Leases to release (`leases.rs`) | 48 | 112 | 57 | 431 | 4.7 s |
| b. Ready to mark or promote (`ready.rs`) | 53 | 119 | 58 | 157 | 4.1 s |
| c. Keys and grants (`auth.rs`) | 78, and its queries | 339 | 130 | 757 | 5.9 s |

All 221 proofs, with the 93 of section 4, take 7.3–8.0 s (21 s of processor time). About 3 s of each time alone is start-up.

What is proven, for every state and input:

- **a.** `releasable` gives ranges that have a strength's window exactly when the strength is below the floor and no kept band covers it. `releases` then returns, in order and without repeats, only edges of those leases. If it returns fewer than its limit, it has all of them.
- **b.** `is_ready` is true exactly when every child of the owner is there and done; a missing child is not ready, and the loop reads any number of edges, 256 at a time. `advance` marks or promotes a node exactly when its row and children allow it, and changes nothing else in the store. Two consequences are proven too: doing so keeps "whatever is done has only done children", and hence a root that is ready has everything below it done, however deep. That is what the comment in `promotion.rs` claims ("Roots are completion certificates").
- **c.** `change` accepts a request exactly when the written-out rule does. After it, each verifier has one key, the index of verifiers and both orders of grants have an entry for each row and nothing else, each grant is to a key that is there, and the rows are what the request says. A refusal or an error leaves the store as it was.

**Checks that the rule is the right one.** The compiled, proven code ran over redb files, beside the server's own `turso::compaction::releasable`, `promotion_ready`, `Directory::accepts` and `auth::store`, and the two `UPDATE` statements taken from the text of `turso/promotion.rs`.

| | Cases | What happened in them | Differences |
|---|---:|---|---:|
| a | 60,000 | 59,023 edges released, 574,017 kept, 12,208 cut short by the limit | 0 |
| b | 60,000 | 349,650 ready and 299,594 not; 22,597 nodes advanced, 566,647 refused; up to 550 children | 0 |
| c | 58,515 | 16,280 changes made, the rest refused for each of the five reasons; 5,250 swaps of verifiers | 0 |
| redb against the proven model | 60,000 batches | 2.2 million reads, both ways; 10,610 batches abandoned part way | 0 |

- **Planted bugs**: 16 in the rules, five or six in each. Every proof fails (`verus/mutate-rules.sh`, 23 s). One bug in each rule was also compiled and compared with the SQL, and the comparison noticed all three.
- **The proof found a real mistake in this spike.** `kv::apply` keyed the index of verifiers by verifier alone, and the proof of index upkeep in section 4 requires entries that differ for each row. When two keys take each other's verifier in one event, which the server allows, the replay lost an index entry. My earlier index checks left out `auth.turso`. Fixed by ending the key in the id, as every other index does; the rows and digests were never wrong.

### How the code had to bend

| | What changed |
|---|---|
| Strings | All text is `Vec<u8>`. The rules only compare it and join it |
| Big integers | None of the three needs one: strengths are bytes, and encoded numbers are only compared. Rules that add to a Milestone will need a small trusted wrapper around `BigUint` |
| Iterators, closures | `while` loops with an index. No `map`, `filter`, `sort_by` or `min`; there is a hand-written insertion sort for bands |
| Maps | `BTreeMap<&Grant, bool>` became lists that are searched. A request has at most 100 grants or so |
| Errors | `?` works. `anyhow` and its messages do not: a refusal is `false` for now, where the server says which rule it was. An enum would do |
| Outside the proof, in plain Rust | JSON, RFC 3339 times, the form of ids, verifiers and Flow names, lengths of names |

**Time spent**: about 25 minutes by this machine's clock for condition 2, with the comparisons; the three rules passed on the sixth run of the checker, and the model of a store on the seventh. That is my time and says little about a person's. The ratio carries over better: about three lines of specification and proof for each line of code, over all five files.

### What the proofs cover, exactly

One correction to what was expected: **the key encoding and the row encoding are proven now**, not trusted. Keys keep the order of their texts, can be read in one way only, and the keys that start with a text are exactly one range. A row that was written reads back as the same columns. That the older `codec.rs` makes the same bytes is tested.

| | |
|---|---|
| **Proven** | The three rules above; the encodings; that some store can do what the trait says |
| **Tested only** | That redb with its adapter (80 lines, `Disk` in `rules.rs`) does what the trait says; that the written-out rules mean what the SQL means; that callers pass what the rules require (a valid starting state, bands whose ends are in order), as plain Rust can call them without |
| **Trusted** | redb, the file system, rustc, Verus and Z3, and Verus's descriptions of `Vec`, slices and `String` |
| **Not covered** | Concurrency: the proofs assume that nothing else writes between a rule's reads and its `apply`. The server must keep one writer, or read inside the write transaction, as redb allows. Crashes, as files are disposable. That the two paging loops end, which they do if a store is finite. Speed |

### The server's other rules

Inferred, from `MAPPING.md`.

| | Rules | Why |
|---|---|---|
| **Similar cost** | Freed nodes with no edges; idle kernel nodes; nodes to promote; the kernel's marks and promotions; floors and tails; latest order at or below a place; oldest of each queue; grants in pages; updates that check a revision; `retainer < node` | A range, a lookup for each, and a stop, as in b. The kernel's rules are b with other tables. `last` is there for backward ranges |
| **More, perhaps twice as much each** | Upkeep of every index at replay (proven as a model in section 4, not as code); "no node is freed while something retains it", over commit, reserve, sweep and erase; branches that still need a Flow; beginning a round of compaction | Statements over several tables that every transaction has to keep, as in c. The second is the one most worth having |
| **Needs a decision or a wrapper first** | Viewpoints compared by length and then text; anything that adds to a Milestone | Use lexidecimal keys, and prove their order as was done for the others. Wrap `BigUint` |
| **Needs no proof** | The depth-first scan that plans marks | `advance` checks each node again, so a wrong plan can only do too little |
| **Does not fit** | SHA-384 and CRC checks, JSON, times, the OpenFGA evaluator, S3 and tasks, counts for observability | Outside libraries, or input and output. Test them |

## Next step

**Go, for (b), in one bounded piece:** write neutral edits into each event beside Turso's, read from the logical frame, and have the tests replay both and compare every row. Decide first: the key encoding, decimal or ordered Viewpoints in the two task tables, and that revisions and times are values in the edit. Drop the pages from events once that has held for a while, and keep a way to install a backup for followers that are far behind, as large events replay more slowly.

**What would make it a no-go:** a change that Turso's logical frame does not carry. None was found in the 1,410 workload events or in the 4,182 of the repo's own tests. The kernel's compaction and bulk orders are still to be seen.

**For (c), redb: go, after (b).** Both conditions hold (section 8). Give it a set cache size, one writer, and the storage trait as the only way in. Port one rule at a time with its proof, and run it beside the SQL on the same events until the last one is over. The first proof to add is that no node is freed while something retains it.

**What would make redb a no-go:** a rule whose port and SQL differ on real events for a reason that can't be fixed in the port, or ranges that matter on a path where readers wait. Neither was seen.

## What was not done

- Branches, bulk orders and `auth.turso` were checked for being the same, but not measured. Kernel compaction and the kernel's bulk orders were neither. `recent.turso` is local and was left out. Promotion and compaction were recorded and replayed, not ported.
- No real data, no S3, no network. The library's tests were run (131 passed); those in `tests/`, which need a server, were not.
- `redb-tables` against one tree for all: replay times are within about 20%, and its file was smaller (53 MB against 106).
- Reads were one round each of 20,000. The own tree was not measured with readers in threads.
- Turso statements were not tuned. The server prepares many of them anew for each event, and that is in "SQL" above.
- Why some 64-edge ranges are slow in redb (mean 42 µs): looked into later. Mostly my decoding of keys (section 8).
- The three proven rules run in the comparison only, not in the server or in the replay.

## To run it again

In WSL, in `~/basinsync-spike`. Sources: this branch, in `repo/`, and `verus/`.

```
bash -l build-spike.sh                  # build, then: cp target/release/examples/spike spike-timed
export BASINSYNC_SCRATCH_DIR=$PWD/scratch
./spike-timed record data/medium 8192   # 1m40s; writes events, compares every row
./replay-times.sh medium 3 turso turso-logical turso-sql redb-single redb-tables redb-cow own
./bench.sh medium reads forks readers backups same
./last.sh; ./build-times.sh
python3 -I tables.py $PWD > results/TABLES.md
bash verus/check.sh; bash verus/mutate.sh
./spike-timed wide data/wide            # nodes with contexts, and BulkOrders
./spike-timed zset-sizes data/medium > results/zset-sizes-medium.jsonl   # also small, wide; writes packed.bin
./spike-timed zset-check data/small none 999999 1    # or update-old, delete-old, packed-column, late-read
./old-rows.sh 1 2 3; python3 -I zsizes.py . medium wide; python3 -I ztimes.py .
./no-vfs.sh                             # 19 minutes: undo, pins, net changes and recovery, three rounds
python3 -I no-vfs.py .; python3 -I holds.py results
./spike-timed hold data/medium turso-mvcc held 0      # also free, a window of 8, and the other engines
./spike-timed net-sizes data/medium; ./spike-timed net-bug data/medium last-old   # or skip, no-deletes, none
./spike-timed levels data/medium 10 4
./small-cache.sh medium 1; ./small-cache.sh large 1; ./small-cache.sh default 1; python3 -I cache.py results/cache.jsonl   # 4, 6 and 1.5 minutes
bash verus/mutate-rules.sh              # 16 bugs in the proven rules; each proof must fail
bash rules.sh 20000 11 results/rules.jsonl   # the proven rules over redb against the SQL; 75 s
cd repo && cargo test --release --lib   # each event shadowed by its neutral edits; SPIKE_BREAK=1 must fail
```

Raw numbers are in `results/*.jsonl` and `data/*/events.jsonl`. The machine: a 16-thread x86-64 computer with 31 GB of memory, under WSL2, on ext4 (`results/machine.txt`).

Not in the branch: the recorded events in `data/` (11 GB), builds, logs, and the Verus release and redb source that were used. Recording again gives events with other random revisions, so not the same bytes. A full set of runs needs about 60 GB of disk.

Installed, in the home folder only: Rust toolchain 1.100.1, which this Verus needs (`rustup toolchain uninstall 1.100.1` removes it; the default is unchanged). Checksums of the Verus release and the redb crate matched GitHub's and crates.io's.
