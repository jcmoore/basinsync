#!/usr/bin/env python3
"""Build the offline formal-methods review library."""
import json,struct
from html import escape
from pathlib import Path
BASE=Path(__file__).resolve().parents[2]
def duration(path):
 with path.open('rb') as f:
  def boxes(end):
   while f.tell()<end:
    start=f.tell();size,kind=struct.unpack('>I4s',f.read(8))
    if size==1:size=struct.unpack('>Q',f.read(8))[0]
    elif size==0:size=end-start
    stop=start+size
    if kind==b'moov':
     result=boxes(stop)
     if result:return result
    elif kind==b'mvhd':
     b=f.read(40);offset=20 if b[0]==1 else 12;scale=struct.unpack_from('>I',b,offset)[0];ticks=struct.unpack_from('>Q' if b[0]==1 else '>I',b,offset+4)[0];return ticks/scale
    f.seek(stop)
  return boxes(path.stat().st_size)
manifest=json.loads((BASE/'coverage.json').read_text())
paths=sorted(BASE.glob('*/video/narration.json'),key=lambda p:(0 if p.parent.parent.name in ['cddl','kani','quint'] else 1,p.parent.parent.name))
rows=[]
for p in paths:
 topic=p.parent.parent.name;source=json.loads(p.read_text());video=p.parent/'explainer.mp4'
 # While recording, a missing final file is visibly labeled pending; final builds require all files.
 seconds=round(duration(video)) if video.exists() else 0
 if not seconds:label='Recording pending'
 else:m,s=divmod(seconds,60);label=f'{m}:{s:02}'
 chapters=len({s['chapter_id'] for s in source['scenes']})
 rows.append(dict(id=topic,kind=topic.split('-')[0],title=source['title'],description=source['description'],duration=seconds,scenes=len(source['scenes']),chapters=chapters,label=label))
data=json.dumps(rows,ensure_ascii=False).replace('</','<\\/')
html='''<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Basinsync formal-methods review library</title><style>:root{color-scheme:light;font-family:system-ui,sans-serif;background:#f7f8fb;color:#252a35}body{max-width:1280px;margin:32px auto;padding:0 20px}h1{font-size:2rem;max-width:30ch}h2{font-size:1.35rem;font-weight:600}p{line-height:1.6;max-width:85ch}a{color:#315fa8}article{padding:24px 0;border-top:1px solid #b5bfce}.meta,footer{color:#596476}video{display:block;width:100%;max-width:960px;aspect-ratio:16/9;background:#e9eef7}header{margin-bottom:24px}form{display:flex;gap:16px;flex-wrap:wrap}label{display:grid;gap:6px;flex:1 1 220px;min-width:0}input,select{font:inherit;padding:10px;min-width:0}details{margin-top:14px}summary{cursor:pointer}button{font:inherit}</style><header><p>BASINSYNC · REVIEW PR #5</p><h1>From the first concept to every actual specification.</h1><p>Start with the three introductions, then choose a source walkthrough. CDDL lessons group message contracts; Kani lessons group codec properties; each Quint model edition keeps its state, actions, and properties together.</p><p><a href="coverage.html">Find any definition and open its exact slide</a> · <a href="README.md">Review route</a> · <a href="sources.json">Pinned sources</a> · <a href="examples/results.json">Local example checks</a></p><p id="stats"></p><form onsubmit="return false"><label>Notation<select id="kind"><option value="">All</option><option value="cddl">CDDL</option><option value="kani">Kani</option><option value="quint">Quint</option></select></label><label>Find a lesson<input id="query" type="search" placeholder="e.g. Heap, r6, margins, requests"></label></form><p>Captions appear above the slide content. Every slide has its number and total. Use the linked source slides for selectable text, narration, and exact source links.</p></header><main id="lessons"></main><footer><p>Zonos3 Mini · Savannah narration, generated locally. Kani and Apalache results are archived evidence; these media do not claim a fresh proof run. Historical models retain their original assumptions and bounds.</p></footer><script id="library" type="application/json">'''+data+'''</script><script>(()=>{const rows=JSON.parse(document.getElementById('library').textContent),kind=document.getElementById('kind'),query=document.getElementById('query');function link(text,url){const a=document.createElement('a');a.textContent=text;a.href=url;return a}function render(){const q=query.value.toLowerCase(),selected=rows.filter(r=>(!kind.value||r.kind===kind.value)&&(!q||(r.title+' '+r.description+' '+r.id).toLowerCase().includes(q)));document.getElementById('stats').textContent=`${selected.length} of ${rows.length} videos · ${selected.reduce((n,r)=>n+r.scenes,0)} numbered slides`;const list=document.getElementById('lessons');list.replaceChildren();for(const r of selected){const article=document.createElement('article'),h=document.createElement('h2'),desc=document.createElement('p'),meta=document.createElement('p');h.textContent=r.title;desc.textContent=r.description;meta.className='meta';meta.textContent=`${r.label} · ${r.scenes} slides · ${r.chapters} chapters`;article.append(h,desc,meta);const p=document.createElement('p');p.append(link('Open numbered slides',`${r.id}/video/slides.html`),' · ',link('Video and chapters',`${r.id}/video/watch.html`),' · ',link('Review guide',`${r.id}/README.md`));article.append(p);const details=document.createElement('details'),summary=document.createElement('summary'),v=document.createElement('video');summary.textContent='Play video here';v.controls=true;v.preload='none';v.src=`${r.id}/video/explainer.mp4`;const track=document.createElement('track');track.kind='captions';track.srclang='en';track.label='English';track.src=`${r.id}/video/captions.vtt`;v.append(track);details.append(summary,v);details.addEventListener('toggle',()=>{if(!details.open)v.pause()});article.append(details);list.append(article)}}kind.addEventListener('input',render);query.addEventListener('input',render);render()})();</script></html>'''
(BASE/'index.html').write_text(html)
(BASE/'production/library.json').write_text(json.dumps(rows,indent=2,ensure_ascii=False)+'\n')
print('Built formal-methods index:',len(rows),'videos,',sum(r['scenes'] for r in rows),'numbered slides')
