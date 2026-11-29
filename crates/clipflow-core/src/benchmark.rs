//! Development benchmarks.
//!
//! Every number is measured on the machine running the benchmark — nothing
//! is estimated. Each stage records wall time, processing speed relative to
//! audio duration, peak RSS, mean CPU, and *heartbeat delay* (how late a
//! 16 ms ticker thread wakes up while the stage runs — a proxy for how much
//! the work would make a UI stutter). During transcription NVIDIA GPU
//! utilisation and VRAM are sampled through `nvidia-smi` when available.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::chunking::{self, ChunkPlan};
use crate::diarization::{self, MicActivityParams, SpeakerTurn};
use crate::hardware::{self, HardwareInfo};
use crate::media::{AudioSelect, Ffmpeg, SyntheticSpeech, ANALYSIS_SAMPLE_RATE};
use crate::multicam::{self, Camera, CameraRole, MulticamRules};
use crate::profiles::ProcessingParams;
use crate::resources::ResourceMonitor;
use crate::silence::{self, ActivityEnvelope, SilenceParams};
use crate::transcription::{self, ModelHost, TranscribeJob, TranscribeOptions};
use crate::util::{run_probe, unix_now};
use crate::Result;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StageResult {
    pub name: String,
    pub wall_ms: f64,
    /// Seconds of audio processed (if applicable).
    pub audio_s: Option<f64>,
    /// audio_s / wall seconds — "x realtime", measured.
    pub speed_x: Option<f64>,
    pub peak_rss_mb: f64,
    pub rss_growth_mb: f64,
    pub mean_cpu_percent: f32,
    pub max_heartbeat_delay_ms: f64,
    pub gpu_util_percent_max: Option<f32>,
    pub vram_used_mb_max: Option<f32>,
    pub notes: Vec<String>,
    pub skipped: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchReport {
    pub clipflow_version: String,
    pub created_unix: u64,
    pub label: String,
    pub hardware: HardwareInfo,
    pub params: ProcessingParams,
    pub whisper_compiled: bool,
    pub stages: Vec<StageResult>,
}

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub label: String,
    /// Real media file for decode / transcription stages.
    pub input: Option<PathBuf>,
    /// Length of the synthetic signal for the DSP stages.
    pub synthetic_s: f64,
    pub model_path: Option<PathBuf>,
    pub model_id: String,
    /// Transcribe at most this many seconds of `input`.
    pub transcribe_s: f64,
    pub language: Option<String>,
    pub ffmpeg: Option<PathBuf>,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            label: "dev".into(),
            input: None,
            synthetic_s: 3600.0,
            model_path: None,
            model_id: "small-q5_1".into(),
            transcribe_s: 120.0,
            language: Some("sk".into()),
            ffmpeg: None,
        }
    }
}

/// Samples resources on helper threads while a stage runs.
struct Sampler {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
    data: Arc<Mutex<SampleData>>,
    start_rss: f64,
}

#[derive(Default)]
struct SampleData {
    peak_rss: u64,
    cpu_sum: f32,
    cpu_n: u32,
    max_delay_ms: f64,
    gpu_util: Option<f32>,
    vram: Option<f32>,
}

