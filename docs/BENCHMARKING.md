# Benchmarking

Rule: **no performance claim without a measurement**. "Real-time" may only be stated for a configuration when a benchmark run on that hardware shows speed ≥ 1×.

## Run

```bash
cargo run --release -p clipflow-bench --features whisper -- \
  --input samples/podcast_10min.mp4 --model path/ggml-small-q5_1.bin \
  --profile balanced --label reference-laptop
```

Options: `--profile eco|balanced|performance`, `--threads N`, `--no-gpu`, `--transcribe-s N`, `--synthetic-s N`, `--out DIR`. Writes JSON + Markdown. The in-app Benchmark page runs the same stages and additionally records UI frame gaps.

## Stages & metrics

| Stage | What it measures |
|---|---|
| hardware_detection | detection time |
| dsp_envelope_synthetic | streamed RMS analysis of N s synthetic speech (RAM must stay flat) |
| silence_detection | 10× detection on the envelope |
| media_decode_analysis | FFmpeg decode + analysis of your file |
| chunking_and_multicam | chunk plan + 1 h of multicam decisions |
| diarization_mic_activity | 2-mic DSP diarization |
| model_load | whisper model load (backend shown) |
| transcription | real inference incl. measured × realtime |

Per stage: wall time, speed (audio s / wall s), peak RSS, RSS growth, mean CPU, heartbeat delay (16 ms ticker lateness ≈ UI stutter), NVIDIA GPU util / VRAM.

## Reference matrix (to fill on real hardware)

| Machine | Profile | Backend | Transcription × | Peak RAM | Notes |
|---|---|---|---:|---:|---|
| i5-10300H · GTX 1650 Ti · 32 GB | Eco | CPU | | | |
| i5-10300H · GTX 1650 Ti · 32 GB | Balanced | CUDA | | | |
| i5-10300H · GTX 1650 Ti · 32 GB | Balanced | CPU (`--no-gpu`) | | | |
| i5-10300H · GTX 1650 Ti · 32 GB | Performance | CUDA | | | |
| + Premiere Pro playing a timeline | Balanced | CUDA | | | |

## First measured sample

[`bench-sample-ci-container.md`](bench-sample-ci-container.md) — a 4-vCPU Xeon cloud container, no GPU, Eco profile, synthetic Slovak TTS speech. It is **not** the reference machine; it only shows the stages work end to end (e.g. 1 h of audio analysed in 1.6 s at 6 MB RSS; whisper small-q5_1 at 1.5× realtime on 2 threads).
