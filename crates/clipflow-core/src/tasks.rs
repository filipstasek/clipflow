//! Background task queue.
//!
//! * Every job runs on a worker thread — never on the UI thread.
//! * Concurrency is bounded and adapts to memory pressure.
//! * Inference jobs (transcription, diarization) are additionally limited so
//!   only one model is busy at a time.
//! * Jobs are cooperative: they poll [`TaskContext::check`] and stop promptly
//!   when cancelled.
//! * Failed jobs can be retried automatically (`max_retries`).
//! * Progress events are throttled so a fast job cannot flood the UI.

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::priority::{self, ProcessingPriority};
use crate::resources::{adaptive_concurrency, MemoryPressure};
use crate::util::unix_now;
use crate::{CoreError, Result};

pub type TaskId = u64;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    SilenceDetection,
    Transcription,
    Diarization,
    AudioAnalysis,
    ProxyGeneration,
    MulticamAnalysis,
    SyncAnalysis,
    ModelDownload,
    Benchmark,
    Export,
}

impl TaskKind {
    /// Uses an AI model (counts against the inference limit). The benchmark
    /// loads its own model, so it is serialized with real inference too.
    pub fn is_inference(self) -> bool {
        matches!(self, TaskKind::Transcription | TaskKind::Diarization | TaskKind::Benchmark)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_terminal(self) -> bool {
        matches!(self, TaskState::Completed | TaskState::Failed | TaskState::Cancelled)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskInfo {
    pub id: TaskId,
    pub kind: TaskKind,
    pub title: String,
    pub state: TaskState,
    /// 0.0 – 1.0
    pub progress: f32,
    pub message: String,
    pub error: Option<String>,
    pub attempts: u32,
    pub max_retries: u32,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub result: Option<serde_json::Value>,
}

pub type Job = Box<dyn FnMut(&TaskContext) -> Result<serde_json::Value> + Send>;

pub struct TaskSpec {
    pub kind: TaskKind,
    pub title: String,
    pub max_retries: u32,
    pub job: Job,
}

impl TaskSpec {
    pub fn new(
        kind: TaskKind,
        title: impl Into<String>,
        job: impl FnMut(&TaskContext) -> Result<serde_json::Value> + Send + 'static,
    ) -> Self {
        Self { kind, title: title.into(), max_retries: 0, job: Box::new(job) }
    }

    pub fn retries(mut self, n: u32) -> Self {
        self.max_retries = n;
        self
    }
}

/// Receives task updates (the Tauri shell forwards them to the UI).
pub trait TaskEvents: Send + Sync {
    fn on_update(&self, info: &TaskInfo);
}

impl<F: Fn(&TaskInfo) + Send + Sync> TaskEvents for F {
    fn on_update(&self, info: &TaskInfo) {
        self(info)
    }
}

/// Handed to a running job.
pub struct TaskContext {
    pub id: TaskId,
    cancel: Arc<AtomicBool>,
    inner: Arc<Inner>,
    last_emit: Mutex<Instant>,
}

impl TaskContext {
    /// Returns `Err(Cancelled)` if the task was cancelled. Call often.
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(CoreError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Shared cancel flag, for engines that need an owned handle (whisper abort).
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    /// The raw cancel flag, for APIs that poll an `AtomicBool`.
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// Report progress (0–1) with a status message. Throttled to ~10 Hz.
    pub fn progress(&self, fraction: f32, message: impl Into<String>) {
        let fraction = fraction.clamp(0.0, 1.0);
        let mut last = self.last_emit.lock();
        let force = fraction >= 1.0;
        if !force && last.elapsed() < Duration::from_millis(100) {
            return;
        }
        *last = Instant::now();
        drop(last);
        let info = {
            let mut st = self.inner.state.lock();
            let Some(t) = st.find_mut(self.id) else { return };
            t.info.progress = fraction;
            t.info.message = message.into();
            t.info.clone()
        };
        self.inner.events.on_update(&info);
    }
}

struct Entry {
    info: TaskInfo,
    cancel: Arc<AtomicBool>,
    job: Option<Job>,
    started: Option<Instant>,
}

#[derive(Default)]
struct QueueState {
    entries: VecDeque<Entry>,
    next_id: TaskId,
    running: usize,
    running_inference: usize,
    shutdown: bool,
}

impl QueueState {
    fn find_mut(&mut self, id: TaskId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.info.id == id)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QueueLimits {
    pub max_concurrent: usize,
    pub max_inference: usize,
    pub priority: ProcessingPriority,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self { max_concurrent: 2, max_inference: 1, priority: ProcessingPriority::Normal }
    }
}

type PressureFn = Box<dyn Fn() -> MemoryPressure + Send + Sync>;

struct Inner {
    state: Mutex<QueueState>,
    cv: Condvar,
    events: Arc<dyn TaskEvents>,
    limits: Mutex<QueueLimits>,
    pressure: Mutex<Option<PressureFn>>,
}

const MAX_HISTORY: usize = 200;

#[derive(Clone)]
pub struct TaskQueue {
    inner: Arc<Inner>,
}

impl TaskQueue {
    pub fn new(limits: QueueLimits, events: Arc<dyn TaskEvents>) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(QueueState { next_id: 1, ..Default::default() }),
            cv: Condvar::new(),
            events,
            limits: Mutex::new(limits),
            pressure: Mutex::new(None),
        });
        let d = inner.clone();
        std::thread::Builder::new()
            .name("clipflow-dispatcher".into())
            .spawn(move || dispatcher(d))
            .expect("spawn dispatcher");
        Self { inner }
    }

    /// Install a memory-pressure probe used for adaptive concurrency.
    pub fn set_pressure_probe(&self, f: impl Fn() -> MemoryPressure + Send + Sync + 'static) {
        *self.inner.pressure.lock() = Some(Box::new(f));
    }

    pub fn set_limits(&self, limits: QueueLimits) {
        *self.inner.limits.lock() = limits;
        self.inner.cv.notify_all();
    }

    pub fn limits(&self) -> QueueLimits {
        *self.inner.limits.lock()
    }

    pub fn submit(&self, spec: TaskSpec) -> TaskId {
        let info = {
            let mut st = self.inner.state.lock();
            let id = st.next_id;
            st.next_id += 1;
            let info = TaskInfo {
                id,
                kind: spec.kind,
                title: spec.title,
                state: TaskState::Queued,
                progress: 0.0,
                message: "Queued".into(),
                error: None,
                attempts: 0,
                max_retries: spec.max_retries,
                created_at: unix_now(),
                started_at: None,
                finished_at: None,
                elapsed_ms: None,
                result: None,
            };
            st.entries.push_back(Entry {
                info: info.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
                job: Some(spec.job),
                started: None,
            });
            prune_history(&mut st);
            info
        };
        self.inner.events.on_update(&info);
        self.inner.cv.notify_all();
        info.id
    }

    /// Cancel a queued or running task. Running jobs stop at their next check.
    pub fn cancel(&self, id: TaskId) -> bool {
        let info = {
            let mut st = self.inner.state.lock();
            let Some(e) = st.find_mut(id) else { return false };
            if e.info.state.is_terminal() {
                return false;
            }
            e.cancel.store(true, Ordering::Relaxed);
            if e.info.state == TaskState::Queued {
                e.info.state = TaskState::Cancelled;
                e.info.message = "Cancelled".into();
                e.info.finished_at = Some(unix_now());
                e.job = None;
                Some(e.info.clone())
            } else {
                e.info.message = "Cancelling…".into();
                Some(e.info.clone())
            }
        };
        if let Some(i) = info {
            self.inner.events.on_update(&i);
        }
        self.inner.cv.notify_all();
        true
    }

    pub fn cancel_all(&self) {
        let ids: Vec<TaskId> = self.list().iter().filter(|t| !t.state.is_terminal()).map(|t| t.id).collect();
        for id in ids {
            self.cancel(id);
        }
    }

    pub fn get(&self, id: TaskId) -> Option<TaskInfo> {
        self.inner.state.lock().entries.iter().find(|e| e.info.id == id).map(|e| e.info.clone())
    }

    pub fn list(&self) -> Vec<TaskInfo> {
        self.inner.state.lock().entries.iter().map(|e| e.info.clone()).collect()
    }

    /// Remove finished tasks from the history.
    pub fn clear_finished(&self) {
        self.inner.state.lock().entries.retain(|e| !e.info.state.is_terminal());
    }

    /// Block until the task is terminal or the timeout passes (tests, CLI).
    pub fn wait(&self, id: TaskId, timeout: Duration) -> Option<TaskInfo> {
        let deadline = Instant::now() + timeout;
        loop {
            let info = self.get(id)?;
            if info.state.is_terminal() || Instant::now() >= deadline {
                return Some(info);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl TaskQueue {
    /// Cancel everything and stop the dispatcher (application exit).
    pub fn shutdown(&self) {
        let mut st = self.inner.state.lock();
        st.shutdown = true;
        for e in st.entries.iter() {
            e.cancel.store(true, Ordering::Relaxed);
        }
        drop(st);
        self.inner.cv.notify_all();
    }
}

fn prune_history(st: &mut QueueState) {
    while st.entries.len() > MAX_HISTORY {
        match st.entries.iter().position(|e| e.info.state.is_terminal()) {
            Some(i) => {
                st.entries.remove(i);
            }
            None => break,
        }
    }
}

fn dispatcher(inner: Arc<Inner>) {
    loop {
        let limits = *inner.limits.lock();
        let pressure = inner.pressure.lock().as_ref().map(|f| f()).unwrap_or(MemoryPressure::Normal);

        let mut st = inner.state.lock();
        if st.shutdown {
            return;
        }
        let mut allowed = adaptive_from_limits(limits.max_concurrent, pressure);
        // Never deadlock: with nothing running, always allow one task.
        if allowed == 0 && st.running == 0 {
            allowed = 1;
        }

        let mut launched = None;
        if st.running < allowed {
            let running_inference = st.running_inference;
            let pos = st.entries.iter().position(|e| {
                e.info.state == TaskState::Queued
                    && e.job.is_some()
                    && (!e.info.kind.is_inference() || running_inference < limits.max_inference)
            });
            if let Some(pos) = pos {
                let e = &mut st.entries[pos];
                e.info.state = TaskState::Running;
                e.info.attempts += 1;
                e.info.message = if e.info.attempts > 1 {
                    format!("Retrying (attempt {})", e.info.attempts)
                } else {
                    "Starting".into()
                };
                e.info.started_at.get_or_insert(unix_now());
                e.started.get_or_insert_with(Instant::now);
                let job = e.job.take().expect("job present");
                let ctx = TaskContext {
                    id: e.info.id,
                    cancel: e.cancel.clone(),
                    inner: inner.clone(),
                    last_emit: Mutex::new(Instant::now() - Duration::from_secs(1)),
                };
                let is_inf = e.info.kind.is_inference();
                let info = e.info.clone();
                st.running += 1;
                if is_inf {
                    st.running_inference += 1;
                }
                launched = Some((job, ctx, is_inf, info));
            }
        }

        match launched {
            Some((job, ctx, is_inf, info)) => {
                drop(st);
                inner.events.on_update(&info);
                let worker_inner = inner.clone();
                let prio = limits.priority;
                let spawned = std::thread::Builder::new()
                    .name(format!("clipflow-task-{}", ctx.id))
                    .spawn(move || run_job(worker_inner, job, ctx, is_inf, prio));
                if spawned.is_err() {
                    log::error!("failed to spawn worker thread");
                }
            }
            None => {
                // Wake on submit/finish/cancel, or periodically to re-check pressure.
                inner.cv.wait_for(&mut st, Duration::from_millis(500));
            }
        }
    }
}

fn adaptive_from_limits(max: usize, pressure: MemoryPressure) -> usize {
    adaptive_concurrency(max, pressure)
}

fn run_job(inner: Arc<Inner>, mut job: Job, ctx: TaskContext, is_inf: bool, prio: ProcessingPriority) {
    priority::apply_to_current_thread(prio);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&ctx)))
        .unwrap_or_else(|_| Err(CoreError::Inference("task panicked".into())));

    let info = {
        let mut st = inner.state.lock();
        st.running -= 1;
        if is_inf {
            st.running_inference -= 1;
        }
        let Some(e) = st.find_mut(ctx.id) else { return };
        let now = unix_now();
        let elapsed = e.started.map(|s| s.elapsed().as_millis() as u64);
        match outcome {
            Ok(v) => {
                e.info.state = TaskState::Completed;
                e.info.progress = 1.0;
                e.info.message = "Done".into();
                e.info.result = Some(v);
                e.info.finished_at = Some(now);
                e.info.elapsed_ms = elapsed;
            }
            Err(err) if err.is_cancelled() || e.cancel.load(Ordering::Relaxed) => {
                e.info.state = TaskState::Cancelled;
                e.info.message = "Cancelled".into();
                e.info.finished_at = Some(now);
                e.info.elapsed_ms = elapsed;
            }
            Err(err) if e.info.attempts <= e.info.max_retries => {
                // Re-queue with the same job for another attempt.
                e.info.state = TaskState::Queued;
                e.info.error = Some(err.to_string());
                e.info.message = format!("Failed ({err}); will retry");
                e.job = Some(job);
            }
            Err(err) => {
                e.info.state = TaskState::Failed;
                e.info.error = Some(err.to_string());
                e.info.message = "Failed".into();
                e.info.finished_at = Some(now);
                e.info.elapsed_ms = elapsed;
            }
        }
        e.info.clone()
    };
    inner.events.on_update(&info);
    inner.cv.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn queue(max: usize) -> TaskQueue {
        TaskQueue::new(
            QueueLimits { max_concurrent: max, max_inference: 1, priority: ProcessingPriority::Normal },
            Arc::new(|_: &TaskInfo| {}),
        )
    }

    #[test]
    fn runs_and_completes() {
        let q = queue(2);
        let id = q.submit(TaskSpec::new(TaskKind::AudioAnalysis, "t", |ctx| {
            ctx.progress(0.5, "half");
            Ok(serde_json::json!(42))
        }));
        let t = q.wait(id, Duration::from_secs(5)).unwrap();
        assert_eq!(t.state, TaskState::Completed);
        assert_eq!(t.result, Some(serde_json::json!(42)));
    }

    #[test]
    fn cancellation_stops_running_job() {
        let q = queue(1);
        let id = q.submit(TaskSpec::new(TaskKind::AudioAnalysis, "loop", |ctx| loop {
            ctx.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }));
        std::thread::sleep(Duration::from_millis(50));
        assert!(q.cancel(id));
        assert_eq!(q.wait(id, Duration::from_secs(5)).unwrap().state, TaskState::Cancelled);
    }

    #[test]
    fn respects_concurrency_and_inference_limits() {
        let q = queue(3);
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let ids: Vec<_> = (0..4)
            .map(|_| {
                let (a, p) = (active.clone(), peak.clone());
                q.submit(TaskSpec::new(TaskKind::Transcription, "inf", move |_| {
                    let now = a.fetch_add(1, Ordering::SeqCst) + 1;
                    p.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    a.fetch_sub(1, Ordering::SeqCst);
                    Ok(serde_json::Value::Null)
                }))
            })
            .collect();
        for id in ids {
            assert_eq!(q.wait(id, Duration::from_secs(5)).unwrap().state, TaskState::Completed);
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1, "inference must be serialized");
    }

    #[test]
    fn retries_then_succeeds() {
        let q = queue(1);
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let id = q.submit(
            TaskSpec::new(TaskKind::Export, "flaky", move |_| {
                if n2.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(CoreError::Media("transient".into()))
                } else {
                    Ok(serde_json::Value::Null)
                }
            })
            .retries(2),
        );
        let t = q.wait(id, Duration::from_secs(5)).unwrap();
        assert_eq!(t.state, TaskState::Completed);
        assert_eq!(t.attempts, 2);
    }

    #[test]
    fn critical_pressure_still_makes_progress() {
        let q = queue(4);
        q.set_pressure_probe(|| MemoryPressure::Critical);
        let id = q.submit(TaskSpec::new(TaskKind::Export, "x", |_| Ok(serde_json::Value::Null)));
        assert_eq!(q.wait(id, Duration::from_secs(5)).unwrap().state, TaskState::Completed);
    }

    #[test]
    fn panicking_job_fails_cleanly() {
        let q = queue(1);
        let id = q.submit(TaskSpec::new(TaskKind::Export, "boom", |_| panic!("boom")));
        assert_eq!(q.wait(id, Duration::from_secs(5)).unwrap().state, TaskState::Failed);
    }
}
