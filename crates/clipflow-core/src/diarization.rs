//! Modular offline speaker diarization, independent of transcription.
//!
//! Pipeline: VAD → speech regions → speaker embeddings → clustering →
//! assignment (with confidence and an explicit *unknown* speaker).
//!
//! * VAD is energy-based on the cached [`ActivityEnvelope`], so embeddings are
//!   only computed for speech — never for silence.
//! * Embedding models plug in through [`SpeakerEmbedder`] and are loaded only
//!   when diarization runs (candidate: a compact ONNX speaker-embedding model,
//!   see `docs/MODELS.md`).
//! * For the very common podcast setup — one microphone per person —
//!   [`mic_activity`] diarizes with pure DSP and needs no model at all.
//! * Results are editable: [`relabel`] / [`set_speaker`] implement manual correction.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::silence::ActivityEnvelope;
use crate::{CoreError, Result};

pub const UNKNOWN: &str = "unknown";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeechRegion {
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakerTurn {
    pub start_s: f64,
    pub end_s: f64,
    /// Speaker label, or [`UNKNOWN`].
    pub speaker: String,
    /// 0–1.
    pub confidence: f32,
    /// Other speakers talking at the same time.
    pub overlap_with: Vec<String>,
    /// Set when the user corrected this turn.
    pub manual: bool,
}

impl SpeakerTurn {
    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }
}

// ---------------------------------------------------------------- VAD

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VadParams {
    /// dB above the noise floor that counts as speech.
    pub margin_db: f32,
    pub min_speech_ms: u32,
    /// Keep a region open across pauses shorter than this.
    pub hangover_ms: u32,
}

impl Default for VadParams {
    fn default() -> Self {
        Self { margin_db: 10.0, min_speech_ms: 250, hangover_ms: 300 }
    }
}

pub fn vad(env: &ActivityEnvelope, p: &VadParams) -> Vec<SpeechRegion> {
    let th = env.percentile(10.0) + p.margin_db;
    let w = env.window_s();
    let hang = (p.hangover_ms as f64 / 1000.0 / w).round() as usize;
    let mut out: Vec<SpeechRegion> = Vec::new();
    let mut start: Option<usize> = None;
    let mut quiet = 0usize;
    for (i, &d) in env.db.iter().enumerate() {
        if d > th {
            start.get_or_insert(i);
            quiet = 0;
        } else if let Some(s) = start {
            quiet += 1;
            if quiet > hang {
                out.push(SpeechRegion { start_s: s as f64 * w, end_s: (i + 1 - quiet) as f64 * w });
                start = None;
                quiet = 0;
            }
        }
    }
    if let Some(s) = start {
        out.push(SpeechRegion { start_s: s as f64 * w, end_s: (env.db.len() - quiet) as f64 * w });
    }
    let min = p.min_speech_ms as f64 / 1000.0;
    out.retain(|r| r.end_s - r.start_s >= min);
    out
}

/// Split long regions into windows suitable for embedding extraction.
pub fn embedding_windows(regions: &[SpeechRegion], win_s: f64, hop_s: f64) -> Vec<SpeechRegion> {
    let mut out = Vec::new();
    for r in regions {
        let len = r.end_s - r.start_s;
        if len <= win_s * 1.5 {
            out.push(r.clone());
            continue;
        }
        let mut t = r.start_s;
        while t + win_s <= r.end_s + 1e-9 {
            out.push(SpeechRegion { start_s: t, end_s: t + win_s });
            t += hop_s;
        }
        if t < r.end_s && r.end_s - t > win_s * 0.5 {
            out.push(SpeechRegion { start_s: r.end_s - win_s, end_s: r.end_s });
        }
    }
    out
}

// ---------------------------------------------------------------- embeddings

