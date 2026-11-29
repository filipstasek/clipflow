//! Whisper model catalog and on-demand model downloads.
//!
//! Models are not bundled with the installer. They are downloaded once (with
//! SHA-256 verification) into the user's model directory and then used fully
//! offline. Memory figures are *planning estimates*; real numbers must come
//! from `clipflow-bench` on the target machine.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{CoreError, Result};

const MB: u64 = 1024 * 1024;
const HF_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub file_name: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    /// Estimated peak RAM for CPU inference (model + compute buffers).
    pub est_ram_bytes: u64,
    /// Estimated VRAM needed for GPU inference.
    pub est_vram_bytes: u64,
    pub quantization: &'static str,
    /// Qualitative expectation for Slovak; to be replaced by measured WER.
    pub slovak_quality: &'static str,
    pub license: &'static str,
    pub notes: &'static str,
}

impl ModelSpec {
    pub fn url(&self) -> String {
        format!("{HF_BASE}{}", self.file_name)
    }
}

/// Curated catalog. Hashes and sizes are taken from the upstream repository.
pub const CATALOG: &[ModelSpec] = &[
    ModelSpec {
        id: "tiny-q5_1",
        display_name: "Whisper Tiny (Q5_1)",
        file_name: "ggml-tiny-q5_1.bin",
        size_bytes: 32_152_673,
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
        est_ram_bytes: 150 * MB,
        est_vram_bytes: 200 * MB,
        quantization: "Q5_1",
        slovak_quality: "Poor",
        license: "MIT",
        notes: "Smoke tests and very weak machines only.",
    },
    ModelSpec {
        id: "base-q5_1",
        display_name: "Whisper Base (Q5_1)",
        file_name: "ggml-base-q5_1.bin",
        size_bytes: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        est_ram_bytes: 250 * MB,
        est_vram_bytes: 300 * MB,
        quantization: "Q5_1",
        slovak_quality: "Weak",
        license: "MIT",
        notes: "Eco fallback for machines with < 8 GB RAM.",
    },
    ModelSpec {
        id: "small-q5_1",
        display_name: "Whisper Small (Q5_1)",
        file_name: "ggml-small-q5_1.bin",
        size_bytes: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        est_ram_bytes: 600 * MB,
        est_vram_bytes: 700 * MB,
        quantization: "Q5_1",
        slovak_quality: "Usable",
        license: "MIT",
        notes: "Primary Balanced model under evaluation.",
    },
    ModelSpec {
        id: "small-q8_0",
        display_name: "Whisper Small (Q8_0)",
        file_name: "ggml-small-q8_0.bin",
        size_bytes: 264_464_607,
        sha256: "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f",
        est_ram_bytes: 700 * MB,
        est_vram_bytes: 800 * MB,
        quantization: "Q8_0",
        slovak_quality: "Usable",
        license: "MIT",
        notes: "Slightly more accurate than Q5_1, more memory.",
    },
    ModelSpec {
        id: "medium-q5_0",
        display_name: "Whisper Medium (Q5_0)",
        file_name: "ggml-medium-q5_0.bin",
        size_bytes: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        est_ram_bytes: 1_300 * MB,
        est_vram_bytes: 1_500 * MB,
        quantization: "Q5_0",
        slovak_quality: "Good",
        license: "MIT",
        notes: "Slow on CPU; prefer large-v3-turbo with a GPU.",
    },
    ModelSpec {
        id: "large-v3-turbo-q5_0",
        display_name: "Whisper Large v3 Turbo (Q5_0)",
        file_name: "ggml-large-v3-turbo-q5_0.bin",
        size_bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        est_ram_bytes: 1_500 * MB,
        est_vram_bytes: 1_800 * MB,
        quantization: "Q5_0",
        slovak_quality: "Best",
        license: "MIT",
        notes: "Performance profile with a supported GPU.",
    },
];

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.id == id)
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    #[serde(flatten)]
    pub spec: ModelSpec,
    pub installed: bool,
    pub path: Option<PathBuf>,
}

/// Owns the model directory.
#[derive(Debug, Clone)]
pub struct ModelStore {
    dir: PathBuf,
}

impl ModelStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, m: &ModelSpec) -> PathBuf {
        self.dir.join(m.file_name)
    }

    /// A model counts as installed when the file exists with the expected size.
    /// (Full hash verification happens once, at download time.)
    pub fn is_installed(&self, m: &ModelSpec) -> bool {
        fs::metadata(self.path_for(m)).map(|md| md.len() == m.size_bytes).unwrap_or(false)
    }

    pub fn list(&self) -> Vec<ModelStatus> {
        CATALOG
            .iter()
            .map(|m| {
                let installed = self.is_installed(m);
                ModelStatus { spec: m.clone(), installed, path: installed.then(|| self.path_for(m)) }
            })
            .collect()
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let m = spec(id).ok_or_else(|| CoreError::Model(format!("unknown model {id}")))?;
        let p = self.path_for(m);
        if p.exists() {
            fs::remove_file(p)?;
        }
        Ok(())
    }

    /// Download a model with streaming SHA-256 verification. Writes to a
    /// `.part` file and renames only after the hash matches, so a cancelled or
    /// corrupted download never looks installed. Memory use is one 64 KiB buffer.
    pub fn download(
        &self,
        id: &str,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<PathBuf> {
        let m = spec(id).ok_or_else(|| CoreError::Model(format!("unknown model {id}")))?;
        fs::create_dir_all(&self.dir)?;
        let final_path = self.path_for(m);
        if self.is_installed(m) {
            return Ok(final_path);
        }
        let part = final_path.with_extension("bin.part");

        let resp = ureq::get(&m.url())
            .call()
            .map_err(|e| CoreError::Download(e.to_string()))?;
        let mut reader = resp.into_body().into_reader();
        let mut out = File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(CoreError::Cancelled);
            }
            let n = reader.read(&mut buf).map_err(|e| CoreError::Download(e.to_string()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            done += n as u64;
            progress(done, m.size_bytes);
        }
        out.flush()?;
        drop(out);
        let digest = hex(&hasher.finalize());
        if digest != m.sha256 {
            let _ = fs::remove_file(&part);
            return Err(CoreError::Download(format!(
                "checksum mismatch for {} (expected {}, got {digest})",
                m.file_name, m.sha256
            )));
        }
        fs::rename(&part, &final_path)?;
        Ok(final_path)
    }
}

/// SHA-256 of a file, streamed.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_consistent() {
        for m in CATALOG {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(m.file_name.ends_with(".bin"));
            assert!(m.est_ram_bytes > 0 && m.size_bytes > 0);
        }
        assert!(spec("small-q5_1").is_some());
    }

    #[test]
    fn missing_model_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path());
        assert!(store.list().iter().all(|m| !m.installed));
    }
}
