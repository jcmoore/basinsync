[basin-backup]: <../docs/basin-backup.md>
[basin-timeline]: <../docs/basin-timeline.md>
[development]: <development.md>
[diy/0zgf/261230-test-suite-audit]: <diy/0zgf/261230-test-suite-audit/README.md>
[message-schemas]: <../docs/message-schemas.md>
[neutral-events]: <neutral-events.md>
[storage-spike]: <https://github.com/jcmoore/basinsync/tree/storage-spike>
[turso-state]: <../docs/turso-state.md>

# Plan: rows in S3, and engines to choose from

The order, the table of steps, and the rule at the end are agreed. How schemas change was added after that. The *design
note*[~][neutral-events] has the reasons, and the *spike*[~][storage-spike] the measurements, layouts, and proofs that
this starts from.

## What an event has

`ingestrows` takes the place of `ingestturso` in *each event*[~][basin-timeline], with one list of edits instead of
one for each database. *Shared definitions*[~][message-schemas] are as they are.

```cddl
ingestrows-command = command<"sync.memoremix.com", "sts/0/databasin/ingestrows", {
  layout: "rows/1",        ; how `edits` is encoded, not what it is about
  rules: decimal,          ; by which its commands were decided
  milestone: decimal,      ; of this event
  parent: hex384 / null,   ; SHA-384 of the event before, null for the first
  state: hex384,           ; digest of all rows after this event
  edits: bstr,             ; the layout below
}>
```

`edits` is a net change: each row once, in order of collection and key, and none that stays as it was.

```text
edits   = count, edit*
edit    = collection << 2 | kind, key length, key, fields, before
kind    = 0 delete: `fields` is the old row, no `before`
          1 insert: `fields` is the new row, no `before`
          2 update: `fields` is the new row, `before` the old values of those that changed
key     = for each key field: a tag, its bytes, 00
          tag 01 null, 02 integer (8 bytes, no 00 after), 03 text, 04 bytes; 00 within text or bytes is 00 ff
fields  = mask, value*: bit n of the mask says that field n is there; the values follow in order of n
value   = n << 2 | type, then n bytes of text or bytes
          type 0 null, or absent if n is 1; 1 integer (n is its zigzag); 2 text; 3 bytes
```

Counts, lengths, masks, and heads are LEB128. Comparing keys byte by byte orders them as their fields.

- **`state`** is the sum, modulo 2^384, of the SHA-384 of every row, as collection, key length, key, and fields. A server
  takes off the hash of the old row *that it has*, not the one that the event states, so a row that went astray shows once
  it is changed. One that is never changed shows only when every row is read, which each backup and each recovery does.
- **Refuse an event** if an old value isn't what the store has, an inserted row is there already, the order
  is wrong, or `state` differs. As now, also decide its commands again, and compare.
- **The first event** inserts the rows that a schema starts with. There is no initial image.
- **Left out:** index entries, which follow from the rows, and each database's own record of the Milestone.
- **Not compressed.** It can come with a later `layout`.

How large that is, for the spike's 1,410 events:

| | MB |
| --- | --- |
| Now | 776 |
| of which pages | 730 |
| Now without the pages, so with only Turso's logical log | 46 |
| Rows, old and new | 28 |

So dropping the pages gives nearly all of it. Rows take 0.6 of what the logical log would, as they have no index
entries. The masks add at most 0.2 MB (computed), and defaults that are left out take some away.

## How a schema changes

What there is, and how it is laid out, are rows as well, in three collections that every reader knows:

| Collection | Key | Fields |
| --- | --- | --- |
| 1 `collections` | id | name, retired |
| 2 `fields` | collection, id | name, type, place in the key or none, default, retired |
| 3 `indexes` | collection, id | fields in order, unique, retired |

So changing a schema is an edit like any other. It can come in any event, beside edits of rows, and later events simply
follow the new one. It has its old values too, so it can be undone. Whoever replays edits, adds them up, undoes them, or
checks the digest never needs to know what a collection is for: that code has no names of basinsync's tables in it, and an
example for *Flows*[~][neutral-events] can use the same layout.

Five rules make this hold:

1. **Ids are never used again**, and a field's type, default, and place in the key never change. Only names and `retired` do.
   So a row's bytes mean the same under every later schema.
2. **A field that has its default is left out.** A new field needs no row to be rewritten, and a row has the same digest
   whether it was written before the field came or after.
