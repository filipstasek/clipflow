//! DSP silence detection — no AI models, no GPU.
//!
//! Two stages, so parameters can be tweaked without decoding the media again:
//!
//! 1. [`analyze`] streams audio once and produces an [`ActivityEnvelope`]:
//!    one RMS level (dBFS) per short window. For one hour at 20 ms windows
//!    that is 180 000 floats ≈ 720 KB — bounded and cacheable.
//! 2. [`detect`] turns the envelope into non-destructive [`CutProposal`]s
//!    using thresholds, minimum duration, padding, merging and optional
//!    breath preservation. This step takes milliseconds.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::media::SampleSource;
use crate::{CoreError, Result};

pub const FLOOR_DB: f32 = -100.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActivityEnvelope {
    pub sample_rate: u32,
    pub window_ms: u32,
    /// RMS level per window in dBFS (≥ FLOOR_DB).
    pub db: Vec<f32>,
}

impl ActivityEnvelope {
    pub fn window_s(&self) -> f64 {
        self.window_ms as f64 / 1000.0
    }

    pub fn duration_s(&self) -> f64 {
        self.db.len() as f64 * self.window_s()
    }

    pub fn index_at(&self, t: f64) -> usize {
        ((t / self.window_s()).floor().max(0.0) as usize).min(self.db.len().saturating_sub(1))
    }

    /// Mean level over [start, end).
    pub fn mean_db(&self, start: f64, end: f64) -> f32 {
        let a = self.index_at(start);
        let b = self.index_at(end).max(a + 1).min(self.db.len());
        if a >= b {
            return FLOOR_DB;
        }
        self.db[a..b].iter().sum::<f32>() / (b - a) as f32
    }

    /// Re-align a file's envelope to timeline time, where
    /// `file_time = timeline_time + offset_s`. Missing audio becomes silence.
    pub fn to_timeline(&self, offset_s: f64, timeline_s: f64) -> ActivityEnvelope {
        let w = self.window_s();
        let n = (timeline_s / w).ceil().max(0.0) as usize;
        let shift = (offset_s / w).round() as i64;
        let db = (0..n as i64)
            .map(|j| {
                let i = j + shift;
                if i < 0 || i as usize >= self.db.len() { FLOOR_DB } else { self.db[i as usize] }
            })
            .collect();
        ActivityEnvelope { sample_rate: self.sample_rate, window_ms: self.window_ms, db }
    }

    /// Percentile of window levels (0–100), ignoring digital silence.
    pub fn percentile(&self, p: f32) -> f32 {
        self.percentiles(&[p])[0]
    }

    /// Several percentiles from one copy, each found in O(n) by selection.
    pub fn percentiles(&self, ps: &[f32]) -> Vec<f32> {
        let mut v: Vec<f32> = self.db.iter().copied().filter(|d| *d > FLOOR_DB + 1.0).collect();
        if v.is_empty() {
            return vec![FLOOR_DB; ps.len()];
        }
        let last = v.len() - 1;
        ps.iter()
            .map(|p| {
                let idx = (((p / 100.0) * last as f32).round() as usize).min(last);
                *v.select_nth_unstable_by(idx, |a, b| a.total_cmp(b)).1
            })
            .collect()
    }

    /// Down-sampled envelope for drawing a waveform overview (mean level per
    /// bucket, so pauses remain visible even for multi-hour files).
    pub fn overview(&self, points: usize) -> Vec<f32> {
        if self.db.is_empty() || points == 0 {
            return Vec::new();
        }
        let step = (self.db.len() as f64 / points as f64).max(1.0);
        (0..points.min(self.db.len()))
            .map(|i| {
                let a = (i as f64 * step) as usize;
                let b = (((i + 1) as f64 * step) as usize).clamp(a + 1, self.db.len());
                self.db[a..b].iter().sum::<f32>() / (b - a) as f32
            })
            .collect()
    }

