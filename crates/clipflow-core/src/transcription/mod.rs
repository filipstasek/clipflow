//! Offline transcription.
//!
//! * [`TranscriptionEngine`] abstracts the inference backend; whisper.cpp is
//!   the primary implementation (`whisper` feature).
//! * [`ModelHost`] keeps at most one model in memory, loads it on demand and
//!   unloads it when idle.
//! * Loading tries the profile's GPU backend first and falls back to CPU on
//!   any failure; a GPU failure *during* inference also retries the chunk on
//!   CPU. GPU is never required.
//! * [`transcribe`] streams audio once, chunk by chunk, writes each finished
//!   chunk to a [`Journal`] and can resume after an interruption.

#[cfg(feature = "whisper")]
pub mod whisper;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::chunking::{self, Chunk, ChunkPlan};
use crate::hardware::InferenceBackend;
use crate::media::SampleSource;
use crate::silence::ActivityEnvelope;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Segment {
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
    /// Mean token probability, when the engine provides it.
    pub confidence: Option<f32>,
    /// Filled by diarization — never by Whisper.
    pub speaker: Option<String>,
    /// Word-level timing (for captions); empty if the engine has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Word {
    pub start_s: f64,
    pub end_s: f64,
    /// Without surrounding whitespace.
    pub text: String,
    pub probability: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribeOptions {
    /// ISO code, e.g. "sk". `None` = auto-detect.
    pub language: Option<String>,
    pub threads: usize,
    pub initial_prompt: Option<String>,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        Self { language: Some("sk".into()), threads: 4, initial_prompt: None }
    }
}

pub trait TranscriptionEngine: Send {
    fn backend(&self) -> InferenceBackend;
    /// Transcribe mono 16 kHz PCM. Returned times are relative to `pcm[0]`.
    fn transcribe(
        &mut self,
        pcm: &[f32],
        opts: &TranscribeOptions,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Segment>>;
}

/// Creates engines; lets tests and future backends plug in.
pub trait EngineFactory: Send + Sync {
    fn create(&self, model_path: &Path, backend: InferenceBackend) -> Result<Box<dyn TranscriptionEngine>>;
}

/// The default factory for this build.
pub fn default_factory() -> Arc<dyn EngineFactory> {
    #[cfg(feature = "whisper")]
    {
        Arc::new(whisper::WhisperFactory)
    }
    #[cfg(not(feature = "whisper"))]
    {
        Arc::new(UnavailableFactory)
    }
}

pub struct UnavailableFactory;

impl EngineFactory for UnavailableFactory {
    fn create(&self, _: &Path, _: InferenceBackend) -> Result<Box<dyn TranscriptionEngine>> {
        Err(CoreError::Unsupported(
            "this build has no transcription engine (compile with --features whisper)".into(),
        ))
    }
}

pub fn engine_available() -> bool {
    cfg!(feature = "whisper")
}

// ---------------------------------------------------------------- model host

struct Loaded {
    key: (PathBuf, Option<InferenceBackend>),
    engine: Box<dyn TranscriptionEngine>,
    last_used: Instant,
    load_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatus {
    pub loaded_model: Option<String>,
    pub backend: Option<InferenceBackend>,
    pub idle_s: Option<u64>,
    pub last_load_ms: Option<u64>,
    pub notes: Vec<String>,
}

/// Holds at most one loaded model.
pub struct ModelHost {
    factory: Arc<dyn EngineFactory>,
    loaded: Mutex<Option<Loaded>>,
    notes: Mutex<Vec<String>>,
}

impl ModelHost {
    pub fn new(factory: Arc<dyn EngineFactory>) -> Self {
        Self { factory, loaded: Mutex::new(None), notes: Mutex::new(Vec::new()) }
    }

    fn note(&self, s: String) {
        log::info!("{s}");
        let mut n = self.notes.lock();
        n.push(s);
        let len = n.len();
        if len > 20 {
            n.drain(..len - 20);
        }
    }

