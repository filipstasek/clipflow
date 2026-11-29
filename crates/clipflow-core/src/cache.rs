//! Bounded on-disk cache for derived data (activity envelopes, transcription
//! journals, proxies). Oldest entries are evicted once the budget is exceeded.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Result;

#[derive(Debug, Clone)]
pub struct BoundedCache {
    dir: PathBuf,
    budget_bytes: u64,
}

impl BoundedCache {
    pub fn new(dir: impl Into<PathBuf>, budget_bytes: u64) -> Self {
        Self { dir: dir.into(), budget_bytes }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Stable key for a media file: path + size + mtime. Changes when the file does.
    pub fn media_key(path: &Path) -> String {
        let md = std::fs::metadata(path).ok();
        let size = md.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = md
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut h = Sha256::new();
        h.update(path.to_string_lossy().as_bytes());
        h.update(size.to_le_bytes());
        h.update(mtime.to_le_bytes());
        h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect()
    }

    /// Path for an entry; creates the cache directory.
    pub fn path(&self, key: &str, suffix: &str) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        Ok(self.dir.join(format!("{key}.{suffix}")))
    }

    /// Path for an entry in a sub-folder (e.g. proxies). Sub-folders share
    /// the same budget, eviction and clearing.
    pub fn path_in(&self, sub: &str, key: &str, suffix: &str) -> Result<PathBuf> {
        let d = self.dir.join(sub);
        std::fs::create_dir_all(&d)?;
        Ok(d.join(format!("{key}.{suffix}")))
    }

    pub fn total_size(&self) -> u64 {
        self.entries().iter().map(|e| e.1).sum()
    }

    /// All files, including those in sub-folders.
    fn entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let mut out = Vec::new();
        let mut dirs = vec![self.dir.clone()];
        while let Some(d) = dirs.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let Ok(md) = e.metadata() else { continue };
                if md.is_dir() {
                    dirs.push(e.path());
                } else if md.is_file() {
                    out.push((e.path(), md.len(), md.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
                }
            }
        }
        out
    }

    /// Evict least-recently-modified files until within budget. Returns bytes freed.
    pub fn enforce(&self) -> u64 {
        let mut entries = self.entries();
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        entries.sort_by_key(|e| e.2);
        let mut freed = 0;
        for (path, size, _) in entries {
            if total <= self.budget_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= size;
                freed += size;
            }
        }
        freed
    }

    pub fn clear(&self) -> u64 {
        let mut freed = 0;
        for (p, s, _) in self.entries() {
            if std::fs::remove_file(p).is_ok() {
                freed += s;
            }
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_over_budget() {
        let dir = tempfile::tempdir().unwrap();
        let c = BoundedCache::new(dir.path(), 2500);
        for i in 0..4 {
            std::fs::write(c.path(&format!("k{i}"), "bin").unwrap(), vec![0u8; 1000]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert_eq!(c.total_size(), 4000);
        c.enforce();
        assert!(c.total_size() <= 2500);
        assert!(c.path("k3", "bin").unwrap().exists(), "newest kept");
        // Sub-folders count towards the same budget.
        std::fs::write(c.path_in("proxies", "p", "mp4").unwrap(), vec![0u8; 2000]).unwrap();
        c.enforce();
        assert!(c.total_size() <= 2500);
    }
}
