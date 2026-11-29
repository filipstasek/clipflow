//! ClipFlow desktop shell: exposes the core to the UI as Tauri commands.
//!
//! Commands either return quickly (pure computations on cached data, such as
//! re-running silence detection with new parameters) or submit a background
//! task and return its id immediately. Heavy work never runs on the UI thread.

mod state;

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use clipflow_core::benchmark::{self, BenchConfig};
use clipflow_core::chunking::ChunkPlan;
use clipflow_core::diarization::{self, MicActivityParams, SpeakerTurn};
use clipflow_core::editor_import;
use clipflow_core::captions;
use clipflow_core::export::{self, ExportTarget, SourceMedia, Timeline};
use clipflow_core::hardware::{self, HardwareInfo};
use clipflow_core::media::{AudioSelect, MediaInfo};
use clipflow_core::models::{self, ModelStatus};
use clipflow_core::multicam::{self, Camera, ManualOverride, MulticamPlan, MulticamRules, Shot};
use clipflow_core::profiles::{self, PerformanceProfile, ProcessingParams};
use clipflow_core::resources::ResourceSnapshot;
use clipflow_core::settings::AppSettings;
use clipflow_core::silence::{self, ActivityEnvelope, CutProposal, SilenceParams, SilenceResult};
use clipflow_core::sync;
use clipflow_core::tasks::{TaskContext, TaskId, TaskInfo, TaskKind, TaskSpec};
use clipflow_core::transcription::{self, HostStatus, Journal, Segment, TranscribeJob, TranscribeOptions};
use clipflow_core::{CoreError, Result as CoreResult};
use tauri::{Emitter, Manager, State};

use state::{envelope_key, AppState, Shared};

type Cmd<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- system

#[derive(Serialize)]
struct SystemInfo {
    hardware: HardwareInfo,
    params: ProcessingParams,
    recommended: PerformanceProfile,
    all_profiles: Vec<ProcessingParams>,
    settings: AppSettings,
    ffmpeg: Option<String>,
    whisper_available: bool,
    model_dir: PathBuf,
    cache_dir: PathBuf,
    cache_size_bytes: u64,
    version: &'static str,
}

fn system_info(s: &AppState) -> SystemInfo {
    let hw = s.hardware.read().clone();
    let settings = s.settings.read().clone();
    let all_profiles = [PerformanceProfile::Eco, PerformanceProfile::Balanced, PerformanceProfile::Performance]
        .into_iter()
        .map(|p| profiles::resolve(p, &hw, &settings.overrides))
        .collect();
    let cache = s.cache();
    SystemInfo {
        recommended: profiles::recommend(&hw),
        hardware: hw,
        params: s.params.read().clone(),
        all_profiles,
        model_dir: s.dirs.models(&settings),
        cache_dir: cache.dir().to_path_buf(),
        cache_size_bytes: cache.total_size(),
        settings,
        ffmpeg: s.ffmpeg.read().as_ref().map(|f| f.version.clone()),
        whisper_available: transcription::engine_available(),
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[tauri::command]
fn get_system(state: State<'_, Shared>) -> SystemInfo {
    system_info(&state)
}

#[tauri::command]
async fn detect_hardware(state: State<'_, Shared>) -> Cmd<SystemInfo> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        *s.hardware.write() = hardware::detect();
        s.refresh_params();
        system_info(&s)
    })
    .await
    .map_err(err)
}

#[tauri::command]
fn update_settings(state: State<'_, Shared>, settings: AppSettings) -> Cmd<SystemInfo> {
    settings.save(&state.dirs.settings_file()).map_err(err)?;
    *state.settings.write() = settings;
    state.refresh_params();
    Ok(system_info(&state))
}

#[tauri::command]
fn resources(state: State<'_, Shared>) -> ResourceSnapshot {
    state.monitor.snapshot(&state.params.read())
}

#[tauri::command]
fn model_host_status(state: State<'_, Shared>) -> HostStatus {
    state.host.status()
}

#[tauri::command]
fn unload_model(state: State<'_, Shared>) -> bool {
    state.host.unload()
}

#[tauri::command]
fn clear_cache(state: State<'_, Shared>) -> u64 {
    state.envelopes.write().clear();
    state.cache().clear()
}

// ---------------------------------------------------------------- tasks

