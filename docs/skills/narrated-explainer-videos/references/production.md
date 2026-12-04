[dynaudnorm]: <https://ffmpeg.org/ffmpeg-filters.html#dynaudnorm>
[meter]: <https://github.com/csteinmetz1/pyloudnorm>

# Local production path

The basinsync series uses the approved Zonos3 Mini profile in `zonos3.md`: local
Apple Silicon synthesis, whole slide utterances, and separate word alignment.
The included renderer also retains the older macOS `say` / `afconvert` path for
projects that explicitly select it. Do not fall back to that voice when Zonos3
is unavailable. Both paths require Python, recorded slide states, and FFmpeg with
libx264, AAC, libass, and loudnorm. Inspect available tools first and preserve the
user-selected voice/provider.

Copy the script and assets into a shared project tools directory when the output
must remain reproducible without this installed skill. The script finds templates
beside itself, or in its package's `assets/` directory. The narration JSON and final
artifacts can live beside each tutorial. Keep every published local link inside
the requested documentation bundle.

```sh
python3 <skill>/scripts/build_video.py prepare --spec <lesson>/narration.json --work <ignored-work>
```

For Zonos3, synthesize and align the cache first and set `EXPLAINER_SPEECH_CACHE`;
`narration_backend: "zonos3"` selects it. Run preparation with the Zonos3 runtime's
Python so its NumPy, SoundFile, and SciPy dependencies are available.

`prepare` writes timed audio, an ASS rendering track, cue timings, `timeline.json`,
and `capture.html` into the work directory. It writes transcript, SRT, VTT, and
`watch.html` beside the source. Zonos3 clips are shared by exact spoken text and
the pinned narrator settings; records retain the actual seed and request.
Legacy voice clips are cached by text, voice, and speed.
Do not modify audio/timing files while an encoder is consuming them.

Load the self-contained capture page with browser file access or `setContent`.
At a 1920×1080 viewport, for each scene:

1. Await `window.videoShow(index)`; it validates text and diagram bounds.
2. Set `window.videoFrame(frame * 100)` for frames zero through nine.
3. Capture each PNG as `<work>/frames/SS-FF.png`, with two-digit zero-based indices.

For Playwright CLI, `scripts/make_capture_job.py --work DIR --begin 0 --end 8 --output JOB.js` generates a bounded `run-code --filename=JOB.js` job after you have selected that recorder under the host rules. Capture in bounded batches when the browser client's call timeout is short. These
are actual animation samples, followed by a held last state; do not screenshot an
unsettled transition and hold that state for the rest of the narration.

```sh
python3 <skill>/scripts/build_video.py assemble --work <ignored-work> --ffmpeg <ffmpeg-path>
```

The output is `explainer.mp4` beside the source. The encoder expands sparse frames
**before** drawing captions and pads the last held image; output-only frame
repetition freezes captions and can lose the ending. It produces one video track
and one audio track. Burned captions are always visible; the external SRT/VTT
files allow reuse without adding a default duplicate subtitle track.

Check the output duration against `timeline.json`, expect duration × the selected output frame rate in video
frames, and verify all chapter starts. Compare each scene after its transition
against its source screenshot, excluding the subtitle area. Confirm that caption
images change during a held slide. A useful audio target is around −16 LUFS with
true peak below −1 dBTP; inspect the encoded audio rather than assuming the filter
settings guarantee the result. AAC encoding can overshoot a normalization ceiling;
prepared Zonos3 passages already have loudness and peak headroom. Preserve that
mastering during assembly: another whole-film dynamic normalization pass can
reintroduce volume drift and fading, even when requested as a linear pass.
For AAC overshoot, try a higher bitrate from the original WAV before lowering
otherwise stable passage levels. If the encoded measurement
fails, correct the audio and verify that final encoded track again. Check the actual local player's video decoder and
seek behavior. These checks are production verification, not benchmarks of the
software described by the tutorial.

Whole-file normalization is insufficient for a slideshow. `level_speech.py`
masters each raw passage to −16 LUFS (±0.5 LU), checks three-second speech
windows for drift and fading endings, and retains immutable raw synthesis in a
separate cache. Install `pyloudnorm==0.2.0`; set `EXPLAINER_FFMPEG` when FFmpeg
is not on PATH. The bounded local gain pass uses alternative boundary handling
so the *bounded gain filter*[~][dynaudnorm] does not add a fade at a clip boundary.
The *BS.1770 loudness meter*[~][meter] records its installed version in the cache
profile. Measure the encoded
slides too; preserve pauses and reject an unrepairably weak take. Keep the
per-slide report with the delivered media, not only a whole-video average.

```sh
<runtime-python> <skill>/scripts/check_slide_audio.py --plan <work>/timeline.json --cache <speech-cache> --ffmpeg <ffmpeg-path> --output <work>/encoded-slide-audio.json
```

Captions use a reserved top lane above all slide content. The ASS track is
aligned top-center; VTT cues request a top line position. Source-image checks
exclude that lane. Verify encoded caption pixels and slide numbers after moving
layout. `EXPLAINER_SPEECH_CACHE` shares aligned Zonos3 passages. The legacy
`EXPLAINER_VOICE_CACHE` variable shares cached macOS voice clips;
per-clip locks protect concurrent preparation. Static code scenes have no active
animations, so one validated captured state can fill their ten identical samples.

The engine defaults to 10 output frames per second, retaining all ten recorded
animation samples per second. `output_fps: 30` selects a denser caption frame grid.
Both preserve the recorded motion states; validate the actual selected rate.
