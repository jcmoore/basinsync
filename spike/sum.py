import json,sys,statistics as st
rows={}
for l in open(sys.argv[1]):
    r=json.loads(l); rows.setdefault(r['label'],[]).append(r)
med=lambda rs,k:st.median([r[k] for r in rs if r[k] is not None]) if any(r[k] is not None for r in rs) else float('nan')
print(f"{'label':24}{'n':>4}{'event':>9}{'ev.z':>8}{'kv ev':>8}{'kv.z':>8}{'phys':>9}{'logic':>8}{'edits':>8}{'ed.z':>7}{'rows':>6}{'idx':>7}{'turso us':>10}{'derive':>8}{'native':>8}")
for k,rs in rows.items():
    m=lambda c:med(rs,c)
    print(f"{k:24}{len(rs):4}{m('event'):9.0f}{m('event_zstd'):8.0f}{m('kv_event'):8.0f}{m('kv_event_zstd'):8.0f}{m('physical'):9.0f}{m('logical'):8.0f}{m('edits'):8.0f}{m('edits_zstd'):7.0f}{m('edit_rows'):6.0f}{m('index_bytes'):7.0f}{m('turso_us'):10.0f}{m('derive_us'):8.0f}{m('native_us'):8.0f}")
if len(sys.argv)>2:
    for k,rs in rows.items():
        ph={}
        for r in rs:
            for p,v in r['phases_us'].items(): ph.setdefault(p,[]).append(v)
        print(k,{p:round(st.median(v)) for p,v in ph.items()})
