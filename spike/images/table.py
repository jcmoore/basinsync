import json,sys
from statistics import median as m
rows={}
for l in open(sys.argv[1]):
    r=json.loads(l); rows.setdefault((r['link_ms'],r['way'],r['piece']),[]).append(r)
f=lambda x:f"{x:,.0f}" if x>=10 else f"{x:.1f}"
print('link | way | first read | 100 reads | +100 events | all local | MB | requests | later read us')
for (link,way,p),rs in rows.items():
    g=lambda k:f(m([r[k] for r in rs]))+f" ({f(min(r[k] for r in rs))}-{f(max(r[k] for r in rs))})"
    print(link,way,p//1024,g('first_ms'),'|',g('read_ms'),'|',g('caught_up_ms'),'|',g('full_ms'),'|',f"{rs[0]['asked'][1]/1e6:.1f}",rs[0]['asked'][0],f"first {rs[0]['first_asked'][1]/1e3:.0f}KB/{rs[0]['first_asked'][0]}",f(m([r['later_reads_us'] for r in rs])))
