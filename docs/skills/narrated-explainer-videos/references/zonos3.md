[aligner]: <https://github.com/Zyphra/fusealign-multilingual/tree/64d311875e55e797dafae2a7c3b0c1e45967459f>
[model]: <https://huggingface.co/Zyphra/ZONOS3-Mini/tree/2921b8821772b0bd10a04456863d21abf9d2f283>
[runtime]: <https://github.com/Zyphra/ZONOS3-Mini/tree/a50e14117d99181ba7f28047b451ba03ba1a09a9/servers/mlx>

# Approved basinsync narration profile

Use the *pinned Zonos3 Mini model*[~][model] through its *MLX runtime*[~][runtime].
The user approved the bundled `Savannah_en-American_F_1` embedding, `full_mr`
decoder, and speaking-rate condition `16.0` UTF-8 bytes/second. These are this
series' settings, not general speech defaults. Do not silently substitute a
different model, decoder, voice, cloud service, or the old macOS voice.

Generate one complete slide passage per utterance. Use the existing pronunciation
mapping for synthesis while preserving the original narration in captions and
the transcript. Use *FuseAlign*[~][aligner] afterward for word timings; do not
break generation into caption chunks. The approved trial used model revision
`2921b8821772b0bd10a04456863d21abf9d2f283`, runtime commit
`a50e14117d99181ba7f28047b451ba03ba1a09a9`, and the aligner checkpoint
`fusealign-multilingual-cjkft-step2500.safetensors` at
`Zyphra/fusealign` revision `a4d58de4f0c6aff1e00f36e27bc58c901a39c359`.

## Local setup

Keep the runtime, weights, and intermediate audio in ignored work directories.
The runtime pins Python 3.12. Clone the runtime at the commit above, initialize
`third_party/fusealign-multilingual`, and run:

```sh
uv sync --locked --package zonos3-mlx --no-dev
```

Download only the needed model files at the pinned revision:
`gguf/backbone-ptq.gguf`, `gguf/zac.gguf`, `gguf/steer.gguf`, and
`gguf/voices/English/Savannah_en-American_F_1.embedding.npy`. A bundled embedding
does not require the reference encoders. Download the pinned aligner checkpoint
separately. Record file sizes and SHA-256 hashes in production provenance.
The original trial's `full_mr` decoder is the full-size `zac.gguf`, not the
pruned `zac-keep2.gguf` decoder.

## Scene source and commands

Set `voice` to `Zonos3 Mini · Savannah`, `narration_backend` to `zonos3`, and add:

```json
{
  "narrator": {
    "settings": {
      "model": "Zyphra/ZONOS3-Mini",
      "revision": "2921b8821772b0bd10a04456863d21abf9d2f283",
      "runtime": "a50e14117d99181ba7f28047b451ba03ba1a09a9",
      "voice": "Savannah_en-American_F_1",
      "decoder": "full_mr",
      "condition_values": {"speaking_rate": 16.0}
    }
  }
}
```

Use one shared cache for a series. `zonos3_index.py` deduplicates exact full
passages; existing approved recordings may seed that cache with their original
seed and alignment. Index with ordinary Python; run synthesis/alignment and
preparation using the pinned runtime's Python:

```sh
python3 <skill>/scripts/zonos3_index.py --spec <sources...> --output <jobs.json>
<runtime-python> <skill>/scripts/zonos3_synthesize.py --jobs <jobs.json> --cache <cache> --weights <gguf-directory> --speaker <embedding.npy> --state <synthesis-state.json>
<runtime-python> <skill>/scripts/zonos3_align.py --jobs <jobs.json> --cache <cache> --checkpoint <aligner.safetensors> --device mps --state <alignment-state.json> --synthesis-state <synthesis-state.json>
EXPLAINER_FFMPEG=<ffmpeg> EXPLAINER_LEVELLED_CACHE=<mastered-cache> EXPLAINER_SPEECH_CACHE=<cache> <runtime-python> <skill>/scripts/build_video.py prepare --spec <narration.json> --work <work>
python3 <skill>/scripts/build_video.py assemble --work <work> --ffmpeg <ffmpeg>
```

