// Demo backend used only when the UI runs in a plain browser (no Tauri).
// It simulates the reference laptop (i5-10300H, GTX 1650 Ti 4 GB, 32 GB RAM)
// so every screen can be developed and previewed. Nothing here is a
// measurement — real numbers come from the Rust backend and clipflow-bench.

import type {
  AppSettings, Camera, CutProposal, ModelStatus, MulticamRules, ProcessingParams, Shot, SilenceParams,
  SilenceResult, SpeakerTurn, SystemInfo, TaskInfo,
} from "./types";

const MB = 1024 * 1024;
const GB = 1024 * MB;
type Listener = (p: any) => void;
const listeners = new Map<string, Listener[]>();

function emit(ev: string, payload: unknown) {
  for (const l of listeners.get(ev) ?? []) l(payload);
}

export async function mockListen(ev: string, cb: Listener) {
  const list = listeners.get(ev) ?? [];
  list.push(cb);
  listeners.set(ev, list);
  return () => listeners.set(ev, (listeners.get(ev) ?? []).filter((x) => x !== cb));
}

let picks = 0;
const demoFiles = ["D:/Podcast/E042/cam_wide.mp4", "D:/Podcast/E042/cam_anna.mp4", "D:/Podcast/E042/cam_boris.mp4", "D:/Podcast/E042/mic_anna.wav", "D:/Podcast/E042/mic_boris.wav"];
export async function mockPick() {
  return demoFiles[picks++ % demoFiles.length];
}
export async function mockSave(p: string) {
  return `D:/Podcast/E042/${p}`;
}

// ---------------------------------------------------------------- system

const reasons = {
  eco: ["CPU budget 2 of 8 threads (4 physical cores).", "GPU disabled for this profile; CPU inference."],
  balanced: ["CPU budget 4 of 8 threads (4 physical cores).", "CUDA selected: 3796 MB VRAM free."],
  performance: ["CPU budget 6 of 8 threads (4 physical cores).", "CUDA preferred; CPU fallback on failure."],
};

function profile(p: "eco" | "balanced" | "performance"): ProcessingParams {
  const base = {
    eco: { cpu_thread_budget: 2, threads_per_inference: 2, max_concurrent_tasks: 1, gpu_policy: "off", gpu_backend: null, whisper_model: "small-q5_1", transcription_overlap_s: 1, audio_block_samples: 4096, analysis_window_ms: 30, cache_budget_bytes: 512 * MB, memory_budget_bytes: 2 * GB, min_free_system_ram_bytes: 6.4 * GB, model_idle_unload_s: 30, proxy_height: 540, live_multicam_preview: false, max_preview_streams: 1 },
    balanced: { cpu_thread_budget: 4, threads_per_inference: 4, max_concurrent_tasks: 2, gpu_policy: "auto", gpu_backend: "cuda", whisper_model: "small-q5_1", transcription_overlap_s: 1.5, audio_block_samples: 16384, analysis_window_ms: 20, cache_budget_bytes: 2 * GB, memory_budget_bytes: 4 * GB, min_free_system_ram_bytes: 4 * GB, model_idle_unload_s: 120, proxy_height: 720, live_multicam_preview: true, max_preview_streams: 2 },
    performance: { cpu_thread_budget: 6, threads_per_inference: 4, max_concurrent_tasks: 2, gpu_policy: "prefer", gpu_backend: "cuda", whisper_model: "large-v3-turbo-q5_0", transcription_overlap_s: 2, audio_block_samples: 65536, analysis_window_ms: 20, cache_budget_bytes: 8 * GB, memory_budget_bytes: 12 * GB, min_free_system_ram_bytes: 2.67 * GB, model_idle_unload_s: 600, proxy_height: 1080, live_multicam_preview: true, max_preview_streams: 4 },
  }[p];
  return { profile: p, max_concurrent_inference: 1, transcription_chunk_s: 30, reasons: reasons[p], ...base } as ProcessingParams;
}

