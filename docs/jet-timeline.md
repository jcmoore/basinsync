[analogue]: <glossary/analogue.md>
[basin]: <glossary/basin.md>
[basin-backup]: <basin-backup.md>
[basin-timeline]: <basin-timeline.md>
[bulk-order]: <glossary/bulk-order.md>
[byte-coordinate]: <glossary/byte-coordinate.md>
[conditional-write]: <glossary/conditional-write.md>
[crc32c]: <glossary/crc32c.md>
[delta-event]: <glossary/delta-event.md>
[envbuf]: <glossary/envbuf.md>
[epilogue]: <glossary/epilogue.md>
[flexbuffers]: <glossary/flexbuffers.md>
[flow]: <glossary/flow.md>
[jet]: <glossary/jet.md>
[kernelspace]: <glossary/kernelspace.md>
[lexidecimal]: <glossary/lexidecimal.md>
[margin]: <glossary/margin.md>
[message-schemas]: <message-schemas.md>
[milestone]: <glossary/milestone.md>
[object-keys]: <object-keys.md>
[publication]: <glossary/publication.md>
[recovery-anchor]: <glossary/recovery-anchor.md>
[reservoir]: <glossary/reservoir.md>
[revision]: <glossary/revision.md>
[rsocket]: <rsocket.md>
[timeline]: <glossary/timeline.md>
[turso-state]: <turso-state.md>
[update-id]: <glossary/update-id.md>

# Jet Timeline

A *Jet*[~][jet] appends clients' *DeltaEvents*[~][delta-event] to one or more
*Flow*[~][flow] *Timelines*[~][timeline] atomically. It follows the
*Basin Timeline*[~][basin-timeline] and *Basin backup*[~][basin-backup]
protocols, with its own *Timeline*[~][timeline], *Analogue*[~][analogue],
*Epilogue*[~][epilogue], and *KernelSpace*[~][kernelspace] databases under the
*Jet object keys*[~][object-keys]. This page gives only what differs.

## Deltaflow

One tuple is both the client's request and the command its *Jet*[~][jet] journals:

```ts
type DeltaflowCommand = Command<"sync.memoremix.com", "sts/0/databasin/deltaflow", {
  deltas: { [flow: string]: FlowDelta };  // at least one
}>;
type FlowDelta = {
  milestone: PositiveLexidecimal;           // the Flow's latest; 0zg0 for none
  updates: [Uint8Array, ...Uint8Array[]];   // its update id, then one per event
  events: Uint8Array | null;                // a feed of DeltaEvents; null for none
};
```

```cddl
deltaflow-command = command<"sync.memoremix.com", "sts/0/databasin/deltaflow", {
  deltas: { + tstr => flow-delta }
}>
flow-delta = {
  milestone: positive-lexidecimal,  ; the Flow's latest; 0zg0 for none
  updates: [+ bstr],                ; its update id, then one per event
  events: bstr / null,              ; a feed of DeltaEvents; null for none
}
```

Shared definitions such as `command` and `decimal`, and TypeScript ones such as
`Command` and `Decimal`, are in the *message schemas*[~][message-schemas].

`milestone` and the first of `updates` name the last *DeltaEvent*[~][delta-event]
the client has seen in that *Flow's*[~][flow] *Timeline*[~][timeline]: its
*Lexidecimal*[~][lexidecimal] *Milestone*[~][milestone] and its
*update id*[~][update-id], which is empty at *Milestone*[~][milestone] zero. Each
event in the feed takes the next *Milestone*[~][milestone] and the next of
`updates`. A `null` feed appends nothing, only requiring that the *Flow*[~][flow]
has not progressed.

Accept a request only if every named *Flow's*[~][flow] latest
*Milestone*[~][milestone] and *update id*[~][update-id] match; otherwise change
none of them. The id catches what the *Milestone*[~][milestone] alone cannot: another
client's event where the sender expected its own. So a client may send a request
that builds on one still unanswered, and it fails if the earlier one does.

*Flow ids*[~][object-keys] must already be lowercase, and `updates` one longer
than its feed has events. Each event is one nested *EnvBuf*[~][envbuf] with
eight-byte alignment (descriptor `0x83`), without *margins*[~][margin] between events. Check
its framing, but keep its message opaque and its bytes unchanged. A request
follows the *Basin's*[~][basin] 8 MiB limit; a larger one ends its channel
unanswered.

The *Flow*[~][flow] must exist in the *Basin*[~][basin], whose first commit
assigns the *revision*[~][revision] that both *Reservoirs*[~][reservoir] use in its
*object keys*[~][object-keys]. Look it up in the *Basin's*[~][basin]
*published*[~][publication] state, catching up before calling it missing, and
record it with the *Flow's*[~][flow] first event. A deltaflow may name a *Flow*[~][flow]
in a `null` feed before then: it has no row, and is at *Milestone*[~][milestone] zero.

## RPC

Clients open an *RSocket*[~][rsocket] channel and send one deltaflow tuple
per payload, as a bare *FlexBuffers*[~][flexbuffers] message in its data. Ignore
payload metadata and SETUP's MIME types. A channel keeps requests in order even when large
ones are fragmented, and its credit is the server's admission limit: grant only
what admission can hold. Separate channels are independent.

