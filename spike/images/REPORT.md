# Images, rows, and established formats

An experiment of 2026-12-30, on top of `storage-spike`. Not meant to be merged. It asks what redb's own file is
like as a backup, against rows, and whether an established format could take the place of our own.

The events are the 1,410 that the storage spike recorded, on one machine. The link is simulated: each request
waits, up to 16 go at once, and all share the bandwidth. Every fetched piece is checked by its SHA-256
digest first, and every way ends with the same rows, compared. Medians of 3.

`own.rs`, `rules.rs`, and what Verus needs are taken out, so that it builds without Verus.

## How soon a server answers

*First* is one lookup, *100* that many spread over all Flows and nodes, and *+100 events* is once 100 later events
are applied too. In ms; first with 25 ms for each request and 20 MiB/s, then with 10 ms and 200 MiB/s.

| 59,267 rows | First | 100 | +100 events | MB fetched by the first / in all |
| --- | --- | --- | --- | --- |
| Rows, all loaded | 970 / 734 | 972 / 736 | 1,329 / 1,092 | 4.4 / 4.4 |
| Sorted entries, blocks of 64 KB | 241 / 159 | 732 / 237 | 1,056 / 557 | 0.17 / 9.4 |
| redb's file, chunks of 16 KB | 294 / 119 | 901 / 194 | 1,244 / 535 | 0.24 / 12.4 |
| redb's file, chunks of 64 KB | 214 / 88 | 751 / 155 | 1,107 / 493 | 0.14 / 10.9 |
| redb's file, chunks of 256 KB | 198 / 80 | 710 / 146 | 1,059 / 493 | 0.31 / 10.5 |

| 8 times the rows | First | 100 | +100 events | MB fetched by the first / in all |
| --- | --- | --- | --- | --- |
| Rows, all loaded | 8,875 / 7,550 | 8,877 / 7,553 | 9,404 / 8,075 | 30.5 / 30.5 |
| Sorted entries, blocks of 64 KB | 855 / 731 | 3,766 / 1,062 | 4,064 / 1,357 | 0.59 / 60.4 |
| redb's file, chunks of 16 KB | 412 / 143 | 3,963 / 518 | 4,487 / 1,132 | 1.7 / 76.7 |
| redb's file, chunks of 64 KB | 205 / 79 | 3,442 / 417 | 3,928 / 920 | 0.48 / 69.0 |
| redb's file, chunks of 256 KB | 170 / 67 | 3,579 / 422 | 4,112 / 943 | 0.32 / 72.4 |

Everything is fetched in the background from the start, so the later columns also wait for that.

## What a backup uploads

Only what changed, with zstd-3; mean and median in KB.

| | Every 10 events | Every 100 |
| --- | --- | --- |
| Rows, net changes merged by 4 | 75 / 2.0 | 497 / 241 |
| Sorted entries, merged likewise | 149 / 2.1 | 1,000 / 356 |
| redb's file, chunks of 16 KB | 778 / 232 | 2,200 / 1,750 |
| redb's file, chunks of 64 KB | 1,332 / 585 | 2,900 / 2,600 |
| Turso's files, chunks of 16 KB | | 1,290 (mean) |
| Turso's files, chunks of 64 KB | | 1,900 (mean) |

redb's file is 85.5 MB here, and 10.8 MB in squeezed chunks of 64 KB. Copying the changed chunks holds the writer
for 1.4 ms (every 10 events) or 6.8 ms (every 100), at the median. Before each backup, redb has to commit once with
`quick_repair`, or whoever opens the file reads all of it.

## Vortex 0.99

`vortex/`, over the same rows and events.

| | Vortex | Beside it |
| --- | --- | --- |
| All rows | 4.61 MB, or 3.94 with the compact encodings | 4.45 MB as rows with zstd |
| Decoding all | 16 to 19 ms | |
| One row by its key | 0.56 to 1.5 ms | 3 to 15 µs from redb |
| One event, median | 17 KB, and 36 to 45 ms to write | 1.2 KB as rows |
| 201 events | 4.1 to 4.7 MB | 1.8 MB |

A file has one schema and can't be changed in place.

## Established encodings of an event

`formats.py` and `flex.ts`: the edits alone, without the commands. Each has the key once. An update has the whole new row and
the old values of what changed, as the spike's own layout has.

| 1,410 events | Median, bytes | Total, MB | With zstd-3, MB | One form for each value |
| --- | --- | --- | --- | --- |
| The spike's own layout | 1,224 | 12.62 | not measured here | yes |
| CBOR, maps by field id | 1,249 | 12.88 | 3.33 | yes, by RFC 8949's deterministic rules |
| FlexBuffers, maps by field id, strings shared | 1,123 | 9.87 | 4.75 | no |
| The same, strings not shared | 1,639 | 15.41 | 4.19 | no |
| Protobuf | 1,296 | 13.15 | 3.36 | not promised |
| JSON, bytes in hex | 1,540 | 14.95 | 3.31 | no |

## What this doesn't show

- Nothing was fetched from a real S3, and only made-up data was used. The 8-fold state is 8 copies with other names.
- Backing up an image and small changes after it was not run as one.