const settings: AppSettings = {
  profile: null,
  overrides: { cpu_threads: null, max_concurrent_tasks: null, gpu_policy: null, whisper_model: null, chunk_seconds: null, chunk_overlap_seconds: null, memory_budget_mb: null, cache_budget_mb: null, proxy_height: null, live_multicam_preview: null },
  processing_priority: "normal",
  low_priority_consent: false,
  ffmpeg_path: null,
  model_dir: null,
  cache_dir: null,
  detect_on_startup: true,
  update_channel: "stable",
  check_updates_on_start: true,
};

function system(): SystemInfo {
  const prof = settings.profile ?? "balanced";
  return {
    hardware: {
      os: "windows",
      os_version: "Windows 11 Home 24H2",
      cpu: { model: "Intel(R) Core(TM) i5-10300H CPU @ 2.50GHz", vendor: "GenuineIntel", arch: "x86_64", physical_cores: 4, logical_threads: 8, features: ["sse4.1", "avx", "avx2", "fma", "f16c"] },
      memory: { total_bytes: 32 * GB, available_bytes: 21.4 * GB },
      gpus: [
        { name: "NVIDIA GeForce GTX 1650 Ti", vendor: "nvidia", vram_total_bytes: 4096 * MB, vram_free_bytes: 3796 * MB, driver_version: "566.36", integrated: false, source: "nvidia-smi" },
        { name: "Intel(R) UHD Graphics", vendor: "intel", vram_total_bytes: 1024 * MB, vram_free_bytes: null, driver_version: "31.0.101.2125", integrated: true, source: "Win32_VideoController" },
      ],
      backends: [
        { backend: "cpu", available_on_system: true, compiled_in: true, note: "Always available (baseline)." },
        { backend: "cuda", available_on_system: true, compiled_in: true, note: "NVIDIA driver responded via nvidia-smi." },
        { backend: "vulkan", available_on_system: true, compiled_in: false, note: "Vulkan loader found." },
        { backend: "metal", available_on_system: false, compiled_in: false, note: "Metal is macOS-only." },
      ],
      storage: [{ mount: "C:\\", name: "NVMe SSD", total_bytes: 476 * GB, available_bytes: 182 * GB, removable: false }],
      detected_at_unix: Date.now() / 1000,
      warnings: [],
    },
    params: profile(prof),
    recommended: "balanced",
    all_profiles: [profile("eco"), profile("balanced"), profile("performance")],
    settings: structuredClone(settings),
    ffmpeg: "ffmpeg version 7.1 (bundled)",
    whisper_available: true,
    model_dir: "C:/Users/demo/AppData/Roaming/ClipFlow/data/models",
    cache_dir: "C:/Users/demo/AppData/Local/ClipFlow/cache",
    cache_size_bytes: 38 * MB,
    version: "0.1.0",
  };
}

// ---------------------------------------------------------------- tasks

const tasks: TaskInfo[] = [];
let nextId = 1;
const timers = new Map<number, ReturnType<typeof setInterval>>();

function submit(kind: string, title: string, ms: number, result: () => unknown, message = "Processing"): number {
  const t: TaskInfo = { id: nextId++, kind, title, state: "running", progress: 0, message, error: null, attempts: 1, max_retries: 0, created_at: Date.now() / 1000, started_at: Date.now() / 1000, finished_at: null, elapsed_ms: null, result: null };
  tasks.push(t);
  emit("task", { ...t });
  const start = performance.now();
  const timer = setInterval(() => {
    const f = Math.min(1, (performance.now() - start) / ms);
    t.progress = f;
    if (f >= 1) {
      clearInterval(timer);
      t.state = "completed";
      t.message = "Done";
      t.result = result();
      t.finished_at = Date.now() / 1000;
      t.elapsed_ms = Math.round(performance.now() - start);
    }
    emit("task", { ...t });
  }, 120);
  timers.set(t.id, timer);
  return t.id;
}

