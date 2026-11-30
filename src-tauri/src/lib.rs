//! ClipFlow desktop shell: exposes the core to the UI as Tauri commands.
//!
//! Commands either return quickly (pure computations on cached data, such as
//! re-running silence detection with new parameters) or submit a background
//! task and return its id immediately. Heavy work never runs on the UI thread.

mod state;

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clipflow_core::benchmark::{self, BenchConfig};
use clipflow_core::chunking::ChunkPlan;
use clipflow_core::diarization::{self, MicActivityParams, SpeakerTurn};
use clipflow_core::editor_import;
use clipflow_core::live::{self, Editor};
use clipflow_core::premiere;
use clipflow_core::timeline_audio;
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
use clipflow_core::transcription::{self, Journal, Segment, TranscribeJob, TranscribeOptions};
use clipflow_core::cache::BoundedCache;
use clipflow_core::util::{file_name, file_stem, unix_now, write_text};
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
async fn update_settings(state: State<'_, Shared>, settings: AppSettings) -> Cmd<SystemInfo> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        settings.save(&s.dirs.settings_file()).map_err(err)?;
        *s.settings.write() = settings;
        s.refresh_params();
        Ok(system_info(&s))
    })
    .await
    .map_err(err)?
}

#[tauri::command]
fn resources(state: State<'_, Shared>) -> ResourceSnapshot {
    state.monitor.snapshot(&state.params.read())
}

#[tauri::command]
fn unload_model(state: State<'_, Shared>) -> bool {
    state.host.unload()
}

#[tauri::command]
fn clear_cache(state: State<'_, Shared>) -> u64 {
    state.envelopes.write().clear();
    // Proxies live in a sub-folder of the cache and are cleared too.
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

/// One audio source on the timeline clock: `file_time = timeline_time + offset_s`.
#[derive(Debug, Clone, Deserialize)]
struct AudioRef {
    path: PathBuf,
    #[serde(default)]
    stream: usize,
    #[serde(default)]
    channel: Option<usize>,
    #[serde(default)]
    offset_s: f64,
}

/// Decode once, cache the activity envelope; later calls are instant.
/// Progress is reported into `[base, base + span]` of the task.
/// FFmpeg for a task, downloading it once (with progress) when missing.
fn ensure_ffmpeg(s: &AppState, ctx: &TaskContext) -> CoreResult<clipflow_core::media::Ffmpeg> {
    s.ffmpeg_with_progress(
        |done, total| {
            let mb = |b: u64| b as f64 / 1_048_576.0;
            ctx.progress(
                if total > 0 { (done as f64 / total as f64) as f32 } else { 0.0 },
                &format!("Downloading FFmpeg, one time only · {:.0} of {:.0} MB", mb(done), mb(total)),
            )
        },
        ctx.cancel_flag(),
    )
}

fn ensure_envelope(s: &AppState, ctx: &TaskContext, audio: &AudioRef, base: f32, span: f32) -> CoreResult<(String, Arc<ActivityEnvelope>, MediaInfo)> {
    ensure_ffmpeg(s, ctx)?;
    let info = s.probe(&audio.path)?;
    if info.audio.is_empty() {
        return Err(CoreError::Media(format!("{} has no audio stream", audio.path.display())));
    }
    let p = s.params.read().clone();
    let key = envelope_key(&audio.path, audio.stream, audio.channel, p.analysis_window_ms);
    if let Some(e) = s.envelope(&key) {
        return Ok((key, e, info));
    }
    let ff = s.ffmpeg().map_err(CoreError::Media)?;
    let mut reader = ff.open_audio(&audio.path, &AudioSelect { stream: audio.stream, channel: audio.channel, ..Default::default() })?;
    let env = silence::analyze(&mut reader, p.analysis_window_ms, p.audio_block_samples, info.duration_s, ctx.cancel_flag(), |f| {
        ctx.progress(base + f * span, "Analyzing audio")
    })?;
    let cache = s.cache();
    env.save(&cache.path(&key, "env")?)?;
    cache.enforce();
    let env = Arc::new(env);
    s.remember_envelope(&key, env.clone());
    Ok((key, env, info))
}

#[tauri::command]
fn start_audio_analysis(state: State<'_, Shared>, audio: AudioRef) -> TaskId {
    let s = state.inner().clone();
    let title = format!("Analyze audio · {}", file_name(&audio.path));
    state.queue.submit(
        TaskSpec::new(TaskKind::AudioAnalysis, title, move |ctx| {
            let (key, env, info) = ensure_envelope(&s, ctx, &audio, 0.0, 1.0)?;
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
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let info = s.probe(&req.media).map_err(err)?;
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
        let (key, env, info) = ensure_envelope(&s, ctx, &req.audio, 0.0, 0.1)?;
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
    })
    .uses_model(true)))
}

