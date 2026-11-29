// Teaching abstraction of one Epilogue position, not the full r6 protocol.
module publication {
  pure val SERVERS = Set("A", "B")
  var owner: str
  var acked: Set[str]
  action init = all { owner' = "none", acked' = Set() }
  action publish(s: str): bool = all {
    owner == "none",
    owner' = s,
    acked' = acked,
  }
  action ack(s: str): bool = all {
    owner == s,
    owner' = owner,
    acked' = acked.union(Set(s)),
  }
  action step = any {
    nondet s = SERVERS.oneOf()
    publish(s),
    nondet s = SERVERS.oneOf()
    ack(s),
  }
  val durable = acked.forall(s => owner == s)
  val noAck = acked == Set()

  // Deliberate mutation: confirms success without checking publication.
  action badAck(s: str): bool = all {
    owner' = owner,
    acked' = acked.union(Set(s)),
  }
  action unsafeStep = any {
    nondet s = SERVERS.oneOf()
    publish(s),
    nondet s = SERVERS.oneOf()
    badAck(s),
  }
  run success = init.then(publish("A")).then(ack("A")).expect(durable)
  run mutation = init.then(badAck("A")).expect(not(durable))
}