// ---------------------------------------------------------------- audio

const DUR = 2537.4; // 42 min podcast
const WIN = 0.1;
let envelope: number[] | null = null;
function demoEnvelope(): number[] {
  if (envelope) return envelope;
  let seed = 42;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
  const out: number[] = [];
  let t = 0;
  while (t < DUR) {
    const talk = 2 + rnd() * 9;
    for (let i = 0; i < talk / WIN; i++) out.push(-22 + rnd() * 8 - (rnd() < 0.08 ? 14 : 0));
    const pause = rnd() < 0.55 ? 0.15 + rnd() * 0.4 : 0.6 + rnd() * 2.6;
    for (let i = 0; i < pause / WIN; i++) out.push(-58 + rnd() * 5 + (rnd() < 0.1 ? 14 : 0));
    t += talk + pause;
  }
  return (envelope = out.slice(0, Math.round(DUR / WIN)));
}

function overview(points: number): number[] {
  const e = demoEnvelope();
  const step = e.length / points;
  return Array.from({ length: points }, (_, i) => {
    const sl = e.slice(Math.floor(i * step), Math.max(Math.floor((i + 1) * step), Math.floor(i * step) + 1));
    return sl.reduce((a, b) => a + b, 0) / sl.length;
  });
}

function percentile(v: number[], p: number) {
  const s = [...v].sort((a, b) => a - b);
  return s[Math.round((p / 100) * (s.length - 1))];
}

// Same algorithm as clipflow-core::silence::detect (simplified port for the demo).
function detect(p: SilenceParams): SilenceResult {
  const e = demoEnvelope();
  const floor = percentile(e, 10);
  const speech = percentile(e, 90);
  const th = p.auto_threshold ? Math.min(floor + p.auto_margin_db, speech - 10) : p.threshold_db;
  const runs: [number, number][] = [];
  let s = -1;
  e.forEach((d, i) => {
    if (d < th && s < 0) s = i;
    if (d >= th && s >= 0) {
      runs.push([s, i]);
      s = -1;
    }
  });
  if (s >= 0) runs.push([s, e.length]);
  const merged: [number, number][] = [];
  let breaths = 0;
  for (const r of runs) {
    const last = merged[merged.length - 1];
    if (last) {
      const gap = r[0] - last[1];
      const peak = Math.max(...e.slice(last[1], r[0]));
      const isBreath = gap * WIN * 1000 <= p.breath_max_ms && peak < th + p.breath_band_db;
      if (p.keep_breaths && isBreath) breaths++;
      else if (gap * WIN * 1000 <= p.merge_gap_ms) {
        last[1] = r[1];
        continue;
      }
    }
    merged.push([...r]);
  }
  const proposals: CutProposal[] = [];
  for (const [a, b] of merged) {
    if ((b - a) * WIN * 1000 < p.min_silence_ms) continue;
    const cs = a === 0 ? 0 : a * WIN + p.padding_ms / 1000;
    const ce = b >= e.length ? DUR : b * WIN - p.padding_ms / 1000;
    if (ce - cs < 0.05) continue;
    const mean = e.slice(a, b).reduce((x, y) => x + y, 0) / (b - a);
    proposals.push({ id: proposals.length, start_s: cs, end_s: ce, kind: "silence", mean_db: mean, confidence: 0.5 + Math.min(0.5, Math.max(0, (th - mean) / 24)), accepted: true });
  }
  return { duration_s: DUR, threshold_db: th, noise_floor_db: floor, speech_level_db: speech, proposals, total_cut_s: proposals.reduce((x, c) => x + c.end_s - c.start_s, 0), breaths_kept: breaths };
}