#[tauri::command]
fn export_srt(segments: Vec<Segment>, output: PathBuf) -> Cmd<PathBuf> {
    write_text(&output, &export::to_srt(&segments)).map_err(err)?;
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
            let (_, env, info) = ensure_envelope(&s, ctx, &m.audio, i as f32 / n * 0.95, 0.95 / n)?;
            duration = duration.max(info.duration_s - m.audio.offset_s);
            raw.push((m.speaker.clone(), env, m.audio.offset_s));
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
        let (_, a, _) = ensure_envelope(&s, ctx, &reference, 0.0, 0.45)?;
        let (_, b, _) = ensure_envelope(&s, ctx, &other, 0.45, 0.45)?;
        ctx.progress(0.92, "Correlating");
        let mut est = sync::estimate_offset(&a, &b, 120.0, 600.0)?;
        // Measured against the reference file; report it on the timeline clock.
        est.offset_s += reference.offset_s;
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
    master_audio: Option<AudioRef>,
    target: ExportTarget,
    output: PathBuf,
}

#[tauri::command]
async fn export_multicam(state: State<'_, Shared>, req: MulticamExport) -> Cmd<PathBuf> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut cams = Vec::new();
        for c in &req.cameras {
            cams.push((c.clone(), SourceMedia::from_info(&s.probe(&c.media_path).map_err(err)?)));
        }
        let master = match &req.master_audio {
            Some(a) => Some((SourceMedia::from_info(&s.probe(&a.path).map_err(err)?), a.offset_s)),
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
    write_text(&req.output, &body).map_err(err)?;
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
    premiere_extension_dir: Option<PathBuf>,
    premiere_extension_installed: bool,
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
        premiere_extension_dir: editor_import::premiere_extension_dir(),
        premiere_extension_installed: editor_import::premiere_extension_installed(),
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
    let stamp = unix_now();
    Ok(dir.join(format!("{}_{stamp}.{ext}", safe.trim())))
}

// ---------------------------------------------------------------- live link (Resolve / Premiere)

/// Heartbeat of the connected editor, if any.
#[tauri::command]
fn live_status() -> Option<live::Heartbeat> {
    live::connected()
}

#[tauri::command]
fn live_disconnect() -> Cmd<()> {
    let ed = live::connected().map(|h| h.editor).ok_or("No editor is connected")?;
    live::disconnect(ed).map_err(err)
}

fn connected_editor() -> Cmd<Editor> {
    live::connected()
        .map(|h| h.editor)
        .ok_or_else(|| "No editor connected — in Resolve run Workspace › Scripts › ClipFlow, or open Premiere Pro with the ClipFlow extension".to_string())
}

fn live_call(ed: Editor, action: &str, params: serde_json::Value, timeout: Duration) -> Cmd<serde_json::Value> {
    live::call(ed, action, params, timeout, &std::sync::atomic::AtomicBool::new(false)).map_err(err)
}

/// The editor's current timeline: raw answer and parsed clips.
fn live_info(ed: Editor) -> CoreResult<(serde_json::Value, editor_import::ImportedTimeline)> {
    // Generous: Resolve answers slowly while it is in the background.
    let v = live::call(ed, "timeline_info", json!({}), Duration::from_secs(300), &std::sync::atomic::AtomicBool::new(false))?;
    let mut t = editor_import::from_live(&v)?;
    t.format = format!("{} (live)", ed.label());
    Ok((v, t))
}

/// Cameras, microphones and offsets straight from the editor's current timeline.
#[tauri::command]
async fn live_timeline() -> Cmd<editor_import::MulticamSuggestion> {
    let ed = connected_editor()?;
    tauri::async_runtime::spawn_blocking(move || live_info(ed).map(|(_, t)| editor_import::suggest_multicam(t)).map_err(err))
        .await
        .map_err(err)?
}

/// The timeline's audio, mixed by ClipFlow from the recordings on it (only
/// the chosen audio tracks when `tracks` is given), then analysed like a
/// file. Times are timeline times. Resolve renders only as a fallback.
#[tauri::command]
fn start_live_audio(state: State<'_, Shared>, tracks: Option<Vec<usize>>) -> Cmd<TaskId> {
    let ed = connected_editor()?;
    let s = state.inner().clone();
    Ok(state.queue.submit(TaskSpec::new(TaskKind::AudioAnalysis, format!("Analyze {} timeline", ed.label()), move |ctx| {
        ctx.progress(0.02, "Reading the timeline");
        let (v, t) = live_info(ed)?;
        let ff = ensure_ffmpeg(&s, ctx)?;
        ctx.progress(0.05, "Mixing the timeline audio");
        let out = live::work_file(ed, "wav")?;
        let path = match timeline_audio::mix_audio(&ff, &t, tracks.as_deref(), &out, ctx.cancel_flag()) {
            Ok(()) => out,
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            // Clips without a file (compound clips, …): let Resolve render the mix.
            Err(e) if ed == Editor::Resolve && tracks.is_none() => {
                log::warn!("timeline mix failed, rendering in Resolve instead: {e}");
                ctx.progress(0.05, "Rendering timeline audio in Resolve");
                let r = live::call(ed, "render_audio", json!({}), Duration::from_secs(4 * 3600), ctx.cancel_flag())?;
                PathBuf::from(r["path"].as_str().ok_or_else(|| CoreError::Invalid("Resolve returned no file".into()))?)
            }
            Err(e) => return Err(e),
        };
        let timeline = v["name"].clone();
        let audio = AudioRef { path: path.clone(), stream: 0, channel: None, offset_s: 0.0 };
        let (key, env, info) = ensure_envelope(&s, ctx, &audio, 0.5, 0.5)?;
        Ok(json!({
            "envelope_key": key,
            "duration_s": env.duration_s(),
            "window_ms": env.window_ms,
            "overview": env.overview(1600),
            "media": info,
            "timeline": timeline,
            "path": path,
        }))
    })))
}

/// Audio tracks of the editor's timeline and the recordings on them.
#[tauri::command]
async fn live_audio_tracks() -> Cmd<Vec<timeline_audio::AudioTrack>> {
    let ed = connected_editor()?;
    tauri::async_runtime::spawn_blocking(move || live_info(ed).map(|(_, t)| timeline_audio::audio_tracks(&t)).map_err(err))
        .await
        .map_err(err)?
}

/// Premiere: write a ClipFlow sequence as FCP7 XML and have Premiere import and open it.
fn premiere_import(s: &AppState, v: &serde_json::Value, t: &editor_import::ImportedTimeline, seq: &premiere::Sequence, name: String) -> Cmd<serde_json::Value> {
    let ff = s.ffmpeg().ok();
    let media = premiere::probe_media(ff.as_ref(), t);
    let width = v["width"].as_u64().unwrap_or(1920) as u32;
    let height = v["height"].as_u64().unwrap_or(1080) as u32;
    let xml = premiere::to_xml(&name, t.rate, width, height, seq, &media);
    let path = live::work_file(Editor::Premiere, "xml").map_err(err)?;
    write_text(&path, &xml).map_err(err)?;
    live_call(Editor::Premiere, "import_sequence", json!({ "path": path, "name": name, "pieces": seq.pieces() }), Duration::from_secs(600))
}

/// A new, cut timeline in the editor from accepted silence cuts.
#[tauri::command]
async fn live_apply_cuts(state: State<'_, Shared>, cuts: Vec<CutProposal>, duration_s: f64, name: Option<String>) -> Cmd<serde_json::Value> {
    let ed = connected_editor()?;
    let kept = silence::kept_ranges(duration_s, &cuts);
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match ed {
        Editor::Resolve => {
            let kept: Vec<[f64; 2]> = kept.into_iter().map(|(a, b)| [a, b]).collect();
            live_call(ed, "apply_cuts", json!({ "kept": kept, "name": name }), Duration::from_secs(600))
        }
        Editor::Premiere => {
            let (v, t) = live_info(ed).map_err(err)?;
            let seq = premiere::cut_sequence(&t, &kept).map_err(err)?;
            premiere_import(&s, &v, &t, &seq, name.unwrap_or_else(|| format!("{} (ClipFlow cuts)", t.name)))
        }
    })
    .await
    .map_err(err)?
}

