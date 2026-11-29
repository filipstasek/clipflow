//! Multicam decision engine.
//!
//! Works only on metadata — speaker turns, camera mapping, sync offsets and
//! rules — and outputs an edit decision list of [`Shot`]s. It never decodes or
//! renders video, needs no GPU, and processes an hour of turns in
//! milliseconds. Final rendering stays in Premiere Pro / DaVinci Resolve.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::diarization::{SpeakerTurn, UNKNOWN};
use crate::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CameraRole {
    /// Close-up of one or more speakers.
    Closeup { speakers: Vec<String> },
    /// Wide / master shot.
    Wide,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Camera {
    pub id: String,
    pub name: String,
    pub media_path: PathBuf,
    pub role: CameraRole,
    /// camera_time = timeline_time + sync_offset_s
    pub sync_offset_s: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FallbackAction {
    /// Cut to the wide shot.
    Wide,
    /// Stay on the current camera.
    Hold,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MulticamRules {
    /// No shot is shorter than this.
    pub min_shot_s: f64,
    /// Do not cut *back* to the camera just left within this time (anti ping-pong).
    pub switch_cooldown_s: f64,
    /// Speaker turns shorter than this ("mhm", "yes") do not trigger a cut.
    pub min_turn_s: f64,
    /// Cut slightly before the speaker starts, as editors do.
    pub lead_in_s: f64,
    pub on_overlap: FallbackAction,
    pub on_unknown: FallbackAction,
    /// Turns below this confidence are treated as unknown.
    pub min_confidence: f32,
    /// Break up very long close-ups with a wide shot (None = never).
    pub max_closeup_s: Option<f64>,
    pub wide_insert_s: f64,
}

impl Default for MulticamRules {
    fn default() -> Self {
        Self {
            min_shot_s: 2.0,
            switch_cooldown_s: 1.5,
            min_turn_s: 0.8,
            lead_in_s: 0.2,
            on_overlap: FallbackAction::Wide,
            on_unknown: FallbackAction::Hold,
            min_confidence: 0.35,
            max_closeup_s: Some(25.0),
            wide_insert_s: 3.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShotReason {
    Speaker,
    Overlap,
    Unknown,
    Start,
    Variety,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Shot {
    pub start_s: f64,
    pub end_s: f64,
    pub camera_id: String,
    pub reason: ShotReason,
    pub speaker: Option<String>,
}

impl Shot {
    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }
}

/// A user-forced camera for a time range; always wins over automatic decisions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManualOverride {
    pub start_s: f64,
    pub end_s: f64,
    pub camera_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MulticamPlan {
    pub shots: Vec<Shot>,
    pub switches: usize,
    pub average_shot_s: f64,
    /// (camera_id, seconds on screen)
    pub screen_time: Vec<(String, f64)>,
    pub warnings: Vec<String>,
}

struct Request {
    t: f64,
    camera: String,
    reason: ShotReason,
    speaker: Option<String>,
}

pub fn decide(
    turns: &[SpeakerTurn],
    cameras: &[Camera],
    rules: &MulticamRules,
    overrides: &[ManualOverride],
    duration_s: f64,
) -> Result<MulticamPlan> {
    if cameras.is_empty() {
        return Err(CoreError::Invalid("at least one camera is required".into()));
    }
    let mut warnings = Vec::new();
    let wide = cameras.iter().find(|c| c.role == CameraRole::Wide).map(|c| c.id.clone());
    if wide.is_none() {
        warnings.push("No wide camera configured: overlap/unknown fall back to holding the current shot.".into());
    }
    let closeup_for = |speaker: &str| -> Option<String> {
        cameras
            .iter()
            .find(|c| matches!(&c.role, CameraRole::Closeup { speakers } if speakers.iter().any(|s| s == speaker)))
            .map(|c| c.id.clone())
    };
    for t in turns {
        if t.speaker != UNKNOWN && closeup_for(&t.speaker).is_none() && !warnings.iter().any(|w: &String| w.contains(t.speaker.as_str())) {
            warnings.push(format!("Speaker '{}' has no close-up camera; using the wide shot.", t.speaker));
        }
    }
    let fallback = |action: FallbackAction| -> Option<String> {
        match action {
            FallbackAction::Wide => wide.clone(),
            FallbackAction::Hold => None,
        }
    };

    // 1. Turns → camera requests.
    let mut reqs: Vec<Request> = Vec::new();
    for t in turns {
        if t.duration_s() < rules.min_turn_s && !t.manual {
            continue;
        }
        let unknown = t.speaker == UNKNOWN || t.confidence < rules.min_confidence;
        let (cam, reason) = if !t.overlap_with.is_empty() {
            (fallback(rules.on_overlap), ShotReason::Overlap)
        } else if unknown {
            (fallback(rules.on_unknown), ShotReason::Unknown)
        } else {
            (closeup_for(&t.speaker).or_else(|| wide.clone()), ShotReason::Speaker)
        };
        if let Some(camera) = cam {
            reqs.push(Request {
                t: (t.start_s - rules.lead_in_s).max(0.0),
                camera,
                reason,
                speaker: (!unknown).then(|| t.speaker.clone()),
            });
        }
    }

    // 2. Walk requests applying min shot length and cooldown.
    let first_cam = reqs.first().map(|r| r.camera.clone()).or_else(|| wide.clone()).unwrap_or_else(|| cameras[0].id.clone());
    let mut shots = vec![Shot { start_s: 0.0, end_s: duration_s, camera_id: first_cam, reason: ShotReason::Start, speaker: None }];
    let mut previous_cam: Option<(String, f64)> = None; // (camera left, time left)
    for (i, r) in reqs.iter().enumerate() {
        let cur = shots.last().unwrap();
        if r.camera == cur.camera_id {
            continue;
        }
        let mut cut = r.t.max(cur.start_s + rules.min_shot_s);
        if let Some((prev, left_at)) = &previous_cam {
            if *prev == r.camera {
                cut = cut.max(left_at + rules.switch_cooldown_s);
            }
        }
        // If the situation changes again before we may cut, skip this request.
        if let Some(next) = reqs.get(i + 1) {
            if next.t <= cut {
                continue;
            }
        }
        if cut >= duration_s - rules.min_shot_s.min(0.5) {
            continue;
        }
        let cur = shots.last_mut().unwrap();
        cur.end_s = cut;
        previous_cam = Some((cur.camera_id.clone(), cut));
        if shots.len() == 1 && shots[0].reason == ShotReason::Start && cut <= 1e-9 {
            shots.clear();
        }
        shots.push(Shot { start_s: cut, end_s: duration_s, camera_id: r.camera.clone(), reason: r.reason, speaker: r.speaker.clone() });
    }
    shots.retain(|s| s.duration_s() > 1e-6);

    // 3. Variety: break long close-ups with the wide shot.
    if let (Some(max), Some(w)) = (rules.max_closeup_s, wide.clone()) {
        let mut out = Vec::with_capacity(shots.len());
        for s in shots {
            let is_closeup = s.camera_id != w;
            if !is_closeup || s.duration_s() <= max + rules.wide_insert_s + rules.min_shot_s {
                out.push(s);
                continue;
            }
            let mut t = s.start_s;
            while s.end_s - t > max + rules.wide_insert_s + rules.min_shot_s {
                out.push(Shot { start_s: t, end_s: t + max, ..s.clone() });
                out.push(Shot { start_s: t + max, end_s: t + max + rules.wide_insert_s, camera_id: w.clone(), reason: ShotReason::Variety, speaker: s.speaker.clone() });
                t += max + rules.wide_insert_s;
            }
            out.push(Shot { start_s: t, ..s });
        }
        shots = out;
    }

    // 4. Manual overrides win.
    for o in overrides {
        if !cameras.iter().any(|c| c.id == o.camera_id) {
            warnings.push(format!("Override uses unknown camera '{}'", o.camera_id));
            continue;
        }
        shots = apply_override(shots, o);
    }
    let shots = merge_adjacent(shots);

    let switches = shots.len().saturating_sub(1);
    let average_shot_s = if shots.is_empty() { 0.0 } else { duration_s / shots.len() as f64 };
    let mut screen_time: Vec<(String, f64)> = cameras.iter().map(|c| (c.id.clone(), 0.0)).collect();
    for s in &shots {
        if let Some(e) = screen_time.iter_mut().find(|(id, _)| *id == s.camera_id) {
            e.1 += s.duration_s();
        }
    }
    Ok(MulticamPlan { shots, switches, average_shot_s, screen_time, warnings })
}

fn apply_override(shots: Vec<Shot>, o: &ManualOverride) -> Vec<Shot> {
    let mut out = Vec::with_capacity(shots.len() + 2);
    for s in shots {
        if s.end_s <= o.start_s || s.start_s >= o.end_s {
            out.push(s);
            continue;
        }
        if s.start_s < o.start_s {
            out.push(Shot { end_s: o.start_s, ..s.clone() });
        }
        if s.end_s > o.end_s {
            out.push(Shot { start_s: o.end_s, ..s.clone() });
        }
    }
    out.push(Shot { start_s: o.start_s, end_s: o.end_s, camera_id: o.camera_id.clone(), reason: ShotReason::Manual, speaker: None });
    out.sort_by(|a, b| a.start_s.partial_cmp(&b.start_s).unwrap());
    out
}

fn merge_adjacent(shots: Vec<Shot>) -> Vec<Shot> {
    let mut out: Vec<Shot> = Vec::with_capacity(shots.len());
    for s in shots {
        match out.last_mut() {
            Some(l) if l.camera_id == s.camera_id && (s.start_s - l.end_s).abs() < 1e-6 && l.reason != ShotReason::Manual && s.reason != ShotReason::Manual => {
                l.end_s = s.end_s;
            }
            _ => out.push(s),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cams() -> Vec<Camera> {
        let c = |id: &str, role: CameraRole| Camera { id: id.into(), name: id.into(), media_path: format!("{id}.mp4").into(), role, sync_offset_s: 0.0 };
        vec![
            c("wide", CameraRole::Wide),
            c("camA", CameraRole::Closeup { speakers: vec!["anna".into()] }),
            c("camB", CameraRole::Closeup { speakers: vec!["boris".into()] }),
        ]
    }

    fn turn(a: f64, b: f64, who: &str) -> SpeakerTurn {
        SpeakerTurn { start_s: a, end_s: b, speaker: who.into(), confidence: 0.9, overlap_with: vec![], manual: false }
    }

    fn check_invariants(p: &MulticamPlan, dur: f64, rules: &MulticamRules) {
        assert_eq!(p.shots.first().unwrap().start_s, 0.0);
        assert!((p.shots.last().unwrap().end_s - dur).abs() < 1e-9);
        for w in p.shots.windows(2) {
            assert!((w[0].end_s - w[1].start_s).abs() < 1e-9, "contiguous");
            assert_ne!(w[0].camera_id, w[1].camera_id);
        }
        for s in &p.shots[..p.shots.len() - 1] {
            if s.reason != ShotReason::Manual {
                assert!(s.duration_s() >= rules.min_shot_s - 1e-9, "min shot violated: {s:?}");
            }
        }
    }

    #[test]
    fn follows_speakers_with_lead_in() {
        let turns = vec![turn(0.0, 10.0, "anna"), turn(10.0, 20.0, "boris"), turn(20.0, 30.0, "anna")];
        let r = MulticamRules::default();
        let p = decide(&turns, &cams(), &r, &[], 30.0).unwrap();
        check_invariants(&p, 30.0, &r);
        let ids: Vec<&str> = p.shots.iter().map(|s| s.camera_id.as_str()).collect();
        assert_eq!(ids, vec!["camA", "camB", "camA"]);
        assert!((p.shots[1].start_s - 9.8).abs() < 1e-9);
    }

    #[test]
    fn short_interjections_do_not_cut_and_min_shot_holds() {
        let turns = vec![turn(0.0, 10.0, "anna"), turn(10.0, 10.4, "boris"), turn(10.4, 11.0, "anna"), turn(11.0, 12.0, "boris"), turn(12.0, 20.0, "anna")];
        let r = MulticamRules::default();
        let p = decide(&turns, &cams(), &r, &[], 20.0).unwrap();
        check_invariants(&p, 20.0, &r);
    }

    #[test]
    fn overlap_goes_wide_and_unknown_holds() {
        let mut ov = turn(10.0, 14.0, "anna");
        ov.overlap_with = vec!["boris".into()];
        let mut unk = turn(14.0, 18.0, "boris");
        unk.confidence = 0.1;
        let turns = vec![turn(0.0, 10.0, "anna"), ov, unk, turn(18.0, 30.0, "boris")];
        let p = decide(&turns, &cams(), &MulticamRules::default(), &[], 30.0).unwrap();
        let ids: Vec<&str> = p.shots.iter().map(|s| s.camera_id.as_str()).collect();
        assert_eq!(ids, vec!["camA", "wide", "camB"]);
        assert_eq!(p.shots[1].reason, ShotReason::Overlap);
    }

    #[test]
    fn long_closeups_get_wide_inserts_and_overrides_win() {
        let turns = vec![turn(0.0, 90.0, "anna")];
        let r = MulticamRules::default();
        let p = decide(&turns, &cams(), &r, &[], 90.0).unwrap();
        assert!(p.shots.iter().any(|s| s.reason == ShotReason::Variety));
        check_invariants(&p, 90.0, &r);
        let o = ManualOverride { start_s: 5.0, end_s: 8.0, camera_id: "camB".into() };
        let p = decide(&turns, &cams(), &r, &[o], 90.0).unwrap();
        let s = p.shots.iter().find(|s| s.reason == ShotReason::Manual).unwrap();
        assert_eq!((s.start_s, s.end_s, s.camera_id.as_str()), (5.0, 8.0, "camB"));
    }

    #[test]
    fn handles_an_hour_quickly() {
        let mut turns = Vec::new();
        let mut t = 0.0;
        let mut i = 0;
        while t < 3600.0 {
            let len = 1.0 + (i % 7) as f64 * 1.7;
            turns.push(turn(t, t + len, if i % 2 == 0 { "anna" } else { "boris" }));
            t += len;
            i += 1;
        }
        let start = std::time::Instant::now();
        let r = MulticamRules::default();
        let p = decide(&turns, &cams(), &r, &[], t).unwrap();
        assert!(start.elapsed().as_millis() < 500);
        check_invariants(&p, t, &r);
    }
}