function turns(names: string[] = ["Anna", "Boris"]): SpeakerTurn[] {
  const out: SpeakerTurn[] = [];
  let t = 0;
  let i = 0;
  let seed = 9;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
  while (t < DUR) {
    const len = 0.6 + rnd() * 18;
    const overlap = rnd() < 0.05;
    const who = names[i % names.length];
    const other = names[(i + 1) % names.length];
    out.push({ start_s: t, end_s: Math.min(DUR, t + len), speaker: who, confidence: overlap ? 0.3 : 0.55 + rnd() * 0.45, overlap_with: overlap && other !== who ? [other] : [], manual: false });
    t += len + rnd() * 0.4;
    i++;
  }
  return out;
}

function decide(ts: SpeakerTurn[], cams: Camera[], r: MulticamRules, dur: number) {
  const wide = cams.find((c) => c.role.type === "wide")?.id;
  const close = (s: string) => cams.find((c) => c.role.type === "closeup" && c.role.speakers.includes(s))?.id;
  const shots: Shot[] = [];
  let cur = { start_s: 0, end_s: dur, camera_id: close(ts[0]?.speaker) ?? wide ?? cams[0].id, reason: "start", speaker: null } as Shot;
  for (const t of ts) {
    if (t.end_s - t.start_s < r.min_turn_s) continue;
    const cam = t.overlap_with.length ? (r.on_overlap === "wide" ? wide : undefined) : close(t.speaker) ?? wide;
    if (!cam || cam === cur.camera_id) continue;
    const cut = Math.max(t.start_s - r.lead_in_s, cur.start_s + r.min_shot_s);
    if (cut >= t.end_s || cut >= dur - 0.5) continue;
    cur.end_s = cut;
    shots.push(cur);
    cur = { start_s: cut, end_s: dur, camera_id: cam, reason: t.overlap_with.length ? "overlap" : "speaker", speaker: t.speaker };
  }
  shots.push(cur);
  const screen: [string, number][] = cams.map((c) => [c.id, shots.filter((s) => s.camera_id === c.id).reduce((a, s) => a + s.end_s - s.start_s, 0)]);
  return { shots, switches: shots.length - 1, average_shot_s: dur / shots.length, screen_time: screen, warnings: [] };
}

const models: ModelStatus[] = [
  ["tiny-q5_1", "Whisper Tiny (Q5_1)", 32152673, 150, 200, "Q5_1", "Poor", "Smoke tests and very weak machines only.", false],
  ["base-q5_1", "Whisper Base (Q5_1)", 59707625, 250, 300, "Q5_1", "Weak", "Eco fallback for machines with < 8 GB RAM.", false],
  ["small-q5_1", "Whisper Small (Q5_1)", 190085487, 600, 700, "Q5_1", "Usable", "Primary Balanced model under evaluation.", true],
  ["small-q8_0", "Whisper Small (Q8_0)", 264464607, 700, 800, "Q8_0", "Usable", "Slightly more accurate than Q5_1, more memory.", false],
  ["medium-q5_0", "Whisper Medium (Q5_0)", 539212467, 1300, 1500, "Q5_0", "Good", "Slow on CPU; prefer large-v3-turbo with a GPU.", false],
  ["large-v3-turbo-q5_0", "Whisper Large v3 Turbo (Q5_0)", 574041195, 1500, 1800, "Q5_0", "Best", "Performance profile with a supported GPU.", false],
].map(([id, display_name, size, ram, vram, q, sk, notes, inst]) => ({
  id, display_name, file_name: `ggml-${id}.bin`, size_bytes: size, sha256: "", est_ram_bytes: (ram as number) * MB, est_vram_bytes: (vram as number) * MB,
  quantization: q, slovak_quality: sk, license: "MIT", notes, installed: inst, path: inst ? `models/ggml-${id}.bin` : null,
})) as ModelStatus[];

