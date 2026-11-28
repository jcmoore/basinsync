[build_decks]: <scripts/build_decks.py>
[build_index]: <scripts/build_index.py>
[build_video]: <scripts/build_video.py>
[media-checks]: <media-checks.json>

# Local production

The *video engine*[~][build_video] uses macOS `say` and `afconvert`, an installed
Ava premium voice, browser-captured frames, and FFmpeg with H.264/AAC, libass,
loudnorm, and alimiter. No service or installed personal skill is needed to reuse
these project-local sources. The recordings disclose synthetic narration.

From `docs/review/formal-methods`, prepare one lesson in an ignored working folder:

```sh
python3 production/scripts/build_video.py prepare --spec cddl/video/narration.json --work <work>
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

Repeat for `kani` and `quint`. The *deck builder*[~][build_decks] makes portable
slide viewers with keyboard controls, visible progress, narration, and source
links. The *index builder*[~][build_index] reads final MP4 durations directly.
Intermediate audio, timing plans, and frames belong outside the documentation
bundle. Sources, captions, transcripts, players, and MP4s stay inside it.

Preparation measures each spoken segment for captions. Assembly uses sparse
motion samples followed by a held scene, expands to 30 fps before drawing
captions, and preserves chapters. Audio normalization and a post-resampling
limiter provide headroom; verify the encoded audio rather than assuming a filter
setting guarantees its true peak. Check every scene's layout and source image,
full-file decoding, cue timing, chapters, actual browser playback, and local links
before delivering a changed video.

The *recorded media checks*[~][media-checks] report scene/image agreement, complete
decoding, caption timing, chapters, encoded audio, visible number checks, browser
playback, and responsive deck controls for this revision.
