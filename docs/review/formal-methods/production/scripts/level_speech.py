"""Level whole speech passages without altering timing, then check local loudness.

Requires NumPy, SoundFile, pyloudnorm (tested with 0.2.0), and FFmpeg with dynaudnorm.
Raw synthesis is immutable. A separately versioned cache holds mastered speech.
"""
import hashlib
import json
from importlib.metadata import version
from pathlib import Path
import subprocess
import numpy as np
import soundfile as sf
import pyloudnorm as pyln

PROFILE = dict(version=1, target_lufs=-16., ceiling_dbfs=-3.,
               slide_tolerance_lu=.5, local_spread_lu=3., max_tail_drop_lu=2.,
               window_seconds=3., meter=f'pyloudnorm {version("pyloudnorm")} / BS.1770-4')


def loudness(data, rate):
    if len(data) < rate * .4:
        data = np.pad(data, (0, int(rate * .4) - len(data)))
    return float(pyln.Meter(rate).integrated_loudness(data))


def measures(data, rate, words=None):
    """Measure speech, excluding pauses at slide boundaries and unvoiced windows."""
    intervals = [(float(w['start']), float(w['end'])) for w in (words or [])
                 if w.get('placed') and w['end'] > w['start']]
    begin = max(0., min((a for a,b in intervals), default=0.))
    end = min(len(data)/rate, max((b for a,b in intervals), default=len(data)/rate))
    width = min(PROFILE['window_seconds'], end-begin)
    starts = list(np.arange(begin, max(begin,end-width)+.001, .75))
    if not starts or end-width > starts[-1]+.05: starts.append(max(begin,end-width))
    windows = []
    for a in starts:
        b = min(end,a+width)
        coverage = sum(max(0.,min(b,y)-max(a,x)) for x,y in intervals) / max(.001,b-a)
        if intervals and coverage < .35: continue
        value = loudness(data[round(a*rate):round(b*rate)],rate)
        if np.isfinite(value): windows.append(dict(start=round(a,3),end=round(b,3),lufs=round(value,3)))
    assert windows, 'No measurable speech windows'
    values = np.array([w['lufs'] for w in windows]);median = float(np.median(values))
    integrated = loudness(data,rate)
    return dict(integrated_lufs=round(integrated,3), peak_dbfs=round(20*np.log10(max(1e-12,float(np.max(np.abs(data))))),3),
                local_median_lufs=round(median,3),local_spread_lu=round(float(np.percentile(values,90)-np.percentile(values,10)),3),
                tail_drop_lu=round(max(0.,median-values[-1]),3),windows=windows)


def acceptable(stats):
    return (abs(stats['integrated_lufs']-PROFILE['target_lufs']) <= PROFILE['slide_tolerance_lu']
            and stats['local_spread_lu'] <= PROFILE['local_spread_lu']
            and stats['tail_drop_lu'] <= PROFILE['max_tail_drop_lu'])


def level_clip(ffmpeg, source, cache, words):
    source, cache = Path(source), Path(cache);cache.mkdir(parents=True,exist_ok=True)
    raw_hash=hashlib.sha256(source.read_bytes()).hexdigest()
    stamp=hashlib.sha256(json.dumps(dict(raw=raw_hash,profile=PROFILE),sort_keys=True).encode()).hexdigest()
    output=cache/(stamp+'.wav');record=cache/(stamp+'.json')
    if record.exists() and output.exists():
        report=json.loads(record.read_text());assert report['raw_sha256']==raw_hash and report['profile']==PROFILE
        return output,report
    original,sr=sf.read(source,dtype='float64');assert original.ndim==1
    before=measures(original,sr,words);trials=[]
    def run(args):
        q=subprocess.run([str(ffmpeg),'-hide_banner','-loglevel','error','-y','-threads','1','-filter_threads','1',*map(str,args)],capture_output=True,text=True)
        assert q.returncode==0,q.stderr[-2000:]
    intermediate=cache/(stamp+'.working.wav');limited=cache/(stamp+'.limited.wav')
    for frame,gauss in [(250,11),(150,9),(100,7)]:
        # b=1 is essential: default boundary handling itself adds a fade-out.
        dynamics=f'dynaudnorm=f={frame}:g={gauss}:p=0.85:m=10:r=0.18:b=1:t=0.01'
        run(['-i',source,'-af',dynamics,'-ar','48000','-c:a','pcm_f32le',intermediate])
        audio,rate=sf.read(intermediate,dtype='float64')
        assert abs(len(audio)/rate-len(original)/sr)<.001,'Leveling altered timing'
        gain=PROFILE['target_lufs']-loudness(audio,rate)
        for _ in range(3):
            ceiling=10**(PROFILE['ceiling_dbfs']/20)
            chain=f'volume={gain:.6f}dB,aresample=192000,alimiter=limit={ceiling:.9f}:level=0:attack=5:release=50:latency=1,aresample=48000'
            run(['-i',intermediate,'-af',chain,'-ar','48000','-c:a','pcm_s16le',limited])
            result,rate=sf.read(limited,dtype='float64');after=measures(result,rate,words)
            trials.append(dict(dynamics=dynamics,gain_db=round(gain,6),after=after))
            if abs(after['integrated_lufs']-PROFILE['target_lufs'])<=PROFILE['slide_tolerance_lu']:break
            gain+=PROFILE['target_lufs']-after['integrated_lufs']
        if acceptable(after):
            assert abs(len(result)/rate-len(original)/sr)<.001
            limited.replace(output)
            report=dict(profile=PROFILE,raw_sha256=raw_hash,output_sha256=hashlib.sha256(output.read_bytes()).hexdigest(),
                        seconds=len(result)/rate,before=before,after=after,trials=trials)
            record.write_text(json.dumps(report,indent=2)+'\n');intermediate.unlink(missing_ok=True)
            return output,report
    failure=cache/(stamp+'.failure.json');failure.write_text(json.dumps(dict(before=before,trials=trials),indent=2)+'\n')
    raise ValueError(f'Speech loudness needs review: {source.name}; {failure}')