#[tauri::command]
fn list_tasks(state: State<'_, Shared>) -> Vec<TaskInfo> {
    state.queue.list()
}

#[tauri::command]
fn cancel_task(state: State<'_, Shared>, id: TaskId) -> bool {
    state.queue.cancel(id)
}

#[tauri::command]
fn clear_finished_tasks(state: State<'_, Shared>) {
    state.queue.clear_finished()
}

// ---------------------------------------------------------------- media

#[tauri::command]
async fn probe_media(state: State<'_, Shared>, path: PathBuf) -> Cmd<MediaInfo> {
    let ff = state.ffmpeg()?;
    tauri::async_runtime::spawn_blocking(move || ff.probe(&path).map_err(err)).await.map_err(err)?
}

/// Decode once, cache the activity envelope; later calls are instant.
fn ensure_envelope(s: &AppState, ctx: Option<&TaskContext>, path: &Path, stream: usize, channel: Option<usize>, base: f32, span: f32) -> CoreResult<(String, Arc<ActivityEnvelope>, MediaInfo)> {
    let ff = s.ffmpeg().map_err(CoreError::Media)?;
    let info = ff.probe(path)?;
    if info.audio.is_empty() {
        return Err(CoreError::Media(format!("{} has no audio stream", path.display())));
    }
    let p = s.params.read().clone();
    let key = envelope_key(path, stream, channel, p.analysis_window_ms);
    if let Some(e) = s.envelope(&key) {
        return Ok((key, e, info));
    }
    let mut reader = ff.open_audio(path, &AudioSelect { stream, channel, ..Default::default() })?;
    let never = AtomicBool::new(false);
    let cancel = ctx.map(|c| c.cancel_flag()).unwrap_or(&never);
    let env = silence::analyze(&mut reader, p.analysis_window_ms, p.audio_block_samples, info.duration_s, cancel, |f| {
        if let Some(c) = ctx {
            c.progress(base + f * span, "Analyzing audio");
        }
    })?;
    let cache = s.cache();
    let file = cache.path(&key, "env")?;
    env.save(&file)?;
    cache.enforce();
    let env = Arc::new(env);
    s.remember_envelope(&key, env.clone());
    Ok((key, env, info))
}

#[derive(Debug, Clone, Deserialize)]
struct AudioRef {
    path: PathBuf,
    #[serde(default)]
    stream: usize,
    #[serde(default)]
    channel: Option<usize>,
}

#[tauri::command]
fn start_audio_analysis(state: State<'_, Shared>, audio: AudioRef) -> TaskId {
    let s = state.inner().clone();
    let title = format!("Analyze audio · {}", file_name(&audio.path));
    state.queue.submit(
        TaskSpec::new(TaskKind::AudioAnalysis, title, move |ctx| {
            let (key, env, info) = ensure_envelope(&s, Some(ctx), &audio.path, audio.stream, audio.channel, 0.0, 1.0)?;
            Ok(json!({
                "envelope_key": key,
                "duration_s": env.duration_s(),
                "window_ms": env.window_ms,
                "overview": env.overview(1600),
                "media": info,
            }))
        })
        .retries(1),
    )
}

// ---------------------------------------------------------------- silence

#[tauri::command]
fn detect_silence(state: State<'_, Shared>, envelope_key: String, params: SilenceParams) -> Cmd<SilenceResult> {
    let env = state.envelope(&envelope_key).ok_or("audio analysis not found — analyze the file again")?;
    Ok(silence::detect(&env, &params))
}

#[derive(Deserialize)]
struct SilenceExport {
    media: PathBuf,
    duration_s: f64,
    cuts: Vec<CutProposal>,
    target: ExportTarget,
    output: PathBuf,
}

