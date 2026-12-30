import json,sys,os,collections,statistics as st
b=sys.argv[1]; R=[r for r in (1,2,3) if os.path.exists(f"{b}/results/digests-{r}.jsonl")]
def load(p): return [json.loads(l) for l in open(p) if l.strip()]
eng=["turso-sql","turso-sql-old","redb-single","redb-old","redb-packed"]
t={e:[{x["label"]:x for x in load(f"{b}/results/old-{e}-{r}.jsonl") if "label" in x} for r in R] for e in eng}
def sp(v): return f"{st.median(v):.2f} ({min(v):.2f}–{max(v):.2f})"
L=[l for l in t["turso-sql"][0] if not l.startswith("seed-")]
print("### Follower, ms per event: median of three rounds' medians (range)\n\n| Event | n | "+" | ".join(eng)+" |\n|---|--:|"+"--:|"*5)
for l in L: print(f"| {l} | {t['turso-sql'][0][l]['n']} | "+" | ".join(sp([r[l]["p50_us"]/1e3 for r in t[e]]) for e in eng)+" |")
print("| **all events, s** | | "+" | ".join(sp([sum(x["mean_us"]*x["n"] for k,x in r.items() if not k.startswith("seed-"))/1e6 for r in t[e]]) for e in eng)+" |")
print("\n### Leader, ms per event\n\nEvent = making it today. New = two new connections on the version before, statements prepared anew. Kept = the same with them open.\n\n| Event | n | rows read | making the event | old rows, new | old rows, kept | old rows, redb | packing |\n|---|--:|--:|--:|--:|--:|--:|--:|")
ld=[[x for x in load(f"{b}/data/leader-{r}/events.jsonl")] for r in R]
print("<!-- fields:",list(ld[0][0]),"-->")
total=next(k for k in ("turso_us",) if k in ld[0][5]) if True else None
sz={}
for x in load(f"{b}/results/zset-sizes-medium.jsonl"): sz.setdefault(x["label"],[]).append(x["edits"])
keys=[total,"old_us","old_kept_us","old_redb_us","pack_us"]
for l in L:
    print(f"| {l} | {len([x for x in ld[0] if x['label']==l])} | {int(st.median(sz[l]))} | "+" | ".join("-" if k is None else sp([st.median(x[k] for x in d if x["label"]==l)/1e3 for d in ld]) for k in keys)+" |")
print("| **all events, s** | | | "+" | ".join("-" if k is None else sp([sum(x[k] for x in d if not x["label"].startswith("seed-"))/1e6 for d in ld]) for k in keys)+" |")
print("\n### Digests\n\n| Event | rows hashed | SHA-384 sum, µs | LtHash, µs |\n|---|--:|--:|--:|")
dg=[load(f"{b}/results/digests-{r}.jsonl") for r in R]
rows={}
for x in load(f"{b}/results/zset-sizes-medium.jsonl"): rows.setdefault(x["label"],[]).append(sum(v[3]+2*v[4]+v[5] for v in x["tables"].values()))
g=lambda d,e,l:next(x["p50_us"] for x in d if x.get("label")==l and x["engine"]==e)
for l in L: print(f"| {l} | {int(st.median(rows[l]))} | "+" | ".join(sp([g(d,e,l) for d in dg]) for e in("sha384-sum","lthash"))+" |")
for e in("sha384-sum","lthash"):
    a=[x for d in dg for x in d if x["engine"]==e and "from_scratch_ms" in x]
    print(f"\n{e}: {sp([x['us_per_row'] for x in a])} µs a row; all rows from the start {sp([x['from_scratch_ms'] for x in a])} ms")