/// Captions on the editor's current timeline: styled Text+ in Resolve, a
/// subtitle caption track in Premiere.
#[tauri::command]
async fn live_add_captions(captions: Vec<captions::Caption>, style: captions::CaptionStyle) -> Cmd<serde_json::Value> {
    let ed = connected_editor()?;
    tauri::async_runtime::spawn_blocking(move || match ed {
        Editor::Resolve => {
            let caps: Vec<serde_json::Value> = captions
                .iter()
                .map(|c| {
                    let text = c.lines.join("\n");
                    // Uppercase here: Lua's upper() mangles diacritics.
                    let text = if style.uppercase { text.to_uppercase() } else { text };
                    json!([c.start_s, c.end_s, text])
                })
                .collect();
            live_call(ed, "add_captions", json!({ "captions": caps, "style": style }), Duration::from_secs(900))
        }
        Editor::Premiere => {
            let path = live::work_file(ed, "srt").map_err(err)?;
            write_text(&path, &captions::to_srt(&captions, &style)).map_err(err)?;
            live_call(ed, "add_captions", json!({ "path": path, "count": captions.len() }), Duration::from_secs(300))
        }
    })
    .await
    .map_err(err)?
}

/// The multicam edit as a new timeline in the editor. Cameras must come from
/// the live timeline (ids "v<track>").
#[tauri::command]
async fn live_build_multicam(state: State<'_, Shared>, shots: Vec<Shot>, name: Option<String>) -> Cmd<serde_json::Value> {
    let ed = connected_editor()?;
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match ed {
        Editor::Resolve => {
            let mut list = Vec::with_capacity(shots.len());
            for sh in &shots {
                let track: usize = sh
                    .camera_id
                    .strip_prefix('v')
                    .and_then(|t| t.parse().ok())
                    .ok_or("Load the cameras from the Resolve timeline first (Use current timeline)")?;
                list.push(json!([sh.start_s, sh.end_s, track]));
            }
            live_call(ed, "build_multicam", json!({ "shots": list, "name": name }), Duration::from_secs(600))
        }
        Editor::Premiere => {
            let (v, t) = live_info(ed).map_err(err)?;
            let seq = premiere::multicam_sequence(&t, &shots).map_err(err)?;
            premiere_import(&s, &v, &t, &seq, name.unwrap_or_else(|| format!("{} (ClipFlow multicam)", t.name)))
        }
    })
    .await
    .map_err(err)?
}

