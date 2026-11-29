//! Resource monitoring: ClipFlow's own RSS / CPU and system memory pressure.
//!
//! The task queue consults [`ResourceMonitor::pressure`] before starting work
//! and lowers its effective concurrency when memory gets tight.

use parking_lot::Mutex;
use serde::Serialize;
use sysinfo::{MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

use crate::profiles::ProcessingParams;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum MemoryPressure {
    Normal,
    Elevated,
    Critical,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceSnapshot {
    pub process_rss_bytes: u64,
    /// CPU use of the ClipFlow process, 100 = one full core.
    pub process_cpu_percent: f32,
    pub system_cpu_percent: f32,
    pub system_total_bytes: u64,
    pub system_available_bytes: u64,
    pub pressure: MemoryPressure,
}

pub struct ResourceMonitor {
    sys: Mutex<Option<System>>,
    pid: Option<Pid>,
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceMonitor {
    pub fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()),
        )
        .ok();
        Self { sys: Mutex::new(sys), pid: sysinfo::get_current_pid().ok() }
    }

    /// Take a snapshot. Cheap enough to call about once per second.
    pub fn snapshot(&self, params: &ProcessingParams) -> ResourceSnapshot {
        let mut guard = self.sys.lock();
        let Some(sys) = guard.as_mut() else {
            return ResourceSnapshot {
                process_rss_bytes: 0,
                process_cpu_percent: 0.0,
                system_cpu_percent: 0.0,
                system_total_bytes: 0,
                system_available_bytes: 0,
                pressure: MemoryPressure::Normal,
            };
        };
        sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        sys.refresh_cpu_usage();
        let (rss, cpu) = match self.pid {
            Some(pid) => {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    ProcessRefreshKind::nothing().with_memory().with_cpu(),
                );
                sys.process(pid).map(|p| (p.memory(), p.cpu_usage())).unwrap_or((0, 0.0))
            }
            None => (0, 0.0),
        };
        let total = sys.total_memory();
        let avail = sys.available_memory();
        ResourceSnapshot {
            process_rss_bytes: rss,
            process_cpu_percent: cpu,
            system_cpu_percent: sys.global_cpu_usage(),
            system_total_bytes: total,
            system_available_bytes: avail,
            pressure: classify(rss, avail, params),
        }
    }

    pub fn pressure(&self, params: &ProcessingParams) -> MemoryPressure {
        self.snapshot(params).pressure
    }
}

/// Pure classification, unit-testable.
pub fn classify(rss: u64, system_available: u64, p: &ProcessingParams) -> MemoryPressure {
    let min_free = p.min_free_system_ram_bytes;
    if (system_available > 0 && system_available < min_free / 2) || rss > p.memory_budget_bytes {
        MemoryPressure::Critical
    } else if (system_available > 0 && system_available < min_free) || rss > p.memory_budget_bytes * 3 / 4 {
        MemoryPressure::Elevated
    } else {
        MemoryPressure::Normal
    }
}

/// Effective task concurrency under the current pressure.
pub fn adaptive_concurrency(max_concurrent: usize, pressure: MemoryPressure) -> usize {
    match pressure {
        MemoryPressure::Normal => max_concurrent,
        MemoryPressure::Elevated => (max_concurrent / 2).max(1),
        // Keep finishing what runs, but start nothing new.
        MemoryPressure::Critical => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::HardwareInfo;
    use crate::profiles::{resolve, PerformanceProfile};

    const GB: u64 = 1 << 30;

    #[test]
    fn pressure_levels_reduce_concurrency() {
        let mut hw = HardwareInfo::fallback();
        hw.cpu.logical_threads = 8;
        hw.cpu.physical_cores = Some(4);
        hw.memory.total_bytes = 32 * GB;
        let p = resolve(PerformanceProfile::Performance, &hw, &Default::default());
        assert_eq!(classify(100 << 20, 20 * GB, &p), MemoryPressure::Normal);
        assert_eq!(classify(100 << 20, p.min_free_system_ram_bytes - 1, &p), MemoryPressure::Elevated);
        assert_eq!(classify(p.memory_budget_bytes + 1, 20 * GB, &p), MemoryPressure::Critical);
        assert_eq!(adaptive_concurrency(p.max_concurrent_tasks, MemoryPressure::Critical), 0);
        assert!(adaptive_concurrency(p.max_concurrent_tasks, MemoryPressure::Elevated) >= 1);
    }

    #[test]
    fn snapshot_reads_own_process() {
        let hw = HardwareInfo::fallback();
        let p = resolve(PerformanceProfile::Balanced, &hw, &Default::default());
        let s = ResourceMonitor::new().snapshot(&p);
        assert!(s.system_total_bytes > 0);
    }
}