/// A speaker-embedding model. Implementations are created only when needed.
pub trait SpeakerEmbedder: Send {
    fn dim(&self) -> usize;
    /// Embed mono 16 kHz PCM of one speech window.
    fn embed(&mut self, pcm: &[f32]) -> Result<Vec<f32>>;
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClusterParams {
    /// Merge clusters while their average cosine similarity exceeds this.
    pub similarity_threshold: f32,
    /// Upper bound on speakers (if known, e.g. from camera mapping).
    pub max_speakers: Option<usize>,
    /// Below this assignment confidence a window becomes `unknown`.
    pub min_confidence: f32,
}

impl Default for ClusterParams {
    fn default() -> Self {
        Self { similarity_threshold: 0.55, max_speakers: None, min_confidence: 0.15 }
    }
}

/// Average-linkage agglomerative clustering on cosine similarity.
/// O(n²) memory in the number of *speech windows* (not samples): a one-hour
/// podcast with 1.5 s windows is ~2 400 windows → ~23 MB for the matrix.
pub fn cluster(embeddings: &[Vec<f32>], p: &ClusterParams) -> Vec<usize> {
    let n = embeddings.len();
    if n == 0 {
        return Vec::new();
    }
    let mut sim = vec![0f32; n * n];
    for i in 0..n {
        for j in (i + 1)..n {
            let s = cosine(&embeddings[i], &embeddings[j]);
            sim[i * n + j] = s;
            sim[j * n + i] = s;
        }
    }
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    let mut active: Vec<bool> = vec![true; n];
    let mut count = n;
    let avg = |a: &[usize], b: &[usize], sim: &[f32]| -> f32 {
        let mut s = 0.0;
        for &i in a {
            for &j in b {
                s += sim[i * n + j];
            }
        }
        s / (a.len() * b.len()) as f32
    };
    loop {
        let mut best = (f32::MIN, 0, 0);
        for i in 0..n {
            if !active[i] {
                continue;
            }
            for j in (i + 1)..n {
                if active[j] {
                    let s = avg(&members[i], &members[j], &sim);
                    if s > best.0 {
                        best = (s, i, j);
                    }
                }
            }
        }
        let must_merge = p.max_speakers.map(|m| count > m).unwrap_or(false);
        if best.0 == f32::MIN || (best.0 < p.similarity_threshold && !must_merge) {
            break;
        }
        let (_, i, j) = best;
        let moved = std::mem::take(&mut members[j]);
        members[i].extend(moved);
        active[j] = false;
        count -= 1;
    }
    // Relabel clusters by first appearance so speaker_1 talks first.
    let mut labels = vec![usize::MAX; n];
    let mut next = 0;
    for i in 0..n {
        if labels[i] != usize::MAX {
            continue;
        }
        let c = (0..n).find(|&c| active[c] && members[c].contains(&i)).unwrap();
        for &m in &members[c] {
            labels[m] = next;
        }
        next += 1;
    }
    labels
}

/// Turn clustered windows into speaker turns with per-window confidence.
pub fn assign(windows: &[SpeechRegion], embeddings: &[Vec<f32>], labels: &[usize], p: &ClusterParams) -> Vec<SpeakerTurn> {
    let k = labels.iter().copied().max().map(|m| m + 1).unwrap_or(0);
    let dim = embeddings.first().map(Vec::len).unwrap_or(0);
    let mut centroids = vec![vec![0f32; dim]; k];
    for (e, &l) in embeddings.iter().zip(labels) {
        for (c, v) in centroids[l].iter_mut().zip(e) {
            *c += v;
        }
    }
    let mut turns: Vec<SpeakerTurn> = Vec::new();
    for ((w, e), &l) in windows.iter().zip(embeddings).zip(labels) {
        let own = cosine(e, &centroids[l]);
        let other = (0..k).filter(|&c| c != l).map(|c| cosine(e, &centroids[c])).fold(-1.0f32, f32::max);
        // Confidence: margin over the runner-up centroid (1.0 if only one speaker).
        let conf = if k <= 1 { own.clamp(0.0, 1.0) } else { ((own - other) * 2.0).clamp(0.0, 1.0) };
        let speaker = if conf < p.min_confidence { UNKNOWN.to_string() } else { format!("speaker_{}", l + 1) };
        push_turn(&mut turns, w.start_s, w.end_s, speaker, conf);
    }
    turns
}

fn push_turn(turns: &mut Vec<SpeakerTurn>, start: f64, end: f64, speaker: String, conf: f32) {
    if let Some(last) = turns.last_mut() {
        if last.speaker == speaker && start <= last.end_s + 0.25 {
            let d0 = last.duration_s();
            let d1 = end - start;
            last.confidence = ((last.confidence as f64 * d0 + conf as f64 * d1) / (d0 + d1).max(1e-9)) as f32;
            last.end_s = last.end_s.max(end);
            return;
        }
        if start < last.end_s {
            // Overlapping embedding windows: split the difference.
            let mid = (start + last.end_s) / 2.0;
            last.end_s = mid;
            turns.push(SpeakerTurn { start_s: mid, end_s: end, speaker, confidence: conf, overlap_with: vec![], manual: false });
            return;
        }
    }
    turns.push(SpeakerTurn { start_s: start, end_s: end, speaker, confidence: conf, overlap_with: vec![], manual: false });
}

/// Full model-based pipeline over speech windows. `pcm_for` fetches audio for
/// a window (from a decoder seek or a cached chunk) so audio is never held whole.
pub fn diarize_with_embedder(
    env: &ActivityEnvelope,
    embedder: &mut dyn SpeakerEmbedder,
    mut pcm_for: impl FnMut(&SpeechRegion) -> Result<Vec<f32>>,
    vad_p: &VadParams,
    cp: &ClusterParams,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<Vec<SpeakerTurn>> {
    let regions = vad(env, vad_p);
    let windows = embedding_windows(&regions, 1.5, 0.75);
    let mut embs = Vec::with_capacity(windows.len());
    for (i, w) in windows.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        embs.push(embedder.embed(&pcm_for(w)?)?);
        progress(i as f32 / windows.len().max(1) as f32 * 0.9);
    }
    let labels = cluster(&embs, cp);
    progress(1.0);
    Ok(assign(&windows, &embs, &labels, cp))
}

// ---------------------------------------------------------------- mic activity (DSP)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MicActivityParams {
    /// A mic is active when this many dB above its own noise floor.
    pub margin_db: f32,
    /// A mic must beat every other active mic by this much to "own" the
    /// window; otherwise it is overlap (handles bleed between microphones).
    pub dominance_db: f32,
    /// Turns shorter than this are absorbed into neighbours.
    pub min_turn_ms: u32,
}