impl Sampler {
    fn start(params: &ProcessingParams, monitor: Arc<ResourceMonitor>, gpu: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let data = Arc::new(Mutex::new(SampleData::default()));
        let start_rss = monitor.snapshot(params).process_rss_bytes as f64;
        let mut handles = Vec::new();
        {
            let (stop, data, p) = (stop.clone(), data.clone(), params.clone());
            handles.push(std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let s = monitor.snapshot(&p);
                    let mut d = data.lock();
                    d.peak_rss = d.peak_rss.max(s.process_rss_bytes);
                    d.cpu_sum += s.process_cpu_percent;
                    d.cpu_n += 1;
                    drop(d);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }));
        }
        {
            let (stop, data) = (stop.clone(), data.clone());
            handles.push(std::thread::spawn(move || {
                let tick = Duration::from_millis(16);
                while !stop.load(Ordering::Relaxed) {
                    let t = Instant::now();
                    std::thread::sleep(tick);
                    let late = t.elapsed().saturating_sub(tick).as_secs_f64() * 1000.0;
                    let mut d = data.lock();
                    d.max_delay_ms = d.max_delay_ms.max(late);
                }
            }));
        }
        if gpu {
            let (stop, data) = (stop.clone(), data.clone());
            handles.push(std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(out) = run_probe(
                        "nvidia-smi",
                        &["--query-gpu=utilization.gpu,memory.used", "--format=csv,noheader,nounits"],
                        Duration::from_secs(2),
                    ) {
                        let mut it = out.lines().next().unwrap_or("").split(',').map(|s| s.trim().parse::<f32>().ok());
                        let (u, m) = (it.next().flatten(), it.next().flatten());
                        let mut d = data.lock();
                        if let Some(u) = u {
                            d.gpu_util = Some(d.gpu_util.unwrap_or(0.0).max(u));
                        }
                        if let Some(m) = m {
                            d.vram = Some(d.vram.unwrap_or(0.0).max(m));
                        }
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }));
        }
        Self { stop, handles, data, start_rss }
    }

    fn finish(self, mut r: StageResult) -> StageResult {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.handles {
            let _ = h.join();
        }
        let d = self.data.lock();
        r.peak_rss_mb = d.peak_rss as f64 / 1_048_576.0;
        r.rss_growth_mb = (d.peak_rss as f64 - self.start_rss).max(0.0) / 1_048_576.0;
        r.mean_cpu_percent = if d.cpu_n > 0 { d.cpu_sum / d.cpu_n as f32 } else { 0.0 };
        r.max_heartbeat_delay_ms = d.max_delay_ms;
        r.gpu_util_percent_max = d.gpu_util;
        r.vram_used_mb_max = d.vram;
        r
    }
}

fn skipped(name: &str, why: impl Into<String>) -> StageResult {
    StageResult { name: name.into(), skipped: Some(why.into()), ..Default::default() }
}

