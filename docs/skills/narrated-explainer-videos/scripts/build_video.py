#!/usr/bin/env python3
"""Build a narrated explainer from a self-contained narration.json.

prepare --spec PATH --work DIR: local speech-cache preparation or legacy macOS synthesis, measured captions,
transcript, local player, and deterministic capture.html. Capture frames as
DIR/frames/SS-FF.png (10 samples, 0..900ms, for each scene).
assemble --work DIR --ffmpeg PATH: H.264/AAC MP4 with captions and chapters.
Assets live beside this script or in the skill package's assets/ directory.
"""
import argparse
import array
import hashlib
import fcntl
import json
import math
import os
from pathlib import Path
from html import escape
import re
import subprocess
import shutil
import textwrap
import wave

HERE = Path(__file__).resolve().parent
TEMPLATES = HERE if (HERE / "scenes.html").exists() else HERE.parent / "assets"
FPS = 10
LEAD = 0.8
TAIL = 0.8
PAUSE = 0.18
RATE = 48000


def run(args):
    subprocess.run([str(x) for x in args], check=True)


def clock(seconds, vtt=False):
    ms = round(seconds * 1000)
    h, ms = divmod(ms, 3600000)
    m, ms = divmod(ms, 60000)
    s, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{s:02}{'.' if vtt else ','}{ms:03}"


def zonos_provider():
    import importlib.util
    module = importlib.util.spec_from_file_location("zonos3_provider", HERE / "zonos3_prepare.py")
    provider = importlib.util.module_from_spec(module)
    module.loader.exec_module(provider)
    return provider


def spoken(text):
    names = {
        "Basinsync": "Basin sync", "basinsync": "Basin sync",
        "SHA-384": "S H A three eighty four", "SHA": "S H A",
        "ETag": "E tag", "EnvBuf": "envy buff", "EnvBufs": "envy buffs",
        "JSON0": "jay son zero", "JSON": "jay son",
        "If-None-Match": "If None Match", "If-Match": "If Match",
        "Lexidecimal": "lexi decimal", "VFS": "V F S", "MVCC": "M V C C",
        "CRC32C": "C R C thirty two C", "CRC": "C R C", "SQL": "sequel",
        "UUID": "you you I D", "CDDL": "C D D L", "CBOR": "see bore",
        "HTTP": "H T T P", "API": "A P I", "URL": "U R L", "PR": "P R",
        "CPU": "C P U", "UTF": "U T F", "VP": "V P", "MS": "M S",
        "ASCII": "ascii", "DAG": "dag", "WAL": "wall",
    }
    # Capitalization is visual notation, not an instruction to spell a word.
    ordinary = "DATA APPLE BERRY MORE PUT GET LIST COPY POST HEAD DELETE PATCH OPTIONS SERVERS ACTORS FLOWS HEIGHT NODES POSITIONS CHILDREN CLIENTS BLOBS CONTENTS NONE MAX MILESTONES PIPELINE PIPE WRITERS SENTINEL TOMBSTONE TASKS KEYS".split()
    names.update({word: word.lower() for word in ordinary})
    components = {"MAX":"max", "REQ":"request", "REQS":"requests", "REV":"revision", "POS":"position", "VP":"V P", "VPS":"V P S", "MS":"M S", "M":"M", "EMPTY":"empty", "ETAG":"E tag", "VIEW":"view", "ZERO":"zero", "BATCH":"batch", "ORDER":"order", "FLOW":"flow", "INBOX":"inbox"}
    constants = "MAX_VP MAX_MARGIN MAX_REQ MAX_REV EMPTY_ETAG MAX_HEIGHT MAX_MS MAX_POS MAX_M MAX_MILESTONE MAX_REQS MAX_EPOCH BATCH_MAX MAX_INBOX ZERO_FLOWS REQ_ORDER REQS REQ_FLOW REQ_VP EMPTY_VIEW VPS".split()
    names.update({word: " ".join(components.get(part,part.lower()) for part in word.split("_")) for word in constants})
    pattern = r"(?<!\w)(?:" + "|".join(re.escape(k) for k in sorted(names,key=len,reverse=True)) + r")(?!\w)"
    return re.sub(pattern, lambda m: names[m.group()], text)