#[tauri::command]
async fn export_silence(state: State<'_, Shared>, req: SilenceExport) -> Cmd<PathBuf> {
    let ff = state.ffmpeg()?;
    tauri::async_runtime::spawn_blocking(move || {
        let info = ff.probe(&req.media).map_err(err)?;
        let kept = silence::kept_ranges(req.duration_s, &req.cuts);
        let name = format!("{} (ClipFlow cuts)", file_stem(&req.media));
        let t = Timeline::from_kept_ranges(&name, SourceMedia::from_info(&info), &kept).map_err(err)?;
        export::write(req.target, &t, &req.output).map_err(err)?;
        Ok(req.output)
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------- transcription

#[derive(Deserialize)]
struct TranscribeReq {
    audio: AudioRef,
    language: Option<String>,
    model_id: Option<String>,
}

#[tauri::command]
fn start_transcription(state: State<'_, Shared>, req: TranscribeReq) -> Cmd<TaskId> {
    if !transcription::engine_available() {
        return Err("This build has no transcription engine.".into());
    }
    let s = state.inner().clone();
    let p = state.params.read().clone();
    let model_id = req.model_id.unwrap_or_else(|| p.whisper_model.clone());
    let spec = models::spec(&model_id).ok_or("unknown model")?;
    let store = state.models();
    if !store.is_installed(spec) {
        return Err(format!("{} is not downloaded yet — open Models to download it.", spec.display_name));
    }
    let model_path = store.path_for(spec);
    let title = format!("Transcribe · {}", file_name(&req.audio.path));
    Ok(state.queue.submit(TaskSpec::new(TaskKind::Transcription, title, move |ctx| {
        // Envelope first: lets chunking snap to pauses and skip silent chunks.
        let (key, env, info) = ensure_envelope(&s, Some(ctx), &req.audio.path, req.audio.stream, req.audio.channel, 0.0, 0.1)?;
        let plan = ChunkPlan::new(p.transcription_chunk_s as f64, p.transcription_overlap_s as f64);
        let cache = s.cache();
        let journal = Journal::open(
            cache.path(&format!("{key}-{model_id}-{}", req.language.clone().unwrap_or("auto".into())), "jsonl")?,
            &key,
            &model_id,
            req.language.as_deref(),
            &clipflow_core::chunking::plan(info.duration_s, plan, Some(&env)),
        );
        let (_, start) = transcription::resume_point(info.duration_s, plan, Some(&env), Some(&journal));
        let ff = s.ffmpeg().map_err(CoreError::Media)?;
        let mut reader = ff.open_audio(&req.audio.path, &AudioSelect { stream: req.audio.stream, channel: req.audio.channel, start_s: Some(start), duration_s: None })?;
        // The task's own cancel flag doubles as whisper.cpp's abort flag.
        let cancel = ctx.cancel_handle();
        let t = transcription::transcribe(
            TranscribeJob {
                source: &mut reader,
                source_offset_s: start,
                duration_s: info.duration_s,
                plan,
                envelope: Some(&env),
                host: &s.host,
                model_path: &model_path,
                model_id: &model_id,
                gpu: p.gpu_backend,
                options: TranscribeOptions { language: req.language.clone(), threads: p.threads_per_inference, initial_prompt: None },
                journal: Some(&journal),
                cancel,
            },
            |f, msg| ctx.progress(0.1 + f * 0.9, msg),
        )?;
        Ok(serde_json::to_value(t)?)
    })))
}

#[tauri::command]
fn export_srt(segments: Vec<Segment>, output: PathBuf) -> Cmd<PathBuf> {
    std::fs::write(&output, export::to_srt(&segments)).map_err(err)?;
    Ok(output)
}

// ---------------------------------------------------------------- models

#[tauri::command]
fn list_models(state: State<'_, Shared>) -> Vec<ModelStatus> {
    state.models().list()
}

#[tauri::command]
fn download_model(state: State<'_, Shared>, id: String) -> Cmd<TaskId> {
    let spec = models::spec(&id).ok_or("unknown model")?;
    let store = state.models();
    let title = format!("Download · {}", spec.display_name);
    Ok(state.queue.submit(
        TaskSpec::new(TaskKind::ModelDownload, title, move |ctx| {
            let path = store.download(&id, ctx.cancel_flag(), |done, total| {
                ctx.progress(done as f32 / total.max(1) as f32, format!("{:.0} / {:.0} MB", done as f64 / 1e6, total as f64 / 1e6));
            })?;
            Ok(json!({ "path": path }))
        })
        .retries(2),
    ))
}

#[tauri::command]
fn delete_model(state: State<'_, Shared>, id: String) -> Cmd<()> {
    state.host.unload();
    state.models().remove(&id).map_err(err)
}

// ---------------------------------------------------------------- diarization / multicam

#[derive(Deserialize)]
struct MicSource {
    speaker: String,
    audio: AudioRef,
    /// `file_time = timeline_time + offset_s` (from an imported timeline).
    #[serde(default)]
    offset_s: f64,
}

#[tauri::command]
fn start_mic_diarization(state: State<'_, Shared>, mics: Vec<MicSource>, params: Option<MicActivityParams>) -> Cmd<TaskId> {
    if mics.is_empty() {
        return Err("add at least one microphone".into());
    }
    let s = state.inner().clone();
    let params = params.unwrap_or_default();
    Ok(state.queue.submit(TaskSpec::new(TaskKind::Diarization, "Speaker activity (microphones)", move |ctx| {
        let n = mics.len() as f32;
        let mut raw = Vec::new();
        let mut duration: f64 = 0.0;
        // Sequential, one decoder at a time — bounded memory and CPU.
        for (i, m) in mics.iter().enumerate() {
            ctx.check()?;
            let (_, env, info) = ensure_envelope(&s, Some(ctx), &m.audio.path, m.audio.stream, m.audio.channel, i as f32 / n * 0.95, 0.95 / n)?;
            duration = duration.max(info.duration_s - m.offset_s);
            raw.push((m.speaker.clone(), env, m.offset_s));
        }
        // Put every microphone on the timeline clock.
        let envs: Vec<(String, ActivityEnvelope)> = raw.iter().map(|(k, e, off)| (k.clone(), e.to_timeline(*off, duration))).collect();
        let refs: Vec<(String, &ActivityEnvelope)> = envs.iter().map(|(k, e)| (k.clone(), e)).collect();
        let turns = diarization::mic_activity(&refs, &params)?;
        let stats = diarization::speaker_stats(&turns);
        Ok(json!({ "turns": turns, "duration_s": duration, "stats": stats }))
    })))
}

#[tauri::command]
fn start_sync_analysis(state: State<'_, Shared>, reference: AudioRef, other: AudioRef) -> TaskId {
    let s = state.inner().clone();
    let title = format!("Sync · {}", file_name(&other.path));
    state.queue.submit(TaskSpec::new(TaskKind::SyncAnalysis, title, move |ctx| {
        let (_, a, _) = ensure_envelope(&s, Some(ctx), &reference.path, reference.stream, reference.channel, 0.0, 0.45)?;
        let (_, b, _) = ensure_envelope(&s, Some(ctx), &other.path, other.stream, other.channel, 0.45, 0.45)?;
        ctx.progress(0.92, "Correlating");
        let est = sync::estimate_offset(&a, &b, 120.0, 600.0)?;
        Ok(serde_json::to_value(est)?)
    }))
}

#[tauri::command]
fn decide_multicam(turns: Vec<SpeakerTurn>, cameras: Vec<Camera>, rules: MulticamRules, overrides: Vec<ManualOverride>, duration_s: f64) -> Cmd<MulticamPlan> {
    multicam::decide(&turns, &cameras, &rules, &overrides, duration_s).map_err(err)
}

#[derive(Deserialize)]
struct MulticamExport {
    cameras: Vec<Camera>,
    shots: Vec<Shot>,
    master_audio: Option<PathBuf>,
    master_offset_s: f64,
    target: ExportTarget,
    output: PathBuf,
}

#[tauri::command]
async fn export_multicam(state: State<'_, Shared>, req: MulticamExport) -> Cmd<PathBuf> {
    let ff = state.ffmpeg()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut cams = Vec::new();
        for c in &req.cameras {
            let info = ff.probe(&c.media_path).map_err(err)?;
            cams.push((c.clone(), SourceMedia::from_info(&info)));
        }
        let master = match &req.master_audio {
            Some(p) => Some((SourceMedia::from_info(&ff.probe(p).map_err(err)?), req.master_offset_s)),
            None => None,
        };
        let t = Timeline::from_multicam("ClipFlow multicam", &cams, &req.shots, master).map_err(err)?;
        export::write(req.target, &t, &req.output).map_err(err)?;
        Ok(req.output)
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------- captions

#[derive(Serialize)]
struct CaptionPresets {
    presets: Vec<captions::Preset>,
    fonts: Vec<&'static str>,
}

#[tauri::command]
fn caption_presets() -> CaptionPresets {
    CaptionPresets { presets: captions::presets(), fonts: captions::FONTS.to_vec() }
}

#[tauri::command]
fn build_captions(segments: Vec<Segment>, layout: captions::CaptionLayout) -> Vec<captions::Caption> {
    captions::build(&segments, &layout)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaptionFormat {
    Srt,
    Ass,
    Fcpxml,
}

#[derive(Deserialize)]
struct CaptionExport {
    captions: Vec<captions::Caption>,
    style: captions::CaptionStyle,
    format: CaptionFormat,
    output: PathBuf,
    /// Timeline frame rate for FCPXML (defaults to 25 fps).
    fps_num: Option<u32>,
    fps_den: Option<u32>,
}

#[tauri::command]
fn export_captions(req: CaptionExport) -> Cmd<PathBuf> {
    let body = match req.format {
        CaptionFormat::Srt => captions::to_srt(&req.captions, &req.style),
        CaptionFormat::Ass => captions::to_ass(&req.captions, &req.style),
        CaptionFormat::Fcpxml => {
            let rate = clipflow_core::timecode::FrameRate::new(req.fps_num.unwrap_or(25), req.fps_den.unwrap_or(1)).normalized();
            captions::to_fcpxml_titles(&req.captions, &req.style, rate, "ClipFlow captions")
        }
    };
    if let Some(d) = req.output.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    std::fs::write(&req.output, body).map_err(err)?;
    Ok(req.output)
}

// ---------------------------------------------------------------- editor bridge

#[derive(Serialize)]
struct BridgeStatus {
    inbox: PathBuf,
    outbox: PathBuf,
    latest: Option<PathBuf>,
    latest_age_s: Option<u64>,
    resolve_scripts_dir: Option<PathBuf>,
    resolve_scripts_installed: bool,
}

#[tauri::command]
fn bridge_status() -> BridgeStatus {
    let latest = editor_import::latest_inbox_file();
    let latest_age_s = latest
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok())
        .map(|d| d.as_secs());
    BridgeStatus {
        inbox: editor_import::bridge_inbox(),
        outbox: editor_import::bridge_outbox(),
        latest,
        latest_age_s,
        resolve_scripts_dir: editor_import::resolve_scripts_dir(),
        resolve_scripts_installed: editor_import::resolve_scripts_installed(),
    }
}

#[tauri::command]
fn install_resolve_scripts() -> Cmd<PathBuf> {
    editor_import::install_resolve_scripts().map_err(err)
}

/// Read a timeline exported from Resolve (FCPXML) or Premiere (FCP7 XML) and
/// suggest cameras, microphones and offsets.
#[tauri::command]
async fn import_editor_timeline(path: PathBuf) -> Cmd<editor_import::MulticamSuggestion> {
    tauri::async_runtime::spawn_blocking(move || editor_import::read(&path).map(editor_import::suggest_multicam).map_err(err))
        .await
        .map_err(err)?
}

/// A path in the bridge outbox, picked up by "ClipFlow - Import Result" in Resolve.
#[tauri::command]
fn bridge_output_path(name: String, ext: String) -> Cmd<PathBuf> {
    let dir = editor_import::bridge_outbox();
    std::fs::create_dir_all(&dir).map_err(err)?;
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Ok(dir.join(format!("{}_{stamp}.{ext}", safe.trim())))
}

// ---------------------------------------------------------------- proxies

#[tauri::command]
fn start_proxy(state: State<'_, Shared>, path: PathBuf, height: Option<u32>) -> Cmd<TaskId> {
    let s = state.inner().clone();
    let p = state.params.read().clone();
    let height = height.unwrap_or(p.proxy_height);
    let title = format!("Proxy {height}p · {}", file_name(&path));
    Ok(state.queue.submit(TaskSpec::new(TaskKind::ProxyGeneration, title, move |ctx| {
        let ff = s.ffmpeg().map_err(CoreError::Media)?;
        let info = ff.probe(&path)?;
        let out = s.proxies_dir().join(format!("{}-{height}p.mp4", clipflow_core::cache::BoundedCache::media_key(&path)));
        if out.exists() {
            return Ok(json!({ "proxy": out, "cached": true }));
        }
        // Proxies use at most half the CPU budget: they are a convenience.
        let threads = (p.cpu_thread_budget / 2).max(1);
        ff.make_proxy(&path, &out, height, threads, info.duration_s, ctx.cancel_flag(), |f| ctx.progress(f, "Encoding proxy"))?;
        clipflow_core::cache::BoundedCache::new(s.proxies_dir(), p.cache_budget_bytes).enforce();
        Ok(json!({ "proxy": out, "cached": false }))
    })))
}

// ---------------------------------------------------------------- benchmark

#[derive(Deserialize)]
struct BenchReq {
    input: Option<PathBuf>,
    model_id: Option<String>,
    synthetic_s: Option<f64>,
    transcribe_s: Option<f64>,
}

#[tauri::command]
fn start_benchmark(state: State<'_, Shared>, req: BenchReq) -> TaskId {
    let s = state.inner().clone();
    state.queue.submit(TaskSpec::new(TaskKind::Benchmark, "Benchmark", move |ctx| {
        let p = s.params.read().clone();
        let hw = s.hardware.read().clone();
        let model_id = req.model_id.clone().unwrap_or_else(|| p.whisper_model.clone());
        let store = s.models();
        let model_path = models::spec(&model_id).filter(|m| store.is_installed(m)).map(|m| store.path_for(m));
        let cfg = BenchConfig {
            label: "app".into(),
            input: req.input.clone(),
            synthetic_s: req.synthetic_s.unwrap_or(1800.0),
            model_path,
            model_id,
            transcribe_s: req.transcribe_s.unwrap_or(60.0),
            language: Some("sk".into()),
            ffmpeg: s.settings.read().ffmpeg_path.clone(),
        };
        // The benchmark loads its own model instance; free ours first.
        s.host.unload();
        let report = benchmark::run(&cfg, &p, Some(hw), &ctx.cancel_handle(), |stage, f| ctx.progress(f, stage))?;
        let dir = s.benchmarks_dir();
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(format!("bench-{:?}-{}.json", p.profile, report.created_unix).to_lowercase());
        std::fs::write(&file, serde_json::to_vec_pretty(&report)?)?;
        std::fs::write(file.with_extension("md"), benchmark::to_markdown(&report))?;
        Ok(serde_json::to_value(report)?)
    }))
}

#[tauri::command]
fn list_benchmarks(state: State<'_, Shared>) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(state.benchmarks_dir()) else { return Vec::new() };
    let mut v: Vec<serde_json::Value> = rd
        .flatten()
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
        .collect();
    v.sort_by_key(|r| std::cmp::Reverse(r["created_unix"].as_u64().unwrap_or(0)));
    v.truncate(20);
    v
}

// ---------------------------------------------------------------- helpers

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn file_stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------- entry point

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let events = Arc::new(move |info: &TaskInfo| {
                let _ = handle.emit("task", info);
            });
            let state = AppState::new(events);
            app.manage(state.clone());

            // Housekeeping: resource events for the UI (1 Hz), idle model
            // unloading, and cache budget enforcement. One light thread.
            let handle = app.handle().clone();
            std::thread::Builder::new().name("clipflow-housekeeping".into()).spawn(move || {
                let mut tick: u64 = 0;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    tick += 1;
                    let p = state.params.read().clone();
                    let snap = state.monitor.snapshot(&p);
                    let _ = handle.emit("resources", &snap);
                    if tick % 5 == 0 {
                        state.host.unload_if_idle(Duration::from_secs(p.model_idle_unload_s));
                    }
                    if tick % 120 == 0 {
                        state.cache().enforce();
                        // Proxies live in their own folder; they share the cache budget.
                        clipflow_core::cache::BoundedCache::new(state.proxies_dir(), p.cache_budget_bytes).enforce();
                    }
                }
            })?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                if let Some(s) = window.app_handle().try_state::<Shared>() {
                    s.queue.shutdown();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_system,
            detect_hardware,
            update_settings,
            resources,
            model_host_status,
            unload_model,
            clear_cache,
            list_tasks,
            cancel_task,
            clear_finished_tasks,
            probe_media,
            start_audio_analysis,
            detect_silence,
            export_silence,
            start_transcription,
            export_srt,
            list_models,
            download_model,
            delete_model,
            start_mic_diarization,
            start_sync_analysis,
            decide_multicam,
            export_multicam,
            start_proxy,
            bridge_status,
            caption_presets,
            build_captions,
            export_captions,
            install_resolve_scripts,
            import_editor_timeline,
            bridge_output_path,
            start_benchmark,
            list_benchmarks,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ClipFlow");
}
