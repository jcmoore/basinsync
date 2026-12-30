"""The report's tables, from the raw results. python3 -I tables.py ~/basinsync-spike"""
import glob, json, statistics as st, sys
root = sys.argv[1]
WL = ["commit-1", "commit-1-root", "commit-256", "deltaflow-1", "deltaflow-256", "upload-64-leaves", "upload-parent-64-edges",
      "lease-renewal-1", "lease-renewal-64", "sweep-16-commits", "sweep-uploads", "erase", "promote-256",
      "compaction-begin", "compaction-markers", "compaction-leases"]
def lines(p): return [json.loads(l) for l in open(p)]
def med(rs, k):
    v = [r[k] for r in rs if r.get(k) is not None]
    return st.median(v) if v else None
def n(x): return "–" if x is None else f"{x:,.0f}"
def spread(v, unit=1):
    v = [x / unit for x in v if x is not None]
    if not v: return "–"
    f = lambda x: f"{x:,.2f}" if x < 10 else f"{x:,.0f}"
    return f(st.median(v)) + (f" ({f(min(v))}–{f(max(v))})" if len(v) > 1 else "")
for size in ("medium", "small"):
    by = {}
    for r in lines(f"{root}/data/{size}/events.jsonl"): by.setdefault(r["label"], []).append(r)
    print(f"\n### Bytes of an event, {size} (medians)\n")
    print("| Workload | n | Now | zstd | of which pages | logical frame | Neutral | zstd | edits | Now ÷ neutral | both zstd |\n|---|" + "---:|" * 10)
    for w in WL:
        rs = by.get(w)
        if not rs: continue
        a, az, k, kz = (med(rs, c) for c in ("event", "event_zstd", "kv_event", "kv_event_zstd"))
        print(f"| {w} | {len(rs)} | {n(a)} | {n(az)} | {n(med(rs,'physical'))} | {n(med(rs,'logical'))} | {n(k)} | {n(kz)} | {n(med(rs,'edits'))} | {a/k:.0f}× | {az/kz:.0f}× |")
    runs = []
    for p in sorted(glob.glob(f"{root}/results/record-{size}-*.jsonl")):
        d = {}
        for r in lines(p): d.setdefault(r["label"], []).append(r)
        runs.append(d)
    if runs:
        print(f"\n### Time to make an event, {size}, ms (median of {len(runs)} runs' medians, and their range)\n")
        print("| Workload | Turso now | of which SQL | neutral edits from its frame | same transaction over redb |\n|---|---:|---:|---:|---:|")
        for w in WL:
            rs = [d[w] for d in runs if w in d]
            if not rs: continue
            sql = [st.median([r["phases_us"].get("sql", 0) for r in x]) for x in rs]
            print(f"| {w} | {spread([med(x,'turso_us') for x in rs],1e3)} | {spread(sql,1e3)} | {spread([med(x,'derive_us') for x in rs],1e3)} | {spread([med(x,'native_us') for x in rs],1e3)} |")
    eng = ["turso", "turso-logical", "turso-sql", "redb-single", "redb-tables", "redb-cow", "own"]
    got = {}
    for e in eng:
        for p in sorted(glob.glob(f"{root}/results/replay-{size}-{e}-[0-9].jsonl")):
            for r in lines(p): got.setdefault((e, r["label"]), []).append(r["p50_us"])
    eng = [e for e in eng if any(k[0] == e for k in got)]
    print(f"\n### Time to replay an event, {size}, ms (median of rounds' medians, and their range)\n")
    print("| Workload | " + " | ".join(eng) + " |\n|---|" + "---:|" * len(eng))
    for w in WL:
        if (eng[0], w) in got: print(f"| {w} | " + " | ".join(spread(got.get((e, w), []), 1e3) for e in eng) + " |")
    print(f"\n### Whole Timeline, {size}, seconds of replay (sum of all events)\n")
    for e in eng:
        t = [sum(r["mean_us"] * r["n"] for r in lines(p) if "/" not in r["label"]) / 1e6 for p in sorted(glob.glob(f"{root}/results/replay-{size}-{e}-[0-9].jsonl"))]
        print(f"- {e}: {spread(t)}")
    rs = [r for x in by.values() for r in x]
    print(f"- bytes, all {len(rs)} events: now {sum(r['event'] for r in rs):,}; zstd {sum(r['event_zstd'] for r in rs):,}; neutral {sum(r['kv_event'] for r in rs):,}; zstd {sum(r['kv_event_zstd'] for r in rs):,}")
