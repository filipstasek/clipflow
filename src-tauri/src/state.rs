//! Application state shared by all commands.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clipflow_core::cache::BoundedCache;
use clipflow_core::hardware::{self, HardwareInfo};
use clipflow_core::media::Ffmpeg;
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
    /// Small in-memory LRU of envelopes (each ≤ ~1 MB per hour of audio).
    pub envelopes: RwLock<HashMap<String, Arc<ActivityEnvelope>>>,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(queue_events: Arc<dyn clipflow_core::tasks::TaskEvents>) -> Shared {
        let dirs = AppDirs::discover();
        let settings = AppSettings::load(&dirs.settings_file());
        // Hardware detection never blocks or fails startup.
        let hw = if settings.detect_on_startup { hardware::detect() } else { HardwareInfo::fallback() };
        let profile = settings.profile.unwrap_or_else(|| profiles::recommend(&hw));
        let params = profiles::resolve(profile, &hw, &settings.overrides);
        let queue = TaskQueue::new(limits(&params, &settings), queue_events);
        let monitor = Arc::new(ResourceMonitor::new());
        {
            let m = monitor.clone();
            let p = params.clone();
            queue.set_pressure_probe(move || m.pressure(&p));
        }
        let ffmpeg = Ffmpeg::locate(settings.ffmpeg_path.as_deref()).ok().map(|f| f.with_priority(settings.effective_priority()));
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
        *self.ffmpeg.write() = Ffmpeg::locate(s.ffmpeg_path.as_deref()).ok().map(|f| f.with_priority(s.effective_priority()));
    }

    pub fn models(&self) -> ModelStore {
        ModelStore::new(self.dirs.models(&self.settings.read()))
    }

    pub fn cache(&self) -> BoundedCache {
        BoundedCache::new(self.dirs.cache(&self.settings.read()), self.params.read().cache_budget_bytes)
    }

    pub fn ffmpeg(&self) -> Result<Ffmpeg, String> {
        self.ffmpeg.read().clone().ok_or_else(|| clipflow_core::CoreError::FfmpegNotFound.to_string())
    }

    pub fn proxies_dir(&self) -> PathBuf {
        self.dirs.cache(&self.settings.read()).join("proxies")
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
