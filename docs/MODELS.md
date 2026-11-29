# Models & engines

## Transcription — whisper.cpp

| Model | File | Size | RAM (est.) | Role |
|---|---|---:|---:|---|
| tiny-q5_1 | ggml-tiny-q5_1.bin | 31 MB | ~150 MB | smoke tests only |
| base-q5_1 | ggml-base-q5_1.bin | 57 MB | ~250 MB | Eco on < 8 GB RAM |
| **small-q5_1** | ggml-small-q5_1.bin | 181 MB | ~600 MB | **Balanced default (under evaluation)** |
| small-q8_0 | ggml-small-q8_0.bin | 252 MB | ~700 MB | Performance, CPU-only |
| medium-q5_0 | ggml-medium-q5_0.bin | 514 MB | ~1.3 GB | optional |
| large-v3-turbo-q5_0 | ggml-large-v3-turbo-q5_0.bin | 547 MB | ~1.5 GB | Performance with ≥ 3 GB free VRAM |

Source: `huggingface.co/ggerganov/whisper.cpp`, weights MIT-licensed. SHA-256 hashes are pinned in `models.rs` and verified on download.

Measured so far (container, 2 threads, CPU): small-q5_1 loads in ~0.2 s, peaks at ~490 MB RSS and runs at ~1.5× realtime. On the reference laptop with CUDA this must be re-measured.

**Slovak accuracy** is currently a qualitative expectation. Next step: a small Slovak test set (real podcast audio with reference transcripts) and a WER column in the benchmark, comparing small-q5_1 / small-q8_0 / large-v3-turbo-q5_0 on CPU and CUDA.

Decoding settings: greedy (best_of 1), `no_context` per chunk (prevents hallucinations propagating across chunks), language fixed to `sk` by default.

## Diarization

Phase 1 ships:
- **Mic-activity diarization** (DSP): one envelope per microphone; dominance threshold handles bleed, close levels become *overlap*. Zero model cost — ideal for podcast setups.
- The model pipeline (VAD → windows → `SpeakerEmbedder` → agglomerative clustering → confidence/unknown) with tests, ready for an embedding model.

Candidates for the embedder (to evaluate, CPU-first, ONNX via `ort` or sherpa-onnx):
- 3D-Speaker ERes2Net / CAM++ (small, Apache-2.0)
- WeSpeaker ResNet34 (Apache-2.0, ~25 MB)
- pyannote segmentation-3.0 (MIT) for overlap-aware VAD

Selection criteria: CPU speed on the reference laptop, RAM, licence, offline availability, accuracy on Slovak conversational speech.
