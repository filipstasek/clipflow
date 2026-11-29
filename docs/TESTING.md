# Compatibility testing

Automated (every commit, `cargo test -p clipflow-core`): profile resolution for the reference laptop / weak laptop / no-GPU / low-VRAM / CUDA-not-compiled, GPU init and runtime failure → CPU fallback, cancellation, retry, resume without re-transcribing, memory-pressure behaviour, idle model unload, silence edge cases, chunk tiling, multicam invariants (contiguous, min shot), export frame accuracy and XML well-formedness, FFmpeg streaming (when available).

## Manual matrix

| Machine class | Detect | Silence | Transcribe | Multicam | Export → Premiere | Export → Resolve |
|---|---|---|---|---|---|---|
| Low-end laptop (≤ 8 GB, 4 threads) | | | | | | |
| CPU-only desktop | | | | | | |
| Integrated GPU (Intel UHD / AMD APU) | | | | | | |
| **GTX 1650 Ti laptop (reference)** | | | | | | |
| Higher-end NVIDIA (RTX 30/40) | | | | | | |
| Apple Silicon (Metal build) | | | | | | |
| Intel Mac | | | | | | |

## Scenarios

- [ ] 3 h audio file — RAM stays flat during analysis
- [ ] 2 h 4K video — analysis decodes audio only
- [ ] 3–4 cameras + 2–3 mics, different start times (auto-sync)
- [ ] Low RAM: run with < 2 GB free → queue throttles, no crash
- [ ] Limited VRAM: Balanced picks CPU when free VRAM < model + 1 GB
- [ ] GPU backend failure: rename CUDA DLL / unplug eGPU → CPU fallback, note in Models/Tasks
- [ ] Kill app mid-transcription → restart → resumes from journal
- [ ] Cancel each task type → stops within ~1 s, FFmpeg child exits
- [ ] Premiere Pro playing a timeline during transcription (Balanced, low priority on/off) — note playback drops
- [ ] DaVinci Resolve playing during transcription — same
- [ ] Import exported XML/FCPXML: cuts land on correct frames (25, 29.97, 50, 59.94 fps)
