//! Persisted user settings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::priority::ProcessingPriority;
use crate::profiles::{PerformanceProfile, ProfileOverrides};
use crate::Result;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Builds that were tried as beta and promoted.
    #[default]
    Stable,
    /// Every new build, as soon as it is released.
    Beta,
}

impl UpdateChannel {
    /// Where the release workflow publishes this channel's `latest.json`.
    pub fn manifest_url(self, repo: &str) -> String {
        let tag = match self {
            UpdateChannel::Stable => "stable-channel",
            UpdateChannel::Beta => "beta-channel",
        };
        format!("https://github.com/{repo}/releases/download/{tag}/latest.json")
    }
}

/// Check that a channel's update manifest can be downloaded, and explain
/// the usual reasons when it cannot (private repository, nothing promoted).
pub fn check_update_manifest(channel: UpdateChannel, repo: &str) -> std::result::Result<(), String> {
    match ureq::get(&channel.manifest_url(repo)).call() {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(404)) => {
            // Is the repository itself reachable without signing in?
            let private = matches!(
                ureq::get(&format!("https://github.com/{repo}")).call(),
                Err(ureq::Error::StatusCode(404))
            );
            Err(if private {
                format!("Updates are downloaded from github.com/{repo}, which is private. Make the repository public to receive updates.")
            } else if channel == UpdateChannel::Stable {
                "No stable version has been published yet. Switch to the Beta channel, or promote a beta to stable.".into()
            } else {
                "No beta version has been published yet.".into()
            })
        }
        Err(e) => Err(format!("Could not reach GitHub to check for updates ({e}). Check your internet connection.")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    /// `None` = use the profile recommended for the detected hardware.
    pub profile: Option<PerformanceProfile>,
    pub overrides: ProfileOverrides,
    /// Only applied when `low_priority_consent` is true.
    pub processing_priority: ProcessingPriority,
    pub low_priority_consent: bool,
    pub ffmpeg_path: Option<PathBuf>,
    pub model_dir: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    /// Re-run hardware detection on every start (otherwise only on request).
    pub detect_on_startup: bool,
    pub update_channel: UpdateChannel,
    /// Look for a new version when the app starts (never installs by itself).
    pub check_updates_on_start: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            profile: None,
            overrides: ProfileOverrides::default(),
            processing_priority: ProcessingPriority::Normal,
            low_priority_consent: false,
            ffmpeg_path: None,
            model_dir: None,
            cache_dir: None,
            detect_on_startup: true,
            update_channel: UpdateChannel::Stable,
            check_updates_on_start: true,
        }
    }
}

impl AppSettings {
    /// The priority actually in effect (requires explicit consent).
    pub fn effective_priority(&self) -> ProcessingPriority {
        if self.low_priority_consent {
            self.processing_priority
        } else {
            ProcessingPriority::Normal
        }
    }

    /// Load from disk; a missing or corrupt file yields defaults (never blocks startup).
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Atomic save (write temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

/// Standard per-user directories.
#[derive(Debug, Clone, Serialize)]
pub struct AppDirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl AppDirs {
    pub fn discover() -> Self {
        match directories::ProjectDirs::from("app", "ClipFlow", "ClipFlow") {
            Some(d) => Self {
                config: d.config_dir().to_path_buf(),
                data: d.data_dir().to_path_buf(),
                cache: d.cache_dir().to_path_buf(),
            },
            None => {
                let base = std::env::temp_dir().join("clipflow");
                Self { config: base.join("config"), data: base.join("data"), cache: base.join("cache") }
            }
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    pub fn models(&self, s: &AppSettings) -> PathBuf {
        s.model_dir.clone().unwrap_or_else(|| self.data.join("models"))
    }

    pub fn cache(&self, s: &AppSettings) -> PathBuf {
        s.cache_dir.clone().unwrap_or_else(|| self.cache.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_channels_have_their_own_manifest() {
        assert_eq!(UpdateChannel::Stable.manifest_url("o/r"), "https://github.com/o/r/releases/download/stable-channel/latest.json");
        assert!(UpdateChannel::Beta.manifest_url("o/r").contains("/beta-channel/"));
        // Settings saved before channels existed still load (as stable).
        let s: AppSettings = serde_json::from_str(r#"{"profile":"eco"}"#).unwrap();
        assert_eq!(s.update_channel, UpdateChannel::Stable);
    }

    #[test]
    fn roundtrip_and_corrupt_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let mut s = AppSettings::default();
        s.profile = Some(PerformanceProfile::Eco);
        s.processing_priority = ProcessingPriority::Low;
        s.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), s);
        // Low priority without consent is not applied.
        assert_eq!(s.effective_priority(), ProcessingPriority::Normal);
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(AppSettings::load(&path), AppSettings::default());
    }
}
