[build_coverage_page]: <scripts/build_coverage_page.py>
[build_decks]: <scripts/build_decks.py>
[build_index]: <scripts/build_index.py>
[build_video]: <scripts/build_video.py>
[check_coverage]: <scripts/check_coverage.py>
[check_slide_audio]: <scripts/check_slide_audio.py>
[coverage-checks]: <coverage-checks.json>
[media-checks]: <media-checks.json>
[zonos3]: <../../../skills/narrated-explainer-videos/references/zonos3.md>

# Local production

The *video engine*[~][build_video] uses local Zonos3 Mini with the bundled Savannah
voice, FuseAlign word timings, browser-captured frames, and FFmpeg with H.264/AAC,
libass, per-passage loudness mastering, and decoded-slide audio checks. The *pinned profile and setup*[~][zonos3]
include runtime, model, cache, and alignment commands. No service or installed
personal skill is needed to reuse these project-local sources. The recordings
disclose synthetic narration.

Generate and align complete slide passages using that profile. From
`docs/review/formal-methods`, prepare one lesson in an ignored working folder:

```sh
EXPLAINER_FFMPEG=<ffmpeg-path> EXPLAINER_LEVELLED_CACHE=<mastered-cache> EXPLAINER_SPEECH_CACHE=<speech-cache> <runtime-python> production/scripts/build_video.py prepare --spec cddl/video/narration.json --work <work>
```

Load `<work>/capture.html` in a permitted browser recorder at 1920×1080. For each
zero-based scene index, await `videoShow(index)`, then record ten states with
`videoFrame(frame * 100)`, for frame values zero through nine. Save PNGs under
`<work>/frames/SS-FF.png`, using two-digit indices. The controller checks layout
bounds. The source contains a persistent slide number, including on code slides.

```sh
python3 production/scripts/build_video.py assemble --work <work> --ffmpeg <ffmpeg-path>
python3 production/scripts/build_decks.py
python3 production/scripts/build_index.py
```

Repeat for each narration source under `*/video/`. The *deck builder*[~][build_decks] makes portable
slide viewers with keyboard controls, visible progress, narration, and source
links. The *index builder*[~][build_index] reads final MP4 durations directly.
For static code scenes, one captured state may be reused across the ten samples after verifying there are no active animations. Intermediate audio, timing plans, and frames belong outside the documentation
bundle. Sources, captions, transcripts, players, and MP4s stay inside it.

Preparation maps aligned speech to captions in a reserved top lane. VTT cues also
request top positioning. Assembly uses sparse motion samples followed by a held
scene, draws captions at the selected output frame rate, and preserves chapters.
Each passage is mastered to −16 LUFS before joining, with speech-window and
ending-drift checks that preserve pauses. Overly weak takes are replaced.
Assembly preserves those gains; a second dynamic whole-track pass can undo
their consistency. The encoder measures the final AAC track and can add a peak
guard from the uncompressed source while copying the video stream. Check every scene's layout and source image,
full-file decoding, cue timing, chapters, actual browser playback, and local links
before delivering a changed video. The *slide audio checker*[~][check_slide_audio]
measures each decoded AAC passage, including its final sentence; keep the
per-video `audio-levels.json` report with the recording. A whole-track average
cannot establish consistent volume within or across slides.

The *recorded media checks*[~][media-checks] report scene/image agreement, complete
decoding, caption timing, chapters, encoded audio, visible number checks, browser
playback, and responsive deck controls for this revision.

The *coverage checker*[~][check_coverage] validates snapshot hashes, displayed
source text, and complete executable coverage. The *coverage page builder*[~][build_coverage_page]
turns the manifest into searchable exact-slide links:

```sh
python3 production/scripts/check_coverage.py
python3 production/scripts/build_coverage_page.py
```

The *coverage result*[~][coverage-checks] is separate from media validation and
from any protocol proof. `EXPLAINER_SPEECH_CACHE` shares complete aligned Zonos3
passages between working folders; narration-production records preserve seeds
and pronunciation hints. The older `EXPLAINER_VOICE_CACHE` applies only to legacy
macOS synthesis. No cache is needed to play the delivered media.

Recordings use 1080p H.264/AAC. Source walkthroughs with `output_fps: 10` retain all ten sampled animation states per second, with caption transitions on that frame grid. Sources without that option use 30 fps. Both expand the held source states before drawing captions.
