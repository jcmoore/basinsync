#!/usr/bin/env python3
"""Build self-contained, keyboard-controlled review decks from narration sources."""
import importlib.util,json
from html import escape
from pathlib import Path
BASE=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('engine',BASE/'production/scripts/build_video.py');engine=importlib.util.module_from_spec(spec);spec.loader.exec_module(engine)
for topic in sorted(p.parent.parent.name for p in BASE.glob('*/video/narration.json')):
 folder=BASE/topic/'video';source=json.loads((folder/'narration.json').read_text());plan=dict(source);plan['scenes']=[dict(s,index=i) for i,s in enumerate(source['scenes'])]
 canvas=engine.capture_page(plan)
 data=json.dumps(source,ensure_ascii=False).replace('</','<\\/')
 html='<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>'+escape(source['title'])+'</title><style>body{margin:0;background:#f7f8fb;color:#252a35;font:17px/1.5 system-ui,sans-serif}main{max-width:1280px;margin:auto;padding:20px}h1{font-size:1.5rem}.stage{position:relative;width:100%;overflow:hidden}iframe{border:0;width:1920px;height:1080px;transform-origin:top left;display:block}nav{display:flex;gap:14px;align-items:center;flex-wrap:wrap;margin:18px 0}button,select{font:inherit;padding:8px 12px}nav label{flex:1 1 220px;min-width:0;display:flex;gap:8px;align-items:center}select{flex:1;min-width:0;max-width:100%}a{color:#315fa8;overflow-wrap:anywhere}#spoken{max-width:80ch}#references li{margin-bottom:8px}.muted{color:#596476}</style><main><h1>'+escape(source['title'])+'</h1><p class="muted">Numbered slides · arrow keys to navigate · sources and spoken explanation below each slide.</p><div class="stage"><iframe title="Current numbered slide" srcdoc="'+escape(canvas,quote=True)+'"></iframe></div><nav><button id="prev">Previous</button><button id="next">Next</button><label>Slide <select id="jump"></select></label><span id="count" aria-live="polite"></span></nav><p id="spoken"></p><ul id="references"></ul><p><a id="play-scene" href="watch.html">Play this slide</a> · <a href="../README.md">Review guide</a> · <a href="narration.json">Editable source</a></p></main><script id="deck-source" type="application/json">'+data+'</script><script>'+r"""
(() => {
const source=JSON.parse(document.getElementById('deck-source').textContent),frame=document.querySelector('iframe'),stage=document.querySelector('.stage'),jump=document.getElementById('jump');let current=0;
source.scenes.forEach((s,i)=>{const option=document.createElement('option');option.value=i;option.textContent=`${i+1} · ${s.title}`;jump.append(option)});
function resize(){const scale=stage.clientWidth/1920;frame.style.transform=`scale(${scale})`;stage.style.height=`${1080*scale}px`}
async function show(index){current=Math.max(0,Math.min(source.scenes.length-1,index));const s=source.scenes[current];await frame.contentWindow.videoShow(current,true);frame.contentWindow.videoFrame(900);document.getElementById('count').textContent=`${current+1} / ${source.scenes.length}`;jump.value=current;history.replaceState(null,'',`#slide=${current+1}`);document.getElementById('play-scene').href=`watch.html#slide=${current+1}`;document.getElementById('spoken').textContent=s.narration;document.getElementById('prev').disabled=current===0;document.getElementById('next').disabled=current===source.scenes.length-1;const list=document.getElementById('references');list.replaceChildren();for(const item of s.links||[]){const li=document.createElement('li'),a=document.createElement('a');a.href=item.url;a.textContent=item.label;li.append(a);list.append(li)}}
frame.addEventListener('load',()=>{resize();show(Math.max(0,Number(location.hash.match(/slide=(\d+)/)?.[1]||1)-1))});addEventListener('resize',resize);document.getElementById('prev').onclick=()=>show(current-1);document.getElementById('next').onclick=()=>show(current+1);jump.onchange=()=>show(Number(jump.value));addEventListener('keydown',e=>{if(e.target.tagName==='SELECT')return;if(e.key==='ArrowRight'){e.preventDefault();show(current+1)}if(e.key==='ArrowLeft'){e.preventDefault();show(current-1)}});window.reviewShow=show;
})();
"""+'</script></html>'
 (folder/'slides.html').write_text(html)
 print('Built',topic,len(source['scenes']),'numbered slides')
