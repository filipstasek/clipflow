//! Adaptive performance profiles.
//!
//! A profile is not a label: [`resolve`] turns (profile, detected hardware,
//! user overrides) into concrete [`ProcessingParams`] that every processing
//! module reads — thread counts, concurrency, GPU usage, model choice, chunk
//! sizes, buffer sizes, cache and memory budgets. Each decision is recorded in
//! `ProcessingParams::reasons` so the UI can explain *why*.

use serde::{Deserialize, Serialize};

use crate::hardware::{HardwareInfo, InferenceBackend};
use crate::models;

const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum PerformanceProfile {
    Eco,
    #[default]
    Balanced,
    Performance,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum GpuPolicy {
    /// Never use the GPU.
    Off,
    /// Use the GPU only when a backend is usable and VRAM is sufficient.
    #[default]
    Auto,
    /// Use the GPU whenever a backend is usable (still falls back to CPU).
    Prefer,
}

/// Optional user overrides applied on top of the profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProfileOverrides {
    pub cpu_threads: Option<usize>,
    pub max_concurrent_tasks: Option<usize>,
    pub gpu_policy: Option<GpuPolicy>,
    pub whisper_model: Option<String>,
    pub chunk_seconds: Option<f32>,
    pub chunk_overlap_seconds: Option<f32>,
    pub memory_budget_mb: Option<u64>,
    pub cache_budget_mb: Option<u64>,
    pub proxy_height: Option<u32>,
    pub live_multicam_preview: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcessingParams {
    pub profile: PerformanceProfile,
    /// Total CPU threads ClipFlow may keep busy at once.
    pub cpu_thread_budget: usize,
    /// Threads handed to a single inference job (whisper `n_threads`).
    pub threads_per_inference: usize,
    /// Tasks that may run concurrently (light + heavy).
    pub max_concurrent_tasks: usize,
    /// Model-inference tasks that may run concurrently.
    pub max_concurrent_inference: usize,
    pub gpu_policy: GpuPolicy,
    /// The GPU backend that will be tried first, if any. CPU is always the fallback.
    pub gpu_backend: Option<InferenceBackend>,
    pub whisper_model: String,
    pub transcription_chunk_s: f32,
    pub transcription_overlap_s: f32,
    /// Samples read from the decoder per block (bounded streaming buffer).
    pub audio_block_samples: usize,
    /// Activity-analysis window for silence detection / VAD.
    pub analysis_window_ms: u32,
    pub cache_budget_bytes: u64,
    /// Soft cap on ClipFlow's own RSS; above it new tasks are held back.
    pub memory_budget_bytes: u64,
    /// When system free RAM drops below this, concurrency is reduced.
    pub min_free_system_ram_bytes: u64,
    /// Unload an idle model after this many seconds.
    pub model_idle_unload_s: u64,
    pub proxy_height: u32,
    pub live_multicam_preview: bool,
    pub max_preview_streams: u32,
    /// Human-readable explanation of every derived value.
    pub reasons: Vec<String>,
}

/// Pick a sensible default profile for the detected hardware.
pub fn recommend(hw: &HardwareInfo) -> PerformanceProfile {
    let ram = hw.memory.total_bytes;
    let threads = hw.cpu.logical_threads;
    let vram = hw.free_vram_bytes().unwrap_or(0);
    if ram < 8 * GB || threads <= 4 {
        PerformanceProfile::Eco
    } else if hw.best_gpu_backend().is_some() && vram >= 6 * GB && threads >= 12 && ram >= 16 * GB {
        PerformanceProfile::Performance
    } else {
        PerformanceProfile::Balanced
    }
}

pub fn resolve(profile: PerformanceProfile, hw: &HardwareInfo, ov: &ProfileOverrides) -> ProcessingParams {
    use PerformanceProfile::*;
    let mut reasons = Vec::new();
    let logical = hw.cpu.logical_threads.max(1);
    let physical = hw.cpu.physical_or_estimate();
    let ram = hw.memory.total_bytes.max(GB);
    let low_ram = ram < 6 * GB;

    // --- CPU threads ----------------------------------------------------
    // Keep one physical core free on machines without SMT so the editor
    // (Premiere / Resolve) stays responsive.
    let balanced_threads = {
        let t = if logical == physical && physical > 2 { physical - 1 } else { physical };
        t.clamp(2, 8).min(logical)
    };
    let cpu_thread_budget = match profile {
        Eco => (physical / 2).clamp(1, 4),
        Balanced => balanced_threads,
        // Never below Balanced, even on small CPUs.
        Performance => logical.saturating_sub(2).clamp(2, 16).max(balanced_threads),
    };
    reasons.push(format!(
        "CPU budget {cpu_thread_budget} of {logical} threads ({physical} physical cores)."
    ));

    // --- Concurrency ----------------------------------------------------
    let mut max_concurrent_tasks = match profile {
        Eco => 1,
        Balanced => 2,
        Performance => (physical / 2).clamp(2, 4),
    };
    if low_ram {
        max_concurrent_tasks = 1;
        reasons.push("Less than 6 GB RAM: one task at a time.".into());
    }
    // Only one model is loaded at a time; inference is serialized.
    let max_concurrent_inference = 1;

    // --- GPU ------------------------------------------------------------
    let gpu_policy = match profile {
        Eco => GpuPolicy::Off,
        Balanced => GpuPolicy::Auto,
        Performance => GpuPolicy::Prefer,
    };
    let gpu_policy = ov.gpu_policy.unwrap_or(gpu_policy);
    let usable_backend = hw.best_gpu_backend();
    let free_vram = hw.free_vram_bytes();

    // --- Model ----------------------------------------------------------
    let mut model = match profile {
        Eco => {
            if ram >= 8 * GB {
                "small-q5_1"
            } else {
                "base-q5_1"
            }
        }
        Balanced => "small-q5_1",
        Performance => {
            let big_gpu = usable_backend.is_some() && free_vram.unwrap_or(0) >= 3 * GB && gpu_policy != GpuPolicy::Off;
            if big_gpu {
                "large-v3-turbo-q5_0"
            } else {
                "small-q8_0"
            }
        }
    }
    .to_string();
    if low_ram && model != "base-q5_1" {
        model = "base-q5_1".into();
        reasons.push("Low RAM: using Whisper Base to stay within memory.".into());
    }
    if let Some(m) = &ov.whisper_model {
        if models::spec(m).is_some() {
            model = m.clone();
            reasons.push(format!("Model overridden by user: {m}."));
        }
    }
    let spec = models::spec(&model).expect("catalog model");

    let gpu_backend = match (gpu_policy, usable_backend) {
        (GpuPolicy::Off, _) => {
            reasons.push("GPU disabled for this profile; CPU inference.".into());
            None
        }
        (_, None) => {
            reasons.push("No usable GPU backend in this build/system; CPU inference.".into());
            None
        }
        (GpuPolicy::Auto, Some(b)) => {
            // Leave headroom for the NLE's own GPU use.
            let need = spec.est_vram_bytes + 1024 * MB;
            match free_vram {
                Some(v) if v >= need => {
                    reasons.push(format!("{} selected: {} MB VRAM free.", b.label(), v / MB));
                    Some(b)
                }
                Some(v) => {
                    reasons.push(format!(
                        "Only {} MB VRAM free (need ~{} MB incl. headroom for your editor); CPU inference.",
                        v / MB,
                        need / MB
                    ));
                    None
                }
                None => {
                    reasons.push(format!("{} available but VRAM unknown; trying GPU with CPU fallback.", b.label()));
                    Some(b)
                }
            }
        }
        (GpuPolicy::Prefer, Some(b)) => {
            reasons.push(format!("{} preferred; CPU fallback on failure.", b.label()));
            Some(b)
        }
    };

    // With GPU inference the CPU only feeds the GPU; fewer threads suffice.
    let mut threads_per_inference = if gpu_backend.is_some() {
        cpu_thread_budget.min(4)
    } else {
        cpu_thread_budget
    };

    // --- Chunking / buffers ----------------------------------------------
    // Whisper's native window is 30 s. Overlap protects words at boundaries.
    let (chunk_s, overlap_s) = match profile {
        Eco => (30.0, 1.0),
        Balanced => (30.0, 1.5),
        Performance => (30.0, 2.0),
    };
    let audio_block_samples = match profile {
        Eco => 4_096,
        Balanced => 16_384,
        Performance => 65_536,
    };
    let analysis_window_ms = match profile {
        Eco => 30,
        _ => 20,
    };

    // --- Memory ------------------------------------------------------------
    let (mem_cap, mem_frac) = match profile {
        Eco => (2 * GB, 0.15),
        Balanced => (4 * GB, 0.25),
        Performance => (12 * GB, 0.40),
    };
    let mut memory_budget_bytes = ((ram as f64 * mem_frac) as u64).min(mem_cap).max(512 * MB);
    // The model must fit in the budget, or nothing could ever run.
    memory_budget_bytes = memory_budget_bytes.max(spec.est_ram_bytes + 384 * MB);
    let min_free_system_ram_bytes = match profile {
        Eco => (ram / 5).max(GB),
        Balanced => (ram / 8).max(GB),
        Performance => (ram / 12).max(GB),
    };
    let cache_budget_bytes = match profile {
        Eco => 512 * MB,
        Balanced => 2 * GB,
        Performance => 8 * GB,
    };
    let model_idle_unload_s = match profile {
        Eco => 30,
        Balanced => 120,
        Performance => 600,
    };

    // --- Preview ---------------------------------------------------------
    let (proxy_height, live_preview, max_preview_streams) = match profile {
        Eco => (540, false, 1),
        Balanced => (720, true, 2),
        Performance => (1080, true, 4),
    };

    let mut p = ProcessingParams {
        profile,
        cpu_thread_budget,
        threads_per_inference,
        max_concurrent_tasks,
        max_concurrent_inference,
        gpu_policy,
        gpu_backend,
        whisper_model: model,
        transcription_chunk_s: chunk_s,
        transcription_overlap_s: overlap_s,
        audio_block_samples,
        analysis_window_ms,
        cache_budget_bytes,
        memory_budget_bytes,
        min_free_system_ram_bytes,
        model_idle_unload_s,
        proxy_height,
        live_multicam_preview: live_preview,
        max_preview_streams,
        reasons: Vec::new(),
    };

    // --- User overrides (last word, but clamped to sane ranges) -----------
    if let Some(t) = ov.cpu_threads {
        let t = t.clamp(1, logical);
        p.cpu_thread_budget = t;
        threads_per_inference = threads_per_inference.min(t);
        reasons.push(format!("CPU threads limited by user to {t}."));
    }
    p.threads_per_inference = threads_per_inference.max(1);
    if let Some(c) = ov.max_concurrent_tasks {
        p.max_concurrent_tasks = c.clamp(1, 8);
    }
    if let Some(c) = ov.chunk_seconds {
        p.transcription_chunk_s = c.clamp(5.0, 30.0);
    }
    if let Some(o) = ov.chunk_overlap_seconds {
        p.transcription_overlap_s = o.clamp(0.0, p.transcription_chunk_s / 4.0);
    }
    if let Some(m) = ov.memory_budget_mb {
        p.memory_budget_bytes = (m * MB).max(spec.est_ram_bytes + 256 * MB);
    }
    if let Some(c) = ov.cache_budget_mb {
        p.cache_budget_bytes = c.max(64) * MB;
    }
    if let Some(h) = ov.proxy_height {
        p.proxy_height = h.clamp(240, 2160);
    }
    if let Some(l) = ov.live_multicam_preview {
        p.live_multicam_preview = l;
    }
    p.reasons = reasons;
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::*;

    fn machine(threads: usize, cores: usize, ram_gb: u64, nvidia_vram_mb: Option<u64>, cuda_build: bool) -> HardwareInfo {
        let mut hw = HardwareInfo::fallback();
        hw.warnings.clear();
        hw.cpu.logical_threads = threads;
        hw.cpu.physical_cores = Some(cores);
        hw.memory.total_bytes = ram_gb * GB;
        hw.memory.available_bytes = ram_gb * GB / 2;
        if let Some(v) = nvidia_vram_mb {
            hw.gpus.push(GpuInfo {
                name: "NVIDIA GeForce GTX 1650 Ti".into(),
                vendor: GpuVendor::Nvidia,
                vram_total_bytes: Some(v * MB),
                vram_free_bytes: Some(v * MB - 300 * MB),
                driver_version: None,
                integrated: false,
                source: "nvidia-smi".into(),
            });
            hw.backends.push(BackendSupport {
                backend: InferenceBackend::Cuda,
                available_on_system: true,
                compiled_in: cuda_build,
                note: String::new(),
            });
        }
        hw
    }

    /// Reference machine: i5-10300H (4C/8T), GTX 1650 Ti 4 GB, 32 GB RAM.
    fn reference(cuda_build: bool) -> HardwareInfo {
        machine(8, 4, 32, Some(4096), cuda_build)
    }

    #[test]
    fn reference_machine_defaults_to_balanced() {
        assert_eq!(recommend(&reference(true)), PerformanceProfile::Balanced);
    }

    #[test]
    fn profiles_change_real_parameters() {
        let hw = reference(true);
        let eco = resolve(PerformanceProfile::Eco, &hw, &Default::default());
        let bal = resolve(PerformanceProfile::Balanced, &hw, &Default::default());
        let perf = resolve(PerformanceProfile::Performance, &hw, &Default::default());
        assert!(eco.cpu_thread_budget < bal.cpu_thread_budget);
        assert!(bal.cpu_thread_budget <= perf.cpu_thread_budget);
        assert!(eco.max_concurrent_tasks < perf.max_concurrent_tasks);
        assert!(eco.memory_budget_bytes < perf.memory_budget_bytes);
        assert!(eco.cache_budget_bytes < bal.cache_budget_bytes);
        assert_eq!(eco.gpu_backend, None);
        assert_eq!(bal.whisper_model, "small-q5_1");
        assert!(!eco.live_multicam_preview);
    }

    #[test]
    fn balanced_on_reference_uses_cuda_when_compiled() {
        let p = resolve(PerformanceProfile::Balanced, &reference(true), &Default::default());
        assert_eq!(p.gpu_backend, Some(InferenceBackend::Cuda));
        assert!(p.threads_per_inference <= 4);
    }

    #[test]
    fn never_assumes_gpu() {
        // Driver present but this build has no CUDA → CPU.
        let p = resolve(PerformanceProfile::Performance, &reference(false), &Default::default());
        assert_eq!(p.gpu_backend, None);
        assert_eq!(p.whisper_model, "small-q8_0");
        // No GPU at all.
        let p = resolve(PerformanceProfile::Performance, &machine(8, 4, 16, None, true), &Default::default());
        assert_eq!(p.gpu_backend, None);
    }

    #[test]
    fn low_vram_falls_back_to_cpu_in_auto() {
        let hw = machine(8, 4, 16, Some(1024), true);
        let p = resolve(PerformanceProfile::Balanced, &hw, &Default::default());
        assert_eq!(p.gpu_backend, None);
    }

    #[test]
    fn weak_laptop_gets_eco_and_small_footprint() {
        let hw = machine(4, 2, 4, None, false);
        assert_eq!(recommend(&hw), PerformanceProfile::Eco);
        let p = resolve(PerformanceProfile::Eco, &hw, &Default::default());
        assert_eq!(p.whisper_model, "base-q5_1");
        assert_eq!(p.max_concurrent_tasks, 1);
        assert_eq!(p.cpu_thread_budget, 1);
    }

    #[test]
    fn performance_never_has_fewer_threads_than_balanced() {
        for (threads, cores) in [(2, 2), (4, 4), (4, 2), (8, 4), (16, 8)] {
            let hw = machine(threads, cores, 16, None, false);
            let b = resolve(PerformanceProfile::Balanced, &hw, &Default::default());
            let p = resolve(PerformanceProfile::Performance, &hw, &Default::default());
            assert!(p.cpu_thread_budget >= b.cpu_thread_budget, "{threads}t/{cores}c");
        }
    }

    #[test]
    fn overrides_apply_and_clamp() {
        let ov = ProfileOverrides {
            cpu_threads: Some(64),
            gpu_policy: Some(GpuPolicy::Off),
            whisper_model: Some("medium-q5_0".into()),
            ..Default::default()
        };
        let p = resolve(PerformanceProfile::Balanced, &reference(true), &ov);
        assert_eq!(p.cpu_thread_budget, 8);
        assert_eq!(p.gpu_backend, None);
        assert_eq!(p.whisper_model, "medium-q5_0");
    }
}