3. **A writer leaves alone the fields that it doesn't know, and retired ones.** An older server can't lose what a newer one wrote.
4. **Dropping is retiring.** The values stay until an edit removes them, so until then going back loses nothing.
5. **A row has only fields that the schema has**, before or after its event.

| Change | Edits |
| --- | --- |
| Add a field, a collection, or an index; rename; retire | Of the schema only. Each server builds a new index for itself |
| Another type, a field split in two, computed values | A new field, then edits that fill it, in one event or over many, among other traffic. Then retire the old one |
| Another key | A new collection, filled in the same way |

Rows can be edited without knowing them, but commands can't be decided so. So a row says by which `rules` commands are decided
now, and the oldest rules that may still decide beside them:

- **Forwards:** first replace the servers with ones that know the old rules and the new. Only then does the leader publish
  the change, once an operator asks. A follower that doesn't know the new rules goes on applying rows and checking digests, but
  can't check decisions. If its own are older than the oldest allowed, it neither leads nor answers reads from its rows.
- **Backwards:** the reverse change is another event forwards. Nothing in the Timeline is rewritten. It must come before
  what it needs is removed.
- **Replay of old events:** a server decides again only those whose `rules` it has, and applies the others by their rows.

A model of this ran 1,500 random streams in which schema and rows change together. Replay without knowing the schema, undoing,
and net changes over any range all came out right, and it failed for each of five planted mistakes: values by position without a mask, defaults
written out, no mark for a field that was absent, an older writer that drops what it doesn't know, and an id used twice. It
is not of `rules`, nor of indexes. The first step brings a test like it, in Rust.

Before 0.1.0, basinsync's own changes of tables still need no migration, those below included. What is tested is that they could have one.

## What changes in the tables

- Every Viewpoint and Milestone in a key or index becomes positive Lexidecimal, with zero as `0`. `sweeping_tasks` and both
  `marking_tasks` have decimals today, whose order isn't that of the numbers.
- A BulkOrder's manifest moves to a table of its own, so that recording an ETag doesn't write 17 KB again.
- Revisions and times are values in the edit. Replay makes none.

Only servers may read `ingestrows`, since it has what verifies keys: no feed or Flow read includes it, and a test is to show that.

## What a backup has

An *image* is a copy of one database file, byte for byte: pages, indexes, and free space, readable only by its engine. A
*backup*[~][basin-backup] is the whole recovery point: a root message in the Basin's Epilogue, which names one image each of
`default.turso`, `kernel.turso`, and `auth.turso`, all at one Milestone. Today a backup consists of images. Here it consists of rows
instead, and its root is much the same, with `layout` and `state` instead of `version`, and a list instead of three databases:

```cddl
basin-root = {
  layout: tstr, state: hex384,
  milestone: decimal, coordinate: decimal, crc32c: hex-crc32c, parent: hex384,
  parts: [+ { after: decimal, through: decimal, id: tstr, revision: tstr, length: uint, sha384: hex384 }],
}
```

Each part is a node whose bytes are `edits`: the net change after one Milestone through another. The first is after zero, so
it only inserts. At first there is just that one, with every row, streamed from a pinned version: about 14 MB where the images
are 50. Later, small parts can follow a large one, and a part can become an index of blocks, for servers that load by need.
Neither changes an event.

It costs time to load. 59,267 rows took redb 0.36 s, SQLite 0.34, and Turso 0.97, where opening images takes 0.08. So backups
stay images until step 5, which measures this again.

## The engine

```rust
/// One version of the rows, for as long as it is held. Clones share it.
trait Read {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;
    /// Up to `limit` entries from `from` until `to`, from the first on, or from the last back.
    fn first(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>>;
    fn last(&self, from: &[u8], to: &[u8], limit: usize) -> Result<Vec<Entry>>;
}
trait Engine {
    type Version: Read + Clone + Send + Sync;
    fn version(&self) -> Result<Self::Version>;
    /// All of the puts and deletes, or none.
    fn apply(&mut self, changes: &[Change]) -> Result<()>;
}
```

- A key's first byte is its table or index. The engine knows neither; one function above it derives index entries.
- One store has what `default.turso`, `kernel.turso`, and `auth.turso` have now, so an event is one `apply`.
  `recent.turso` stays apart: it is each server's own index of the events that it has on disk, and no event or backup has it.
- The store has only what is published. The one or two batches that are prepared but not published wait in memory as edits,
  and reads of them look there first. A lost race drops them, so nothing has to be rolled back.