/// Run all stages. `progress(stage_name, fraction)` is called between stages.
pub fn run(
    cfg: &BenchConfig,
    params: &ProcessingParams,
    hw: Option<HardwareInfo>,
    host: &ModelHost,
    cancel: &Arc<AtomicBool>,
    mut progress: impl FnMut(&str, f32),
) -> Result<BenchReport> {
    let monitor = Arc::new(ResourceMonitor::new());
    let mut stages = Vec::new();
    let total_stages = 8.0;
    let step = |name: &str, i: f32, progress: &mut dyn FnMut(&str, f32)| progress(name, i / total_stages);

    macro_rules! stage {
        ($name:expr, $gpu:expr, $body:expr) => {{
            if cancel.load(Ordering::Relaxed) {
                return Err(crate::CoreError::Cancelled);
            }
            let s = Sampler::start(params, monitor.clone(), $gpu);
            let t = Instant::now();
            let mut r: StageResult = $body;
            r.name = $name.into();
            r.wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            if let Some(a) = r.audio_s {
                if r.wall_ms > 0.0 {
                    r.speed_x = Some(a / (r.wall_ms / 1000.0));
                }
            }
            s.finish(r)
        }};
    }

    // 1. Hardware detection
    step("Hardware detection", 0.0, &mut progress);
    let detected: HardwareInfo;
    stages.push(stage!("hardware_detection", false, {
        let h = hardware::detect();
        let r = StageResult { notes: h.warnings.clone(), ..Default::default() };
        detected = h;
        r
    }));
    let hw = hw.unwrap_or(detected);

    // 2. Synthetic DSP: streaming envelope over a long signal (constant RAM).
    step("DSP envelope (synthetic)", 1.0, &mut progress);
    let env: ActivityEnvelope;
    stages.push(stage!("dsp_envelope_synthetic", false, {
        let mut src = SyntheticSpeech::new(cfg.synthetic_s, ANALYSIS_SAMPLE_RATE);
        let e = silence::analyze(&mut src, params.analysis_window_ms, params.audio_block_samples, cfg.synthetic_s, cancel, |_| {})?;
        let r = StageResult {
            audio_s: Some(cfg.synthetic_s),
            notes: vec![format!("{} windows, envelope {:.1} KB", e.db.len(), e.db.len() as f64 * 4.0 / 1024.0)],
            ..Default::default()
        };
        env = e;
        r
    }));

    // 3. Silence detection on the envelope (parameter tweak path).
    step("Silence detection", 2.0, &mut progress);
    stages.push(stage!("silence_detection", false, {
        let mut n = 0;
        for _ in 0..10 {
            n = silence::detect(&env, &SilenceParams::default()).proposals.len();
        }
        StageResult { audio_s: Some(cfg.synthetic_s * 10.0), notes: vec![format!("{n} cut proposals; run 10×")], ..Default::default() }
    }));

    // 4. Real media decode + analysis.
    step("Media decode", 3.0, &mut progress);
    let ff = Ffmpeg::locate(cfg.ffmpeg.as_deref()).ok();
    let mut media_env = None;
    let mut media_duration = 0.0;
    stages.push(match (&cfg.input, &ff) {
        (None, _) => skipped("media_decode_analysis", "no --input file given"),
        (_, None) => skipped("media_decode_analysis", "FFmpeg not found"),
        (Some(input), Some(ff)) => stage!("media_decode_analysis", false, {
            let info = ff.probe(input)?;
            media_duration = info.duration_s;
            let mut reader = ff.open_audio(input, &AudioSelect::default())?;
            let e = silence::analyze(&mut reader, params.analysis_window_ms, params.audio_block_samples, info.duration_s, cancel, |_| {})?;
            media_env = Some(e);
            StageResult { audio_s: Some(info.duration_s), notes: vec![format!("{} ({:.1} MB)", info.format, info.size_bytes as f64 / 1e6)], ..Default::default() }
        }),
    });

    // 5. Chunk planning + multicam decisions on one hour of synthetic turns.
    step("Multicam decisions", 4.0, &mut progress);
    stages.push(stage!("chunking_and_multicam", false, {
        let chunks = chunking::plan(env.duration_s(), ChunkPlan::new(params.transcription_chunk_s as f64, params.transcription_overlap_s as f64), Some(&env));
        let turns = synthetic_turns(3600.0);
        let cams = synthetic_cameras();
        let plan = multicam::decide(&turns, &cams, &MulticamRules::default(), &[], 3600.0)?;
        StageResult {
            audio_s: Some(3600.0),
            notes: vec![format!("{} chunks ({} silent); {} turns → {} shots", chunks.len(), chunks.iter().filter(|c| c.silent).count(), turns.len(), plan.shots.len())],
            ..Default::default()
        }
    }));

    // 6. DSP diarization (mic activity).
    step("Diarization (mic activity)", 5.0, &mut progress);
    stages.push(stage!("diarization_mic_activity", false, {
        let mut other = env.clone();
        other.db.rotate_right(260); // second "mic" talks in the pauses
        let turns = diarization::mic_activity(&[("host".into(), &env), ("guest".into(), &other)], &MicActivityParams::default())?;
        StageResult { audio_s: Some(env.duration_s()), notes: vec![format!("{} turns", turns.len())], ..Default::default() }
    }));

    // 7 + 8. Model load and transcription.
    step("Model load", 6.0, &mut progress);
    let have_model = cfg.model_path.as_ref().map(|p| p.exists()).unwrap_or(false);
    // Measure a cold load: release whatever the host currently holds.
    host.unload();
    let gpu = params.gpu_backend;
    if !transcription::engine_available() {
        stages.push(skipped("model_load", "built without the whisper feature"));
        stages.push(skipped("transcription", "built without the whisper feature"));
    } else if !have_model {
        stages.push(skipped("model_load", "no --model file given"));
        stages.push(skipped("transcription", "no --model file given"));
    } else {
        let model = cfg.model_path.clone().unwrap();
        stages.push(stage!("model_load", gpu.is_some(), {
            host.with_engine(&model, gpu, |_| Ok(()))?;
            let st = host.status();
            StageResult {
                notes: vec![format!("{} on {:?}", st.loaded_model.unwrap_or_default(), st.backend)]
                    .into_iter()
                    .chain(st.notes)
                    .collect(),
                ..Default::default()
            }
        }));
        step("Transcription", 7.0, &mut progress);
        stages.push(match (&cfg.input, &ff) {
            (Some(input), Some(ff)) => stage!("transcription", gpu.is_some(), {
                let limit = if media_duration > 0.0 { media_duration.min(cfg.transcribe_s) } else { cfg.transcribe_s };
                let mut reader = ff.open_audio(input, &AudioSelect { duration_s: Some(limit), ..Default::default() })?;
                let t = transcription::transcribe(
                    TranscribeJob {
                        source: &mut reader,
                        source_offset_s: 0.0,
                        duration_s: limit,
                        plan: ChunkPlan::new(params.transcription_chunk_s as f64, params.transcription_overlap_s as f64),
                        envelope: None,
                        host: &host,
                        model_path: &model,
                        model_id: &cfg.model_id,
                        gpu,
                        options: TranscribeOptions { language: cfg.language.clone(), threads: params.threads_per_inference, initial_prompt: None },
                        journal: None,
                        cancel: cancel.clone(),
                    },
                    |_, _| {},
                )?;
                let preview: String = t.segments.iter().take(3).map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
                let words: Vec<String> = t.segments.iter().flat_map(|s| s.words.iter()).take(6).map(|w| format!("{}@{:.2}", w.text, w.start_s)).collect();
                let word_count: usize = t.segments.iter().map(|s| s.words.len()).sum();
                StageResult {
                    audio_s: Some(limit),
                    notes: vec![
                        format!("backend {:?}, {} threads, {} segments", t.backend, params.threads_per_inference, t.segments.len()),
                        format!("inference speed {:.2}× realtime (measured)", t.speed_factor),
                        format!("sample: {}", preview.chars().take(160).collect::<String>()),
                        format!("{word_count} timed words: {}", words.join(" ")),
                    ],
                    ..Default::default()
                }
            }),
            _ => skipped("transcription", "needs --input and FFmpeg"),
        });
    }
    let _ = media_env;
    progress("Done", 1.0);
    Ok(BenchReport {
        clipflow_version: env!("CARGO_PKG_VERSION").into(),
        created_unix: unix_now(),
        label: cfg.label.clone(),
        hardware: hw,
        params: params.clone(),
        whisper_compiled: transcription::engine_available(),
        stages,
    })
}

