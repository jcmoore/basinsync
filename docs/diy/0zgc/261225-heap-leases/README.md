---
prerequisites:
  - 0zgb/261223-flow-reads
---

[basin]: <../../../glossary/basin.md>
[bulk-order]: <../../../glossary/bulk-order.md>
[commit-marker]: <../../../glossary/commit-marker.md>
[development]: <../../../development.md>
[flow]: <../../../glossary/flow.md>
[flow-compaction]: <../../../glossary/flow-compaction.md>
[jet]: <../../../glossary/jet.md>
[lease-protocol]: <../../../lease-protocol.md>
[leasing-window]: <../../../glossary/leasing-window.md>
[node]: <../../../glossary/node.md>
[strength]: <../../../glossary/strength.md>

# Heap leases

Let a *Flow's*[~][flow] events refer to *Heap nodes*[~][node] before a
*CommitMarker*[~][commit-marker] does, by *leasing windows*[~][leasing-window]. Follow
the *lease protocol*[~][lease-protocol].

1. Specify the protocol in Quint. A *node*[~][node] that an accepted event relies on, by a
   lease at or above its `weakness`, stays until the *Flow*[~][flow] is
   *compacted*[~][flow-compaction] to a *marker*[~][commit-marker] that covers that
   event, and the *Basin's*[~][basin] *strength*[~][strength] for a *Flow*[~][flow] never
   passes the *Jet's*[~][jet] published one. Every published event reaches a
   *BulkOrder*[~][bulk-order], so that compaction can find it.
2. Check `weakness` and `strength` in the *Jet*[~][jet], in the order requests are
   prepared, and answer with the *strength*[~][strength] in `latest`.
3. Record *strengths*[~][strength] with every *BulkOrder*[~][bulk-order] planned.
4. Accept `lease` retainers. They create no *Flow*[~][flow].
5. Refuse a commit whose `covers` is lower than the *marker's*[~][commit-marker] before it,
   counting those accepted earlier in the same batch, or names an event that no
   *BulkOrder*[~][bulk-order] has. Look for that in the bucket, never in the *Jet's*[~][jet]
   state.

Test leases against a commit, its sweep, and each other's *strengths*[~][strength]; `covers`
at, below, and above that of the *marker*[~][commit-marker] before, in one batch and across a
restart; events not yet in a *BulkOrder*[~][bulk-order], with and without a *Jet*[~][jet]
that leads; and restart and replay at every step. Commit a
*marker*[~][commit-marker] before and after the event that it covers is in a
*BulkOrder*[~][bulk-order], on a server that hasn't heard of that event. Check that no commit
waits for a *BulkOrder*[~][bulk-order] or for the *Jet*[~][jet]. Run the
*development checks*[~][development].

Until a later tutorial *compacts*[~][flow-compaction] *Flows*[~][flow], no lease is ever
released, and the *Basin's*[~][basin] *strength*[~][strength] for each stays empty.
An appender can raise a *Flow's*[~][flow] *strength*[~][strength] to the highest there is,
after which its events can rely only on leases that are never released. Leave limits on
that, listing leases that no event has used for long, and *Jets*[~][jet] that run without a
*Basin*[~][basin] beside them for later too.
