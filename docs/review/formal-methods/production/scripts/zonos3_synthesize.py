"""Run with the pinned Zonos3 MLX environment; see references/zonos3.md."""
import argparse, json, os, time, traceback
from pathlib import Path
import gc
import mlx.core as mx
import numpy as np
import soundfile as sf
import torch
from zonos3.tokenizer.textnorm import TTSTextNormalizer
from zonos3.tts.plan import Speaker
from zonos3_mlx.engine import Engine
from zonos3_mlx.scheduler import Scheduler

parser=argparse.ArgumentParser(description="Synthesize full slide passages with Zonos3 Mini, using a shared cache.")
parser.add_argument('--jobs',type=Path,required=True)
parser.add_argument('--cache',type=Path,required=True)
parser.add_argument('--weights',type=Path,required=True)
parser.add_argument('--speaker',type=Path,required=True)
parser.add_argument('--state',type=Path,required=True)
args=parser.parse_args()
H=args.state.parent;H.mkdir(parents=True,exist_ok=True);C=args.cache;C.mkdir(parents=True,exist_ok=True);weights=args.weights
jobs=json.loads(args.jobs.read_text());torch.set_num_threads(2)
assert jobs and all(j['settings']==jobs[0]['settings'] for j in jobs), 'Use one voice/model profile per synthesis process.'
assert args.speaker.name==jobs[0]['settings']['voice']+'.embedding.npy', 'Speaker file must match the indexed voice.'
mx.set_cache_limit(2 * 1024**3)
mx.set_memory_limit(10 * 1024**3)
def save(path,value):
 temp=path.with_suffix(path.suffix+'.tmp');temp.write_text(json.dumps(value,indent=2)+'\n');temp.replace(path)
scheduler=None
if any(not ((C/j['key']).with_suffix('.json').exists() and (C/j['key']).with_suffix('.wav').exists()) for j in jobs):
 print('Loading indexed Zonos3 Mini configuration',flush=True)
 engine=Engine.load(weights/'backbone-ptq.gguf',zac=[str(weights/'zac.gguf')],normalizer=TTSTextNormalizer())
 speaker=Speaker('embedding',torch.from_numpy(np.load(args.speaker)))
 scheduler=Scheduler(engine,batch=1);scheduler.start(warmup=False)
done=[];failed=[];started=time.monotonic()
try:
 for i,job in enumerate(jobs):
  k=job['key'];stem=C/k
  if stem.with_suffix('.json').exists() and stem.with_suffix('.wav').exists():
   rec=json.loads(stem.with_suffix('.json').read_text());assert rec['settings']==job['settings'] and rec['text']==job['text'];assert rec['request']['text']==job.get('synthesis_text',job['text']), 'Archive the old take before changing pronunciation hints.';done.append(k)
  else:
   try:
    tick=time.monotonic();request=dict(text=job.get('synthesis_text',job['text']),language=job['settings'].get('language','en_us'),stream=False,speaker_mode='embedding',seed=job['seed'],decoder=job['settings']['decoder'],condition_values=job['settings']['condition_values'],max_tokens=1800)
    result=scheduler.synthesize(request,speaker=speaker);duration=len(result.pcm)/44100;peak=float(np.max(np.abs(result.pcm)))
    assert result.eos_frame is not None and 1<duration<110,(k,'missing or runaway end-of-speech',duration)
    assert np.isfinite(result.pcm).all() and .01<peak<1,(k,'invalid or clipped speech',peak)
    tmp=stem.with_suffix('.part.wav');sf.write(tmp,result.pcm,44100,subtype='PCM_16');tmp.replace(stem.with_suffix('.wav'))
    save(stem.with_suffix('.json'),dict(text=job['text'],request=request,settings=job['settings'],seed=result.seed,duration=duration,peak=peak,synthesis_seconds=round(time.monotonic()-tick,2),mlx_active_bytes=mx.get_active_memory(),mlx_cache_bytes=mx.get_cache_memory()))
    del result
    if i % 20 == 0:gc.collect()
    done.append(k);print('SYNTHESIZED',i+1,'/',len(jobs),job['first_video'],round(duration,1),'s',flush=True)
   except Exception as error:
    failed.append(k);save(stem.with_suffix('.error.json'),dict(error=str(error),traceback=traceback.format_exc()));print('SYNTHESIS FAILED',k,str(error),flush=True)
  save(args.state,dict(total=len(jobs),complete=done,failed=failed,elapsed=round(time.monotonic()-started,1)))
finally:
 if scheduler is not None:scheduler.stop()
print('SYNTHESIS FINISHED',len(done),'complete',len(failed),'failed',flush=True)
raise SystemExit(1 if failed else 0)