const segs = [
  "Dobrý deň, vitajte pri ďalšej epizóde nášho podcastu.",
  "Dnes sa budeme rozprávať o strihaní videa na slabších počítačoch.",
  "Mnohí z vás píšu, že im Premiere pri dlhých nahrávkach seká.",
  "Presne preto sme začali hľadať spôsob, ako si prácu rozdeliť.",
  "Najprv necháme program nájsť ticho a navrhnúť strihy.",
  "Potom už len skontrolujeme návrhy a exportujeme ich do strižne.",
  "A čo multikamera? To býva na notebooku najťažšie.",
  "Rozhodnutia o strihu sa robia z mikrofónov, video sa vôbec nedekóduje.",
];

// ---------------------------------------------------------------- dispatcher

export async function mockCall<T>(cmd: string, a: any = {}): Promise<T> {
  await new Promise((r) => setTimeout(r, 30));
  const r = ((): unknown => {
    switch (cmd) {
      case "get_system":
      case "detect_hardware":
        return system();
      case "update_settings":
        Object.assign(settings, a.settings);
        return system();
      case "list_tasks":
        return tasks.map((t) => ({ ...t }));
      case "cancel_task": {
        const t = tasks.find((x) => x.id === a.id);
        if (t && t.state === "running") {
          clearInterval(timers.get(t.id));
          t.state = "cancelled";
          t.message = "Cancelled";
          emit("task", { ...t });
        }
        return true;
      }
      case "clear_finished_tasks":
        tasks.splice(0, tasks.length, ...tasks.filter((t) => t.state === "running" || t.state === "queued"));
        return null;
      case "model_host_status":
        return { loaded_model: null, backend: null, idle_s: null, last_load_ms: null, notes: [] };
      case "unload_model":
        return false;
      case "clear_cache":
        return 38 * MB;
      case "probe_media":
        return { path: a.path, duration_s: DUR, format: "mov,mp4", size_bytes: 3.1 * GB, audio: [{ index: 0, codec: "aac", channels: 2, sample_rate: 48000, language: null }], video: { codec: "h264", width: 3840, height: 2160, fps_num: 25, fps_den: 1, start_timecode: null } };
      case "start_audio_analysis":
        return submit("audio_analysis", `Analyze audio · ${a.audio.path.split("/").pop()}`, 2200, () => ({
          envelope_key: "demo", duration_s: DUR, window_ms: 100, overview: overview(1600),
          media: { path: a.audio.path, duration_s: DUR, format: "mov,mp4", size_bytes: 3.1 * GB, audio: [{ index: 0, codec: "aac", channels: 2, sample_rate: 48000, language: null }], video: { codec: "h264", width: 3840, height: 2160, fps_num: 25, fps_den: 1, start_timecode: null } },
        }), "Analyzing audio");
      case "detect_silence":
        return detect(a.params);
      case "export_silence":
      case "export_multicam":
        return a.req.output;
      case "export_srt":
        return a.output;
      case "start_transcription":
        return submit("transcription", `Transcribe · ${a.req.audio.path.split("/").pop()}`, 4000, () => ({
          segments: segs.map((text, i) => {
            const ws = text.split(" ");
            const step = 5.6 / ws.length;
            return { start_s: i * 6.2, end_s: i * 6.2 + 5.6, text, confidence: 0.82 + (i % 3) * 0.05, speaker: null,
              words: ws.map((w, k) => ({ start_s: i * 6.2 + k * step, end_s: i * 6.2 + (k + 0.85) * step, text: w, probability: 0.9 })) };
          }),
          language: "sk", model: "small-q5_1", backend: "cuda", chunks_total: 86, chunks_skipped_silent: 3, chunks_resumed: 0, audio_s: DUR, inference_s: 0, speed_factor: 0,
        }), "Transcribing");
      case "list_models":
        return models;
      case "download_model": {
        const m = models.find((x) => x.id === a.id)!;
        return submit("model_download", `Download · ${m.display_name}`, 3500, () => {
          m.installed = true;
          return {};
        }, "Downloading");
      }
      case "delete_model":
        models.find((x) => x.id === a.id)!.installed = false;
        return null;
      case "start_mic_diarization": {
        const ts = turns(a.mics.map((m: any) => m.speaker));
        return submit("diarization", "Speaker activity (microphones)", 2500, () => ({ turns: ts, duration_s: DUR, stats: [["Anna", 1180], ["Boris", 1103]] }), "Analyzing microphones");
      }
      case "start_sync_analysis":
        return submit("sync_analysis", "Sync analysis", 1500, () => ({ offset_s: 1.84, confidence: 0.91, resolution_s: 0.02 }), "Correlating");
      case "decide_multicam":
        return decide(a.turns, a.cameras, a.rules, a.durationS ?? a.duration_s);
      case "start_proxy":
        return submit("proxy_generation", `Proxy 720p · ${String(a.path).split("/").pop()}`, 3000, () => ({ proxy: "proxy.mp4", cached: false }), "Encoding proxy");
      case "start_benchmark":
        return submit("benchmark", "Benchmark", 3000, () => null, "Running");
      case "list_benchmarks":
        return [];
      case "resources":
        return null;
      case "check_update":
        return { version: "0.2.0-beta.4", current: "0.1.0", notes: "Resolve live link\nStyled captions", date: null, channel: settings.update_channel };
      case "install_update":
        throw new Error("Updates are installed by the desktop app.");
      case "live_disconnect":
        return null;
      case "live_status":
        return demoEditor;
      case "live_audio_tracks":
        return [{ track: 1, files: ["zoom_h6.wav"] }, { track: 2, files: ["zoom_h6.wav"] }, { track: 3, files: ["cam_wide.mp4"] }];
      case "live_timeline":
        return mockCall("import_editor_timeline", {});
      case "start_live_audio":
        return mockCall("start_audio_analysis", { audio: { path: "Podcast E42 (timeline mix)" } });
      case "live_apply_cuts":
        return { timeline: "Podcast E42 · ClipFlow cuts", pieces: 452, skipped: 0 };
      case "live_build_multicam":
        return { timeline: "Podcast E42 · ClipFlow multicam", pieces: 238, shots_without_media: 0 };
      case "live_add_captions":
        return { added: (a.captions ?? []).length, styled: (a.captions ?? []).length, track: 4 };
      case "caption_presets":
        return { presets: captionPresets(), fonts: ["Montserrat", "Poppins", "Inter", "Bebas Neue", "Roboto", "Open Sans", "Anton", "Lato"] };
      case "build_captions":
        return buildCaptions(a.segments, a.layout);
      case "export_captions":
        return a.req.output;
      case "bridge_status":
        return { inbox: "C:/Users/demo/ClipFlow/bridge/inbox", outbox: "C:/Users/demo/ClipFlow/bridge/outbox", latest: "C:/Users/demo/ClipFlow/bridge/inbox/Podcast E42_1795950000.fcpxml", latest_age_s: 240, resolve_scripts_dir: "C:/Users/demo/AppData/Roaming/Blackmagic Design/DaVinci Resolve/Support/Fusion/Scripts/Edit", resolve_scripts_installed: true, premiere_extension_dir: "C:/Users/demo/AppData/Roaming/Adobe/CEP/extensions/com.clipflow.premiere", premiere_extension_installed: demoEditor.editor === "premiere" };
      case "install_premiere_extension":
        return "C:/Users/demo/AppData/Roaming/Adobe/CEP/extensions/com.clipflow.premiere";
      case "install_resolve_scripts":
        return "C:/Users/demo/AppData/Roaming/Blackmagic Design/DaVinci Resolve/Support/Fusion/Scripts/Edit";
      case "bridge_output_path":
        return `C:/Users/demo/ClipFlow/bridge/outbox/${a.name}.${a.ext}`;
      case "import_editor_timeline":
        return {
          timeline: { name: "Podcast E42", format: "FCPXML (DaVinci Resolve)", duration_s: DUR, clips: [], warnings: [] },
          cameras: [
            { id: "v1", name: "V1 · cam_wide.mp4", media_path: "D:/Podcast/E042/cam_wide.mp4", role: { type: "wide" }, sync_offset_s: 0 },
            { id: "v2", name: "V2 · cam_anna.mp4", media_path: "D:/Podcast/E042/cam_anna.mp4", role: { type: "closeup", speakers: ["Speaker 1"] }, sync_offset_s: 3.12 },
            { id: "v3", name: "V3 · cam_boris.mp4", media_path: "D:/Podcast/E042/cam_boris.mp4", role: { type: "closeup", speakers: ["Speaker 2"] }, sync_offset_s: -1.48 },
          ],
          mics: [
            { speaker: "Speaker 1", path: "D:/Podcast/E042/zoom_h6.wav", channel: 0, offset_s: 0.52, track: 1 },
            { speaker: "Speaker 2", path: "D:/Podcast/E042/zoom_h6.wav", channel: 1, offset_s: 0.52, track: 2 },
          ],
          warnings: [],
        };
    }
    throw new Error(`demo backend: unknown command ${cmd}`);
  })();
  return r as T;
}