fn synthetic_turns(duration: f64) -> Vec<SpeakerTurn> {
    let mut v = Vec::new();
    let (mut t, mut i) = (0.0, 0usize);
    while t < duration {
        let len = 0.5 + ((i * 7919) % 23) as f64 * 0.9;
        v.push(SpeakerTurn {
            start_s: t,
            end_s: (t + len).min(duration),
            speaker: ["anna", "boris", "unknown"][i % 3].into(),
            confidence: 0.4 + ((i * 31) % 6) as f32 * 0.1,
            overlap_with: if i % 17 == 0 { vec!["boris".into()] } else { vec![] },
            manual: false,
        });
        t += len;
        i += 1;
    }
    v
}

fn synthetic_cameras() -> Vec<Camera> {
    vec![
        Camera { id: "wide".into(), name: "Wide".into(), media_path: "wide.mp4".into(), role: CameraRole::Wide, sync_offset_s: 0.0 },
        Camera { id: "a".into(), name: "A".into(), media_path: "a.mp4".into(), role: CameraRole::Closeup { speakers: vec!["anna".into()] }, sync_offset_s: 0.0 },
        Camera { id: "b".into(), name: "B".into(), media_path: "b.mp4".into(), role: CameraRole::Closeup { speakers: vec!["boris".into()] }, sync_offset_s: 0.0 },
    ]
}

