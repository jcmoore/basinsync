"""Sizes of each event's changes in established encodings, against the spike's own packed layout.
Each change has its key once, and only the fields that change: new ones, old ones, or both."""
import json,struct,statistics,zlib
try:
    from compression import zstd; comp=lambda b:len(zstd.compress(b,3)); cname='zstd-3'
except ImportError: comp=lambda b:len(zlib.compress(b,6)); cname='deflate-6'
tables={int(k):v for k,v in json.load(open('vortex/data/tables.json')).items()}
b=memoryview(open('vortex/data/events.bin','rb').read()); at=0
def u32():
    global at; at+=4; return struct.unpack_from('<I',b,at-4)[0]
def val():
    global at; t=b[at]; at+=1; n=u32(); d=bytes(b[at:at+n]); at+=n
    return None if t==0 else struct.unpack('<q',d)[0] if t==1 else d.decode() if t==2 else d
def head(m,n):
    if n<24: return bytes([m<<5|n])
    for i,s in enumerate((1,2,4,8)):
        if n<1<<8*s: return bytes([m<<5|24+i])+n.to_bytes(s,'big')
def cbor(v):
    if v is None: return b'\xf6'
    if isinstance(v,int): return head(0,v) if v>=0 else head(1,-1-v)
    if isinstance(v,str): d=v.encode(); return head(3,len(d))+d
    if isinstance(v,bytes): return head(2,len(v))+v
    if isinstance(v,list): return head(4,len(v))+b''.join(map(cbor,v))
    return head(5,len(v))+b''.join(cbor(k)+cbor(x) for k,x in sorted(v.items()))
def vi(n):
    o=bytearray()
    while n>127: o.append(n&127|128); n>>=7
    o.append(n); return bytes(o)
def ld(f,d): return vi(f<<3|2)+vi(len(d))+d
def pval(f,v):
    if v is None: return b''
    if isinstance(v,int): return vi(f<<3)+vi(v&(1<<64)-1)
    return ld(f,v.encode() if isinstance(v,str) else v)
def pmsg(r): return b''.join(pval(f+1,v) for f,v in sorted(r.items()))
sizes={k:[] for k in ('own','cbor','protobuf','json')}; zs={k:[] for k in ('cbor','protobuf','json')}
def js(v): return v.hex() if isinstance(v,bytes) else {str(k):js(x) for k,x in v.items()} if isinstance(v,dict) else [js(x) for x in v] if isinstance(v,list) else v
while at<len(b):
    n=u32(); own=u32(); by={}
    for _ in range(n):
        t,w,k=b[at],b[at+1],b[at+2]; at+=3
        rows=[[val() for _ in range(w)] for _ in range((k&1)+(k>>1))]
        old=rows[0] if k&1 else [None]*w; new=rows[-1] if k&2 else [None]*w
        pk=[i if isinstance(i,int) else tables[t]['cols'].index(i) for i in tables[t]['pk']]
        ch=[i for i in range(w) if i not in pk and old[i]!=new[i]]
        by.setdefault(t,[]).append(({i:(new if k&2 else old)[i] for i in pk},{i:old[i] for i in ch if old[i] is not None} if k&1 else None,{i:new[i] for i in ch if new[i] is not None} if k&2 else None))
    c=cbor({t:[[list(p.values()),o,x] for p,o,x in rs] for t,rs in by.items()})
    p=b''.join(ld(t,b''.join(ld(1,ld(1,pmsg(p))+(b'' if o is None else ld(2,pmsg(o)))+(b'' if x is None else ld(3,pmsg(x)))) for p,o,x in rs)) for t,rs in by.items())
    j=json.dumps(js({t:[[list(p.values()),o,x] for p,o,x in rs] for t,rs in by.items()}),separators=(',',':')).encode()
    sizes['own'].append(own)
    for k,d in (('cbor',c),('protobuf',p),('json',j)): sizes[k].append(len(d)); zs[k].append(comp(d))
N=len(sizes['own']); print(N,'events',cname)
for k,v in sizes.items():
    q=sorted(v); z=sorted(zs.get(k,[0])); print(f"{k:9} median {q[N//2]:7,} p90 {q[N*9//10]:7,} total {sum(v)/1e6:6.2f} MB | compressed median {z[len(z)//2]:6,} total {sum(z)/1e6:5.2f} MB")
