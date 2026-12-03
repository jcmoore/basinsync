"""Prepare full-passage Zonos3 narration from a shared, aligned speech cache.

Cache entries are KEY.wav, KEY.json and KEY.alignment.json. KEY hashes the
spoken text and narrator settings; metadata records the actual seed and request.
Low-confidence alignments require a documented KEY.review.json decision.
"""
import argparse
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import re
import textwrap


def cache_key(text, settings):
    return hashlib.sha256(json.dumps(dict(settings=settings, text=text), sort_keys=True).encode()).hexdigest()


def load_engine():
    path = Path(__file__).with_name('build_video.py')
    module = importlib.util.spec_from_file_location('explainer_engine', path)
    engine = importlib.util.module_from_spec(module)
    module.loader.exec_module(engine)
    return engine


def prepare(spec_path, work, cache, engine=None):
    import numpy as np
    import soundfile as sf
    from scipy.signal import resample_poly

    module_spec = importlib.util.spec_from_file_location('level_speech', Path(__file__).with_name('level_speech.py'))
    mastering = importlib.util.module_from_spec(module_spec)
    module_spec.loader.exec_module(mastering)
    import shutil
    ffmpeg = os.environ.get('EXPLAINER_FFMPEG') or shutil.which('ffmpeg')
    if not ffmpeg:
        raise ValueError('Set EXPLAINER_FFMPEG to FFmpeg for per-passage loudness leveling.')

    engine = engine or load_engine()
    spec_path, work, cache = map(Path, (spec_path, work, cache))
    spec = json.loads(spec_path.read_text())
    settings = spec['narrator']['settings']
    out = spec_path.parent
    work.mkdir(exist_ok=True, parents=True)
    (work / 'frames').mkdir(exist_ok=True)
    catalog = json.loads((out / spec['schema_catalog']).read_text())['schemas'] if spec.get('schema_catalog') else {}
    rate, cursor, cues, timeline, clips, levels = 48000, 0., [], [], [], []
    with sf.SoundFile(work / 'narration.wav', 'w', samplerate=rate, channels=1, subtype='PCM_16') as joined:
        for i, scene in enumerate(spec['scenes']):
            speech = engine.spoken(scene['narration'])
            key = cache_key(speech, settings)
            stem = cache / key
            record = json.loads(stem.with_suffix('.json').read_text())
            alignment = json.loads(stem.with_suffix('.alignment.json').read_text())
            assert record['text'] == speech and record['settings'] == settings
            words = alignment['words']
            weak = [w for w in words if not w['placed'] or w['presence'] < .5]
            review = None
            if weak:
                review = json.loads(stem.with_suffix('.review.json').read_text())
                assert review['decision'] == 'accept', (i, key, weak)
            original_words = scene['narration'].split()
            groups = [engine.spoken(w).split() for w in original_words]
            assert [t for group in groups for t in group] == [w['word'] for w in words], (i, 'spoken token mapping')
            positions, at = [], 0
            for group in groups:
                positions.append((words[at]['start'], words[at + len(group) - 1]['end']))
                at += len(group)
            chunks = [part for sentence in re.split(r'(?<=[.!?])\s+(?=[A-Z])', scene['narration'])
                      for part in textwrap.wrap(sentence, 108, break_long_words=False, break_on_hyphens=False)]
            ranges, at = [], 0
            for chunk in chunks:
                count = len(chunk.split())
                ranges.append((positions[at][0], positions[at + count - 1][1], chunk))
                at += count
            assert at == len(original_words)
            leveled, level_report = mastering.level_clip(ffmpeg, stem.with_suffix('.wav'),
                Path(os.environ.get('EXPLAINER_LEVELLED_CACHE', str(cache / 'levelled-v1'))), words)
            audio, sr = sf.read(leveled, dtype='float32')
            assert sr in (44100, 48000) and audio.ndim == 1
            audio = resample_poly(audio, 160, 147) if sr == 44100 else audio
            speech_duration = len(audio) / rate
            duration = math.ceil((.8 + speech_duration + .8) * 10) / 10
            boundaries = [max(0, ranges[0][0])]
            repairs = 0
            for left, right in zip(ranges, ranges[1:]):
                boundary = (left[1] + right[0]) / 2
                if boundary <= boundaries[-1]:
                    assert boundaries[-1] - boundary < .3, (i, 'alignment needs review')
                    boundary = boundaries[-1] + .005
                    repairs += 1
                boundaries.append(boundary)
            boundaries.append(min(speech_duration, ranges[-1][1] + .12))
            for j, (_, _, text) in enumerate(ranges):
                a, b = cursor + .8 + boundaries[j], cursor + .8 + boundaries[j + 1]
                assert a < b <= cursor + duration, (i, 'invalid caption bounds')
                cues.append([round(a, 3), round(b, 3), text])
            joined.write(np.zeros(round(.8 * rate), dtype=np.float32))
            joined.write(audio)
            joined.write(np.zeros(round(duration * rate) - round(.8 * rate) - len(audio), dtype=np.float32))
            resolved = [dict(c, text=catalog[c['schema_ref']]['text']) if c.get('schema_ref') else c for c in scene.get('code', [])]
            timeline.append(dict(scene, resolved_code=resolved, index=i, start=round(cursor, 3), duration=duration,
                                 speech_start=round(cursor + .8, 3), speech_duration=speech_duration))
            clips.append(dict(key=key, seed=record['seed'], seconds=speech_duration,
                              synthesis_text=record['request']['text'],
                              mastering_sha256=level_report['output_sha256'],
                              reviewed_alignment=review, caption_boundary_repairs=repairs))
            levels.append(dict(slide=i+1,key=key,raw_sha256=level_report['raw_sha256'],
                               mastered_sha256=level_report['output_sha256'],before=level_report['before'],after=level_report['after']))
            cursor += duration
    plan = dict(output_fps=spec.get('output_fps', 10), video_file=spec.get('video_file', 'explainer.mp4'),
                id=spec['id'], title=spec['title'], strapline=spec.get('strapline', 'EXPLAINED STEP BY STEP'),
                output=str(out.resolve()), voice=spec['voice'], speed=spec.get('words_per_minute', 150),
                narration_backend='zonos3', duration=round(cursor, 3), fps=10, scenes=timeline)
    (work / 'timeline.json').write_text(json.dumps(plan, indent=2) + '\n')
    (work / 'cue-timing.json').write_text(json.dumps(cues, indent=2) + '\n')
    (work / 'speech-clips.json').write_text(json.dumps(clips, indent=2) + '\n')
    (work / 'audio-levels.json').write_text(json.dumps(dict(profile=mastering.PROFILE,slides=levels),indent=2)+'\n')
    (work / 'capture.html').write_text(engine.capture_page(plan))
    (out / 'captions.srt').write_text('\n\n'.join(f'{i+1}\n{engine.clock(a)} --> {engine.clock(b)}\n' + '\n'.join(textwrap.wrap(t, 92)) for i, (a,b,t) in enumerate(cues)) + '\n')
    (out / 'captions.vtt').write_text('WEBVTT\n\n' + '\n\n'.join(f'{engine.clock(a,True)} --> {engine.clock(b,True)} line:2% position:50% align:center\n' + '\n'.join(textwrap.wrap(t,92)) for a,b,t in cues) + '\n')
    ass = ['[Script Info]', 'ScriptType: v4.00+', 'PlayResX: 1920', 'PlayResY: 1080', 'WrapStyle: 0', '', '[V4+ Styles]',
           'Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding',
           'Style: Default,Arial,30,&H00FFFFFF,&H00FFFFFF,&H60000000,&H60000000,0,0,0,0,100,100,0,0,3,7,0,8,135,135,20,1', '', '[Events]',
           'Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text']
    for a,b,text in cues:
        caption = '\\N'.join(textwrap.wrap(text,92))
        ass.append(f'Dialogue: 0,{engine.clock(a,True)[:-1]},{engine.clock(b,True)[:-1]},Default,,0,0,0,,{caption}')
    (work / 'captions.ass').write_text('\n'.join(ass) + '\n')
    (out / 'transcript.txt').write_text(spec['title'] + '\n' + spec['narration_type'] + '\n\n' + '\n\n'.join(s['chapter'] + '\n' + s['narration'] for s in timeline) + '\n')
    page_spec = dict(spec)
    for parent in spec_path.resolve().parents:
        if (parent / 'README.md').is_file():
            page_spec.setdefault('review_guide', os.path.relpath(parent / 'README.md', out))
            break
    minutes, seconds = divmod(round(cursor), 60)
    details = f'<p id="video-details">{minutes}:{seconds:02} · 1080p · synthetic Zonos3 narration · {len({s["chapter_id"] for s in timeline})} chapters</p>'
    watch = engine.watch_page(page_spec, details, timeline)
    video = spec.get('video_file', 'explainer.mp4')
    watch = watch.replace('src="explainer.mp4"', f'src="{video}"').replace('href="explainer.mp4"', f'href="{video}"')
    from html import escape
    watch = watch.replace('Narration uses a locally synthesized voice.', 'Narration uses ' + escape(spec['voice']) + ', generated locally.')
    (out / 'watch.html').write_text(watch)
    if spec.get('caption_alias'):
        import shutil
        for extension in ('srt', 'vtt'):
            shutil.copy2(out / f'captions.{extension}', out / f'{spec["caption_alias"]}.{extension}')
    print('ZONOS3 PREPARED', spec['id'], len(timeline), plan['duration'], flush=True)
    return plan


