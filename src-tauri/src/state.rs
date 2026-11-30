//! Application state shared by all commands.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clipflow_core::cache::BoundedCache;
use clipflow_core::hardware::HardwareInfo;
use clipflow_core::media::{Ffmpeg, MediaInfo};
use clipflow_core::models::ModelStore;
use clipflow_core::profiles::{self, ProcessingParams};
use clipflow_core::resources::ResourceMonitor;
use clipflow_core::settings::{AppDirs, AppSettings};
use clipflow_core::silence::ActivityEnvelope;
use clipflow_core::tasks::{QueueLimits, TaskQueue};
use clipflow_core::transcription::{self, ModelHost};

pub struct AppState {
    pub dirs: AppDirs,
    pub settings: RwLock<AppSettings>,
    pub hardware: RwLock<HardwareInfo>,
    pub params: RwLock<ProcessingParams>,
    pub queue: TaskQueue,
    pub monitor: Arc<ResourceMonitor>,
    pub host: Arc<ModelHost>,
    pub ffmpeg: RwLock<Option<Ffmpeg>>,
    /// Small in-memory set of envelopes (each ≤ ~1 MB per hour of audio).
    pub envelopes: RwLock<HashMap<String, Arc<ActivityEnvelope>>>,
    /// ffprobe results keyed by file identity (path + size + mtime).
    probes: RwLock<HashMap<String, MediaInfo>>,
    /// One FFmpeg download at a time.
    ffmpeg_fetch: parking_lot::Mutex<()>,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(queue_events: Arc<dyn clipflow_core::tasks::TaskEvents>) -> Shared {
        let dirs = AppDirs::discover();
        let settings = AppSettings::load(&dirs.settings_file());
        // Real detection runs in the background after the window opens.
        let hw = HardwareInfo::fallback();
        let profile = settings.profile.unwrap_or_else(|| profiles::recommend(&hw));
        let params = profiles::resolve(profile, &hw, &settings.overrides);
        let queue = TaskQueue::new(limits(&params, &settings), queue_events);
        let monitor = Arc::new(ResourceMonitor::new());
        {
            let m = monitor.clone();
            let p = params.clone();
            queue.set_pressure_probe(move || m.pressure(&p));
        }
        let downloaded = clipflow_core::tools::ffmpeg_dir(&dirs.data);
        let ffmpeg = Ffmpeg::locate_with(settings.ffmpeg_path.as_deref(), Some(&downloaded)).ok().map(|f| f.with_priority(settings.effective_priority()));
        Arc::new(Self {
            dirs,
            settings: RwLock::new(settings),
            hardware: RwLock::new(hw),
            params: RwLock::new(params),
            queue,
            monitor,
            host: Arc::new(ModelHost::new(transcription::default_factory())),
            ffmpeg: RwLock::new(ffmpeg),
            envelopes: RwLock::new(HashMap::new()),
            probes: RwLock::new(HashMap::new()),
            ffmpeg_fetch: parking_lot::Mutex::new(()),
        })
    }

    /// Re-resolve parameters after settings or hardware changed.
    pub fn refresh_params(self: &Arc<Self>) {
        let s = self.settings.read().clone();
        let hw = self.hardware.read().clone();
        let profile = s.profile.unwrap_or_else(|| profiles::recommend(&hw));
        let p = profiles::resolve(profile, &hw, &s.overrides);
        self.queue.set_limits(limits(&p, &s));
        let m = self.monitor.clone();
        let pc = p.clone();
        self.queue.set_pressure_probe(move || m.pressure(&pc));
        *self.params.write() = p;
        // Locating FFmpeg spawns processes; only redo it when the path changed.
        let mut ff = self.ffmpeg.write();
        let same_path = ff.as_ref().map(|f| s.ffmpeg_path.as_ref().map_or(true, |p| *p == f.ffmpeg)).unwrap_or(false);
        if same_path {
            if let Some(f) = ff.as_mut() {
                f.priority = s.effective_priority();
            }
        } else {
            *ff = Ffmpeg::locate_with(s.ffmpeg_path.as_deref(), Some(&self.ffmpeg_dir())).ok().map(|f| f.with_priority(s.effective_priority()));
        }
    }

