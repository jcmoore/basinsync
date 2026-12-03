"""Run with the pinned FuseAlign environment; review low-confidence words before preparation."""
import argparse,dataclasses,json,time,traceback,subprocess,sys
from pathlib import Path
import numpy as np
import soundfile as sf
import torch
from fusealign_hub import load_aligner

parser=argparse.ArgumentParser(description="Align whole-passage speech for independently timed captions.")
parser.add_argument('--jobs',type=Path,required=True)
parser.add_argument('--cache',type=Path,required=True)
parser.add_argument('--checkpoint',type=Path,required=True)
parser.add_argument('--state',type=Path,required=True)
parser.add_argument('--synthesis-state',type=Path,required=True)
parser.add_argument('--device',default='mps')
parser.add_argument('--max-new-clips',type=int,default=32)
parser.add_argument('--worker',action='store_true',help=argparse.SUPPRESS)
args=parser.parse_args()
if not args.worker:
 while True:
  result=subprocess.run([sys.executable,__file__,*sys.argv[1:],'--worker'])
  if result.returncode==75:
   print('Restarting bounded alignment worker',flush=True)
   continue
  raise SystemExit(result.returncode)

H=args.state.parent;H.mkdir(parents=True,exist_ok=True);C=args.cache;jobs=json.loads(args.jobs.read_text());torch.set_num_threads(4)
def save(path,value):
 temp=path.with_suffix(path.suffix+'.tmp');temp.write_text(json.dumps(value,indent=2)+'\n');temp.replace(path)
aligner=None
done=[];flagged=[];failed=[];started=time.monotonic();new_count=0
for i,job in enumerate(jobs):
 k=job['key'];stem=C/k;out=stem.with_suffix('.alignment.json')
 while not (stem.with_suffix('.wav').exists() and stem.with_suffix('.json').exists()):
  state=json.loads(args.synthesis_state.read_text()) if args.synthesis_state.exists() else {}
  if k in state.get('failed',[]):break
  time.sleep(2)
 if not stem.with_suffix('.json').exists():failed.append(k);continue
 try:
  if out.exists():result=json.loads(out.read_text())
  else:
   if aligner is None:
    print('Loading selected FuseAlign checkpoint',flush=True)
    aligner=load_aligner(checkpoint=args.checkpoint,device=args.device,batch_size=1)
   data,sr=sf.read(stem.with_suffix('.wav'),dtype='float32');tick=time.monotonic()
   words=aligner.align(torch.from_numpy(np.asarray(data)),sr,job['text'],asr_words=[])
   new_count+=1
   result=dict(seconds=round(time.monotonic()-tick,2),device=args.device,words=[dataclasses.asdict(w) for w in words]);save(out,result)
  weak=[w for w in result['words'] if not w['placed'] or w['presence']<.5]
  if weak:flagged.append(k);print('ALIGNMENT FLAGGED',i+1,job['first_video'],[(w['word'],round(w['presence'],2)) for w in weak],flush=True)
  else:print('ALIGNED',i+1,'/',len(jobs),job['first_video'],flush=True)
  if torch.backends.mps.is_available():torch.mps.empty_cache()
  error_file=stem.with_suffix('.alignment-error.json')
  if error_file.exists():error_file.unlink()
  done.append(k)
 except Exception as error:failed.append(k);save(stem.with_suffix('.alignment-error.json'),dict(error=str(error),traceback=traceback.format_exc()));print('ALIGNMENT FAILED',k,str(error),flush=True)
 save(args.state,dict(total=len(jobs),complete=done,flagged=flagged,failed=failed,elapsed=round(time.monotonic()-started,1)))
 if new_count>=args.max_new_clips:
  print('ALIGNMENT WORKER CHECKPOINT',new_count,flush=True)
  raise SystemExit(75)
print('ALIGNMENT FINISHED',len(done),'complete',len(flagged),'flagged',len(failed),'failed',flush=True)

raise SystemExit(1 if failed else 0)
