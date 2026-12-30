import json,sys,os,statistics as st,collections
b=sys.argv[1]
def load(p):
    try: return [json.loads(l) for l in open(p) if l.strip()]
    except FileNotFoundError: return []
R=(1,2,3)
def sp(v): return "–" if not v else f"{st.median(v):.3g} ({min(v):.3g}–{max(v):.3g})"
E=["redb","redb-cow","turso-wal","turso-mvcc","turso-cow","sqlite"]
print("### ms: median of three rounds' medians (range)\n\n| | "+" | ".join(E)+" |\n|---|"+"--:|"*len(E))
for l in ["snapshot","first read of a snapshot","apply one","undo 1","undo 2","undo 3","undo 4","undo any","undo by the engine","refuse","refuse, having read old rows","make the inverse"]:
    print(f"| {l} | "+" | ".join(sp([x["p50_us"]/1e3 for r in R for x in load(f"{b}/results/undo-{e}-{r}.jsonl") if x.get("label")==l]) for e in E)+" |")
for l in ["apply","upkeep","snapshot","let one go"]:
    for k in("p50_us","mean_us"):
        print(f"| 1,044 events, 8 kept: {l}, {k[:4]} | "+" | ".join(sp([x[k]/1e3 for r in R for x in load(f"{b}/results/hold-{e}-{r}.jsonl") if x.get("label")==l]) for e in E)+" |")
E=["redb","turso-wal","turso-cow","sqlite"]
print("\n### Ranges, ms, median over ranges and rounds\n\n| events | engine | one by one | net change | times | ranges |\n|--:|---|--:|--:|--:|--:|")
for n in 10,100,1000:
    for e in E:
        one=[];net=[]
        for r in R:
            x=[y for y in load(f"{b}/results/net-{e}-{n}-{r}.jsonl") if "net_ms" in y]
            if x: one.append(sum(st.median(y["one_by_one_ms"]) for y in x)/len(x)); net.append(sum(st.median(y["net_ms"]) for y in x)/len(x)); c=len(x)
        if one: print(f"| {n} | {e} | {sp(one)} | {sp(net)} | {st.median(one)/st.median(net):.1f} | {c} |")
print("\n### Recovery, ms\n\n| from | engine | ms | bytes read | objects |\n|---|---|--:|--:|--:|")
for h in "rows","levels-10-4","levels-10-0","events","image":
    for e in(["redb","turso-wal","sqlite"] if h!="image" else [""]):
        x=[y for r in R for y in load(f"{b}/results/recover-{e+'-' if e else ''}{h}-{r}.jsonl")]
        if x: print(f"| {h} | {x[0]['engine']} | {sp([y['ms'] for y in x])} | {x[0]['bytes']+x[0].get('tail_raw',0):,} | {x[0]['objects']} |")
