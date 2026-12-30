import json,sys,collections,statistics as st
base=sys.argv[1]
for d in sys.argv[2:]:
    rows=[json.loads(l) for l in open(f"{base}/results/zset-sizes-{d}.jsonl")]
    rows=[r for r in rows if not r["label"].startswith("seed-")]
    by=collections.OrderedDict()
    for r in rows: by.setdefault(r["label"],[]).append(r)
    print(f"\n### {d}: {len(rows)} events\n")
    print("| Event | n | a raw / zstd | b raw / zstd | c raw / zstd | b/a zstd | c/a zstd | unchanged edits |\n|---|--:|--:|--:|--:|--:|--:|--:|")
    m=lambda rs,k:int(st.median(r[k] for r in rs))
    f=lambda n:f"{n:,}"
    for l,rs in by.items():
        v={k:m(rs,k) for k in("a","az","b","bz","c","cz")}
        print(f"| {l} | {len(rs)} | {f(v['a'])} / {f(v['az'])} | {f(v['b'])} / {f(v['bz'])} | {f(v['c'])} / {f(v['cz'])} | {v['bz']/v['az']:.2f} | {v['cz']/v['az']:.2f} | {sum(r['same'] for r in rs)} of {sum(r['edits'] for r in rs)} |")
    t={k:sum(r[k] for r in rows) for k in("a","az","b","bz","c","cz","same","edits")}
    print(f"| **all** | {len(rows)} | {f(t['a'])} / {f(t['az'])} | {f(t['b'])} / {f(t['bz'])} | {f(t['c'])} / {f(t['cz'])} | {t['bz']/t['az']:.2f} | {t['cz']/t['az']:.2f} | {t['same']} of {t['edits']} |")
    g=collections.defaultdict(lambda:[0]*6)
    for r in rows:
        for k,v in r["tables"].items():
            for i,x in enumerate(v): g[k][i]+=x
    db=sum(v[1]-v[0] for v in g.values()); dc=sum(v[2]-v[0] for v in g.values())
    print("\n| Table | a | b | c | growth b | share | growth c | share | ins/upd/del |\n|---|--:|--:|--:|--:|--:|--:|--:|--:|")
    for k,v in sorted(g.items(),key=lambda x:x[1][0]-x[1][1]):
        print(f"| {k} | {f(v[0])} | {f(v[1])} | {f(v[2])} | {f(v[1]-v[0])} | {100*(v[1]-v[0])/db:.0f}% | {f(v[2]-v[0])} | {100*(v[2]-v[0])/dc:.0f}% | {v[3]}/{v[4]}/{v[5]} |")