/// Save `<label>-<profile>-<time>.json` and `.md` into `dir`; returns the JSON path.
pub fn save(r: &BenchReport, dir: &std::path::Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stem = format!("{}-{:?}-{}", r.label, r.params.profile, r.created_unix).to_lowercase();
    let json = dir.join(format!("{stem}.json"));
    std::fs::write(&json, serde_json::to_vec_pretty(r)?)?;
    crate::util::write_text(&json.with_extension("md"), &to_markdown(r))?;
    Ok(json)
}

/// Human-readable Markdown summary.
pub fn to_markdown(r: &BenchReport) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let h = &r.hardware;
    let _ = writeln!(s, "# ClipFlow benchmark — {}\n", r.label);
    let _ = writeln!(s, "- CPU: {} ({} threads, {} cores)", h.cpu.model, h.cpu.logical_threads, h.cpu.physical_cores.map(|c| c.to_string()).unwrap_or("?".into()));
    let _ = writeln!(s, "- RAM: {:.1} GB", h.memory.total_bytes as f64 / 1_073_741_824.0);
    for g in &h.gpus {
        let _ = writeln!(s, "- GPU: {} ({})", g.name, g.vram_total_bytes.map(|v| format!("{} MB VRAM", v / 1_048_576)).unwrap_or("VRAM unknown".into()));
    }
    let _ = writeln!(s, "- OS: {} {}", h.os, h.os_version);
    let _ = writeln!(
        s,
        "- Profile: {:?} — {} CPU threads, GPU {:?}, model {}, whisper compiled: {}\n",
        r.params.profile, r.params.cpu_thread_budget, r.params.gpu_backend, r.params.whisper_model, r.whisper_compiled
    );
    s.push_str("| Stage | Wall | Speed | Peak RSS | RSS growth | CPU | Heartbeat delay | GPU / VRAM | Notes |\n|---|---:|---:|---:|---:|---:|---:|---|---|\n");
    for st in &r.stages {
        if let Some(why) = &st.skipped {
            let _ = writeln!(s, "| {} | – | – | – | – | – | – | – | skipped: {} |", st.name, why);
            continue;
        }
        let gpu = match (st.gpu_util_percent_max, st.vram_used_mb_max) {
            (Some(u), Some(v)) => format!("{u:.0}% / {v:.0} MB"),
            _ => "–".into(),
        };
        let _ = writeln!(
            s,
            "| {} | {:.0} ms | {} | {:.0} MB | {:.1} MB | {:.0}% | {:.1} ms | {} | {} |",
            st.name,
            st.wall_ms,
            st.speed_x.map(|x| format!("{x:.1}×")).unwrap_or("–".into()),
            st.peak_rss_mb,
            st.rss_growth_mb,
            st.mean_cpu_percent,
            st.max_heartbeat_delay_ms,
            gpu,
            st.notes.join("; ").replace('|', "/")
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{resolve, PerformanceProfile};

    #[test]
    fn quick_benchmark_runs() {
        let hw = HardwareInfo::fallback();
        let p = resolve(PerformanceProfile::Balanced, &hw, &Default::default());
        let cfg = BenchConfig { synthetic_s: 120.0, ..Default::default() };
        let host = ModelHost::new(transcription::default_factory());
        let r = run(&cfg, &p, Some(hw), &host, &Arc::new(AtomicBool::new(false)), |_, _| {}).unwrap();
        assert!(r.stages.iter().any(|s| s.name == "dsp_envelope_synthetic" && s.speed_x.unwrap_or(0.0) > 1.0));
        assert!(to_markdown(&r).contains("| silence_detection |"));
    }
}
