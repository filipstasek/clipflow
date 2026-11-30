//! Media access through an FFmpeg sidecar process.
//!
//! Audio is never loaded whole: [`AudioReader`] streams decoded mono f32 PCM
//! from FFmpeg's stdout in fixed-size blocks, so memory use is one block
//! regardless of file length. Video frames are never decoded for analysis.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

use crate::priority::{self, ProcessingPriority};
use crate::util::{hide_window, run_probe};
use crate::{CoreError, Result};

/// Analysis sample rate. 16 kHz is what Whisper and speech VADs expect, and
/// it keeps DSP cheap.
pub const ANALYSIS_SAMPLE_RATE: u32 = 16_000;

/// Something that yields mono f32 samples incrementally.
pub trait SampleSource {
    fn sample_rate(&self) -> u32;
    /// Fill `out`; returns the number of samples written. `0` = end of stream.
    fn read(&mut self, out: &mut [f32]) -> Result<usize>;
}

// ---------------------------------------------------------------- locating

#[derive(Debug, Clone, Serialize)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub version: String,
    #[serde(skip)]
    pub priority: ProcessingPriority,
}

impl Ffmpeg {
    /// Find FFmpeg: explicit path → `CLIPFLOW_FFMPEG` → next to the executable
    /// (bundled sidecar) → `PATH`.
    pub fn locate(explicit: Option<&Path>) -> Result<Self> {
        Self::locate_with(explicit, None)
    }

    /// Like [`Ffmpeg::locate`], also trying ClipFlow's own downloaded copy
    /// (before `PATH`).
    pub fn locate_with(explicit: Option<&Path>, downloaded: Option<&Path>) -> Result<Self> {
        let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        let probe_exe = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(p) = explicit {
            candidates.push(p.to_path_buf());
        }
        if let Ok(p) = std::env::var("CLIPFLOW_FFMPEG") {
            candidates.push(PathBuf::from(p));
        }
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            candidates.push(dir.join(exe));
            candidates.push(dir.join("binaries").join(exe));
        }
        if let Some(d) = downloaded {
            candidates.push(d.join(exe));
        }
        candidates.push(PathBuf::from(exe));