impl Default for MicActivityParams {
    fn default() -> Self {
        Self { margin_db: 12.0, dominance_db: 6.0, min_turn_ms: 400 }
    }
}

/// Diarize from one envelope per speaker microphone (all on the same clock,
/// same window size). No model, CPU-trivial.
pub fn mic_activity(mics: &[(String, &ActivityEnvelope)], p: &MicActivityParams) -> Result<Vec<SpeakerTurn>> {
    let Some((_, first)) = mics.first() else { return Ok(Vec::new()) };
    if mics.iter().any(|(_, e)| e.window_ms != first.window_ms) {
        return Err(CoreError::Invalid("all microphone envelopes must use the same window size".into()));
    }
    let w = first.window_s();
    let n = mics.iter().map(|(_, e)| e.db.len()).min().unwrap_or(0);
    let thresholds: Vec<f32> = mics.iter().map(|(_, e)| e.percentile(10.0) + p.margin_db).collect();

    // Per-window decision: None (silence), Some(i) (speaker i), or overlap.
    #[derive(Clone, PartialEq)]
    enum W {
        Silent,
        One(usize, f32),
        Overlap(Vec<usize>),
    }
    // Same speaker / same overlap set, ignoring confidence.
    fn same_kind(a: &W, b: &W) -> bool {
        match (a, b) {
            (W::Silent, W::Silent) => true,
            (W::One(x, _), W::One(y, _)) => x == y,
            (W::Overlap(x), W::Overlap(y)) => x == y,
            _ => false,
        }
    }
    let mut per: Vec<W> = Vec::with_capacity(n);
    for t in 0..n {
        // Level above own threshold, per mic.
        let lv: Vec<f32> = mics.iter().zip(&thresholds).map(|((_, e), th)| e.db[t] - th).collect();
        let active: Vec<usize> = (0..lv.len()).filter(|&i| lv[i] > 0.0).collect();
        per.push(match active.len() {
            0 => W::Silent,
            1 => W::One(active[0], (lv[active[0]] / 12.0).clamp(0.3, 1.0)),
            _ => {
                let mut idx = active.clone();
                idx.sort_by(|a, b| mics[*b].1.db[t].partial_cmp(&mics[*a].1.db[t]).unwrap());
                let lead = mics[idx[0]].1.db[t] - mics[idx[1]].1.db[t];
                if lead >= p.dominance_db {
                    W::One(idx[0], (lead / (2.0 * p.dominance_db)).clamp(0.4, 1.0))
                } else {
                    W::Overlap(idx)
                }
            }
        });
    }

    // Run-length encode into turns.
    let mut turns: Vec<SpeakerTurn> = Vec::new();
    let mut i = 0;
    while i < n {
        let cur = per[i].clone();
        let mut j = i + 1;
        let mut conf_sum = match &cur { W::One(_, c) => *c, _ => 0.0 };
        while j < n && same_kind(&per[j], &cur) {
            if let W::One(_, c) = &per[j] {
                conf_sum += c;
            }
            j += 1;
        }
        let (s, e) = (i as f64 * w, j as f64 * w);
        match cur {
            W::Silent => {}
            W::One(k, _) => turns.push(SpeakerTurn {
                start_s: s,
                end_s: e,
                speaker: mics[k].0.clone(),
                confidence: conf_sum / (j - i) as f32,
                overlap_with: vec![],
                manual: false,
            }),
            W::Overlap(ks) => turns.push(SpeakerTurn {
                start_s: s,
                end_s: e,
                speaker: mics[ks[0]].0.clone(),
                confidence: 0.3,
                overlap_with: ks[1..].iter().map(|k| mics[*k].0.clone()).collect(),
                manual: false,
            }),
        }
        i = j;
    }
    Ok(smooth(turns, p.min_turn_ms as f64 / 1000.0))
}

