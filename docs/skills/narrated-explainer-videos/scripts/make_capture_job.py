#!/usr/bin/env python3
"""Create a bounded Playwright-CLI run-code job for prepared explainer scenes.

This generates code only; use the browser workflow permitted by the host before
choosing a recording backend. Screenshots are written inside the chosen work dir.
"""
import argparse,json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--work',type=Path,required=True)
p.add_argument('--begin',type=int,default=0)
p.add_argument('--end',type=int)
p.add_argument('--output',type=Path,required=True)
p.add_argument('--frames',type=Path,help='optional screenshot directory before copying into work/frames')
a=p.parse_args();work=a.work.resolve()
plan=json.loads((work/'timeline.json').read_text());end=a.end if a.end is not None else len(plan['scenes'])
assert 0<=a.begin<end<=len(plan['scenes'])
frames=a.frames.resolve() if a.frames else work/'frames';frames.mkdir(parents=True,exist_ok=True)
code='async page => {await page.setViewportSize({width:1920,height:1080});await page.emulateMedia({colorScheme:"light",reducedMotion:"no-preference"});await page.setContent('+json.dumps((work/'capture.html').read_text())+');const states=[];'
code+=f'for(let i={a.begin};i<{end};i++)'+'{states.push(await page.evaluate(n=>window.videoShow(n),i));for(let f=0;f<10;f++){await page.evaluate(t=>window.videoFrame(t),f*100);await page.screenshot({path:'+json.dumps(str(frames))+'+`/${String(i).padStart(2,"0")}-${String(f).padStart(2,"0")}.png`});}}return {states};}'
a.output.write_text(code)
print(a.output)