def prepare(spec_path, work, voice, speed):
    spec = json.loads(spec_path.read_text())
    if spec.get("narration_backend") == "zonos3":
        if voice and voice != spec["voice"]:
            raise ValueError("Change narrator.settings and regenerate the speech cache to select another Zonos3 voice.")
        if speed and speed != spec.get("words_per_minute"):
            raise ValueError("Set narrator.settings.condition_values to change Zonos3 pace; --speed is a legacy voice control.")
        cache = os.environ.get("EXPLAINER_SPEECH_CACHE")
        if not cache:
            raise ValueError("Zonos3 preparation requires EXPLAINER_SPEECH_CACHE with complete aligned passages; see the Zonos3 production reference.")
        return zonos_provider().prepare(spec_path, work, Path(cache))
    out = spec_path.parent
    assert spec["scenes"] and all(len(s["items"]) in (1,2,3) for s in spec["scenes"])
    work.mkdir(parents=True, exist_ok=True)
    clips = work / "audio"
    clips.mkdir(exist_ok=True)
    (work / "frames").mkdir(exist_ok=True)
    voice = voice or spec["voice"]
    speed = speed or spec["words_per_minute"]
    # Reuse spoken segments even when inserting or reordering scenes.
    cache = Path(os.environ.get("EXPLAINER_VOICE_CACHE", str(clips / "by-text"))).resolve()
    cache.mkdir(exist_ok=True)
    for old_stamp in clips.glob("*.sha256"):
        old_wav = old_stamp.with_suffix(".wav")
        fingerprint = old_stamp.read_text().strip()
        if old_wav.exists() and len(fingerprint) == 64:
            target = cache / (fingerprint + ".wav")
            if not target.exists(): shutil.copy2(old_wav, target)
    schema_catalog = json.loads((spec_path.parent / spec["schema_catalog"]).read_text())["schemas"] if spec.get("schema_catalog") else {}
    def resolve_code(scene):
        return [dict(block, text=schema_catalog[block["schema_ref"]]["text"]) if block.get("schema_ref") else block for block in scene.get("code", [])]
    timeline, cues, cursor = [], [], 0.0
    with wave.open(str(work / "narration.wav"), "wb") as combined:
        combined.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        for i, scene in enumerate(spec["scenes"]):
            # Render caption-sized speech units separately. Their measured audio
            # lengths give exact cue boundaries instead of estimated word timing.
            chunks = [chunk for sentence in re.split(r"(?<=[.!?])\s+(?=[A-Z])", scene["narration"])
                      for chunk in textwrap.wrap(sentence, 108, break_long_words=False, break_on_hyphens=False)]
            pieces, offset = [], 0.0
            for j, chunk in enumerate(chunks):
                speech = spoken(chunk)
                fingerprint = hashlib.sha256(f"{voice}\n{speed}\n{speech}".encode()).hexdigest()
                stem = cache / fingerprint
                wav = stem.with_suffix(".wav")
                stamp = stem.with_suffix(".sha256")
                with stem.with_suffix(".lock").open("a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    if not wav.exists():
                        stem.with_suffix(".txt").write_text(speech)
                        run(["say", "-v", voice, "-r", speed, "-f", stem.with_suffix(".txt"), "-o", stem.with_suffix(".aiff")])
                        run(["afconvert", "-f", "WAVE", "-d", f"LEI16@{RATE}", "-c", "1", stem.with_suffix(".aiff"), wav])
                        stamp.write_text(fingerprint)
                with wave.open(str(wav), "rb") as clip:
                    assert clip.getnchannels() == 1 and clip.getsampwidth() == 2 and clip.getframerate() == RATE
                    part = clip.readframes(clip.getnframes())
                    measured = clip.getnframes() / RATE
                cues.append((cursor + LEAD + offset, cursor + LEAD + offset + measured, chunk))
                pieces.append(part)
                offset += measured
                if j < len(chunks) - 1:
                    pieces.append(b"\0" * round(PAUSE * RATE) * 2)
                    offset += PAUSE
            pcm = b"".join(pieces)
            duration = len(pcm) / (RATE * 2)
            # At least one second of visual transition, then a short quiet margin.
            length = math.ceil((LEAD + duration + TAIL) * FPS) / FPS
            combined.writeframes(b"\0" * round(LEAD * RATE) * 2)
            combined.writeframes(pcm)
            silence = round(length * RATE) - round(LEAD * RATE) - len(pcm) // 2
            combined.writeframes(b"\0" * silence * 2)
            timeline.append(dict(scene, resolved_code=resolve_code(scene), index=i, start=round(cursor, 3), duration=length,
                                 speech_start=round(cursor + LEAD, 3), speech_duration=duration))
            cursor += length
            print(f"Voice {i + 1}/{len(spec['scenes'])}: {duration:.1f}s", flush=True)
    srt = "\n\n".join(f"{i+1}\n{clock(a)} --> {clock(b)}\n" + "\n".join(textwrap.wrap(text, 92)) for i, (a,b,text) in enumerate(cues)) + "\n"
    vtt = "WEBVTT\n\n" + "\n\n".join(f"{clock(a,True)} --> {clock(b,True)} line:2% position:50% align:center\n" + "\n".join(textwrap.wrap(text, 92)) for a,b,text in cues) + "\n"
    (out / "captions.srt").write_text(srt)
    (out / "captions.vtt").write_text(vtt)
    ass = ["[Script Info]", "ScriptType: v4.00+", "PlayResX: 1920", "PlayResY: 1080", "WrapStyle: 0", "", "[V4+ Styles]",
           "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
           "Style: Default,Arial,30,&H00FFFFFF,&H00FFFFFF,&H60000000,&H60000000,0,0,0,0,100,100,0,0,3,7,0,8,135,135,20,1",
           "", "[Events]", "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text"]
    for a, b, text in cues:
        caption = "\\N".join(textwrap.wrap(text, 92))
        ass += [f"Dialogue: 0,{clock(a,True)[:-1]},{clock(b,True)[:-1]},Default,,0,0,0,,{caption}"]
    (work / "captions.ass").write_text("\n".join(ass) + "\n")
    (out / "transcript.txt").write_text(spec["title"] + "\n" + spec["narration_type"] + "\n\n" + "\n\n".join(s["chapter"] + "\n" + s["narration"] for s in timeline) + "\n")
    plan = dict(output_fps=spec.get("output_fps", 10), video_file=spec.get("video_file", "explainer.mp4"), id=spec["id"], title=spec["title"], strapline=spec.get("strapline", "EXPLAINED STEP BY STEP"), output=str(out), voice=voice, speed=speed, duration=round(cursor,3), fps=FPS, scenes=timeline)
    (work / "timeline.json").write_text(json.dumps(plan, indent=2))
    (work / "cue-timing.json").write_text(json.dumps(cues, indent=2))
    (work / "capture.html").write_text(capture_page(plan))
    watch = out / "watch.html"
    minutes, seconds = divmod(round(cursor), 60)
    chapters_count = len({s["chapter_id"] for s in timeline})
    details = f'<p id="video-details">{minutes}:{seconds:02} · 1080p · synthetic narration · {chapters_count} chapters</p>'
    page_spec = dict(spec)
    for parent in spec_path.resolve().parents:
        guide = parent / "README.md"
        if guide.is_file():
            page_spec.setdefault("review_guide", os.path.relpath(guide, out))
            break
    watch.write_text(watch_page(page_spec, details, timeline).replace('src="explainer.mp4"', 'src="' + spec.get("video_file", "explainer.mp4") + '"').replace('href="explainer.mp4"', 'href="' + spec.get("video_file", "explainer.mp4") + '"'))
    if spec.get("caption_alias"):
        for extension in ("srt", "vtt"):
            shutil.copy2(out / ("captions." + extension), out / (spec["caption_alias"] + "." + extension))
    samples = array.array("h")
    with wave.open(str(work / "narration.wav"), "rb") as audio:
        samples.frombytes(audio.readframes(audio.getnframes()))
    peak = max(abs(s) for s in samples) / 32768
    assert 0.01 < peak < 1.0, f"silent or clipped speech: {peak}"
    print(json.dumps(dict(duration=plan["duration"], scenes=len(timeline), voice=voice, peak=round(peak,4))))


def watch_page(spec, details, timeline):
    schema_link = ' · <a href="' + escape(spec["schema_notes"], quote=True) + '">Schema sources (CDDL)</a>' if spec.get("schema_notes") else ""
    chapters = []
    for i,s in enumerate(timeline):
        if i and s["chapter_id"] == timeline[i-1]["chapter_id"]: continue
        m,sec=divmod(round(s["start"]),60)
        chapters.append(f'<li><button data-start="{s["start"]}">{m}:{sec:02} · {escape(s["chapter"])}</button></li>')
    slide_options = "".join(f'<option value="{scene["start"]}">{i+1} / {len(timeline)} · {escape(scene["title"])}</option>' for i,scene in enumerate(timeline))
    page = """<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>""" + escape(spec["title"]) + """</title><style>
:root{color-scheme:light dark;font-family:system-ui,sans-serif}body{max-width:1280px;margin:32px auto;padding:0 20px}h1{font-size:1.4rem;font-weight:500}video{display:block;width:100%;aspect-ratio:16/9;background:#17181c}p{line-height:1.5}a,button{color:inherit}button{font:inherit;background:transparent;border:0;text-align:left;text-decoration:underline;padding:8px 0}ol{padding-left:24px}select{display:block;box-sizing:border-box;width:100%;min-width:0;max-width:100%;padding:10px;font:inherit;overflow:hidden;text-overflow:ellipsis}label{display:block;min-width:0}
</style></head><body><h1>""" + escape(spec["title"]) + "</h1>" + details + "<p>" + escape(spec["description"]) + """</p>
<video controls preload="metadata"><source src="explainer.mp4" type="video/mp4"><track src="captions.vtt" kind="captions" srclang="en" label="English"><a href="explainer.mp4">Open the MP4</a></video>
<p>Captions appear at the top of the picture. Narration uses a locally synthesized voice.</p>
<label>Jump to slide <select id="jump-slide">""" + slide_options + """</select></label>
<p><a id="slide-source" href="slides.html#slide=1">Read this slide and its sources</a></p>
<nav aria-label="Video chapters"><ol>""" + "".join(chapters) + """</ol></nav>
<p><a href="transcript.txt">Transcript</a> · <a href="captions.srt">SRT captions</a> · <a href="narration.json">Editable scene source</a> · <a href="../README.md">Review guide</a>""" + schema_link + """</p>
<script>document.querySelector('nav').addEventListener('click',event=>{const b=event.target.closest('button[data-start]');if(!b)return;const v=document.querySelector('video');v.currentTime=Number(b.dataset.start);v.play().catch(()=>{});});const jump=document.getElementById('jump-slide'),video=document.querySelector('video');function jumpTo(i){jump.selectedIndex=Math.max(0,Math.min(jump.options.length-1,i));video.currentTime=Number(jump.value);document.getElementById('slide-source').href=`slides.html#slide=${jump.selectedIndex+1}`;}jump.onchange=()=>jumpTo(jump.selectedIndex);video.addEventListener('loadedmetadata',()=>{const i=Number(location.hash.match(/slide=(\\d+)/)?.[1]||1)-1;if(i>0)jumpTo(i)});video.addEventListener('timeupdate',()=>{let i=0;while(i+1<jump.options.length&&Number(jump.options[i+1].value)<=video.currentTime+0.001)i++;jump.selectedIndex=i;document.getElementById('slide-source').href=`slides.html#slide=${i+1}`;});</script>
</body></html>"""
    return page.replace('href="../README.md"', 'href="' + escape(spec.get("review_guide", "../README.md"), quote=True) + '"')


def capture_page(plan):
    source = (TEMPLATES / "scenes.html").read_text()
    source = re.sub(r"<title>.*?</title>", "<title>" + escape(plan["title"]) + "</title>", source)
    css = (TEMPLATES / "video.css").read_text()
    controller = (TEMPLATES / "capture.js").read_text()
    source = source.replace("</head>", "<style>" + css + "</style></head>")
    data = json.dumps(plan, ensure_ascii=False).replace("</", "<\\/")
    source = source.replace("</body>", '<script id="film-plan" type="application/json">' + data + '</script><script>' + controller + '</script></body>')
    return source


def ffquote(path):
    return str(path).replace("'", "'\\''")


def assemble(work, ffmpeg):
    plan = json.loads((work / "timeline.json").read_text())
    images = []
    for scene in plan["scenes"]:
        for frame in range(FPS):
            path = work / "frames" / f"{scene['index']:02}-{frame:02}.png"
            assert path.is_file(), path
            duration = 1 / FPS if frame < FPS - 1 else scene["duration"] - (FPS - 1) / FPS
            images += [f"file '{ffquote(path)}'", f"duration {duration:.6f}"]
    images += [f"file '{ffquote(path)}'"]
    concat = work / "frames.ffconcat"
    concat.write_text("ffconcat version 1.0\n" + "\n".join(images) + "\n")
    chapters = [";FFMETADATA1"]
    boundaries = [i for i, s in enumerate(plan["scenes"]) if i == 0 or s["chapter_id"] != plan["scenes"][i-1]["chapter_id"]]
    labels = [plan["scenes"][i]["chapter"].split(" · ", 1)[1] for i in boundaries]
    for j, begin in enumerate(boundaries):
        end = plan["scenes"][boundaries[j+1]]["start"] if j+1 < len(boundaries) else plan["duration"]
        chapters += ["[CHAPTER]", "TIMEBASE=1/1000", f"START={round(plan['scenes'][begin]['start']*1000)}", f"END={round(end*1000)}", f"title={labels[j]}"]
    metadata = work / "chapters.txt"
    metadata.write_text("\n".join(chapters) + "\n")
    output = Path(plan["output"]) / plan.get("video_file", "explainer.mp4")
    temporary = work / "render.mp4"
    # Expand sparse stills BEFORE drawing captions: output-only frame duplication
    # would freeze each caption throughout a long hold and truncate the final hold.
    output_fps = json.loads((Path(plan["output"]) / "narration.json").read_text()).get("output_fps", 10)
    assert output_fps in (10, 30)
    plan["output_fps"] = output_fps
    (work / "timeline.json").write_text(json.dumps(plan, indent=2))
    filter_text = f"fps={output_fps},tpad=stop_mode=clone:stop_duration=1,ass=filename='{ffquote(work / 'captions.ass')}'"
    audio_filter = (zonos_provider().normalization_filter(ffmpeg, work) if plan.get("narration_backend") == "zonos3"
                    else "loudnorm=I=-16:TP=-3:LRA=11,aresample=48000,alimiter=limit=0.5:level=false,volume=1dB")
    run([ffmpeg, "-hide_banner", "-y", "-f", "concat", "-safe", "0", "-i", concat,
         "-i", work / "narration.wav", "-i", metadata,
         "-map", "0:v:0", "-map", "1:a:0", "-map_metadata", "2", "-map_chapters", "2",
         "-vf", filter_text, "-r", str(output_fps), "-c:v", "libx264", "-threads", "2", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p",
         "-c:a", "aac", "-b:a", "128k", "-af", audio_filter, "-ar", "48000",
         "-metadata:s:a:0", "language=eng", "-metadata", "title=" + plan["title"],
         "-metadata", "comment=Synthetic narration; scripted tutorial visualization", "-movflags", "+faststart",
         "-t", str(plan["duration"]), temporary])
    if plan.get("narration_backend") == "zonos3":
        zonos_provider().check_encoded_audio(ffmpeg, work, temporary)
    import shutil
    shutil.move(str(temporary), output)
    print(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("prepare", "assemble"))
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--spec", type=Path, help="narration.json; deliverables go beside it")
    parser.add_argument("--voice")
    parser.add_argument("--speed", type=int)
    parser.add_argument("--ffmpeg", default=os.environ.get("FFMPEG", "ffmpeg"))
    args = parser.parse_args()
    if args.command == "prepare":
        if args.spec is None: parser.error("prepare requires --spec")
        prepare(args.spec.resolve(), args.work.resolve(), args.voice, args.speed)
    else:
        assemble(args.work.resolve(), args.ffmpeg)


if __name__ == "__main__":
    main()