/// Absorb very short turns into the previous turn and merge equal neighbours.
pub fn smooth(turns: Vec<SpeakerTurn>, min_s: f64) -> Vec<SpeakerTurn> {
    let mut out: Vec<SpeakerTurn> = Vec::new();
    for t in turns {
        if let Some(last) = out.last_mut() {
            let gap = t.start_s - last.end_s;
            let same = last.speaker == t.speaker && last.overlap_with == t.overlap_with;
            if same && gap < 0.6 {
                last.end_s = t.end_s;
                continue;
            }
            if t.duration_s() < min_s && gap < 0.3 && !t.manual {
                last.end_s = t.end_s;
                continue;
            }
        }
        out.push(t);
    }
    out
}

// ---------------------------------------------------------------- manual correction

/// Rename a speaker everywhere (e.g. "speaker_1" → "Anna", or merge two).
pub fn relabel(turns: &mut [SpeakerTurn], from: &str, to: &str) {
    for t in turns.iter_mut() {
        if t.speaker == from {
            t.speaker = to.to_string();
            t.manual = true;
        }
        for o in t.overlap_with.iter_mut() {
            if o == from {
                *o = to.to_string();
            }
        }
    }
}

pub fn set_speaker(turns: &mut [SpeakerTurn], index: usize, speaker: &str) -> Result<()> {
    let t = turns.get_mut(index).ok_or_else(|| CoreError::Invalid("turn index out of range".into()))?;
    t.speaker = speaker.to_string();
    t.confidence = 1.0;
    t.manual = true;
    Ok(())
}

