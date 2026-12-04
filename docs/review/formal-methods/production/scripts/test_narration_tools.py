"""Regression checks for pronunciation boundaries and audible within-slide fades."""
import importlib.util,json,os,pathlib,subprocess,tempfile,unittest
import numpy as np
import soundfile as sf
from level_speech import level_clip,measures,acceptable
from check_slide_audio import check

HERE=pathlib.Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('engine',HERE/'build_video.py');engine=importlib.util.module_from_spec(spec);spec.loader.exec_module(engine)

class NarrationTools(unittest.TestCase):
    def test_pronunciations_keep_caption_token_mapping_and_word_boundaries(self):
        text="Basinsync’s EnvBufs carry DATA, APPLE and BERRY via GET. MAX_VP uses JSON0."
        self.assertEqual(engine.spoken(text).split(),[t for word in text.split() for t in engine.spoken(word).split()])
        self.assertIn('envy buffs',engine.spoken(text))
        self.assertIn('data, apple and berry via get.',engine.spoken(text))
        self.assertEqual(engine.spoken('DATABASE APPLEBY GETTING'), 'DATABASE APPLEBY GETTING')

    def test_mastering_fixes_a_fading_passage_without_moving_speech_or_filling_pauses(self):
        ffmpeg=os.environ['EXPLAINER_FFMPEG'];rate=48000;t=np.arange(12*rate)/rate
        carrier=.6*np.sin(2*np.pi*300*t)+.3*np.sin(2*np.pi*600*t)+.1*np.sin(2*np.pi*2000*t)
        audio=carrier*.24*np.exp(np.log(.25)*t/12)
        audio[:rate//2]=0;audio[-rate//2:]=0
        words=[dict(start=.5,end=11.5,placed=True)]
        self.assertGreater(measures(audio,rate,words)['tail_drop_lu'],3.)
        with tempfile.TemporaryDirectory() as folder:
            p=pathlib.Path(folder);sf.write(p/'raw.wav',audio,rate,subtype='PCM_16')
            result,report=level_clip(ffmpeg,p/'raw.wav',p/'mastered',words)
            output,sr=sf.read(result)
            self.assertTrue(acceptable(report['after']))
            self.assertLess(abs(len(output)/sr-len(audio)/rate),.001)
            self.assertLess(np.max(np.abs(output[:rate//4])),1e-5)
            self.assertLess(np.max(np.abs(output[-rate//4:])),1e-5)
            self.assertLess(np.max(np.abs(output)),.8)
            # The delivery gate must survive AAC decoding and serialize real
            # numeric comparisons, not only inspect the uncompressed waveform.
            (p/'audio-levels.json').write_text(json.dumps(dict(profile=report['profile'])))
            chain=engine.zonos_provider().normalization_filter(ffmpeg,p)
            movie=p/'explainer.mp4'
            q=subprocess.run([ffmpeg,'-hide_banner','-loglevel','error','-y','-f','lavfi','-i','color=black:s=16x16:r=1:d=12','-i',str(result),'-c:v','libx264','-threads','1','-af',chain,'-c:a','aac','-b:a','128k','-shortest',str(movie)],capture_output=True,text=True)
            self.assertEqual(q.returncode,0,q.stderr)
            engine.zonos_provider().check_encoded_audio(ffmpeg,p,movie)
            (p/'test.alignment.json').write_text(json.dumps(dict(words=words)))
            (p/'speech-clips.json').write_text(json.dumps([dict(key='test')]))
            (p/'timeline.json').write_text(json.dumps(dict(id='test',output=str(p),scenes=[dict(index=0,title='Fading speech',speech_start=0,speech_duration=12)])))
            check(p/'timeline.json',p,ffmpeg,p/'encoded.json')
            self.assertIs(json.loads((p/'encoded.json').read_text())['slides'][0]['passed'],True)

if __name__=='__main__':unittest.main()
