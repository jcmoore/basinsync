import json,sys,glob,os,re
for f in sorted(glob.glob(sys.argv[1]+"/hold-*-[08].jsonl")+glob.glob(sys.argv[1]+"/hold-*-[08]-[1-9].jsonl")):
    m=re.match(r"hold-(.*?)-(free|held)-(\d)",os.path.basename(f))
    if not m or m[1]=="try": continue
    rows=[]; other=[]
    for l in open(f):
        try: d=json.loads(l)
        except Exception: other.append(l.strip()); continue
        rows.append(d)
    print("==",os.path.basename(f)[5:-6])
    for d in rows:
        if "after" in d and d["after"] in(0,200,600,1000,1044,1045): print("  ",d["after"],"files MB",{k:round(v/1e6,1) for k,v in d["files"].items()},"mem MB",round(d["memory"]/1e6,1),"versions",d["versions"],"ms",round(d["ms_for_these"]),d["note"])
        if "label" in d: print("  ",d["label"],round(d["p50_us"]/1e3,3),"mean",round(d["mean_us"]/1e3,3),"p90",round(d["p90_us"]/1e3,3))
        if "upkeep" in d: print("  ",d["upkeep"],"syncs",d["syncs"],d["sound"])
    for o in other[:4]: print("  !",o[:300])