// Preview the Premiere link with ?editor=premiere.
const demoEditor = {
  editor: (typeof location !== "undefined" && new URLSearchParams(location.search).get("editor") === "premiere" ? "premiere" : "resolve") as "resolve" | "premiere",
  time: Date.now() / 1000, project: "Podcast", timeline: "Podcast E42", version: "1", busy: false,
};

// Fake resource stream.
if (typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window)) {
  let t = 0;
  setInterval(() => {
    t++;
    const busy = tasks.some((x) => x.state === "running");
    emit("resources", {
      process_rss_bytes: (busy ? 610 : 142) * MB + Math.sin(t / 3) * 12 * MB,
      process_cpu_percent: busy ? 290 + Math.sin(t) * 40 : 1.5 + Math.random(),
      system_cpu_percent: busy ? 48 + Math.sin(t) * 6 : 9 + Math.random() * 3,
      system_total_bytes: 32 * GB,
      system_available_bytes: 21.4 * GB - (busy ? 0.6 * GB : 0),
      pressure: "normal",
    });
  }, 1000);
}

// ---------------------------------------------------------------- captions (demo port)

function captionPresets() {
  const base = { bold: false, uppercase: false, text_color: "#FFFFFF", highlight_color: null, outline_color: "#000000", outline_width: 2, shadow: 1, box_color: null, position: "bottom", margin_percent: 7, aspect: "landscape" };
  const yt = { max_chars_per_line: 42, max_lines: 2, max_words: null, min_duration_s: 1, max_duration_s: 6, max_cps: 17, pause_break_s: 0.7, min_gap_s: 0.08, keep_short_words_together: true };
  const reels = { ...yt, max_chars_per_line: 18, max_lines: 1, max_words: 3, min_duration_s: 0.4, max_duration_s: 2.5, max_cps: 25, pause_break_s: 0.4 };
  return [
    { id: "reels_bold", name: "Reels · Bold", description: "Big uppercase words, spoken word highlighted in yellow.", style: { ...base, font_family: "Montserrat", font_size: 86, bold: true, uppercase: true, highlight_color: "#FFE14D", outline_width: 6, shadow: 0, position: "middle", margin_percent: 0, aspect: "portrait" }, layout: reels },
    { id: "reels_box", name: "Reels · Box", description: "Two short lines on a dark box, highlight in green.", style: { ...base, font_family: "Poppins", font_size: 64, bold: true, highlight_color: "#4ADE80", outline_width: 0, shadow: 0, box_color: "#000000B3", margin_percent: 22, aspect: "portrait" }, layout: { ...reels, max_chars_per_line: 22, max_lines: 2, max_words: 6 } },
    { id: "reels_one_word", name: "Reels · One word", description: "One word at a time, condensed display font.", style: { ...base, font_family: "Bebas Neue", font_size: 140, uppercase: true, outline_width: 5, shadow: 2, position: "middle", margin_percent: 0, aspect: "portrait" }, layout: { ...reels, max_words: 1, max_chars_per_line: 14 } },
    { id: "youtube_classic", name: "YouTube · Classic", description: "Two lines at the bottom, outline and soft shadow.", style: { ...base, font_family: "Inter", font_size: 46 }, layout: yt },
    { id: "youtube_box", name: "YouTube · Box", description: "Broadcast-style captions on a translucent box.", style: { ...base, font_family: "Roboto", font_size: 44, outline_width: 0, shadow: 0, box_color: "#000000A6" }, layout: yt },
    { id: "podcast_minimal", name: "Podcast · Minimal", description: "Single calm line, ideal for long interviews.", style: { ...base, font_family: "Open Sans", font_size: 40, text_color: "#F1F1F1", outline_width: 1.5 }, layout: { ...yt, max_lines: 1, max_chars_per_line: 48 } },
  ];
}

