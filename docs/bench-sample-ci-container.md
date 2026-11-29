# ClipFlow benchmark — container

- CPU: Intel(R) Xeon(R) Processor @ 2.10GHz (4 threads, 4 cores)
- RAM: 15.7 GB
- OS: linux Linux (Ubuntu 24.04)
- Profile: Eco — 2 CPU threads, GPU None, model small-q5_1, whisper compiled: true

| Stage | Wall | Speed | Peak RSS | RSS growth | CPU | Heartbeat delay | GPU / VRAM | Notes |
|---|---:|---:|---:|---:|---:|---:|---|---|
| hardware_detection | 1 ms | – | 6 MB | 0.2 MB | 0% | 0.1 ms | – | No GPU detected — ClipFlow will use CPU inference. |
| dsp_envelope_synthetic | 1578 ms | 2280.7× | 6 MB | 0.6 MB | 44% | 0.3 ms | – | 120000 windows, envelope 468.8 KB |
| silence_detection | 88 ms | 411396.0× | 7 MB | 0.5 MB | 0% | 0.2 ms | – | 692 cut proposals; run 10× |
| media_decode_analysis | 243 ms | 79.9× | 7 MB | 0.1 MB | 2% | 0.2 ms | – | mov,mp4,m4a,3gp,3g2,mj2 (16.0 MB) |
| chunking_and_multicam | 11 ms | 334720.6× | 7 MB | 0.0 MB | 0% | 0.2 ms | – | 139 chunks (0 silent); 348 turns → 264 shots |
| diarization_mic_activity | 26 ms | 136537.8× | 7 MB | 0.2 MB | 0% | 0.2 ms | – | 1387 turns |
| model_load | 193 ms | – | 111 MB | 98.8 MB | 27% | 0.2 ms | – | ggml-small-q5_1.bin on Some(Cpu); Loaded ggml-small-q5_1.bin on CPU in 193 ms |
| transcription | 12888 ms | 1.5× | 487 MB | 204.7 MB | 96% | 1.7 ms | – | backend Some(Cpu), 2 threads, 4 segments; inference speed 1.52× realtime (measured); sample: Dobrý deň, vytajte pridaľšej epizólie nášho podsastu. Dnes sa budeme rozprávať o srychaní videa na začích počítačoch. Program Slipflow dokáže automaticky nájst  |