    /// Run `f` with an engine for `model_path`, loading (and unloading any
    /// other model) if needed. GPU load failures fall back to CPU.
    pub fn with_engine<T>(
        &self,
        model_path: &Path,
        preferred_gpu: Option<InferenceBackend>,
        f: impl FnOnce(&mut dyn TranscriptionEngine) -> Result<T>,
    ) -> Result<T> {
        let mut guard = self.loaded.lock();
        let key = (model_path.to_path_buf(), preferred_gpu);
        if guard.as_ref().map(|l| l.key != key).unwrap_or(true) {
            // Free the old model *before* loading the new one.
            *guard = None;
            let started = Instant::now();
            let engine = self.load_with_fallback(model_path, preferred_gpu)?;
            let load_ms = started.elapsed().as_millis() as u64;
            self.note(format!("Loaded {} on {} in {load_ms} ms", file_name(model_path), engine.backend().label()));
            *guard = Some(Loaded { key, engine, last_used: Instant::now(), load_ms });
        }
        let loaded = guard.as_mut().expect("loaded");
        loaded.last_used = Instant::now();
        f(loaded.engine.as_mut())
    }

    fn load_with_fallback(&self, path: &Path, gpu: Option<InferenceBackend>) -> Result<Box<dyn TranscriptionEngine>> {
        if !path.exists() {
            return Err(CoreError::Model(format!("model file not found: {}", path.display())));
        }
        if let Some(b) = gpu {
            match self.factory.create(path, b) {
                Ok(e) => return Ok(e),
                Err(e) => self.note(format!("{} initialisation failed ({e}); falling back to CPU", b.label())),
            }
        }
        self.factory.create(path, InferenceBackend::Cpu)
    }

    /// Replace a failed GPU engine with a CPU one (runtime fallback).
    pub fn demote_to_cpu(&self, model_path: &Path) -> Result<()> {
        let mut guard = self.loaded.lock();
        *guard = None;
        let engine = self.factory.create(model_path, InferenceBackend::Cpu)?;
        self.note("GPU inference failed; continuing on CPU".into());
        *guard = Some(Loaded {
            key: (model_path.to_path_buf(), None),
            engine,
            last_used: Instant::now(),
            load_ms: 0,
        });
        Ok(())
    }

    pub fn unload(&self) -> bool {
        self.loaded.lock().take().is_some()
    }

    /// Unload if unused for longer than `idle`. Call periodically.
    pub fn unload_if_idle(&self, idle: Duration) -> bool {
        // try_lock: never block behind a running inference.
        if let Some(mut g) = self.loaded.try_lock() {
            if g.as_ref().map(|l| l.last_used.elapsed() > idle).unwrap_or(false) {
                *g = None;
                drop(g);
                self.note("Model unloaded after idle timeout".into());
                return true;
            }
        }
        false
    }