const ONE = new Set(["v", "s", "z", "k", "a", "i", "o", "u", "V", "S", "Z", "K", "A", "I", "O", "U"]);
function buildCaptions(segments: any[], l: any) {
  const words = segments.flatMap((s) => s.words ?? []);
  const units: any[][] = [];
  let pend: any[] = [];
  for (const w of words) {
    pend.push(w);
    if (!(l.keep_short_words_together && ONE.has(w.text))) { units.push(pend); pend = []; }
  }
  if (pend.length) units.push(pend);
  const txt = (u: any[]) => u.map((w) => w.text).join(" ");
  const caps: any[] = [];
  let cur: any[][] = [];
  const flush = () => {
    if (!cur.length) return;
    const all = cur.map(txt).join(" ");
    let lines = [all];
    let split = cur.length;
    if (all.length > l.max_chars_per_line && l.max_lines > 1) {
      let best = 1e9;
      for (let k = 1; k < cur.length; k++) {
        const a = cur.slice(0, k).map(txt).join(" "), b = cur.slice(k).map(txt).join(" ");
        if (a.length <= l.max_chars_per_line && b.length <= l.max_chars_per_line && Math.abs(a.length - b.length) < best) { best = Math.abs(a.length - b.length); split = k; lines = [a, b]; }
      }
    }
    const ws = cur.flatMap((u, i) => u.map((w) => ({ start_s: w.start_s, end_s: w.end_s, text: w.text, line: i < split ? 0 : 1 })));
    caps.push({ start_s: ws[0].start_s, end_s: ws[ws.length - 1].end_s, lines, words: ws, speaker: null });
    cur = [];
  };
  for (const u of units) {
    if (cur.length) {
      const trial = [...cur, u];
      const nWords = trial.flat().length;
      const lu = cur[cur.length - 1];
      const lastEnd = lu[lu.length - 1].end_s;
      const fits = (() => {
        const all = trial.map(txt).join(" ");
        if (all.length <= l.max_chars_per_line) return true;
        if (l.max_lines < 2) return false;
        for (let k = 1; k < trial.length; k++) {
          if (trial.slice(0, k).map(txt).join(" ").length <= l.max_chars_per_line && trial.slice(k).map(txt).join(" ").length <= l.max_chars_per_line) return true;
        }
        return false;
      })();
      const sentence = /[.?!]$/.test(lu[lu.length - 1].text);
      const tooLong = u[u.length - 1].end_s - cur[0][0].start_s > l.max_duration_s;
      if ((l.max_words && nWords > l.max_words) || !fits || tooLong || sentence || u[0].start_s - lastEnd > l.pause_break_s) flush();
    }
    cur.push(u);
  }
  flush();
  for (let i = 0; i < caps.length; i++) {
    const next = caps[i + 1]?.start_s ?? Infinity;
    caps[i].end_s = Math.min(Math.max(caps[i].end_s, caps[i].start_s + l.min_duration_s), next - l.min_gap_s);
  }
  return caps;
}