    /// Compact binary cache format: magic, rate, window, count, f32 LE values.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        f.write_all(b"CFENV1")?;
        f.write_all(&self.sample_rate.to_le_bytes())?;
        f.write_all(&self.window_ms.to_le_bytes())?;
        f.write_all(&(self.db.len() as u64).to_le_bytes())?;
        for v in &self.db {
            f.write_all(&v.to_le_bytes())?;
        }
        f.flush()?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut f = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut magic = [0u8; 6];
        f.read_exact(&mut magic)?;
        if &magic != b"CFENV1" {
            return Err(CoreError::Invalid("not an envelope file".into()));
        }
        let mut b4 = [0u8; 4];
        let mut b8 = [0u8; 8];
        f.read_exact(&mut b4)?;
        let sample_rate = u32::from_le_bytes(b4);
        f.read_exact(&mut b4)?;
        let window_ms = u32::from_le_bytes(b4);
        f.read_exact(&mut b8)?;
        let n = u64::from_le_bytes(b8) as usize;
        if n > 50_000_000 {
            return Err(CoreError::Invalid("envelope too large".into()));
        }
        let mut db = Vec::with_capacity(n);
        for _ in 0..n {
            f.read_exact(&mut b4)?;
            db.push(f32::from_le_bytes(b4));
        }
        Ok(Self { sample_rate, window_ms, db })
    }
}

/// Stream a source once and compute its activity envelope.
///
/// `block` is the read size in samples (from the profile); `expected_s` is used
/// only for progress reporting.
pub fn analyze(
    src: &mut dyn SampleSource,
    window_ms: u32,
    block: usize,
    expected_s: f64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<ActivityEnvelope> {
    let rate = src.sample_rate();
    let win = ((rate as u64 * window_ms as u64) / 1000).max(1) as usize;
    let mut buf = vec![0f32; block.max(256)];
    let cap = if expected_s > 0.0 { (expected_s * 1000.0 / window_ms as f64) as usize + 8 } else { 1024 };
    let mut db = Vec::with_capacity(cap);
    let mut acc = 0f64;
    let mut count = 0usize;
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &s in &buf[..n] {
            acc += (s as f64) * (s as f64);
            count += 1;
            if count == win {
                db.push(to_db(acc / win as f64));
                acc = 0.0;
                count = 0;
            }
        }
        total += n as u64;
        if expected_s > 0.0 {
            progress((total as f64 / rate as f64 / expected_s).min(1.0) as f32);
        }
    }
    if count > win / 2 {
        db.push(to_db(acc / count as f64));
    }
    progress(1.0);
    Ok(ActivityEnvelope { sample_rate: rate, window_ms, db })
}

