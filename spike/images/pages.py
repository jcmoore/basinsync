import json,glob
r={}
for f in glob.glob('out/pages-*.jsonl'):
    for l in open(f):
        d=json.loads(l)
        if 'mean' not in d: continue
        r.setdefault((d['every'],d['what']),{})[d['way']]=(d['mean'],d['median'],d['backups'],d['whole'])
ways=['redb','redb-once','sqlite','turso-cow']
for (e,w),v in sorted(r.items()):
    s=lambda x: f"{x[0]:,}/{x[1]:,.0f}" if w.startswith('pages') else f"{x[0]/1e3:,.0f}/{x[1]/1e3:,.1f}K"
    print(e,w.ljust(24),*[ (s(v[k]) if k in v else '-').rjust(20) for k in ways])
print({k:x[k][3] for x in r.values() for k in x})