/// Speakers and their total talk time.
pub fn speaker_stats(turns: &[SpeakerTurn]) -> Vec<(String, f64)> {
    let mut v: Vec<(String, f64)> = Vec::new();
    for t in turns {
        match v.iter_mut().find(|(s, _)| *s == t.speaker) {
            Some(e) => e.1 += t.duration_s(),
            None => v.push((t.speaker.clone(), t.duration_s())),
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(levels: &[(f32, usize)]) -> ActivityEnvelope {
        let mut db = Vec::new();
        for &(d, n) in levels {
            db.extend(std::iter::repeat(d).take(n));
        }
        ActivityEnvelope { sample_rate: 16000, window_ms: 20, db }
    }

    #[test]
    fn vad_skips_silence() {
        let e = env(&[(-70.0, 100), (-20.0, 100), (-70.0, 100), (-20.0, 50)]);
        let r = vad(&e, &VadParams::default());
        assert_eq!(r.len(), 2);
        assert!((r[0].start_s - 2.0).abs() < 1e-6 && (r[0].end_s - 4.0).abs() < 1e-6);
    }

    #[test]
    fn clustering_separates_two_voices() {
        let a = vec![1.0, 0.1, 0.0];
        let b = vec![0.0, 0.2, 1.0];
        let embs = vec![a.clone(), a.clone(), b.clone(), a.clone(), b.clone()];
        let labels = cluster(&embs, &ClusterParams::default());
        assert_eq!(labels, vec![0, 0, 1, 0, 1]);
        let wins: Vec<SpeechRegion> = (0..5).map(|i| SpeechRegion { start_s: i as f64, end_s: i as f64 + 1.0 }).collect();
        let turns = assign(&wins, &embs, &labels, &ClusterParams::default());
        assert_eq!(turns.iter().map(|t| t.speaker.as_str()).collect::<Vec<_>>(), vec!["speaker_1", "speaker_2", "speaker_1", "speaker_2"]);
        let forced = cluster(&embs, &ClusterParams { max_speakers: Some(1), similarity_threshold: 0.99, ..Default::default() });
        assert!(forced.iter().all(|l| *l == 0));
    }

    #[test]
    fn mic_activity_handles_bleed_and_overlap() {
        // Host speaks 0–2 s (guest mic hears bleed 10 dB lower), guest 2–4 s,
        // both 4–5 s.
        let host = env(&[(-60.0, 100), (-20.0, 100), (-32.0, 100), (-20.0, 50), (-60.0, 100)]);
        let guest = env(&[(-60.0, 100), (-30.0, 100), (-20.0, 100), (-21.0, 50), (-60.0, 100)]);
        let turns = mic_activity(&[("host".into(), &host), ("guest".into(), &guest)], &MicActivityParams::default()).unwrap();
        assert_eq!(turns.len(), 3, "{turns:?}");
        assert_eq!(turns[0].speaker, "host");
        assert_eq!(turns[1].speaker, "guest");
        assert_eq!(turns[2].overlap_with, vec!["guest".to_string()]);
    }

    #[test]
    fn manual_correction() {
        let mut t = vec![SpeakerTurn { start_s: 0.0, end_s: 1.0, speaker: UNKNOWN.into(), confidence: 0.1, overlap_with: vec![], manual: false }];
        set_speaker(&mut t, 0, "speaker_1").unwrap();
        relabel(&mut t, "speaker_1", "Anna");
        assert_eq!(t[0].speaker, "Anna");
        assert!(t[0].manual);
    }
}
