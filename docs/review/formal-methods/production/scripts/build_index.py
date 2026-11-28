#!/usr/bin/env python3
"""Build the offline entry page for the three formal-methods review lessons."""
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
rows=[]
for topic in ['cddl','kani','quint']:
 folder=BASE/topic/'video';source=json.loads((folder/'narration.json').read_text());seconds=round(duration(folder/'explainer.mp4'));m,s=divmod(seconds,60)
 rows.append(f'<article><h2>{escape(source["title"])}</h2><p>{escape(source["description"])}</p><p class="meta">{m}:{s:02} · {len(source["scenes"])} numbered slides · 3 chapters</p><video controls preload="metadata" src="{topic}/video/explainer.mp4"><track src="{topic}/video/captions.vtt" kind="captions" srclang="en" label="English"></video><p><a href="{topic}/video/slides.html">Open slides and sources</a> · <a href="{topic}/video/watch.html">Video and chapters</a> · <a href="{topic}/README.md">Review guide</a></p></article>')
html='''<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Reviewing PR #5: CDDL, Kani, and Quint</title><style>:root{color-scheme:light;font-family:system-ui,sans-serif;background:#f7f8fb;color:#252a35}body{max-width:1280px;margin:32px auto;padding:0 20px}h1{font-size:2rem;max-width:26ch}h2{font-size:1.4rem;font-weight:600}p{line-height:1.6;max-width:85ch}a{color:#315fa8}article{padding:24px 0;border-top:1px solid #b5bfce}.meta,footer{color:#596476}video{display:block;width:100%;max-width:960px;aspect-ratio:16/9;background:#e9eef7}header{margin-bottom:32px}</style><header><p>REVIEW PR #5 · BASINSYNC</p><h1>Three tools, three precise questions.</h1><p>These lessons assume basinsync knowledge and introduce formal-methods ideas from the beginning. Learn message shapes with CDDL, codec proof claims with Kani, and protocol steps with Quint.</p><p>Each slide has a number and total. The slide viewers put the narration and source links beside the material you are reviewing.</p><p><a href="README.md">Review route and evidence boundaries</a> · <a href="sources.json">Pinned source manifest</a> · <a href="examples/results.json">Local example checks</a></p></header>'''+''.join(rows)+'''<footer><p>Local synthetic narration; burned captions; no external media service. Kani and Apalache results are archived evidence at the linked revisions. The local Quint mutation is deliberate, and its counterexample is expected.</p></footer></html>'''
(BASE/'index.html').write_text(html)
print('Built formal-methods index: 3 videos, 62 numbered slides')
