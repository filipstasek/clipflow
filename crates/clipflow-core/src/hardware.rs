//! Hardware detection.
//!
//! Detection is best-effort and isolated from application logic: every probe
//! is wrapped so a failure (missing tool, driver crash, timeout) only adds a
//! warning. [`detect`] always returns a usable [`HardwareInfo`], and the
//! application must launch even if every probe fails.
//!
//! A GPU is never assumed. CUDA is reported only when an NVIDIA driver answers
//! `nvidia-smi`; Vulkan only when a loader library is present; Metal only on
//! macOS.

use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::time::Duration;

use crate::util::{run_probe, unix_now};

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const MB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CpuInfo {
    pub model: String,
    pub vendor: String,
    pub arch: String,
    pub physical_cores: Option<usize>,
    pub logical_threads: usize,
    /// SIMD features relevant for whisper.cpp / ggml performance.
    pub features: Vec<String>,
}

impl CpuInfo {
    /// Physical cores, or a conservative estimate when unknown.
    pub fn physical_or_estimate(&self) -> usize {
        self.physical_cores
            .unwrap_or_else(|| (self.logical_threads / 2).max(1))
            .max(1)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl GpuVendor {
    fn from_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") || n.contains("rtx") || n.contains("gtx") {
            GpuVendor::Nvidia
        } else if n.contains("amd") || n.contains("radeon") || n.contains("ati ") {
            GpuVendor::Amd
        } else if n.contains("intel") || n.contains("iris") || n.contains("uhd graphics") || n.contains("arc") {
            GpuVendor::Intel
        } else if n.contains("apple") {
            GpuVendor::Apple
        } else {
            GpuVendor::Other
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vram_total_bytes: Option<u64>,
    pub vram_free_bytes: Option<u64>,
    pub driver_version: Option<String>,
    /// Integrated / unified-memory GPU (shares system RAM).
    pub integrated: bool,
    /// Which probe reported this GPU (for diagnostics).
    pub source: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum InferenceBackend {
    Cpu,
    Cuda,
    Vulkan,
    Metal,
}

impl InferenceBackend {
    pub fn label(self) -> &'static str {
        match self {
            InferenceBackend::Cpu => "CPU",
            InferenceBackend::Cuda => "CUDA",
            InferenceBackend::Vulkan => "Vulkan",
            InferenceBackend::Metal => "Metal",
        }
    }

    /// Whether this ClipFlow build was compiled with support for the backend.
    pub fn compiled_in(self) -> bool {
        match self {
            InferenceBackend::Cpu => true,
            InferenceBackend::Cuda => cfg!(feature = "whisper-cuda"),
            InferenceBackend::Vulkan => cfg!(feature = "whisper-vulkan"),
            InferenceBackend::Metal => cfg!(feature = "whisper-metal"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendSupport {
    pub backend: InferenceBackend,
    /// The system appears to provide this backend (driver / runtime found).
    pub available_on_system: bool,
    /// This build of ClipFlow can use it.
    pub compiled_in: bool,
    pub note: String,
}

impl BackendSupport {
    pub fn usable(&self) -> bool {
        self.available_on_system && self.compiled_in
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageInfo {
    pub mount: String,
    pub name: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub removable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HardwareInfo {
    pub os: String,
    pub os_version: String,
    pub cpu: CpuInfo,
    pub memory: MemoryInfo,
    pub gpus: Vec<GpuInfo>,
    pub backends: Vec<BackendSupport>,
    pub storage: Vec<StorageInfo>,
    pub detected_at_unix: u64,
    /// Non-fatal problems encountered during detection.
    pub warnings: Vec<String>,
}

impl HardwareInfo {
    /// Minimal info used when detection is skipped or fails entirely.
    pub fn fallback() -> Self {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        HardwareInfo {
            os: std::env::consts::OS.into(),
            os_version: String::new(),
            cpu: CpuInfo {
                model: "Unknown CPU".into(),
                arch: std::env::consts::ARCH.into(),
                logical_threads: threads,
                ..Default::default()
            },
            memory: MemoryInfo { total_bytes: 4096 * MB, available_bytes: 2048 * MB },
            backends: vec![cpu_backend()],
            detected_at_unix: unix_now(),
            warnings: vec!["Hardware detection failed; using conservative defaults.".into()],
            ..Default::default()
        }
    }

    pub fn backend(&self, b: InferenceBackend) -> Option<&BackendSupport> {
        self.backends.iter().find(|s| s.backend == b)
    }

    /// Best usable GPU backend in preference order, if any.
    pub fn best_gpu_backend(&self) -> Option<InferenceBackend> {
        [InferenceBackend::Cuda, InferenceBackend::Metal, InferenceBackend::Vulkan]
            .into_iter()
            .find(|b| self.backend(*b).map(|s| s.usable()).unwrap_or(false))
    }

    /// The discrete GPU with the most free VRAM, falling back to any GPU.
    pub fn primary_gpu(&self) -> Option<&GpuInfo> {
        self.gpus
            .iter()
            .filter(|g| !g.integrated)
            .max_by_key(|g| g.vram_free_bytes.or(g.vram_total_bytes).unwrap_or(0))
            .or_else(|| self.gpus.first())
    }

    /// Free VRAM on the primary GPU, if known.
    pub fn free_vram_bytes(&self) -> Option<u64> {
        self.primary_gpu().and_then(|g| g.vram_free_bytes.or(g.vram_total_bytes))
    }
}

/// Run full hardware detection. Never panics, never fails.
pub fn detect() -> HardwareInfo {
    match catch_unwind(detect_inner) {
        Ok(info) => info,
        Err(_) => HardwareInfo::fallback(),
    }
}

fn guarded<T>(warnings: &mut Vec<String>, what: &str, f: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(_) => {
            warnings.push(format!("{what} probe crashed and was skipped"));
            None
        }
    }
}

fn detect_inner() -> HardwareInfo {
    use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};

    let mut warnings = Vec::new();
    let sys = guarded(&mut warnings, "CPU/RAM", || {
        System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        )
        .ok()
    })
    .flatten();

    let mut cpu = CpuInfo {
        arch: std::env::consts::ARCH.into(),
        features: cpu_features(),
        ..Default::default()
    };
    let mut memory = MemoryInfo::default();
    if let Some(sys) = &sys {
        if let Some(c) = sys.cpus().first() {
            cpu.model = c.brand().trim().to_string();
            cpu.vendor = c.vendor_id().trim().to_string();
        }
        cpu.logical_threads = sys.cpus().len();
        cpu.physical_cores = System::physical_core_count().ok();
        memory.total_bytes = sys.total_memory();
        memory.available_bytes = sys.available_memory();
    }
    if cpu.logical_threads == 0 {
        cpu.logical_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    }
    if cpu.model.is_empty() {
        cpu.model = "Unknown CPU".into();
        warnings.push("CPU model could not be read".into());
    }
    if memory.total_bytes == 0 {
        warnings.push("RAM size could not be read; assuming 4 GB".into());
        memory = MemoryInfo { total_bytes: 4096 * MB, available_bytes: 2048 * MB };
    }

    let gpus = guarded(&mut warnings, "GPU", detect_gpus).unwrap_or_default();
    if gpus.is_empty() {
        warnings.push("No GPU detected — ClipFlow will use CPU inference.".into());
    }
    let backends = detect_backends(&gpus);

    let storage = guarded(&mut warnings, "storage", || {
        let Ok(disks) = Disks::new_with_refreshed_list() else { return Vec::new() };
        disks
            .iter()
            .filter(|d| d.total_space() > 0)
            .map(|d| StorageInfo {
                mount: d.mount_point().to_string_lossy().into_owned(),
                name: d.name().to_string_lossy().into_owned(),
                total_bytes: d.total_space(),
                available_bytes: d.available_space(),
                removable: d.is_removable(),
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();

    HardwareInfo {
        os: std::env::consts::OS.into(),
        os_version: System::long_os_version().unwrap_or_default(),
        cpu,
        memory,
        gpus,
        backends,
        storage,
        detected_at_unix: unix_now(),
        warnings,
    }
}

fn cpu_features() -> Vec<String> {
    #[allow(unused_mut)]
    let mut f: Vec<String> = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        macro_rules! check {
            ($($feat:tt),*) => {$(
                if std::arch::is_x86_feature_detected!($feat) { f.push($feat.to_string()); }
            )*};
        }
        check!("sse4.1", "avx", "avx2", "fma", "f16c", "avx512f");
    }
    #[cfg(target_arch = "aarch64")]
    {
        f.push("neon".into());
    }
    f
}

// ---------------------------------------------------------------- GPU probes

fn detect_gpus() -> Vec<GpuInfo> {
    // The driver probe and the OS probe are independent and can each take
    // seconds on a cold system, so run them side by side.
    let (mut gpus, others) = std::thread::scope(|s| {
        let nv = s.spawn(probe_nvidia_smi);
        let others = if cfg!(target_os = "windows") {
            probe_windows_cim()
        } else if cfg!(target_os = "macos") {
            probe_macos()
        } else {
            probe_linux()
        };
        (nv.join().unwrap_or_default(), others)
    });
    // nvidia-smi is authoritative for NVIDIA cards (accurate VRAM); add the rest.
    for g in others {
        let dup = gpus.iter().any(|e| {
            e.vendor == g.vendor && (e.name.contains(&g.name) || g.name.contains(&e.name) || g.vendor == GpuVendor::Nvidia)
        });
        if !dup {
            gpus.push(g);
        }
    }
    gpus
}

/// `nvidia-smi` is shipped with every NVIDIA driver on Windows and Linux.
fn probe_nvidia_smi() -> Vec<GpuInfo> {
    let out = match run_probe(
        "nvidia-smi",
        &["--query-gpu=name,memory.total,memory.free,driver_version", "--format=csv,noheader,nounits"],
        PROBE_TIMEOUT,
    ) {
        Some(o) => o,
        None => return Vec::new(),
    };
    parse_nvidia_smi(&out)
}

pub(crate) fn parse_nvidia_smi(out: &str) -> Vec<GpuInfo> {
    out.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            if parts.len() < 4 || parts[0].is_empty() {
                return None;
            }
            let mib = |s: &str| s.parse::<u64>().ok().map(|v| v * MB);
            Some(GpuInfo {
                name: parts[0].to_string(),
                vendor: GpuVendor::Nvidia,
                vram_total_bytes: mib(parts[1]),
                vram_free_bytes: mib(parts[2]),
                driver_version: Some(parts[3].to_string()),
                integrated: false,
                source: "nvidia-smi".into(),
            })
        })
        .collect()
}

fn probe_windows_cim() -> Vec<GpuInfo> {
    let script = "Get-CimInstance Win32_VideoController | Select-Object Name,AdapterRAM,DriverVersion | ConvertTo-Json -Compress";
    let Some(out) = run_probe("powershell", &["-NoProfile", "-NonInteractive", "-Command", script], PROBE_TIMEOUT)
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(out.trim()) else {
        return Vec::new();
    };
    let items = match v {
        serde_json::Value::Array(a) => a,
        other => vec![other],
    };
    items
        .iter()
        .filter_map(|it| {
            let name = it.get("Name")?.as_str()?.trim().to_string();
            if name.to_ascii_lowercase().contains("basic display") || name.to_ascii_lowercase().contains("remote") {
                return None;
            }
            let vendor = GpuVendor::from_name(&name);
            // AdapterRAM is a uint32 and saturates at 4 GB; treat it as a lower bound.
            let ram = it.get("AdapterRAM").and_then(|r| r.as_u64()).filter(|r| *r > 0);
            Some(GpuInfo {
                integrated: vendor == GpuVendor::Intel && !name.to_ascii_lowercase().contains("arc"),
                name,
                vendor,
                vram_total_bytes: ram,
                vram_free_bytes: None,
                driver_version: it.get("DriverVersion").and_then(|d| d.as_str()).map(String::from),
                source: "Win32_VideoController".into(),
            })
        })
        .collect()
}

fn probe_macos() -> Vec<GpuInfo> {
    let Some(out) = run_probe("system_profiler", &["SPDisplaysDataType", "-json"], Duration::from_secs(8)) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&out) else {
        return Vec::new();
    };
    let Some(items) = v.get("SPDisplaysDataType").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|it| {
            let name = it.get("sppci_model").or_else(|| it.get("_name"))?.as_str()?.to_string();
            let vendor = GpuVendor::from_name(&name);
            let vram = it
                .get("spdisplays_vram")
                .or_else(|| it.get("spdisplays_vram_shared"))
                .and_then(|x| x.as_str())
                .and_then(parse_size_string);
            Some(GpuInfo {
                integrated: vendor == GpuVendor::Apple || vendor == GpuVendor::Intel,
                name,
                vendor,
                vram_total_bytes: vram,
                vram_free_bytes: None,
                driver_version: None,
                source: "system_profiler".into(),
            })
        })
        .collect()
}

fn probe_linux() -> Vec<GpuInfo> {
    let mut gpus = Vec::new();
    if let Some(out) = run_probe("lspci", &["-mm"], PROBE_TIMEOUT) {
        for line in out.lines() {
            let lower = line.to_ascii_lowercase();
            if !(lower.contains("vga") || lower.contains("3d controller") || lower.contains("display controller")) {
                continue;
            }
            // -mm format: slot "class" "vendor" "device" ...
            let fields: Vec<&str> = line.split('"').filter(|s| !s.trim().is_empty()).collect();
            let name = if fields.len() >= 4 {
                format!("{} {}", fields[2].trim(), fields[3].trim())
            } else {
                line.to_string()
            };
            let vendor = GpuVendor::from_name(&name);
            gpus.push(GpuInfo {
                integrated: vendor == GpuVendor::Intel,
                name,
                vendor,
                vram_total_bytes: None,
                vram_free_bytes: None,
                driver_version: None,
                source: "lspci".into(),
            });
        }
    }
    // AMD exposes VRAM through sysfs.
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for e in entries.flatten() {
            let dev = e.path().join("device");
            let total = std::fs::read_to_string(dev.join("mem_info_vram_total")).ok();
            let used = std::fs::read_to_string(dev.join("mem_info_vram_used")).ok();
            if let (Some(t), Some(g)) = (total, gpus.iter_mut().find(|g| g.vendor == GpuVendor::Amd && g.vram_total_bytes.is_none())) {
                let t: Option<u64> = t.trim().parse().ok();
                let u: Option<u64> = used.and_then(|u| u.trim().parse().ok());
                g.vram_total_bytes = t;
                g.vram_free_bytes = t.zip(u).map(|(t, u)| t.saturating_sub(u));
            }
        }
    }
    gpus
}

fn parse_size_string(s: &str) -> Option<u64> {
    let mut it = s.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let unit = it.next().unwrap_or("MB").to_ascii_uppercase();
    let mult = if unit.starts_with('G') { 1024 * MB } else { MB };
    Some((n * mult as f64) as u64)
}

// ---------------------------------------------------------------- backends

fn cpu_backend() -> BackendSupport {
    BackendSupport {
        backend: InferenceBackend::Cpu,
        available_on_system: true,
        compiled_in: true,
        note: "Always available (baseline).".into(),
    }
}

fn detect_backends(gpus: &[GpuInfo]) -> Vec<BackendSupport> {
    let mut v = vec![cpu_backend()];

    let nvidia_driver = gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia && g.source == "nvidia-smi");
    v.push(BackendSupport {
        backend: InferenceBackend::Cuda,
        available_on_system: nvidia_driver,
        compiled_in: InferenceBackend::Cuda.compiled_in(),
        note: if nvidia_driver {
            "NVIDIA driver responded via nvidia-smi.".into()
        } else {
            "No NVIDIA driver found.".into()
        },
    });

    let vulkan = vulkan_loader_present() && !gpus.is_empty();
    v.push(BackendSupport {
        backend: InferenceBackend::Vulkan,
        available_on_system: vulkan,
        compiled_in: InferenceBackend::Vulkan.compiled_in(),
        note: if vulkan { "Vulkan loader found.".into() } else { "No Vulkan loader found.".into() },
    });

    let metal = cfg!(target_os = "macos");
    v.push(BackendSupport {
        backend: InferenceBackend::Metal,
        available_on_system: metal,
        compiled_in: InferenceBackend::Metal.compiled_in(),
        note: if metal { "macOS Metal.".into() } else { "Metal is macOS-only.".into() },
    });
    v
}

fn vulkan_loader_present() -> bool {
    let candidates: &[&str] = if cfg!(target_os = "windows") {
        &["C:\\Windows\\System32\\vulkan-1.dll"]
    } else if cfg!(target_os = "macos") {
        &["/usr/local/lib/libvulkan.1.dylib", "/opt/homebrew/lib/libvulkan.1.dylib"]
    } else {
        &[
            "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
            "/usr/lib/aarch64-linux-gnu/libvulkan.so.1",
            "/usr/lib64/libvulkan.so.1",
            "/usr/lib/libvulkan.so.1",
        ]
    };
    candidates.iter().any(|p| Path::new(p).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_never_panics_and_has_cpu_backend() {
        let hw = detect();
        assert!(hw.cpu.logical_threads >= 1);
        assert!(hw.memory.total_bytes > 0);
        assert!(hw.backend(InferenceBackend::Cpu).unwrap().usable());
    }

    #[test]
    fn parses_nvidia_smi_reference_gpu() {
        let gpus = parse_nvidia_smi("NVIDIA GeForce GTX 1650 Ti, 4096, 3810, 560.94\n");
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert_eq!(gpus[0].vram_total_bytes, Some(4096 * MB));
        assert_eq!(gpus[0].vram_free_bytes, Some(3810 * MB));
    }

    #[test]
    fn garbage_nvidia_output_is_ignored() {
        assert!(parse_nvidia_smi("error\n\n,,").is_empty());
    }
}