def normalization_filter(ffmpeg, work, target_i=-16, target_tp=-2):
    # A second dynamic whole-film pass can reintroduce gain drift and fades.
    # Prepared passages already meet the collection target and have peak headroom.
    work = Path(work)
    if (work / 'audio-levels.json').exists():
        levels = json.loads((work / 'audio-levels.json').read_text())
        (work / 'audio-normalization.json').write_text(json.dumps(dict(
            mode='Preserve per-passage mastering', profile=levels['profile'],
            filter='anull'), indent=2) + '\n')
        return 'anull'
    import subprocess
    result = subprocess.run([str(ffmpeg), '-hide_banner', '-i', str(Path(work) / 'narration.wav'), '-af',
                             f'loudnorm=I={target_i}:TP={target_tp}:LRA=11:print_format=json', '-f', 'null', '-'], capture_output=True, text=True)
    assert result.returncode == 0, result.stderr[-2000:]
    measured = json.loads(re.findall(r'\{\s*"input_i".*?\}', result.stderr, re.S)[-1])
    value = (f'loudnorm=I={target_i}:TP={target_tp}:LRA=11:measured_I=' + measured['input_i'] +
             ':measured_TP=' + measured['input_tp'] + ':measured_LRA=' + measured['input_lra'] +
             ':measured_thresh=' + measured['input_thresh'] + ':offset=' + measured['target_offset'] + ':linear=true')
    (Path(work) / 'audio-normalization.json').write_text(json.dumps(dict(input=measured, filter=value), indent=2) + '\n')
    return value