    /// ffprobe with a cache: one probe per file version per session.
    pub fn probe(&self, path: &Path) -> clipflow_core::Result<MediaInfo> {
        let key = BoundedCache::media_key(path);
        if let Some(i) = self.probes.read().get(&key) {
            return Ok(i.clone());
        }
        let ff = self.ffmpeg().map_err(clipflow_core::CoreError::Media)?;
        let info = ff.probe(path)?;
        let mut m = self.probes.write();
        if m.len() >= 64 {
            m.clear();
        }
        m.insert(key, info.clone());
        Ok(info)
    }

    pub fn models(&self) -> ModelStore {
        ModelStore::new(self.dirs.models(&self.settings.read()))
    }

    pub fn cache(&self) -> BoundedCache {
        BoundedCache::new(self.dirs.cache(&self.settings.read()), self.params.read().cache_budget_bytes)
    }

    pub fn ffmpeg_dir(&self) -> PathBuf {
        clipflow_core::tools::ffmpeg_dir(&self.dirs.data)
    }

    /// FFmpeg, downloading it first when this computer has none. Only call
    /// off the UI thread (tasks, blocking commands).
    pub fn ffmpeg(&self) -> Result<Ffmpeg, String> {
        self.ffmpeg_with_progress(|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).map_err(|e| e.to_string())
    }

    pub fn ffmpeg_with_progress(
        &self,
        mut progress: impl FnMut(u64, u64),
        cancel: &std::sync::atomic::AtomicBool,
    ) -> clipflow_core::Result<Ffmpeg> {
        if let Some(f) = self.ffmpeg.read().clone() {
            return Ok(f);
        }
        let _one = self.ffmpeg_fetch.lock();
        if let Some(f) = self.ffmpeg.read().clone() {
            return Ok(f);
        }
        let dir = self.ffmpeg_dir();
        clipflow_core::tools::download_ffmpeg(&dir, cancel, &mut progress)?;
        let s = self.settings.read().clone();
        let f = Ffmpeg::locate_with(s.ffmpeg_path.as_deref(), Some(&dir))
            .map_err(|_| clipflow_core::CoreError::FfmpegNotFound)?
            .with_priority(s.effective_priority());
        *self.ffmpeg.write() = Some(f.clone());
        Ok(f)
    }

    pub fn benchmarks_dir(&self) -> PathBuf {
        self.dirs.data.join("benchmarks")
    }

    pub fn remember_envelope(&self, key: &str, env: Arc<ActivityEnvelope>) {
        let mut m = self.envelopes.write();
        if m.len() >= 8 {
            if let Some(k) = m.keys().next().cloned() {
                m.remove(&k);
            }
        }
        m.insert(key.to_string(), env);
    }

    /// Envelope from memory, else from the disk cache.
    pub fn envelope(&self, key: &str) -> Option<Arc<ActivityEnvelope>> {
        if let Some(e) = self.envelopes.read().get(key) {
            return Some(e.clone());
        }
        let path = self.cache().path(key, "env").ok()?;
        let e = Arc::new(ActivityEnvelope::load(&path).ok()?);
        self.remember_envelope(key, e.clone());
        Some(e)
    }
}

fn limits(p: &ProcessingParams, s: &AppSettings) -> QueueLimits {
    QueueLimits {
        max_concurrent: p.max_concurrent_tasks,
        max_inference: p.max_concurrent_inference,
        priority: s.effective_priority(),
    }
}

pub fn envelope_key(media: &Path, stream: usize, channel: Option<usize>, window_ms: u32) -> String {
    format!(
        "{}-a{stream}-c{}-w{window_ms}",
        BoundedCache::media_key(media),
        channel.map(|c| c.to_string()).unwrap_or_else(|| "m".into())
    )
}
