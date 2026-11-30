# ClipFlow

**Offline podcast & multicam editing assistant built for ordinary computers.**
ClipFlow finds silences, transcribes speech (Slovak first), works out who is speaking and proposes camera switches — then hands the edit to **Premiere Pro** or **DaVinci Resolve** as a timeline that references your original media. It never renders video and never needs a GPU.

![Overview](docs/screenshots/1-overview.png)

| Silence cuts | Multicam from a Resolve timeline |
|---|---|
| ![Silence](docs/screenshots/2-silence.png) | ![Multicam](docs/screenshots/11-multicam-from-resolve.png) |
| **Silence cuts on the live Resolve timeline** | |
| ![Resolve](docs/screenshots/13-silence-resolve.png) | |
| **Captions — Reels style** | **Captions — YouTube style** |
| ![Reels](docs/screenshots/9-captions-reels.png) | ![YouTube](docs/screenshots/10-captions-youtube.png) |

> Screenshots above come from the browser preview (simulated reference laptop). `docs/screenshots/0-real-app-linux.png` is the real desktop app detecting real hardware.

## Design principles

- **CPU-only baseline, GPU optional.** Every feature works without a GPU. CUDA / Vulkan / Metal are used only when detected *and* compiled in; any GPU failure falls back to CPU automatically — at load time and mid-transcription.
- **Profiles change real parameters.** Eco / Balanced / Performance resolve to thread counts, concurrency, model choice, chunk sizes, buffer sizes, memory/cache budgets and proxy resolution (`crates/clipflow-core/src/profiles.rs`). The UI shows *why* each value was chosen.
- **Incremental and bounded.** Audio is streamed from FFmpeg in fixed blocks; one hour of audio becomes a ~700 KB activity envelope that is cached. Transcription holds at most one chunk (≤ 30 s ≈ 2 MB) of PCM and journals each finished chunk so it **resumes after interruption**.
- **Shares the machine politely.** Bounded task queue (one AI model at a time), adaptive concurrency under memory pressure, idle model unloading, VRAM headroom for your editor, and an *opt-in* lower priority for ClipFlow's own threads and FFmpeg processes only.
- **Non-destructive.** Everything is a proposal until you export. Exports reference original media, never proxies.
- **Measure, don't claim.** `clipflow-bench` and the Benchmark page measure every stage on your machine; no speed is stated without a run.

## Features (phase 1)

| Area | Status |
|---|---|
| Hardware detection (CPU, threads, RAM, GPU/VRAM via `nvidia-smi` / WMI / `system_profiler` / `lspci`, backends, disks) — never blocks startup | ✅ |
| Eco / Balanced / Performance profiles + user overrides | ✅ |
| Task queue: progress, cancel, retry, adaptive concurrency, panic isolation | ✅ |
| DSP silence detection: RMS, auto threshold, min duration, padding, merge, breath preservation | ✅ |
| Transcription: whisper.cpp, chunking with overlap & pause-snapping, silent-chunk skipping, CPU fallback, resume journal, SRT | ✅ |
| Model manager: download on first use, SHA-256 verified, single loaded model, idle unload | ✅ |
| Diarization: energy VAD, embedder interface, clustering, confidence/unknown, manual correction; **mic-per-speaker DSP diarization** | ✅ (embedding model: next phase) |
| Audio sync (envelope cross-correlation) | ✅ |
| Multicam decision engine: min shot, cooldown, lead-in, overlap/unknown handling, wide inserts, manual overrides | ✅ |
| Export: Premiere Pro (FCP7 XML), DaVinci Resolve (FCPXML 1.9), frame-accurate | ✅ |
| Proxy generation (on demand, profile resolution) | ✅ (backend; UI hook next phase) |
| Benchmarks (CLI + in-app, incl. UI frame-gap measurement) | ✅ |
| **Editor timelines in**: Resolve FCPXML / Premiere FCP7 XML → cameras, mics, sync offsets (no file picking) | ✅ |
| **Resolve live link** (`ClipFlow.lua`, free version): read timeline, render audio, apply cuts, build multicam, add Text+ captions | ✅ tested against a Resolve API mock and in Resolve |
| **Premiere Pro live link** (CEP extension, Mac + Windows, Premiere 2021+): read the sequence, analyse its audio, import cut / multicam sequences and caption tracks | ✅ tested against a Premiere API mock — needs testing in Premiere |
| Resolve file bridge (Send Timeline / Import Result) | ✅ fallback |
| **Styled captions**: word timing, Reels/YouTube presets, Slovak line rules → SRT, ASS, Resolve titles | ✅ |
| Installers: Windows `.exe`, macOS `.dmg` (Apple Silicon + Intel), auto-update with Beta / Stable channels | ✅ (not code-signed) |