def check_encoded_audio(ffmpeg, work, video):
    """Check AAC; preserve passage gains and retry codec overshoot from the WAV."""
    import subprocess
    work, video = Path(work), Path(video)
    attempts, target_i, target_tp, bitrate = [], -16., -2., '128k'
    mastered = (work / 'audio-levels.json').exists()
    for attempt in range(6):
        measured = subprocess.run([str(ffmpeg), '-hide_banner', '-i', str(video), '-vn', '-af',
                                   'loudnorm=I=-16:TP=-1.5:LRA=11:print_format=json', '-f', 'null', '-'], capture_output=True, text=True)
        assert measured.returncode == 0, measured.stderr[-2000:]
        stats = json.loads(re.findall(r'\{\s*"input_i".*?\}', measured.stderr, re.S)[-1])
        entry = dict(attempt=attempt, encoded=stats, bitrate=bitrate, mastered_passages=mastered)
        if not mastered: entry.update(target_i=target_i, target_tp=target_tp)
        attempts.append(entry)
        (work / 'encoded-audio-checks.json').write_text(json.dumps(attempts, indent=2) + '\n')
        loudness, peak = float(stats['input_i']), float(stats['input_tp'])
        if -17 < loudness < -15 and peak <= -1:
            return stats
        assert attempt < 5, ('Encoded audio requires review', attempts)
        if mastered:
            assert -17 < loudness < -15, ('Mastered audio loudness requires review', attempts)
            if attempt < 2:
                # Codec overshoot can disappear at a higher bitrate without any
                # gain change. Try that before a limiter lowers quiet passages.
                bitrate, audio_filter = ['192k', '256k'][attempt], 'anull'
                mode = 'Preserve per-passage mastering; higher AAC bitrate controls codec overshoot'
            else:
                bitrate = '256k'
                ceiling = 10 ** ((-3. - (attempt - 2) * .5) / 20)
                audio_filter = f'aresample=192000,alimiter=limit={ceiling:.9f}:level=0:attack=5:release=50:latency=1,aresample=48000'
                mode = 'Preserve per-passage mastering with AAC peak guard'
            (work / 'audio-normalization.json').write_text(json.dumps(dict(
                mode=mode, filter=audio_filter, bitrate=bitrate), indent=2) + '\n')
        else:
            target_i = max(-18., min(-14., target_i + (-16. - loudness)))
            if peak > -1: target_tp -= max(.5, peak + 1.8)
            audio_filter = normalization_filter(ffmpeg, work, target_i, target_tp)
        temporary = work / 'audio-corrected.mp4'
        command = [str(ffmpeg), '-hide_banner', '-y', '-i', str(video), '-i', str(work / 'narration.wav'),
                   '-map', '0:v:0', '-map', '1:a:0', '-map_metadata', '0', '-map_chapters', '0', '-c:v', 'copy',
                   '-af', audio_filter, '-c:a', 'aac', '-b:a', bitrate, '-ar', '48000', '-metadata:s:a:0',
                   'language=eng', '-movflags', '+faststart', str(temporary)]
        result = subprocess.run(command, capture_output=True, text=True)
        assert result.returncode == 0, result.stderr[-2000:]
        temporary.replace(video)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--spec', type=Path, required=True)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--cache', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.spec, args.work, args.cache)