        for c in candidates {
            if let Some(out) = run_probe(&c.to_string_lossy(), &["-hide_banner", "-version"], Duration::from_secs(5)) {
                let version = out.lines().next().unwrap_or("ffmpeg").to_string();
                let ffprobe = c
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.join(probe_exe))
                    .filter(|p| p.exists())
                    .unwrap_or_else(|| PathBuf::from(probe_exe));
                return Ok(Self { ffmpeg: c, ffprobe, version, priority: ProcessingPriority::Normal });
            }
        }
        Err(CoreError::FfmpegNotFound)
    }

    pub fn with_priority(mut self, p: ProcessingPriority) -> Self {
        self.priority = p;
        self
    }

    pub(crate) fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        hide_window(&mut cmd);
        priority::apply_to_command(&mut cmd, self.priority);
        cmd
    }

    /// Inspect container and streams (no decoding).
    pub fn probe(&self, path: &Path) -> Result<MediaInfo> {
        let out = self
            .command(&self.ffprobe)
            .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
            .arg(path)
            .stdin(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(CoreError::Media(format!(
                "ffprobe failed for {}: {}",
                path.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        parse_probe(path, &out.stdout)
    }

    /// Open a streaming mono 16 kHz decoder for one audio stream / channel.
    pub fn open_audio(&self, path: &Path, sel: &AudioSelect) -> Result<AudioReader> {
        let mut cmd = self.command(&self.ffmpeg);
        cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        if let Some(start) = sel.start_s.filter(|s| *s > 0.0) {
            cmd.args(["-ss", &format!("{start:.3}")]);
        }
        cmd.arg("-i").arg(path);
        if let Some(d) = sel.duration_s {
            cmd.args(["-t", &format!("{d:.3}")]);
        }
        cmd.args(["-vn", "-sn", "-dn", "-map", &format!("0:a:{}", sel.stream)]);
        match sel.channel {
            Some(ch) => {
                cmd.args(["-af", &format!("pan=mono|c0=c{ch}")]);
            }
            None => {
                cmd.args(["-ac", "1"]);
            }
        }
        cmd.args(["-ar", &ANALYSIS_SAMPLE_RATE.to_string(), "-f", "f32le", "-"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| CoreError::Media(format!("cannot start ffmpeg: {e}")))?;
        let stdout = child.stdout.take().ok_or_else(|| CoreError::Media("no stdout".into()))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::<u8>::new()));
        if let Some(mut err) = child.stderr.take() {
            let tail = stderr_tail.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock();
                    t.extend(&buf[..n]);
                    while t.len() > 4096 {
                        t.pop_front();
                    }
                }
            });
        }
        Ok(AudioReader {
            child: Some(child),
            stdout: BufReader::with_capacity(64 * 1024, stdout),
            stderr_tail,
            byte_buf: Vec::new(),
            pending: Vec::new(),
        })
    }

    /// Build the FFmpeg arguments for a proxy file (see `proxy` workflow).
    pub fn proxy_args(input: &Path, output: &Path, height: u32, threads: usize) -> Vec<String> {
        vec![
            "-nostdin".into(),
            "-hide_banner".into(),
            "-y".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-threads".into(),
            threads.max(1).to_string(),
            "-vf".into(),
            format!("scale=-2:{height}"),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "veryfast".into(),
            "-crf".into(),
            "28".into(),
            "-g".into(),
            "12".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "128k".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-nostats".into(),
            output.to_string_lossy().into_owned(),
        ]
    }

    /// Generate a proxy, reporting progress (0–1) and honouring cancellation.
    pub fn make_proxy(
        &self,
        input: &Path,
        output: &Path,
        height: u32,
        threads: usize,
        duration_s: f64,
        cancel: &std::sync::atomic::AtomicBool,
        mut progress: impl FnMut(f32),
    ) -> Result<()> {
        use std::io::BufRead;
        use std::sync::atomic::Ordering;
        if let Some(d) = output.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut child = self
            .command(&self.ffmpeg)
            .args(Self::proxy_args(input, output, height, threads))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().ok_or_else(|| CoreError::Media("no stdout".into()))?;
        for line in BufReader::new(stdout).lines() {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(output);
                return Err(CoreError::Cancelled);
            }
            let line = line?;
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                if duration_s > 0.0 {
                    progress((us / 1e6 / duration_s) as f32);
                }
            }
        }
        let status = child.wait()?;
        if !status.success() {
            return Err(CoreError::Media("proxy generation failed".into()));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- probing

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioStreamInfo {
    /// Index among audio streams (for `-map 0:a:N`).
    pub index: usize,
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VideoStreamInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub start_timecode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub duration_s: f64,
    pub format: String,
    pub size_bytes: u64,
    pub audio: Vec<AudioStreamInfo>,
    pub video: Option<VideoStreamInfo>,
}

fn parse_probe(path: &Path, json: &[u8]) -> Result<MediaInfo> {
    let v: serde_json::Value = serde_json::from_slice(json)?;
    let fmt = &v["format"];
    let mut info = MediaInfo {
        path: path.to_path_buf(),
        duration_s: fmt["duration"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0),
        format: fmt["format_name"].as_str().unwrap_or("").to_string(),
        size_bytes: fmt["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        ..Default::default()
    };
    let tc_fmt = fmt["tags"]["timecode"].as_str().map(String::from);
    let mut a_idx = 0;
    for s in v["streams"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        match s["codec_type"].as_str() {
            Some("audio") => {
                info.audio.push(AudioStreamInfo {
                    index: a_idx,
                    codec: s["codec_name"].as_str().unwrap_or("").into(),
                    channels: s["channels"].as_u64().unwrap_or(1) as u32,
                    sample_rate: s["sample_rate"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0),
                    language: s["tags"]["language"].as_str().map(String::from),
                });
                a_idx += 1;
            }
            Some("video") if info.video.is_none() && s["disposition"]["attached_pic"].as_u64() != Some(1) => {
                let (num, den) = parse_rate(s["avg_frame_rate"].as_str().or(s["r_frame_rate"].as_str()).unwrap_or("25/1"));
                info.video = Some(VideoStreamInfo {
                    codec: s["codec_name"].as_str().unwrap_or("").into(),
                    width: s["width"].as_u64().unwrap_or(0) as u32,
                    height: s["height"].as_u64().unwrap_or(0) as u32,
                    fps_num: num,
                    fps_den: den,
                    start_timecode: s["tags"]["timecode"].as_str().map(String::from).or(tc_fmt.clone()),
                });
            }
            _ => {}
        }
        if info.duration_s == 0.0 {
            if let Some(d) = s["duration"].as_str().and_then(|x| x.parse::<f64>().ok()) {
                info.duration_s = d;
            }
        }
    }
    Ok(info)
}

fn parse_rate(s: &str) -> (u32, u32) {
    let mut it = s.split('/');
    let n = it.next().and_then(|x| x.parse().ok()).unwrap_or(25);
    let d = it.next().and_then(|x| x.parse().ok()).unwrap_or(1);
    if n == 0 || d == 0 {
        (25, 1)
    } else {
        (n, d)
    }
}

// ---------------------------------------------------------------- reading

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioSelect {
    /// Audio stream index (0-based among audio streams).
    pub stream: usize,
    /// Single channel to extract (e.g. one lavalier on a multi-channel recorder).
    pub channel: Option<usize>,
    pub start_s: Option<f64>,
    pub duration_s: Option<f64>,
}

pub struct AudioReader {
    child: Option<Child>,
    stdout: BufReader<ChildStdout>,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
    byte_buf: Vec<u8>,
    /// Up to 3 bytes of a partially received sample.
    pending: Vec<u8>,
}

impl AudioReader {
    fn finish(&mut self) -> Result<()> {
        if let Some(mut c) = self.child.take() {
            let status = c.wait()?;
            if !status.success() {
                let tail: Vec<u8> = self.stderr_tail.lock().iter().copied().collect();
                return Err(CoreError::Media(format!(
                    "ffmpeg decode failed: {}",
                    String::from_utf8_lossy(&tail).trim()
                )));
            }
        }
        Ok(())
    }
}

impl SampleSource for AudioReader {
    fn sample_rate(&self) -> u32 {
        ANALYSIS_SAMPLE_RATE
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let want = out.len() * 4;
        self.byte_buf.resize(want, 0);
        let mut filled = self.pending.len();
        self.byte_buf[..filled].copy_from_slice(&self.pending);
        self.pending.clear();
        // Read until at least one whole sample is available or EOF.
        while filled < 4 {
            let n = self.stdout.read(&mut self.byte_buf[filled..want])?;
            if n == 0 {
                self.finish()?;
                return Ok(0);
            }
            filled += n;
        }
        let whole = filled / 4;
        for (i, ch) in self.byte_buf[..whole * 4].chunks_exact(4).enumerate() {
            out[i] = f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
        }
        self.pending.extend_from_slice(&self.byte_buf[whole * 4..filled]);
        Ok(whole)
    }
}

impl Drop for AudioReader {
    fn drop(&mut self) {
        // Cancellation path: make sure the decoder process does not linger.
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

// ---------------------------------------------------------------- test sources

/// In-memory source (tests / synthetic benchmarks only).
pub struct VecSource {
    data: Vec<f32>,
    pos: usize,
    rate: u32,
}

impl VecSource {
    pub fn new(data: Vec<f32>, rate: u32) -> Self {
        Self { data, pos: 0, rate }
    }
}

impl SampleSource for VecSource {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        let n = out.len().min(self.data.len() - self.pos);
        out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Generates a long synthetic "speech with pauses" signal on the fly, without
/// allocating it — used by the benchmark to test multi-hour inputs in O(1) RAM.
pub struct SyntheticSpeech {
    rate: u32,
    total: u64,
    pos: u64,
    seed: u64,
}

impl SyntheticSpeech {
    pub fn new(duration_s: f64, rate: u32) -> Self {
        Self { rate, total: (duration_s * rate as f64) as u64, pos: 0, seed: 0x9E37_79B9_7F4A_7C15 }
    }

    fn noise(&mut self) -> f32 {
        // xorshift64*
        self.seed ^= self.seed >> 12;
        self.seed ^= self.seed << 25;
        self.seed ^= self.seed >> 27;
        ((self.seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

impl SampleSource for SyntheticSpeech {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        let n = (out.len() as u64).min(self.total - self.pos) as usize;
        for o in out.iter_mut().take(n) {
            let t = self.pos as f64 / self.rate as f64;
            // 4 s talk, 1.2 s pause, repeating.
            let phase = t % 5.2;
            let speaking = phase < 4.0;
            let n = self.noise();
            *o = if speaking {
                (0.25 * (2.0 * std::f64::consts::PI * 180.0 * t).sin() as f32) * (0.6 + 0.4 * n.abs()) + 0.02 * n
            } else {
                0.002 * n
            };
            self.pos += 1;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let json = br#"{"streams":[
            {"codec_type":"video","codec_name":"h264","width":3840,"height":2160,"avg_frame_rate":"30000/1001","tags":{"timecode":"01:00:00;00"}},
            {"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"},
            {"codec_type":"audio","codec_name":"pcm_s24le","channels":4,"sample_rate":"48000","tags":{"language":"slk"}}
        ],"format":{"duration":"3600.5","format_name":"mov,mp4","size":"123"}}"#;
        let m = parse_probe(Path::new("a.mp4"), json).unwrap();
        assert_eq!(m.duration_s, 3600.5);
        assert_eq!(m.audio.len(), 2);
        assert_eq!(m.audio[1].index, 1);
        let v = m.video.unwrap();
        assert_eq!((v.fps_num, v.fps_den), (30000, 1001));
        assert_eq!(v.start_timecode.as_deref(), Some("01:00:00;00"));
    }

    #[test]
    fn synthetic_source_is_bounded() {
        let mut s = SyntheticSpeech::new(2.0, 16_000);
        let mut buf = vec![0.0; 4096];
        let mut total = 0;
        loop {
            let n = s.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            total += n;
        }
        assert_eq!(total, 32_000);
    }

    /// Requires FFmpeg on PATH; skipped otherwise.
    #[test]
    fn ffmpeg_streams_audio_when_available() {
        let Ok(ff) = Ffmpeg::locate(None) else { return };
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("tone.wav");
        let ok = Command::new(&ff.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-ar", "48000"])
            .arg(&wav)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let info = ff.probe(&wav).unwrap();
        assert!((info.duration_s - 3.0).abs() < 0.1);
        let mut r = ff.open_audio(&wav, &AudioSelect::default()).unwrap();
        let mut buf = vec![0.0f32; 1000];
        let mut total = 0;
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            total += n;
        }
        assert!((total as i64 - 48_000).abs() < 400, "got {total}");
    }
}