- There is one writer. Rules read a version and return edits, without I/O, so Verus can prove them.
- redb, SQLite, and Turso each hold one table of keys and values. Each is a Cargo feature, and `BASINSYNC_ENGINE` picks one
  that was built in. Tests build all three; a release has only the default unless asked. redb by itself built in 9 s, and Turso in 97.
- Known limits: redb's file grows while an old version is held, and its cache size must be set. SQLite's log
  can't shrink while any version is held, so it has to pause for that. Turso keeps the copy-on-write files.

## One store, though it lists its own backups

The Basin's rows say which objects its backups consist of, so each backup changes rows that the next one has. That it can't
loop comes from the order in time, not from a file of its own: a backup covers through `M`, what records it is published after
`M`, and those events don't count as activity. The root names a backup's objects itself, so no row is needed to find it.

With backups in blocks there is another danger: each new object adds rows at random places, which make other blocks change, which are new
objects. A simulation of 800,000 blocks of 300 rows, of which clients change 10 between backups:

| Blocks written by a backup | 1st | 2nd | 4th | 8th | from then on |
| --- | --- | --- | --- | --- | --- |
| Each block an object | 10 | 54 | 859 | 5,235 | about 5,220: all that has the bookkeeping |
| 64 blocks to an object | 10 | 16 | 16 | 16 | 16 |

A database of its own wouldn't prevent the first row, since its blocks would grow in the same way. Writing it whole each time
costs as much. What prevents it is that an object has many more blocks than the rows that it adds. So that is a rule for whenever
backups are in blocks. As the kernel's collections have ids next to each other, its rows are one range of keys, and could still be a part
of their own if that is ever wanted.

## Measuring engines apart from the design

A new engine can look better for what was redesigned along with it. In the spike, 1,000 events took Turso 3.6 s as it is used now, 1.0 s without
copy-on-write files or MVCC, and redb 0.44 s. So more of that gain came from the design than from the engine. The benchmarks
therefore take the same recorded events and the same requests through:

| | Events | Rules | Engine |
| --- | --- | --- | --- |
| 1 | pages | SQL | Turso, as now |
| 2 | rows | SQL | Turso, as after step 2 |
| 3 | rows | ported | redb |
| 4 | rows | ported | Turso again, set up as well as we can: keys and values or a table for each collection, with the VFS and with its own log |
| 5 | rows | ported | SQLite, likewise |

1 to 4 is what the design gives, and 4 to 3 what redb does. Each has the same cache size, at two sizes of database, for the time to
commit, replay, read, back up, and recover, and for memory, disk, and build time. **Which engine is the default is decided with those
numbers**, not before.

## In what order

Each is a PR, with every check of the *development notes*[~][development].

| | What | Done when |
| --- | --- | --- |
| 1 | Write `ingestrows` beside `ingestturso`, with the schema as rows | In every test, each event replayed from its rows gives what its pages give, in all tables. The spike never saw two: `kernel_compactions` and the kernel's `bulk_orders`. Random changes of schema among edits of rows replay, undo, and add up |
| 2 | Drop `ingestturso`, and with it page capture and the `Legacy` format | All suites pass on rows alone. Events with thousands of edits replay slower on Turso, up to 25 times when seeding |
| 3 | Replay the specs of leases, compaction, branching, and the kernel against the server | Each planted bug in those rules fails a replay |
| 4 | The interface, over Turso, then one rule at a time with its proof, beside its SQL. First: no node is freed while something retains it | No SQL is left. The two never differed in any suite |
| 5 | redb and SQLite, backups as rows, and the benchmarks | All suites pass on each engine, and the five setups are measured. Then choose the default |

The third comes before the port because it guards it: the port rewrites the rules that delete data, and the *specs of
those*[~][diy/0zgf/261230-test-suite-audit] aren't tied to the server yet.

## A rule to change

`AGENTS.md` and *Files*[~][turso-state] say that every database goes through the VFS. Agreed, with step 5:

> Keep every database on disk: on leaders and followers, in recovery, and in tests. Never open one in memory, nor read a
> whole one, or a whole backup, into memory. Give each engine a small cache of a set size. To change or replay one, write
> only what changes. Turso's files go through the VFS (`src/turso/cow.rs`); redb and SQLite keep old versions themselves. Only
> the edits of batches that aren't published yet may wait in memory.
