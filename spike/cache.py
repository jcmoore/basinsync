"""The figures with small caches, from results/cache.jsonl, as Markdown."""
import json, statistics as st, sys
from collections import defaultdict
runs = defaultdict(lambda: defaultdict(list)); at = None
for line in open(sys.argv[1]):
    r = json.loads(line)
    if "run" in r:
        at = (r["run"], r["command"].split()[0], r["command"].split()[1]); continue
    got = runs[at]
    if "label" in r: got[r["label"] + " p50 us"].append(r["p50_us"]); got[r["label"] + " mean us"].append(r["mean_us"])
    elif "reads" in r:
        got[r["reads"] + " MB from disk"].append(r["from_disk"] / 1e6); got["memory after reads MB"].append(r["memory"] / 1e6)
    elif "events" in r:
        for k in ("one_by_one_ms", "net_ms", "undo_1000_ms"): got[f"1000 {r['events']} {k}"].append(r[k])
        got[f"1000 {r['events']} MB from disk"].append(r["from_disk"] / 1e6); got["memory after events MB"].append(r["memory"] / 1e6)
    elif "load_s" in r: got["database MB"].append(r["bytes"] / 1e6)
    else:
        for k, v in r.items():
            if isinstance(v, (int, float)): got[k].append(v)
f = lambda v: f"{v:.3g}" if v < 1000 else f"{v:,.0f}"
for part, command in sorted({k[:2] for k in runs}):
    kinds = [k[2] for k in runs if k[:2] == (part, command)]
    names = list(dict.fromkeys(n for k in kinds for n in runs[(part, command, k)]))
    print(f"\n## {part}, {command}\n\n| | " + " | ".join(kinds) + " |\n|" + "---|" * (len(kinds) + 1))
    for n in names:
        cells = []
        for k in kinds:
            v = runs[(part, command, k)].get(n)
            cells.append("" if not v else f(st.median(v)) + (f" ({f(min(v))}–{f(max(v))})" if len(v) > 1 else ""))
        print(f"| {n} | " + " | ".join(cells) + " |")