#[tauri::command]
fn install_premiere_extension() -> Cmd<PathBuf> {
    editor_import::install_premiere_extension().map_err(err)
}

// ---------------------------------------------------------------- updates

const REPO: &str = "filipstasek/clipflow";

/// Update found by the last check, kept until the user installs it.
#[derive(Default)]
struct PendingUpdate(parking_lot::Mutex<Option<tauri_plugin_updater::Update>>);

#[derive(Serialize, Clone)]
struct UpdateInfo {
    version: String,
    current: String,
    notes: Option<String>,
    date: Option<String>,
    channel: clipflow_core::settings::UpdateChannel,
}

async fn check_for_update(app: &tauri::AppHandle) -> Cmd<Option<UpdateInfo>> {
    use tauri_plugin_updater::UpdaterExt;
    let state = app.state::<Shared>();
    let channel = state.settings.read().update_channel;
    // A clear reason instead of the updater's generic error.
    tauri::async_runtime::spawn_blocking(move || clipflow_core::settings::check_update_manifest(channel, REPO))
        .await
        .map_err(err)??;
    let url = tauri::Url::parse(&channel.manifest_url(REPO)).map_err(err)?;
    let updater = app.updater_builder().endpoints(vec![url]).map_err(err)?.build().map_err(err)?;
    let found = updater.check().await.map_err(err)?;
    let info = found.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone(),
        date: u.date.map(|d| d.to_string()),
        channel,
    });
    *app.state::<PendingUpdate>().0.lock() = found;
    Ok(info)
}

/// Look for a newer version on the chosen channel (stable or beta).
#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Cmd<Option<UpdateInfo>> {
    check_for_update(&app).await
}

/// Download, verify the signature, install and restart. Never runs while
/// background work is in progress, so nothing is lost.
#[tauri::command]
async fn install_update(app: tauri::AppHandle, state: State<'_, Shared>) -> Cmd<()> {
    if state.queue.list().iter().any(|t| !t.state.is_terminal()) {
        return Err("Finish or cancel running tasks before updating.".into());
    }
    let update = app.state::<PendingUpdate>().0.lock().take().ok_or("Check for updates first.")?;
    let mut done: u64 = 0;
    let handle = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = handle.emit("update-progress", json!({ "downloaded": done, "total": total }));
            },
            || {},
        )
        .await
        .map_err(err)?;
    state.queue.shutdown();
    app.restart();
}

// ---------------------------------------------------------------- proxies

