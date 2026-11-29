//! Audio-based synchronization between recordings (e.g. camera audio vs.
//! the main recorder), computed on activity envelopes — not raw audio — so it
//! is cheap and reuses data already cached for silence detection.

use serde::{Deserialize, Serialize};

use crate::silence::ActivityEnvelope;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncEstimate {
    /// `other_time = reference_time + offset_s`
    pub offset_s: f64,
    /// Normalized correlation at the peak (0–1).
    pub confidence: f32,
    /// Resolution of the estimate (one envelope window).
    pub resolution_s: f64,
}

/// Normalized cross-correlation of the two envelopes over ±`max_offset_s`,
/// using at most `analyze_s` seconds of the reference.
pub fn estimate_offset(reference: &ActivityEnvelope, other: &ActivityEnvelope, max_offset_s: f64, analyze_s: f64) -> Result<SyncEstimate> {
    if reference.window_ms != other.window_ms {
        return Err(CoreError::Invalid("envelopes must use the same window size".into()));
    }
    let w = reference.window_s();
    // Work on onset-like features: positive level changes are more distinctive
    // than raw loudness and robust to different gains / mic distances.
    let feat = |e: &ActivityEnvelope| -> Vec<f32> {
        let mut v: Vec<f32> = e.db.windows(2).map(|p| (p[1] - p[0]).max(0.0)).collect();
        let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
        v.iter_mut().for_each(|x| *x -= mean);
        v
    };
    let a = feat(reference);
    let b = feat(other);
    let n = ((analyze_s / w) as usize).min(a.len());
    let max_lag = (max_offset_s / w) as i64;
    if n < 50 || b.len() < 50 {
        return Err(CoreError::Invalid("recordings too short to synchronize".into()));
    }
    let a = &a[..n];
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    // cum[k] = Σ b[..k]², so the energy of any window of b is O(1).
    let mut cum = Vec::with_capacity(b.len() + 1);
    cum.push(0f64);
    for y in &b {
        cum.push(cum.last().unwrap() + (*y as f64) * (*y as f64));
    }
    let mut best = (f32::MIN, 0i64);
    for lag in -max_lag..=max_lag {
        // Overlap of a[i] with b[i + lag], clamped once instead of per sample.
        let lo = (-lag).max(0) as usize;
        let hi = (n as i64).min(b.len() as i64 - lag).max(0) as usize;
        if hi <= lo {
            continue;
        }
        let off = (lo as i64 + lag) as usize;
        let dot: f32 = a[lo..hi].iter().zip(&b[off..off + (hi - lo)]).map(|(x, y)| x * y).sum();
        let nb = (cum[off + (hi - lo)] - cum[off]) as f32;
        if nb > 0.0 {
            let c = dot / (norm_a * nb.sqrt()).max(1e-9);
            if c > best.0 {
                best = (c, lag);
            }
        }
    }
    Ok(SyncEstimate { offset_s: best.1 as f64 * w, confidence: best.0.clamp(0.0, 1.0), resolution_s: w })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_known_offset() {
        // Pseudo-random speech-like pattern.
        let mut seed = 7u64;
        let base: Vec<f32> = (0..6000)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                if (seed >> 60) > 6 { -20.0 } else { -60.0 }
            })
            .collect();
        let shift = 137; // windows → 2.74 s at 20 ms
        let mut other = vec![-60.0; shift];
        other.extend_from_slice(&base);
        let r = ActivityEnvelope { sample_rate: 16000, window_ms: 20, db: base };
        let o = ActivityEnvelope { sample_rate: 16000, window_ms: 20, db: other };
        let est = estimate_offset(&r, &o, 10.0, 120.0).unwrap();
        assert!((est.offset_s - 2.74).abs() < 0.021, "{est:?}");
        assert!(est.confidence > 0.8);
    }
}