Answer each request with one payload, in order:

```ts
type DeltaflowReply = {
  error: null | { code: string; message: string };
  latest: null | { [flow: string]: { milestone: PositiveLexidecimal; update: Uint8Array } };
  timelines: { jet: { milestone: PositiveLexidecimal } };
};
```

```cddl
deltaflow-reply = {
  error: { code: tstr, message: tstr } / null,
  latest: { * tstr => flow-latest } / null,  ; for a conflict, every named Flow
  timelines: { jet: { milestone: positive-lexidecimal } },
}
flow-latest = { milestone: positive-lexidecimal, update: bstr }
```

| `code` | Meaning |
| --- | --- |
| `malformed` | The request breaks a rule above |
| `flow_not_found` | The *Basin*[~][basin] has no such *Flow*[~][flow] |
| `conflict` | A *Flow's*[~][flow] latest *Milestone*[~][milestone] or *update id*[~][update-id] differs; `latest` gives them |
| `internal` | The transaction failed to prepare |
| `stopped` | The server stopped first; the outcome is unknown |

A failed request leaves its channel open, except `stopped`. `timelines.jet.milestone`
is the *Milestone*[~][milestone] a success was *published*[~][publication] at, or
otherwise the *Jet's*[~][jet] known *published*[~][publication] one.

As for a commit, answer a success or conflict only once the prefix it was decided
against, including its own event, is *published*[~][publication]. Either also means
that no server had *published*[~][publication] past that prefix when the request
arrived. Creating the batch's event proves it, but a batch that journals nothing,
such as `null` feeds alone, has no event. Decide one only once everything before
it is *published*[~][publication], from a prefix probed since the requests arrived:
a batch still awaiting its response may have been *published*[~][publication] before
they did, and another server's event after it.

A connection lost before a reply means the same as `stopped`. Resend the request: a
conflict whose `latest` holds its own last *update id*[~][update-id] means it had
succeeded. If others have appended since, look for that id on the
*Flow's*[~][flow] *Timeline*[~][timeline].

## Events

Each *Jet*[~][jet] *DeltaEvent*[~][delta-event] wraps zero or more deltaflow or
`commitkernel` tuples, then `ingestturso` and `rangemanifest`, all as the
*Basin's*[~][basin]. Write one deltaflow tuple per accepted request, copying its
bytes. A *Jet*[~][jet] that loses a race, or whose *publication*[~][publication]
fails, stops alone: answer what is unpublished with `stopped`, close its
connections, and refuse new ones until the server restarts, while the
*Basin*[~][basin] carries on. When the *Basin*[~][basin] stops, the server does.

`kernel.turso` is the *Basin's*[~][basin], with `jet` as the internal owner.
`default.turso` holds what validation and copying need. In both, `jet` replaces
`basin` as the table of the applied *Milestone*[~][milestone]:

```sql
CREATE TABLE jet (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  milestone TEXT NOT NULL
);
CREATE TABLE flows (
  id TEXT PRIMARY KEY NOT NULL,
  revision TEXT NOT NULL CHECK (revision <> ''),
  milestone TEXT NOT NULL,
  update_id BLOB NOT NULL,
  coordinate TEXT NOT NULL,
  crc32c TEXT NOT NULL
);
INSERT INTO jet VALUES (1, '0');
```

`jet.milestone` and `coordinate` are decimal, and `flows.milestone` positive
*Lexidecimal*[~][lexidecimal]. `coordinate` and `crc32c` are the exclusive end of the
*Flow's*[~][flow] own *coordinate run*[~][byte-coordinate] and its
*CRC32C*[~][crc32c]. Capture *state edits*[~][turso-state] as the
*Basin*[~][basin] does.

## Backup

The *Jet*[~][jet] backs up as the *Basin*[~][basin] does, with the same root
message. Before requesting `commitkernel` for *Milestone*[~][milestone] `M`, copy
every *DeltaEvent*[~][delta-event] that deltaflows through `M` carry into its
*Flow's*[~][flow] *Timeline*[~][timeline], byte for byte, in each
*Flow's*[~][flow] *Milestone*[~][milestone] order. Use
*conditional creation*[~][conditional-write], verify existing bytes on retry, and
record:

```text
x-amz-meta-update-id: <lowercase hexadecimal>
x-amz-meta-sha384: <SHA-384 of the complete event>
x-amz-meta-coordinate: <starting byte coordinate in the Flow, canonical decimal>
x-amz-meta-base-crc32c: <cumulative CRC32C at its start>
x-amz-meta-crc32c: <cumulative CRC32C at its exclusive end>
```

A *recovery anchor*[~][recovery-anchor] therefore covers only copied events, and
later backups copy only those after it.

Also coalesce each *Flow's*[~][flow] copied events into
*BulkOrders*[~][bulk-order] in its *Analogue*[~][analogue]. This is best effort:
it never delays or fails a backup, so readers must expect gaps and use the
*Timeline*[~][timeline] for them.