Synthesis and alignment may run concurrently. A cache entry consists of
`KEY.wav`, `KEY.json`, and `KEY.alignment.json`; the key hashes text and settings.
The metadata retains its actual request, seed, duration, and peak. Never reuse
audio merely because the slide title or index matches.
When recreating a published take in a fresh cache, give `zonos3_index.py` its
`--seed-record <narration-production.json...>` records to retain the actual seeds,
including seeds carried forward from the approved trial.
For a repeated pronunciation failure, a job may supply `synthesis_text` with
pronunciation-only hints, such as spelling `SHA` as `S H A`. Keep its canonical
`text`, slides, captions, and meaning unchanged. Record the actual request text
in each published speech-clip entry; `--seed-record` carries those hints forward
along with the seed. Re-align and review the resulting take before publication.

For long runs on unified memory, bound MLX's allocator as well as PyTorch's:
PyTorch reports the other framework's buffers as “other allocations.” The
24 GiB production machine uses a 2 GiB MLX free-cache limit and a 10 GiB MLX
memory guideline, releases completed synthesis results, and clears unused MPS
buffers after each alignment. The unbounded defaults exhausted GPU memory over
a long series even though individual passages fit. Adapt budgets to the machine
and monitor the combined working set.
Allocator limits alone did not bound the long-lived MPS alignment process.
The alignment CLI therefore starts a fresh worker after 32 newly aligned clips;
cached alignments do not count toward that limit. Keep these process boundaries
for a long series instead of relying on `empty_cache()` alone.

## Review and publication

Check finite, unclipped audio and a real end-of-speech signal. Treat ALL-CAPS
labels as visual spellings: use normal word pronunciations for DATA, APPLE,
BERRY, GET, PUT, and similar labels; spell genuine acronyms deliberately.
Use the canonical `EnvBuf` name in source narration and pronounce it “Envy Buff”
once, avoiding a second spoken pronunciation gloss. Flag unplaced or
low-confidence words for review. Repeated spelled letters and technical names can
be alignment ambiguities; investigate them with surrounding words and independent
transcription rather than declaring an omission automatically. A documented
`KEY.review.json` with `decision: "accept"` and its evidence may clear a false
positive. Regenerate actual omissions or repetitions with a recorded alternate
seed, then align and check the replacement again. Automated transcription is
supporting evidence, not a claimed listening pass.

Preparation measures complete WAVs, maps spoken-token timing back to the original
caption text, and adds quiet margins between slides. Master uncompressed passages, then measure the final AAC track. Do not reuse the old limiter chain just
because it worked for the macOS voice; it made the first Zonos3 render too quiet.
Level each complete passage with `level_speech.py` before joining it to the
movie. Check three-second speech windows and the final sentence, not only the
whole-file average. The collection target is −16 LUFS with peak headroom; verify
each encoded slide with `check_slide_audio.py`. Preserve raw recordings and
cache the mastered audio separately. Replace a severely weak or fading take
when bounded leveling cannot keep it stable without excessive amplification.
Assembly preserves the passage gains instead of applying another whole-video
dynamic normalization pass, which can reintroduce drift. The encoder measures
final AAC peaks, which can exceed the PCM target. First try higher AAC bitrates
from the original WAV: 192 or 256 kb/s can remove codec overshoot without changing
passage gains. A transparent peak guard can
correct from the uncompressed WAV while copying the video stream, then remeasure. Corrections are bounded; an unresolved failure must
remain unpublished for inspection.

For an audio-only revision, assert identical scene content and resolved schemas
before reusing recorded visual states. Re-render slide holds, top captions,
chapters, and jump controls for the new durations. Publish each complete verified
bundle and refresh all library durations. Retire misleading old A/B labels once
Zonos3 becomes the primary voice. Preserve approved raw speech; when the user
requests new mastering, update trial aliases to the same volume profile as the
primary movies and retain the preceding render in history or ignored backups.
Keep prior media in ignored backups rather than leaving old audio as the
default player.
