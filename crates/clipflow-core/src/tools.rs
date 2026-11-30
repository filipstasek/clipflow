//! FFmpeg on demand. The installers do not carry FFmpeg (it would make every
//! update ~60 MB larger), so the first task that needs it downloads a
//! static build for this platform — once, SHA-256 verified — into ClipFlow's
//! data folder. A copy the user configured or has on PATH is used first.
//!
//! The builds are mirrored into this repository's `ffmpeg-tools` release by
//! the "FFmpeg builds" workflow, with a manifest listing their checksums.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{CoreError, Result};

pub const MANIFEST_URL: &str = "https://github.com/filipstasek/clipflow/releases/download/ffmpeg-tools/ffmpeg.json";

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub files: BTreeMap<String, ManifestFile>,
}

#[derive(Debug, Deserialize)]
pub struct ManifestFile {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Key of this platform in the manifest.
pub fn platform_key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("macos", "aarch64") => Some("macos-aarch64"),
        ("macos", "x86_64") => Some("macos-x86_64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        _ => None,
    }
}

/// Where the downloaded FFmpeg lives.
pub fn ffmpeg_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools").join("ffmpeg")
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

pub fn is_downloaded(dir: &Path) -> bool {
    dir.join(exe("ffmpeg")).is_file() && dir.join(exe("ffprobe")).is_file()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download, verify and unpack FFmpeg + FFprobe into `dir`.
/// `progress(done, total)` reports bytes.
pub fn download_ffmpeg(dir: &Path, cancel: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
    if is_downloaded(dir) {
        return Ok(dir.join(exe("ffmpeg")));
    }
    let key = platform_key().ok_or_else(|| CoreError::Unsupported("no FFmpeg download for this platform — install FFmpeg and set its path in Settings".into()))?;
    let body = ureq::get(MANIFEST_URL)
        .call()
        .map_err(|e| CoreError::Download(format!("FFmpeg list: {e}")))?
        .into_body()
        .read_to_string()
        .map_err(|e| CoreError::Download(format!("FFmpeg list: {e}")))?;
    let manifest: Manifest = serde_json::from_str(&body).map_err(|e| CoreError::Download(format!("FFmpeg list: {e}")))?;
    let file = manifest.files.get(key).ok_or_else(|| CoreError::Download(format!("no FFmpeg build for {key}")))?;

    fs::create_dir_all(dir)?;
    let part = dir.join("download.zip.part");
    let resp = ureq::get(&file.url).call().map_err(|e| CoreError::Download(format!("FFmpeg: {e}")))?;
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
        progress(done, file.size);
    }
    out.flush()?;
    drop(out);
    let digest = hex(&hasher.finalize());
    if !digest.eq_ignore_ascii_case(&file.sha256) {
        let _ = fs::remove_file(&part);
        return Err(CoreError::Download(format!("FFmpeg download is damaged (checksum {digest}, expected {})", file.sha256)));
    }
    let result = unpack(&part, dir);
    let _ = fs::remove_file(&part);
    result?;
    Ok(dir.join(exe("ffmpeg")))
}

/// Take `ffmpeg` and `ffprobe` (any folder inside the zip) into `dir`.
fn unpack(zip_path: &Path, dir: &Path) -> Result<()> {
    let bad = |e: zip::result::ZipError| CoreError::Download(format!("FFmpeg archive: {e}"));
    let mut archive = zip::ZipArchive::new(File::open(zip_path)?).map_err(bad)?;
    let wanted = [exe("ffmpeg"), exe("ffprobe")];
    let mut found = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(bad)?;
        let name = entry.name().rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if !wanted.contains(&name) || entry.is_dir() {
            continue;
        }
        let target = dir.join(&name);
        let tmp = dir.join(format!("{name}.part"));
        {
            let mut out = File::create(&tmp)?;
            std::io::copy(&mut entry, &mut out)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&tmp, &target)?;
        found += 1;
    }
    if found < wanted.len() {
        return Err(CoreError::Download("the FFmpeg archive does not contain ffmpeg and ffprobe".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_only_the_two_tools_from_any_folder() {
        let dir = std::env::temp_dir().join(format!("clipflow-tools-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("t.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for name in [format!("bin/{}", exe("ffmpeg")), format!("bin/{}", exe("ffprobe")), "README.txt".to_string()] {
                w.start_file(name, opts).unwrap();
                w.write_all(b"x").unwrap();
            }
            w.finish().unwrap();
        }
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        unpack(&zip_path, &out).unwrap();
        assert!(is_downloaded(&out));
        assert!(!out.join("README.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_parses() {
        let m: Manifest = serde_json::from_str(
            r#"{"version":"9.1","files":{"macos-aarch64":{"url":"https://x/y.zip","sha256":"ab","size":3}}}"#,
        )
        .unwrap();
        assert_eq!(m.files["macos-aarch64"].size, 3);
    }
}
