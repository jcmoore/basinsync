#!/usr/bin/env python3
"""Verify pinned source hashes, complete executable coverage, and displayed text."""
import hashlib,json,re
from pathlib import Path
BASE=Path(__file__).resolve().parents[2]
def code_lines(text):
 result=[];block=False
 for n,line in enumerate(text.splitlines(),1):
  out='';i=0;quote=False
  while i<len(line):
   if block:
    j=line.find('*/',i)
    if j<0:break
    i=j+2;block=False;continue
   c=line[i]
   if quote:
    out+=c
    if c=='\\' and i+1<len(line):out+=line[i+1];i+=2;continue
    if c=='"':quote=False
    i+=1;continue
   if c=='"':quote=True;out+=c;i+=1;continue
   if line[i:i+2]=='/*':block=True;i+=2;continue
   if line[i:i+2]=='//':break
   out+=c;i+=1
  if out.strip():result.append((n,out.rstrip()))
 return result

def tokens(text):
 # Preserve spaces inside string literals when comparing wrapped code.
 return re.findall(r'"(?:\\.|[^"\\])*"|[^\s]',text)

def main():
 m=json.loads((BASE/'coverage.json').read_text());sources={r['id']:r for r in m['sources']};decks={v['id']:json.loads((BASE/v['id']/'video/narration.json').read_text()) for v in m['videos']};checked=0
 for row in sources.values():
  data=(BASE/row['snapshot']).read_bytes();assert hashlib.sha256(data).hexdigest()==row['sha256'],row['snapshot']
 for entry in m['coverage']:
  row=sources[entry['source']];text=(BASE/row['snapshot']).read_text();a,b=entry['lines']
  src='\n'.join(l for n,l in code_lines(text) if a<=n<=b) if entry['kind'] in ['Quint','Kani'] else '\n'.join(text.splitlines()[a-1:b])
  scenes=decks[entry['video']]['scenes'];shown='\n'.join(block['text'] for i in entry['slides'] for block in scenes[i-1]['code'])
  if entry['kind'] not in ['Quint','Kani']:
   # Blank lines in Markdown blocks are intentionally absent from the slide.
   src='\n'.join(l for l in src.splitlines() if l.strip())
  assert tokens(src)==tokens(shown),(row['branch'],row['path'],entry['unit'],'displayed text mismatch')
  assert all(scenes[i-1]['narration'].strip() for i in entry['slides']);checked+=1
 for row in sources.values():
  entries=[e for e in m['coverage'] if e['source']==row['id']];text=(BASE/row['snapshot']).read_text()
  if row['path'].endswith('.qnt') or 'kani::proof' in text:
   expected={n for n,l in code_lines(text)}
  elif row['path'].endswith('.cddl'):
   expected={n for n,l in enumerate(text.splitlines(),1) if l.strip()}
  elif row['path'].endswith('.md'):
   expected=set()
   for match in re.finditer(r'```cddl\n(.*?)```',text,re.S):
    start=text[:match.start(1)].count('\n')+1
    expected.update(start+i for i,l in enumerate(match.group(1).splitlines()) if l.strip())
  else:continue # validator supporting code is not itself a formal schema
  covered={n for e in entries for n in range(e['lines'][0],e['lines'][1]+1)}
  assert expected<=covered,(row['branch'],row['path'],'uncovered lines',sorted(expected-covered))
 result=dict(sources=len(sources),source_units=checked,videos=len(decks),slides=sum(len(v['scenes']) for v in decks.values()),all_displayed_source_matches=True,all_executable_spec_lines_covered=True)
 (BASE/'production/coverage-checks.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
if __name__=='__main__':main()
