//! Chunk planning for incremental transcription.
//!
//! Long audio is transcribed in windows of at most `chunk_s` seconds with a
//! controlled overlap. Each chunk *owns* the span between two cut points; the
//! overlap gives Whisper context on both sides, and when results are merged
//! only segments whose midpoint lies in the owned span are kept — so words at
//! a boundary are neither lost nor duplicated. When an activity envelope is
//! available, cut points snap to the quietest nearby moment (ideally a pause),
//! and fully silent chunks are skipped without running inference at all.

use serde::{Deserialize, Serialize};

use crate::silence::ActivityEnvelope;
use crate::transcription::Segment;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chunk {
    pub index: usize,
    /// Audio sent to the model (includes overlap).
    pub start_s: f64,
    pub end_s: f64,
    /// Span this chunk is authoritative for.
    pub own_start_s: f64,
    pub own_end_s: f64,
    /// No speech detected — inference can be skipped.
    pub silent: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ChunkPlan {
    pub chunk_s: f64,
    pub overlap_s: f64,
    /// How far a cut point may move to find a pause.
    pub snap_s: f64,
}

impl ChunkPlan {
    pub fn new(chunk_s: f64, overlap_s: f64) -> Self {
        let overlap_s = overlap_s.clamp(0.0, chunk_s / 4.0);
        Self { chunk_s, overlap_s, snap_s: (chunk_s / 12.0).min(2.0) }
    }

    /// Distance between nominal cut points so a chunk never exceeds `chunk_s`.
    fn step(&self) -> f64 {
        (self.chunk_s - self.overlap_s - 2.0 * self.snap_s).max(1.0)
    }
}

pub fn plan(duration_s: f64, p: ChunkPlan, env: Option<&ActivityEnvelope>) -> Vec<Chunk> {
    if duration_s <= 0.0 {
        return Vec::new();
    }
    let step = p.step();
    let mut cuts = vec![0.0];
    let mut t = 0.0;
    loop {
        let nominal = t + step;
        if nominal >= duration_s - step * 0.25 {
            break;
        }
        let cut = match env {
            Some(e) => quietest(e, nominal - p.snap_s, nominal + p.snap_s).unwrap_or(nominal),
            None => nominal,
        };
        let cut = cut.max(t + step * 0.5);
        cuts.push(cut);
        t = cut;
    }
    cuts.push(duration_s);

    let speech_threshold = env.map(|e| e.percentile(10.0) + 10.0);
    let half = p.overlap_s / 2.0;
    cuts.windows(2)
        .enumerate()
        .map(|(i, w)| {
            let (own_start_s, own_end_s) = (w[0], w[1]);
            let start_s = (own_start_s - half).max(0.0);
            let end_s = (own_end_s + half).min(duration_s);
            let silent = match (env, speech_threshold) {
                (Some(e), Some(th)) => {
                    let a = e.index_at(start_s);
                    let b = e.index_at(end_s).max(a + 1).min(e.db.len());
                    let active = e.db[a..b].iter().filter(|d| **d > th).count();
                    // Less than 1 % active windows → nothing to transcribe.
                    (active as f64) < (b - a) as f64 * 0.01
                }
                _ => false,
            };
            Chunk { index: i, start_s, end_s, own_start_s, own_end_s, silent }
        })
        .collect()
}

fn quietest(e: &ActivityEnvelope, from: f64, to: f64) -> Option<f64> {
    let a = e.index_at(from.max(0.0));
    let b = e.index_at(to).min(e.db.len().saturating_sub(1));
    if a >= b {
        return None;
    }
    // Smooth over ~100 ms so a single quiet window inside a word is not chosen.
    let k = ((100 / e.window_ms.max(1)) as usize).max(1);
    let mut best = (f32::MAX, a);
    for i in a..=b {
        let lo = i.saturating_sub(k);
        let hi = (i + k + 1).min(e.db.len());
        let m = e.db[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        if m < best.0 {
            best = (m, i);
        }
    }
    Some(best.1 as f64 * e.window_s())
}

/// Merge per-chunk results (segments in absolute time) into one transcript.
pub fn merge(chunks: &[Chunk], results: &[(usize, Vec<Segment>)]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for (idx, segs) in results {
        let Some(c) = chunks.iter().find(|c| c.index == *idx) else { continue };
        let last = c.index + 1 == chunks.len();
        for s in segs {
            let mid = (s.start_s + s.end_s) / 2.0;
            if mid >= c.own_start_s && (mid < c.own_end_s || (last && mid <= c.own_end_s)) {
                out.push(s.clone());
            }
        }
    }
    out.sort_by(|a, b| a.start_s.partial_cmp(&b.start_s).unwrap());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(a: f64, b: f64, t: &str) -> Segment {
        Segment { start_s: a, end_s: b, text: t.into(), confidence: None, speaker: None, words: vec![] }
    }

    #[test]
    fn chunks_cover_everything_and_respect_max_length() {
        let p = ChunkPlan::new(30.0, 1.5);
        let chunks = plan(3600.0, p, None);
        assert_eq!(chunks.first().unwrap().own_start_s, 0.0);
        assert_eq!(chunks.last().unwrap().own_end_s, 3600.0);
        for w in chunks.windows(2) {
            assert_eq!(w[0].own_end_s, w[1].own_start_s, "owned spans tile the timeline");
            assert!(w[0].end_s > w[1].start_s, "chunks overlap");
        }
        assert!(chunks.iter().all(|c| c.end_s - c.start_s <= 30.0 + 1e-9));
    }

    #[test]
    fn snaps_to_pauses_and_skips_silence() {
        // 10 ms windows: speech everywhere except a pause at 24.0–24.4 s and
        // complete silence from 60 s on.
        let mut db = vec![-20.0f32; 9000];
        for v in &mut db[2400..2440] {
            *v = -70.0;
        }
        for v in &mut db[6000..] {
            *v = -80.0;
        }
        let env = ActivityEnvelope { sample_rate: 16000, window_ms: 10, db };
        let chunks = plan(90.0, ChunkPlan::new(30.0, 1.0), Some(&env));
        let first_cut = chunks[0].own_end_s;
        assert!((24.0..=24.4).contains(&first_cut), "cut at {first_cut}");
        assert!(chunks.last().unwrap().silent);
        assert!(!chunks[0].silent);
    }

    #[test]
    fn merge_drops_overlap_duplicates() {
        let chunks = plan(50.0, ChunkPlan::new(30.0, 2.0), None);
        let b = chunks[0].own_end_s;
        let results = vec![
            (0, vec![seg(0.0, 5.0, "a"), seg(b - 0.5, b + 0.2, "edge"), seg(b + 0.5, b + 1.0, "dup-late")]),
            (1, vec![seg(b - 0.5, b + 0.2, "edge"), seg(b + 0.5, b + 1.0, "late"), seg(45.0, 50.0, "end")]),
        ];
        let m = merge(&chunks, &results);
        let texts: Vec<&str> = m.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["a", "edge", "late", "end"]);
    }
}
