# Local production path

The bundled engine requires Python 3, macOS `say` and `afconvert`, a voice installed
on this machine, a browser recorder, and FFmpeg with libx264, AAC, libass, and
loudnorm. Inspect available tools first. This engine is a local macOS option;
on another platform, substitute a permitted speech backend while retaining
measured clip timings and the scene/caption contract. Do not silently change a
user-selected voice or external provider.

Copy the script and assets into a shared project tools directory when the output
must remain reproducible without this installed skill. The script finds templates
beside itself, or in its package's `assets/` directory. The narration JSON and final
artifacts can live beside each tutorial. Keep every published local link inside
the requested documentation bundle.

```sh
python3 <skill>/scripts/build_video.py prepare --spec <lesson>/narration.json --work <ignored-work>
```

`prepare` writes timed audio, an ASS rendering track, cue timings, `timeline.json`,
and `capture.html` into the work directory. It writes transcript, SRT, VTT, and
`watch.html` beside the source. Voice clips are cached by text, voice, and speed.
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
the bundled encoder leaves additional peak headroom and applies a limiter after
resampling. If the encoded measurement
fails, correct the audio and verify that final encoded track again. Check the actual local player's video decoder and
seek behavior. These checks are production verification, not benchmarks of the
software described by the tutorial.

Captions use a reserved top lane above all slide content. The ASS track is
aligned top-center; VTT cues request a top line position. Source-image checks
exclude that lane. Verify encoded caption pixels and slide numbers after moving
layout. The optional `EXPLAINER_VOICE_CACHE` variable shares cached voice clips;
per-clip locks protect concurrent preparation. Static code scenes have no active
animations, so one validated captured state can fill their ten identical samples.

The engine defaults to 10 output frames per second, retaining all ten recorded
animation samples per second. `output_fps: 30` selects a denser caption frame grid.
Both preserve the recorded motion states; validate the actual selected rate.