## Repository layout

```
crates/clipflow-core   processing core (no UI) — all logic + unit tests
crates/clipflow-bench  benchmark CLI
src-tauri              desktop shell: Tauri 2 commands & events
ui                     Svelte 5 + TypeScript interface (dark theme)
docs                   architecture, benchmarking, testing, models
```

## Building

Prerequisites: Rust ≥ 1.80, Node 20+, CMake and a C++ compiler (for whisper.cpp), FFmpeg.
Windows: Visual Studio Build Tools + WebView2 (preinstalled on Windows 11). Linux: `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`.

```bash
cd ui && npm install
```

```bash
cd src-tauri && npx --prefix ../ui tauri dev
```

Release build with the default CPU whisper backend:

```bash
cd src-tauri && npx --prefix ../ui tauri build
```

GPU-enabled builds (CUDA Toolkit required at build time; the app still runs without a GPU):

```bash
cd src-tauri && npx --prefix ../ui tauri build --features whisper-cuda
```

Tests:

```bash
cargo test -p clipflow-core
```

### FFmpeg

ClipFlow looks for FFmpeg in this order: path set in Settings → `CLIPFLOW_FFMPEG` → next to the executable → its own downloaded copy → `PATH`. When none is found, the first task that needs FFmpeg downloads a static build for the platform once (SHA-256 verified) from this repository's `ffmpeg-tools` release; **Actions → FFmpeg builds** refreshes those builds (Windows: gyan.dev, macOS/Linux: ffmpeg.martin-riedl.de).

## Installing and updating

Releases run in two channels:

1. **Actions → Release (beta) → Run workflow** builds signed update packages and installers (`ClipFlow_*_x64-setup.exe`, `ClipFlow_*_aarch64.dmg`, `ClipFlow_*_x64.dmg`) as a GitHub pre-release `v<version>-beta.<n>`. Apps on the **Beta** channel offer it immediately.
2. **Actions → Promote to stable**, with that tag, turns the same files into the stable release (nothing is rebuilt). Apps on the **Stable** channel then offer it.

The app checks on start (and in Settings → Updates), shows the version and notes, and installs only after a click — never while tasks are running. Packages are verified with the updater signing key (`TAURI_SIGNING_PRIVATE_KEY` repository secret; the public key is in `src-tauri/tauri.conf.json`). Bump `version` in `tauri.conf.json` when starting a new release line.

Installers are not code-signed yet: Windows shows SmartScreen ("More info → Run anyway"), macOS needs right-click → Open the first time.

**Mac without administrator rights:** open the `.dmg` and drag ClipFlow into the *Applications* folder inside your home folder (`~/Applications`; create it in Finder if it is missing) instead of the system one. Then run once in Terminal:

```bash
xattr -dr com.apple.quarantine ~/Applications/ClipFlow.app
```

Updates then install without a password too, because the app belongs to you. The Premiere extension and the Resolve scripts install into your user folders and never need admin rights.

## Editor workflow

- **DaVinci Resolve (free or Studio):** Settings → *Install Resolve scripts*, restart Resolve, then run *Workspace → Scripts → ClipFlow* once (it connects in the background; run it again to disconnect). Every page gets a *Resolve timeline* source and actions that act in Resolve directly (new cut / multicam timelines, Text+ captions on a new track). See [integrations/resolve](integrations/resolve/README.md).
- **Premiere Pro (2021 or newer):** Settings → *Install Premiere extension*, restart Premiere. The extension starts hidden with Premiere and connects by itself (*Window → Extensions → ClipFlow* shows the status). Every page then works on the open sequence: silence cuts and multicam arrive as new sequences, captions as a caption track. See [integrations/premiere](integrations/premiere/README.md). Without the extension: *File → Export → Final Cut Pro XML* → *Open timeline XML…* in ClipFlow, results back with *File → Import*.

## Benchmarking

```bash
cargo run --release -p clipflow-bench --features whisper -- --input podcast.mp4 --model ggml-small-q5_1.bin --profile balanced
```

See [docs/BENCHMARKING.md](docs/BENCHMARKING.md). The reference machine is an **Intel Core i5 10th gen + GTX 1650 Ti (4 GB) + 32 GB RAM** laptop; numbers for it must be produced on it.

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Models & engines](docs/MODELS.md)
- [Benchmarking](docs/BENCHMARKING.md)
- [Compatibility testing](docs/TESTING.md)
