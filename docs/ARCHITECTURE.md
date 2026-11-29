# Architecture

```
┌──────────── UI (Svelte, WebView) ────────────┐
│ pages → api.ts → invoke / events             │   never blocks: commands return
└───────────────────┬──────────────────────────┘   at once or submit a task
                    │ Tauri commands / "task" + "resources" events
┌───────────────────▼──────────────────────────┐
│ src-tauri (AppState)                          │
│  settings · hardware · ProcessingParams       │
│  TaskQueue · ResourceMonitor · ModelHost      │
│  housekeeping thread (1 Hz): resources,       │
│  idle-model unload, cache budget              │
└───────────────────┬──────────────────────────┘
                    │
┌───────────────────▼──────────────────────────┐
│ clipflow-core                                 │
│ hardware → profiles → ProcessingParams        │
│ media (FFmpeg sidecar, streamed f32 PCM)      │
│   └─ silence::analyze → ActivityEnvelope ─┐   │  cached, ~700 KB/h
│ silence::detect      ◄───────────────────┤   │  milliseconds
│ chunking + transcription (whisper.cpp)  ◄─┤   │  pause-snapped chunks
│ diarization (VAD, embed, cluster, mics) ◄─┤   │
│ sync (envelope cross-correlation)       ◄─┘   │
│ multicam::decide → Shots (EDL)                │
│ export → FCP7 XML / FCPXML / SRT              │
│ tasks · resources · cache · priority · bench  │
└───────────────────────────────────────────────┘
```

## Key decisions

**One decode, many analyses.** Audio is decoded exactly once per (file, stream, channel, window) into an activity envelope stored in the bounded cache. Silence detection, VAD, chunk planning, mic diarization and sync all read the envelope, so changing a slider never touches the media again.

**Profiles are data.** `profiles::resolve(profile, hardware, overrides)` is a pure function, unit-tested against the reference laptop and weak/CPU-only machines. Every module reads `ProcessingParams`; nothing reads the profile name.

**Inference isolation.** `TaskKind::is_inference()` tasks are limited to one at a time; `ModelHost` holds one model, frees the old one before loading another, and unloads after `model_idle_unload_s`. GPU init failure → CPU; GPU inference failure → the host is demoted to CPU and the chunk is retried.

**Memory pressure.** The queue polls `ResourceMonitor::pressure` before starting work: *Elevated* halves concurrency, *Critical* starts nothing new while anything runs (but never deadlocks with an empty queue).

**Resume.** Transcription writes one JSONL line per finished chunk. The journal header pins file identity (path+size+mtime), model, language and chunk plan; any mismatch starts fresh, a torn last line is ignored.

**Priority.** Only with explicit consent, ClipFlow lowers the priority of its own worker threads (`setpriority` per thread / `SetThreadPriority`) and of FFmpeg children (`BELOW_NORMAL_PRIORITY_CLASS` / nice 10). It never changes other processes.

**Exports.** Times are converted to integer sequence frames once; clip positions are derived from integers, so cut lists have no gaps or 1-frame overlaps. NTSC rates (x/1001) are normalised.

## Not in the MVP (by design)

- Rendering — Premiere / Resolve do that.
- Live multi-stream multicam playback — decisions never need it; the setting exists so it can be added behind profiles (`live_multicam_preview`, `max_preview_streams`).
