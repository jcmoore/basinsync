"""Check loudness and trailing-volume drift in every slide of the decoded AAC."""
import argparse,json,pathlib,subprocess
import soundfile as sf
from level_speech import measures,PROFILE

def check(plan_path,cache,ffmpeg,output):
    plan_path,cache,output=map(pathlib.Path,(plan_path,cache,output))
    plan=json.loads(plan_path.read_text());work=plan_path.parent
    video=pathlib.Path(plan['output'])/plan.get('video_file','explainer.mp4')
    clips=json.loads((work/'speech-clips.json').read_text());decoded=work/'decoded-loudness.wav'
    assert len(clips)==len(plan['scenes']), 'Every slide needs a speech record'
    q=subprocess.run([str(ffmpeg),'-hide_banner','-loglevel','error','-y','-i',str(video),'-vn','-ar','48000','-ac','1','-c:a','pcm_f32le',str(decoded)],capture_output=True,text=True)
    assert q.returncode==0,q.stderr[-2000:]
    results=[];failures=[]
    with sf.SoundFile(decoded) as source:
        for scene,clip in zip(plan['scenes'],clips):
            rate=source.samplerate;source.seek(round(scene['speech_start']*rate));audio=source.read(round(scene['speech_duration']*rate),dtype='float64')
            assert len(audio)==round(scene['speech_duration']*rate), ('Truncated speech',scene['index'])
            alignment=json.loads((cache/(clip['key']+'.alignment.json')).read_text())
            stats=measures(audio,rate,alignment['words'])
            passed=bool(abs(stats['integrated_lufs']-PROFILE['target_lufs'])<=.8
                    and stats['local_spread_lu']<=3.5 and stats['tail_drop_lu']<=2.3)
            results.append(dict(slide=scene['index']+1,title=scene['title'],passed=passed,**stats))
            if not passed:failures.append(results[-1])
    decoded.unlink()
    report=dict(measured_from='Decoded final AAC; speech intervals exclude slide pauses',
                profile=PROFILE,tolerances=dict(slide_target_lufs=-16,slide_lu=.8,local_spread_lu=3.5,tail_drop_lu=2.3),
                slides=results,failures=failures)
    output.write_text(json.dumps(report,indent=2)+'\n')
    assert not failures,[(f['slide'],f['integrated_lufs'],f['local_spread_lu'],f['tail_drop_lu']) for f in failures]
    print('ENCODED SLIDE AUDIO VERIFIED',plan['id'],len(results),'slides',flush=True)
    return report

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--plan',type=pathlib.Path,required=True);p.add_argument('--cache',type=pathlib.Path,required=True);p.add_argument('--ffmpeg',required=True);p.add_argument('--output',type=pathlib.Path,required=True);a=p.parse_args();check(a.plan,a.cache,a.ffmpeg,a.output)