fn to_db(mean_sq: f64) -> f32 {
    if mean_sq <= 1e-12 {
        FLOOR_DB
    } else {
        ((10.0 * mean_sq.log10()) as f32).max(FLOOR_DB)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SilenceParams {
    /// Absolute threshold in dBFS (used when `auto_threshold` is false).
    pub threshold_db: f32,
    /// Derive the threshold from the measured noise floor.
    pub auto_threshold: bool,
    /// dB above the noise floor for the automatic threshold.
    pub auto_margin_db: f32,
    /// Silences shorter than this are left alone.
    pub min_silence_ms: u32,
    /// Audio kept on each side of a cut so words are not clipped.
    pub padding_ms: u32,
    /// Silences separated by sound shorter than this (clicks) are merged.
    pub merge_gap_ms: u32,
    /// Keep breaths: quiet short sounds between silences are not merged away.
    pub keep_breaths: bool,
    /// A gap counts as a breath if it is at most this long…
    pub breath_max_ms: u32,
    /// …and no louder than threshold + this many dB.
    pub breath_band_db: f32,
}

impl Default for SilenceParams {
    fn default() -> Self {
        Self {
            threshold_db: -40.0,
            auto_threshold: true,
            auto_margin_db: 8.0,
            min_silence_ms: 500,
            padding_ms: 120,
            merge_gap_ms: 150,
            keep_breaths: false,
            breath_max_ms: 450,
            breath_band_db: 14.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CutKind {
    Silence,
}

/// A proposed removal. Never applied automatically.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CutProposal {
    pub id: usize,
    pub start_s: f64,
    pub end_s: f64,
    pub kind: CutKind,
    pub mean_db: f32,
    /// 0.5–1.0: how clearly below the threshold the region is.
    pub confidence: f32,
    /// User decision; proposals start accepted but are only applied on export.
    pub accepted: bool,
}

impl CutProposal {
    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SilenceResult {
    pub duration_s: f64,
    pub threshold_db: f32,
    pub noise_floor_db: f32,
    pub speech_level_db: f32,
    pub proposals: Vec<CutProposal>,
    pub total_cut_s: f64,
    pub breaths_kept: usize,
}

impl SilenceResult {
    /// Ranges kept after applying all accepted cuts.
    pub fn kept_ranges(&self) -> Vec<(f64, f64)> {
        kept_ranges(self.duration_s, &self.proposals)
    }
}

pub fn kept_ranges(duration: f64, cuts: &[CutProposal]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut t = 0.0;
    let mut sorted: Vec<&CutProposal> = cuts.iter().filter(|c| c.accepted).collect();
    sorted.sort_by(|a, b| a.start_s.partial_cmp(&b.start_s).unwrap());
    for c in sorted {
        if c.start_s > t {
            out.push((t, c.start_s));
        }
        t = t.max(c.end_s);
    }
    if t < duration {
        out.push((t, duration));
    }
    out
}

/// Turn an envelope into cut proposals. Pure and fast.
pub fn detect(env: &ActivityEnvelope, p: &SilenceParams) -> SilenceResult {
    let w = env.window_s();
    let pc = env.percentiles(&[10.0, 90.0]);
    let (noise_floor, speech) = (pc[0], pc[1]);
    let threshold = if p.auto_threshold {
        // Floor + margin, but never so high that normal speech counts as silence.
        let t = noise_floor + p.auto_margin_db;
        let ceiling = speech - 10.0;
        if ceiling > noise_floor { t.min(ceiling) } else { t }
    } else {
        p.threshold_db
    };

    // 1. Raw runs of silent windows: (start_idx, end_idx_exclusive).
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, &d) in env.db.iter().enumerate() {
        match (d < threshold, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                runs.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push((s, env.db.len()));
    }

    // 2. Merge across short gaps, unless the gap looks like a breath to keep.
    let gap_max = (p.merge_gap_ms as f64 / 1000.0 / w).round() as usize;
    let breath_max = (p.breath_max_ms as f64 / 1000.0 / w).round() as usize;
    let mut merged: Vec<(usize, usize)> = Vec::new();
    let mut breaths_kept = 0;
    for r in runs {
        if let Some(last) = merged.last_mut() {
            let gap = r.0 - last.1;
            let gap_peak = env.db[last.1..r.0].iter().copied().fold(FLOOR_DB, f32::max);
            let is_breath = gap <= breath_max && gap_peak < threshold + p.breath_band_db && gap > 0;
            if p.keep_breaths && is_breath {
                breaths_kept += 1;
            } else if gap <= gap_max {
                last.1 = r.1;
                continue;
            }
        }
        merged.push(r);
    }

    // 3. Minimum duration, then padding.
    let min_len = p.min_silence_ms as f64 / 1000.0;
    let pad = p.padding_ms as f64 / 1000.0;
    let duration = env.duration_s();
    let mut proposals = Vec::new();
    for (a, b) in merged {
        let (s, e) = (a as f64 * w, b as f64 * w);
        if e - s < min_len {
            continue;
        }
        // No padding against the file edges: nothing to protect there.
        let cs = if a == 0 { 0.0 } else { s + pad };
        let ce = if b >= env.db.len() { duration } else { e - pad };
        if ce - cs < 0.05 {
            continue;
        }
        let mean = env.mean_db(s, e);
        let confidence = (0.5 + ((threshold - mean) / 24.0).clamp(0.0, 0.5)) as f32;
        proposals.push(CutProposal {
            id: proposals.len(),
            start_s: round_ms(cs),
            end_s: round_ms(ce),
            kind: CutKind::Silence,
            mean_db: mean,
            confidence,
            accepted: true,
        });
    }
    let total_cut_s = proposals.iter().map(CutProposal::duration_s).sum();
    SilenceResult {
        duration_s: duration,
        threshold_db: threshold,
        noise_floor_db: noise_floor,
        speech_level_db: speech,
        proposals,
        total_cut_s,
        breaths_kept,
    }
}

fn round_ms(t: f64) -> f64 {
    (t * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{SyntheticSpeech, VecSource};

    fn env_from(levels: &[(f32, usize)]) -> ActivityEnvelope {
        let mut db = Vec::new();
        for &(d, n) in levels {
            db.extend(std::iter::repeat(d).take(n));
        }
        ActivityEnvelope { sample_rate: 16000, window_ms: 10, db }
    }

    #[test]
    fn rms_of_full_scale_sine_is_minus_3db() {
        let data: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.1).sin()).collect();
        let env = analyze(&mut VecSource::new(data, 16000), 20, 1024, 1.0, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(env.db.len(), 50);
        assert!((env.db[10] + 3.0).abs() < 0.3, "{}", env.db[10]);
    }

    #[test]
    fn detects_pause_with_padding() {
        // 1 s speech, 1 s silence, 1 s speech (10 ms windows).
        let env = env_from(&[(-20.0, 100), (-70.0, 100), (-20.0, 100)]);
        let p = SilenceParams { auto_threshold: false, threshold_db: -45.0, padding_ms: 100, ..Default::default() };
        let r = detect(&env, &p);
        assert_eq!(r.proposals.len(), 1);
        assert!((r.proposals[0].start_s - 1.1).abs() < 1e-6);
        assert!((r.proposals[0].end_s - 1.9).abs() < 1e-6);
        assert_eq!(r.kept_ranges(), vec![(0.0, 1.1), (1.9, 3.0)]);
    }

    #[test]
    fn short_pauses_ignored_and_clicks_merged() {
        let env = env_from(&[(-20.0, 50), (-70.0, 30), (-20.0, 50), (-70.0, 40), (-30.0, 5), (-70.0, 40), (-20.0, 50)]);
        let p = SilenceParams {
            auto_threshold: false,
            threshold_db: -45.0,
            min_silence_ms: 500,
            padding_ms: 0,
            merge_gap_ms: 100,
            ..Default::default()
        };
        let r = detect(&env, &p);
        // 300 ms pause dropped; 400+50+400 ms merged into one cut of 850 ms.
        assert_eq!(r.proposals.len(), 1);
        assert!((r.proposals[0].duration_s() - 0.85).abs() < 1e-6);
    }

    #[test]
    fn breaths_are_preserved_when_enabled() {
        let env = env_from(&[(-20.0, 50), (-70.0, 60), (-50.0, 10), (-70.0, 60), (-20.0, 50)]);
        let mut p = SilenceParams {
            auto_threshold: false,
            threshold_db: -55.0,
            min_silence_ms: 400,
            padding_ms: 0,
            merge_gap_ms: 200,
            ..Default::default()
        };
        assert_eq!(detect(&env, &p).proposals.len(), 1);
        p.keep_breaths = true;
        let r = detect(&env, &p);
        assert_eq!(r.proposals.len(), 2);
        assert_eq!(r.breaths_kept, 1);
    }

    #[test]
    fn auto_threshold_tracks_noise_floor() {
        let env = env_from(&[(-18.0, 400), (-62.0, 200), (-18.0, 400)]);
        let r = detect(&env, &SilenceParams::default());
        assert!(r.threshold_db > -62.0 && r.threshold_db < -18.0);
        assert_eq!(r.proposals.len(), 1);
    }

    #[test]
    fn synthetic_long_input_finds_regular_pauses() {
        let mut src = SyntheticSpeech::new(52.0, 16000);
        let env = analyze(&mut src, 20, 4096, 52.0, &AtomicBool::new(false), |_| {}).unwrap();
        let r = detect(&env, &SilenceParams { min_silence_ms: 800, ..Default::default() });
        // A 1.2 s pause every 5.2 s → 10 pauses in 52 s.
        assert_eq!(r.proposals.len(), 10, "{:?}", r.proposals.len());
    }

    #[test]
    fn to_timeline_shifts_and_pads() {
        let e = ActivityEnvelope { sample_rate: 16000, window_ms: 100, db: vec![1.0, 2.0, 3.0, 4.0] };
        // Clip starts 0.2 s into the file.
        assert_eq!(e.to_timeline(0.2, 0.4).db, vec![3.0, 4.0, FLOOR_DB, FLOOR_DB]);
        // File starts 0.1 s after the timeline.
        assert_eq!(e.to_timeline(-0.1, 0.3).db, vec![FLOOR_DB, 1.0, 2.0]);
    }

    #[test]
    fn envelope_roundtrip_and_cancel() {
        let env = env_from(&[(-20.0, 10), (-60.0, 10)]);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("e.bin");
        env.save(&p).unwrap();
        assert_eq!(ActivityEnvelope::load(&p).unwrap(), env);
        let mut src = SyntheticSpeech::new(10.0, 16000);
        let err = analyze(&mut src, 20, 1024, 10.0, &AtomicBool::new(true), |_| {}).unwrap_err();
        assert!(err.is_cancelled());
    }
}