#[tauri::command]
fn start_proxy(state: State<'_, Shared>, path: PathBuf, height: Option<u32>) -> Cmd<TaskId> {
    let s = state.inner().clone();
    let p = state.params.read().clone();
    let height = height.unwrap_or(p.proxy_height);
    let title = format!("Proxy {height}p · {}", file_name(&path));
    Ok(state.queue.submit(TaskSpec::new(TaskKind::ProxyGeneration, title, move |ctx| {
        let ff = ensure_ffmpeg(&s, ctx)?;
        let info = s.probe(&path)?;
        let cache = s.cache();
        let out = cache.path_in("proxies", &format!("{}-{height}p", BoundedCache::media_key(&path)), "mp4")?;
        if out.exists() {
            return Ok(json!({ "proxy": out, "cached": true }));
        }
        // Proxies use at most half the CPU budget: they are a convenience.
        let threads = (p.cpu_thread_budget / 2).max(1);
        ff.make_proxy(&path, &out, height, threads, info.duration_s, ctx.cancel_flag(), |f| ctx.progress(f, "Encoding proxy"))?;
        cache.enforce();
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
    let p = state.params.read().clone();
    let model_id = req.model_id.clone().unwrap_or_else(|| p.whisper_model.clone());
    let store = state.models();
    let model_path = models::spec(&model_id).filter(|m| store.is_installed(m)).map(|m| store.path_for(m));
    let uses_model = model_path.is_some() && transcription::engine_available();
    state.queue.submit(TaskSpec::new(TaskKind::Benchmark, "Benchmark", move |ctx| {
        let hw = s.hardware.read().clone();
        let cfg = BenchConfig {
            label: "app".into(),
            input: req.input.clone(),
            synthetic_s: req.synthetic_s.unwrap_or(1800.0),
            model_path: model_path.clone(),
            model_id: model_id.clone(),
            transcribe_s: req.transcribe_s.unwrap_or(60.0),
            language: Some("sk".into()),
            ffmpeg: s.settings.read().ffmpeg_path.clone(),
        };
        // Shares the app's model host, so only one model is ever loaded.
        let report = benchmark::run(&cfg, &p, Some(hw), &s.host, &ctx.cancel_handle(), |stage, f| ctx.progress(f, stage))?;
        benchmark::save(&report, &s.benchmarks_dir())?;
        Ok(serde_json::to_value(report)?)
    })
    .uses_model(uses_model))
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

// ---------------------------------------------------------------- entry point

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(PendingUpdate::default())
        .setup(|app| {
            let handle = app.handle().clone();
            let events = Arc::new(move |info: &TaskInfo| {
                let _ = handle.emit("task", info);
            });
            let state = AppState::new(events);
            app.manage(state.clone());

            // Keep the Resolve scripts in step with this app version.
            if editor_import::refresh_installed_resolve_scripts() {
                log::info!("Updated the ClipFlow scripts in DaVinci Resolve");
            }
            if editor_import::refresh_installed_premiere_extension() {
                log::info!("Updated the ClipFlow extension for Premiere Pro");
            }

            // Look for updates in the background; only tell the UI, never install.
            if state.settings.read().check_updates_on_start {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Ok(Some(info)) = check_for_update(&handle).await {
                        let _ = handle.emit("update", &info);
                    }
                });
            }

            // Hardware detection can take seconds (driver probes); the window
            // opens at once with conservative defaults and updates when done.
            if state.settings.read().detect_on_startup {
                let (s, handle) = (state.clone(), app.handle().clone());
                std::thread::spawn(move || {
                    *s.hardware.write() = hardware::detect();
                    s.refresh_params();
                    let _ = handle.emit("system", &system_info(&s));
                });
            }

            // Housekeeping: resource events for the UI (1 Hz), idle model
            // unloading, and cache budget enforcement. One light thread.
            let handle = app.handle().clone();
            std::thread::Builder::new().name("clipflow-housekeeping".into()).spawn(move || {
                let mut tick: u64 = 0;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    tick += 1;
                    let (snap, idle) = {
                        let p = state.params.read();
                        (state.monitor.snapshot(&p), p.model_idle_unload_s)
                    };
                    let _ = handle.emit("resources", &snap);
                    if tick % 2 == 0 {
                        live::touch_app();
                        let _ = handle.emit("editor", &live::connected());
                    }
                    if tick % 5 == 0 {
                        state.host.unload_if_idle(Duration::from_secs(idle));
                    }
                    if tick % 120 == 0 {
                        state.cache().enforce();
                        live::clean_old_renders();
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
            unload_model,
            clear_cache,
            list_tasks,
            cancel_task,
            clear_finished_tasks,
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
            check_update,
            install_update,
            live_status,
            live_disconnect,
            live_timeline,
            start_live_audio,
            live_audio_tracks,
            live_apply_cuts,
            live_add_captions,
            live_build_multicam,
            install_premiere_extension,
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