    pub fn status(&self) -> HostStatus {
        let notes = self.notes.lock().clone();
        match self.loaded.try_lock() {
            Some(g) => match g.as_ref() {
                Some(l) => HostStatus {
                    loaded_model: Some(file_name(&l.key.0)),
                    backend: Some(l.engine.backend()),
                    idle_s: Some(l.last_used.elapsed().as_secs()),
                    last_load_ms: Some(l.load_ms),
                    notes,
                },
                None => HostStatus { loaded_model: None, backend: None, idle_s: None, last_load_ms: None, notes },
            },
            // Locked = in use right now.
            None => HostStatus { loaded_model: Some("(busy)".into()), backend: None, idle_s: Some(0), last_load_ms: None, notes },
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------- journal

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct JournalHeader {
    version: u32,
    media_key: String,
    model: String,
    language: Option<String>,
    chunks: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalEntry {
    chunk: usize,
    segments: Vec<Segment>,
}

/// Append-only JSONL record of finished chunks — incremental saving and resume.
pub struct Journal {
    path: PathBuf,
    header: JournalHeader,
}

impl Journal {
    pub fn open(path: impl Into<PathBuf>, media_key: &str, model: &str, language: Option<&str>, chunks: &[Chunk]) -> Self {
        Self {
            path: path.into(),
            header: JournalHeader {
                version: 1,
                media_key: media_key.into(),
                model: model.into(),
                language: language.map(String::from),
                chunks: chunks.iter().map(|c| (c.own_start_s, c.own_end_s)).collect(),
            },
        }
    }

    /// Finished chunks from a previous run. A journal for a different file,
    /// model or chunk plan is discarded.
    pub fn completed(&self) -> BTreeMap<usize, Vec<Segment>> {
        let mut out = BTreeMap::new();
        let Ok(f) = std::fs::File::open(&self.path) else { return out };
        let mut lines = std::io::BufReader::new(f).lines();
        let header_ok = lines
            .next()
            .and_then(|l| l.ok())
            .and_then(|l| serde_json::from_str::<JournalHeader>(&l).ok())
            .map(|h| h == self.header)
            .unwrap_or(false);
        if !header_ok {
            return out;
        }
        for line in lines.map_while(|l| l.ok()) {
            // A torn last line (crash mid-write) is simply ignored.
            if let Ok(e) = serde_json::from_str::<JournalEntry>(&line) {
                out.insert(e.chunk, e.segments);
            }
        }
        out
    }

    fn start(&self, resume: bool) -> Result<std::fs::File> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        if resume && self.path.exists() {
            return Ok(std::fs::OpenOptions::new().append(true).open(&self.path)?);
        }
        let mut f = std::fs::File::create(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(&self.header)?)?;
        Ok(f)
    }
}

// ---------------------------------------------------------------- pipeline

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transcript {
    pub segments: Vec<Segment>,
    pub language: Option<String>,
    pub model: String,
    pub backend: Option<InferenceBackend>,
    pub chunks_total: usize,
    pub chunks_skipped_silent: usize,
    pub chunks_resumed: usize,
    pub audio_s: f64,
    pub inference_s: f64,
    /// audio seconds per wall-clock second of inference (measured, not claimed).
    pub speed_factor: f64,
}

pub struct TranscribeJob<'a> {
    pub source: &'a mut dyn SampleSource,
    /// Absolute time of the source's first sample (when opened with a seek).
    pub source_offset_s: f64,
    pub duration_s: f64,
    pub plan: ChunkPlan,
    pub envelope: Option<&'a ActivityEnvelope>,
    pub host: &'a ModelHost,
    pub model_path: &'a Path,
    pub model_id: &'a str,
    pub gpu: Option<InferenceBackend>,
    pub options: TranscribeOptions,
    pub journal: Option<&'a Journal>,
    pub cancel: Arc<AtomicBool>,
}

/// Compute the chunk plan and where streaming has to start to resume.
pub fn resume_point(duration_s: f64, plan: ChunkPlan, env: Option<&ActivityEnvelope>, journal: Option<&Journal>) -> (Vec<Chunk>, f64) {
    let chunks = chunking::plan(duration_s, plan, env);
    let done: HashSet<usize> = journal.map(|j| j.completed().into_keys().collect()).unwrap_or_default();
    let start = chunks
        .iter()
        .find(|c| !done.contains(&c.index) && !c.silent)
        .map(|c| c.start_s)
        .unwrap_or(duration_s);
    (chunks, start)
}

/// Stream → chunks → engine → journal. Memory: one chunk of PCM (≤ 30 s ≈ 1.9 MB).
pub fn transcribe(job: TranscribeJob<'_>, mut progress: impl FnMut(f32, &str)) -> Result<Transcript> {
    let rate = job.source.sample_rate() as f64;
    let chunks = chunking::plan(job.duration_s, job.plan, job.envelope);
    let mut results: BTreeMap<usize, Vec<Segment>> = job.journal.map(|j| j.completed()).unwrap_or_default();
    let chunks_resumed = results.len();
    let mut journal_file = match job.journal {
        Some(j) => Some(j.start(chunks_resumed > 0)?),
        None => None,
    };

    let mut buf: Vec<f32> = Vec::with_capacity((job.plan.chunk_s * rate) as usize + 1);
    let mut buf_start = (job.source_offset_s * rate).round() as u64; // absolute sample index of buf[0]
    let mut read_block = vec![0f32; 16_384];
    let mut eof = false;
    let mut backend = None;
    let mut inference = Duration::ZERO;
    let mut skipped = 0;
    let mut gpu = job.gpu;
    let mut transcribed_audio = 0.0;

    for c in &chunks {
        if job.cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        let frac = c.index as f32 / chunks.len().max(1) as f32;
        if results.contains_key(&c.index) {
            continue;
        }
        if c.silent {
            skipped += 1;
            results.insert(c.index, Vec::new());
            continue;
        }
        let a = (c.start_s * rate).round() as u64;
        let b = (c.end_s * rate).round() as u64;
        if a < buf_start {
            // Source was opened past this chunk (should not happen with resume_point).
            return Err(CoreError::Invalid("audio stream starts after chunk".into()));
        }
        // Drop samples before the chunk, then read until the chunk is covered.
        let drop_n = ((a - buf_start) as usize).min(buf.len());
        buf.drain(..drop_n);
        buf_start += drop_n as u64;
        while buf_start < a && !eof {
            // Chunk starts beyond what we have buffered: skip forward.
            let n = job.source.read(&mut read_block)?;
            if n == 0 {
                eof = true;
                break;
            }
            let skip = ((a - buf_start) as usize).min(n);
            buf_start += skip as u64;
            buf.extend_from_slice(&read_block[skip..n]);
        }
        while buf_start + (buf.len() as u64) < b && !eof {
            if job.cancel.load(Ordering::Relaxed) {
                return Err(CoreError::Cancelled);
            }
            let n = job.source.read(&mut read_block)?;
            if n == 0 {
                eof = true;
            } else {
                buf.extend_from_slice(&read_block[..n]);
            }
        }
        let len = ((b - buf_start) as usize).min(buf.len());
        let pcm = &buf[..len];
        progress(frac, &format!("Transcribing {}/{}", c.index + 1, chunks.len()));

        let t0 = Instant::now();
        let run = |engine: &mut dyn TranscriptionEngine| -> Result<(Vec<Segment>, InferenceBackend)> {
            let segs = engine.transcribe(pcm, &job.options, &job.cancel)?;
            Ok((segs, engine.backend()))
        };
        let outcome = match job.host.with_engine(job.model_path, gpu, run) {
            Err(e) if !e.is_cancelled() && gpu.is_some() => {
                // Runtime GPU failure → demote and retry this chunk on CPU.
                log::warn!("GPU inference failed: {e}");
                gpu = None;
                job.host.demote_to_cpu(job.model_path)?;
                job.host.with_engine(job.model_path, None, run)
            }
            other => other,
        };
        let (segs, used) = outcome?;
        inference += t0.elapsed();
        transcribed_audio += len as f64 / rate;
        backend = Some(used);
        let abs: Vec<Segment> = segs
            .into_iter()
            .map(|mut s| {
                s.start_s += c.start_s;
                s.end_s += c.start_s;
                for w in s.words.iter_mut() {
                    w.start_s += c.start_s;
                    w.end_s += c.start_s;
                }
                s
            })
            .collect();
        if let Some(f) = journal_file.as_mut() {
            writeln!(f, "{}", serde_json::to_string(&JournalEntry { chunk: c.index, segments: abs.clone() })?)?;
            f.flush()?;
        }
        results.insert(c.index, abs);
    }
    progress(1.0, "Merging");
    let merged = chunking::merge(&chunks, &results.into_iter().collect::<Vec<_>>());
    let inference_s = inference.as_secs_f64();
    Ok(Transcript {
        segments: merged,
        language: job.options.language.clone(),
        model: job.model_id.into(),
        backend,
        chunks_total: chunks.len(),
        chunks_skipped_silent: skipped,
        chunks_resumed,
        audio_s: job.duration_s,
        inference_s,
        speed_factor: if inference_s > 0.0 { transcribed_audio / inference_s } else { 0.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::SyntheticSpeech;
    use std::sync::atomic::AtomicUsize;

    /// Fake engine: one segment per chunk; can be told to fail on GPU.
    struct Fake {
        backend: InferenceBackend,
        fail_gpu_infer: bool,
        calls: Arc<AtomicUsize>,
    }
    impl TranscriptionEngine for Fake {
        fn backend(&self) -> InferenceBackend {
            self.backend
        }
        fn transcribe(&mut self, pcm: &[f32], _: &TranscribeOptions, _: &Arc<AtomicBool>) -> Result<Vec<Segment>> {
            if self.fail_gpu_infer && self.backend != InferenceBackend::Cpu {
                return Err(CoreError::Gpu("out of memory".into()));
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            let d = pcm.len() as f64 / 16000.0;
            Ok(vec![Segment { start_s: d / 2.0 - 0.5, end_s: d / 2.0 + 0.5, text: "x".into(), confidence: None, speaker: None, words: vec![] }])
        }
    }
    struct FakeFactory {
        gpu_init_fails: bool,
        gpu_infer_fails: bool,
        calls: Arc<AtomicUsize>,
    }
    impl EngineFactory for FakeFactory {
        fn create(&self, _: &Path, b: InferenceBackend) -> Result<Box<dyn TranscriptionEngine>> {
            if b != InferenceBackend::Cpu && self.gpu_init_fails {
                return Err(CoreError::Gpu("no device".into()));
            }
            Ok(Box::new(Fake { backend: b, fail_gpu_infer: self.gpu_infer_fails, calls: self.calls.clone() }))
        }
    }

    fn run(gpu_init_fails: bool, gpu_infer_fails: bool, journal: Option<&Journal>, cancel_after: Option<usize>) -> (Result<Transcript>, usize) {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("m.bin");
        std::fs::write(&model, b"x").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let host = ModelHost::new(Arc::new(FakeFactory { gpu_init_fails, gpu_infer_fails, calls: calls.clone() }));
        let mut src = SyntheticSpeech::new(120.0, 16000);
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let mut n = 0;
        let r = transcribe(
            TranscribeJob {
                source: &mut src,
                source_offset_s: 0.0,
                duration_s: 120.0,
                plan: ChunkPlan::new(30.0, 1.0),
                envelope: None,
                host: &host,
                model_path: &model,
                model_id: "fake",
                gpu: Some(InferenceBackend::Cuda),
                options: TranscribeOptions::default(),
                journal,
                cancel,
            },
            |_, _| {
                n += 1;
                if Some(n) == cancel_after.map(|c| c + 1) {
                    c2.store(true, Ordering::SeqCst);
                }
            },
        );
        (r, calls.load(Ordering::SeqCst))
    }

    #[test]
    fn gpu_init_failure_falls_back_to_cpu() {
        let (r, _) = run(true, false, None, None);
        let t = r.unwrap();
        assert_eq!(t.backend, Some(InferenceBackend::Cpu));
        assert_eq!(t.segments.len(), t.chunks_total);
    }

    #[test]
    fn gpu_runtime_failure_retries_on_cpu() {
        let (r, _) = run(false, true, None, None);
        assert_eq!(r.unwrap().backend, Some(InferenceBackend::Cpu));
    }

    #[test]
    fn resumes_from_journal_after_interruption() {
        let dir = tempfile::tempdir().unwrap();
        let chunks = chunking::plan(120.0, ChunkPlan::new(30.0, 1.0), None);
        let j = Journal::open(dir.path().join("j.jsonl"), "media", "fake", Some("sk"), &chunks);
        let (r, first_calls) = run(false, false, Some(&j), Some(2));
        assert!(r.unwrap_err().is_cancelled());
        assert_eq!(j.completed().len(), first_calls);
        let (r, second_calls) = run(false, false, Some(&j), None);
        let t = r.unwrap();
        assert_eq!(t.chunks_resumed, first_calls);
        assert_eq!(first_calls + second_calls, chunks.len(), "no chunk transcribed twice");
        assert_eq!(t.segments.len(), chunks.len());
    }

    #[test]
    fn idle_model_is_unloaded() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("m.bin");
        std::fs::write(&model, b"x").unwrap();
        let host = ModelHost::new(Arc::new(FakeFactory { gpu_init_fails: false, gpu_infer_fails: false, calls: Default::default() }));
        host.with_engine(&model, None, |_| Ok(())).unwrap();
        assert!(host.status().loaded_model.is_some());
        assert!(!host.unload_if_idle(Duration::from_secs(60)));
        assert!(host.unload_if_idle(Duration::ZERO));
        assert!(host.status().loaded_model.is_none());
    }

    #[test]
    fn missing_engine_reports_unsupported() {
        if engine_available() {
            return;
        }
        let host = ModelHost::new(default_factory());
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("m.bin");
        std::fs::write(&model, b"x").unwrap();
        assert!(matches!(host.with_engine(&model, None, |_| Ok(())), Err(CoreError::Unsupported(_))));
    }
}
