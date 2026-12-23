---
prerequisites:
  - 0zg0/261222-rsocket-over-websockets
  - 0zg7/261118-shallow-basin-backup-nodes
---

[analogue]: <../../../glossary/analogue.md>
[basin]: <../../../glossary/basin.md>
[benchmark]: <benchmark/benchmark.md>
[bulk-order]: <../../../glossary/bulk-order.md>
[delta-event]: <../../../glossary/delta-event.md>
[development]: <../../../development.md>
[diy/0zg4/261117-timeline-recovery-acceleration/0zg6/261117-recovering-from-bulk-orders]: <../../0zg4/261117-timeline-recovery-acceleration/0zg6/261117-recovering-from-bulk-orders/README.md>
[epilogue]: <../../../glossary/epilogue.md>
[flow]: <../../../glossary/flow.md>
[jet]: <../../../glossary/jet.md>
[jet-timeline]: <../../../jet-timeline.md>
[milestone]: <../../../glossary/milestone.md>
[publication]: <../../../glossary/publication.md>
[reservoir]: <../../../glossary/reservoir.md>
[rsocket]: <../../../glossary/rsocket.md>
[timeline]: <../../../glossary/timeline.md>
[update-id]: <../../../glossary/update-id.md>

# Jet deltaflow

Add the third *Reservoir*[~][reservoir], the *Jet*[~][jet]: over
*RSocket*[~][rsocket], clients atomically append blobs to the
*Timelines*[~][timeline] of one or more *Flows*[~][flow]. Follow the
*Jet Timeline protocol*[~][jet-timeline].

1. Specify the protocol in Quint. A request appends to every *Flow*[~][flow] it
   names or to none; *Flow*[~][flow] *Timelines*[~][timeline] stay gapless; a
   request built on one that failed never succeeds; success is answered only
   after *publication*[~][publication]; and `commitkernel` follows the copies it covers.
2. Listen for *RSocket*[~][rsocket] connections in the same server as the HTTP
   API, at `BASINSYNC_JET_LISTEN`; without it, run no *Jet*[~][jet]. First bound
   what one connection can make the server hold: its open streams, and the bytes of
   its unfinished requests. Reject requests past either limit with `REJECTED`.
3. Give the *Jet*[~][jet] the *Basin's*[~][basin] two-batch pipeline and
   *Timeline*[~][timeline], with deltaflow in place of commitflow, and its own
   `default.turso` and `kernel.turso`. Clients pipeline requests without awaiting
   replies.
4. Give it the *Basin's*[~][basin] *Analogue*[~][analogue],
   *Epilogue*[~][epilogue] backups, and recovery. Copy the covered
   *DeltaEvents*[~][delta-event] to *Flow*[~][flow] *Timelines*[~][timeline] before
   `commitkernel`, and *BulkOrders*[~][bulk-order] to *Flow*[~][flow]
   *Analogues*[~][analogue] on a best-effort basis.
   `BASINSYNC_JET_RECOVERY_MODE` defaults to `bidirectional`, with the choices of
   *Recovering from BulkOrders*[~][diy/0zg4/261117-timeline-recovery-acceleration/0zg6/261117-recovering-from-bulk-orders].
5. Benchmark, then set the defaults. `BASINSYNC_JET_BATCH_MAX` defaults to 256 and
   `BASINSYNC_JET_BATCH_WAIT_MS` to 2, from these *measurements*[~][benchmark]. Vary them, the
   number of pipelined batches, event size, *Flows*[~][flow] per request, and
   the requests each client leaves unanswered, with added S3 latency; compare
   throughput and acknowledgement latency with clients that await each reply.

The *Jet*[~][jet] otherwise shares the *Basin's*[~][basin] settings.

Test racing clients and servers, commits after a *Jet*[~][jet] stops, wrong
*Milestones*[~][milestone] and *update ids*[~][update-id], `null` feeds against
stale servers, partial matches across *Flows*[~][flow], pipelined requests behind
a failed one, lost replies, restart at every step of a backup, and failed
*BulkOrder*[~][bulk-order] copies. Run the *development checks*[~][development].

Leave authentication, and serving *Flow*[~][flow] *Timelines*[~][timeline] to
readers, for later.
