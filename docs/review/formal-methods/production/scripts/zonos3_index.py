"""Index complete slide utterances, sharing exact speech across a video series."""
import argparse
import json
from pathlib import Path
from zonos3_prepare import cache_key, load_engine

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--spec',type=Path,nargs='+',required=True)
parser.add_argument('--output',type=Path,required=True)
parser.add_argument('--seed-record',type=Path,nargs='*',default=[],help='Reuse actual seeds from published narration-production.json records.')
args=parser.parse_args()
engine=load_engine()
jobs={}
seeds={}
pronunciations={}
for path in args.seed_record:
    record=json.loads(path.read_text())
    seeds.update({clip['key']:clip['seed'] for clip in record['speech_clips']})
    pronunciations.update({clip['key']:clip['synthesis_text'] for clip in record['speech_clips'] if clip.get('synthesis_text')})
for path in args.spec:
    spec=json.loads(path.read_text())
    settings=spec['narrator']['settings']
    for scene in spec['scenes']:
        text=engine.spoken(scene['narration'])
        key=cache_key(text,settings)
        job=dict(key=key,text=text,seed=seeds.get(key,int(key[:8],16)),settings=settings,first_video=spec['id'])
        if key in pronunciations:job['synthesis_text']=pronunciations[key]
        jobs.setdefault(key,job)
args.output.parent.mkdir(exist_ok=True,parents=True)
args.output.write_text(json.dumps(list(jobs.values()),indent=2,ensure_ascii=False)+'\n')
print('Indexed',len(jobs),'unique full-passage utterances')
