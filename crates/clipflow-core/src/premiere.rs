//! Premiere Pro side of the live link.
//!
//! Premiere's scripting cannot render audio or cut clips reliably, so
//! ClipFlow does that work itself and hands Premiere finished files:
//!
//! * timeline audio — mixed by FFmpeg from the clips the extension reports
//!   (same timing as the sequence, sources untouched);
//! * cut and multicam edits — FCP7 XML sequences that the extension imports
//!   and opens (original media, frame-accurate);
//! * captions — an SRT file the extension adds as a caption track.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::editor_import::{ImportedClip, ImportedTimeline, TrackKind};
use crate::export::{esc, fcp7_url, SourceMedia};
use crate::media::Ffmpeg;
use crate::multicam::Shot;
use crate::timecode::FrameRate;
use crate::{CoreError, Result};

// ---------------------------------------------------------------- audio mix

/// FFmpeg filter graph that lays every audio clip at its timeline position
/// and mixes them to mono 16 kHz. Returns (inputs, graph).
pub fn mix_graph(t: &ImportedTimeline) -> Result<(Vec<PathBuf>, String)> {
    let mut clips: Vec<&ImportedClip> = t.clips.iter().filter(|c| c.kind == TrackKind::Audio).collect();
    if clips.is_empty() {
        // Video-only sequence: use the cameras' own sound.
        clips = t.clips.iter().filter(|c| c.kind == TrackKind::Video).collect();
    }
    clips.retain(|c| c.duration_s() > 0.0);
    if clips.is_empty() {
        return Err(CoreError::Invalid("the sequence has no clips with audio".into()));
    }
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut uses: Vec<usize> = Vec::new();
    let index: Vec<usize> = clips
        .iter()
        .map(|c| match inputs.iter().position(|p| *p == c.path) {
            Some(i) => {
                uses[i] += 1;
                i
            }
            None => {
                inputs.push(c.path.clone());
                uses.push(1);
                inputs.len() - 1
            }
        })
        .collect();

    let mut g = String::new();
    // One decoder per file, split when the file is used by several clips.
    let mut next: Vec<usize> = vec![0; inputs.len()];
    for (i, n) in uses.iter().enumerate() {
        if *n > 1 {
            let _ = write!(g, "[{i}:a:0]asplit={n}");
            for k in 0..*n {
                let _ = write!(g, "[s{i}_{k}]");
            }
            g.push(';');
        }
    }
    for (ci, (c, &i)) in clips.iter().zip(&index).enumerate() {
        let src = if uses[i] > 1 {
            let k = next[i];
            next[i] += 1;
            format!("[s{i}_{k}]")
        } else {
            format!("[{i}:a:0]")
        };
        let delay_ms = (c.record_start_s.max(0.0) * 1000.0).round() as i64;
        let _ = write!(
            g,
            "{src}atrim=start={:.6}:duration={:.6},asetpts=PTS-STARTPTS,aformat=sample_rates=16000:channel_layouts=mono,adelay={delay_ms}:all=1[c{ci}];",
            c.source_in_s.max(0.0),
            c.duration_s()
        );
    }
    for ci in 0..clips.len() {
        let _ = write!(g, "[c{ci}]");
    }
    let _ = write!(g, "amix=inputs={}:duration=longest:dropout_transition=0[mix]", clips.len());
    Ok((inputs, g))
}

/// Mix the sequence's audio into a WAV file (mono 16 kHz, timeline time).
pub fn mix_audio(ff: &Ffmpeg, t: &ImportedTimeline, out: &Path, cancel: &AtomicBool) -> Result<()> {
    let (inputs, mut graph) = mix_graph(t)?;
    // Pad trailing silence so the file is exactly as long as the sequence.
    if t.duration_s > 0.0 {
        graph = graph.replace("[mix]", "[m];[m]apad[mix]");
    }
    let mut cmd = ff.command(&ff.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for p in &inputs {
        cmd.arg("-i").arg(p);
    }
    cmd.args(["-filter_complex", &graph, "-map", "[mix]", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"]);
    if t.duration_s > 0.0 {
        cmd.args(["-t", &format!("{:.3}", t.duration_s)]);
    }
    cmd.arg(out).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            return Err(CoreError::Media(format!("mixing the sequence audio failed: {}", err.trim())));
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(out);
            return Err(CoreError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ---------------------------------------------------------------- sequences

/// A clip in a generated sequence, in whole sequence frames.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// 1-based track within its kind.
    pub track: usize,
    pub path: PathBuf,
    pub rec_in: i64,
    pub rec_out: i64,
    pub src_in: i64,
    /// Audio channel of the file this clip plays (1-based).
    pub source_track: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Sequence {
    pub video: Vec<Placed>,
    pub audio: Vec<Placed>,
}

impl Sequence {
    pub fn pieces(&self) -> usize {
        self.video.len().max(self.audio.len())
    }
}

/// Channel of the file each audio clip plays: a file on several audio tracks
/// is read as one channel per track (dual-mono recorders, Zoom H6, …).
fn source_tracks(t: &ImportedTimeline) -> BTreeMap<(PathBuf, usize), usize> {
    let mut by_file: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for c in t.clips.iter().filter(|c| c.kind == TrackKind::Audio) {
        let v = by_file.entry(c.path.clone()).or_default();
        if !v.contains(&c.track) {
            v.push(c.track);
        }
    }
    let mut out = BTreeMap::new();
    for (path, mut tracks) in by_file {
        tracks.sort();
        for (k, tr) in tracks.iter().enumerate() {
            out.insert((path.clone(), *tr), k + 1);
        }
    }
    out
}

fn place(c: &ImportedClip, rate: FrameRate, from_s: f64, to_s: f64, rec_in: i64, st: &BTreeMap<(PathBuf, usize), usize>) -> Option<Placed> {
    let a = rate.frames(from_s.max(c.record_start_s));
    let b = rate.frames(to_s.min(c.record_end_s));
    (b > a).then(|| Placed {
        track: c.track,
        path: c.path.clone(),
        rec_in,
        rec_out: rec_in + (b - a),
        src_in: rate.frames(c.source_in_s) + a - rate.frames(c.record_start_s),
        source_track: st.get(&(c.path.clone(), c.track)).copied().unwrap_or(1),
    })
}

/// The sequence with only the kept ranges, laid back to back on every track.
pub fn cut_sequence(t: &ImportedTimeline, kept: &[(f64, f64)]) -> Result<Sequence> {
    let rate = t.rate;
    let st = source_tracks(t);
    let mut seq = Sequence::default();
    let mut cursor = 0i64;
    for &(a, b) in kept {
        let (fa, fb) = (rate.frames(a), rate.frames(b));
        if fb <= fa {
            continue;
        }
        for c in &t.clips {
            let start = rate.frames(a.max(c.record_start_s));
            if let Some(p) = place(c, rate, a, b, cursor + start - fa, &st) {
                match c.kind {
                    TrackKind::Video => seq.video.push(p),
                    TrackKind::Audio => seq.audio.push(p),
                }
            }
        }
        cursor += fb - fa;
    }
    if seq.video.is_empty() && seq.audio.is_empty() {
        return Err(CoreError::Export("nothing left to export".into()));
    }
    Ok(seq)
}

/// Camera switches on V1 (from the shots' video tracks `v<n>`), all audio
/// tracks unchanged.
pub fn multicam_sequence(t: &ImportedTimeline, shots: &[Shot]) -> Result<Sequence> {
    let rate = t.rate;
    let st = source_tracks(t);
    let mut seq = Sequence::default();
    for sh in shots {
        let track: usize = sh
            .camera_id
            .strip_prefix('v')
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| CoreError::Invalid("load the cameras from the Premiere sequence first".into()))?;
        let mut covered = false;
        for c in t.clips.iter().filter(|c| c.kind == TrackKind::Video && c.track == track) {
            let rec = rate.frames(sh.start_s.max(c.record_start_s));
            if let Some(mut p) = place(c, rate, sh.start_s, sh.end_s, rec, &st) {
                p.track = 1;
                seq.video.push(p);
                covered = true;
            }
        }
        if !covered {
            return Err(CoreError::Export(format!("V{track} has no clip at {:.1} s", sh.start_s)));
        }
    }
    for c in t.clips.iter().filter(|c| c.kind == TrackKind::Audio) {
        if let Some(p) = place(c, rate, c.record_start_s, c.record_end_s, rate.frames(c.record_start_s), &st) {
            seq.audio.push(p);
        }
    }
    Ok(seq)
}

fn rate_xml(r: FrameRate) -> String {
    format!("<rate><timebase>{}</timebase><ntsc>{}</ntsc></rate>", r.timebase(), if r.is_ntsc() { "TRUE" } else { "FALSE" })
}

/// FCP7 XML (xmeml v4) for a multi-track sequence; Premiere imports it as a
/// new sequence that references the original media.
pub fn to_xml(name: &str, rate: FrameRate, width: u32, height: u32, seq: &Sequence, media: &dyn Fn(&Path) -> SourceMedia) -> String {
    let r = rate_xml(rate);
    let duration = seq.video.iter().chain(&seq.audio).map(|p| p.rec_out).max().unwrap_or(0);
    let mut files: Vec<PathBuf> = Vec::new();
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"4\">\n");
    let _ = writeln!(x, "<sequence id=\"sequence-1\">\n<name>{}</name>\n<duration>{duration}</duration>\n{r}", esc(name));
    let _ = writeln!(
        x,
        "<media>\n<video>\n<format><samplecharacteristics>{r}<width>{width}</width><height>{height}</height><pixelaspectratio>square</pixelaspectratio></samplecharacteristics></format>"
    );
    let mut n = 0usize;
    let mut track_xml = |x: &mut String, items: Vec<&Placed>, audio: bool| {
        x.push_str("<track>\n");
        for p in items {
            n += 1;
            let m = media(&p.path);
            let _ = write!(
                x,
                "<clipitem id=\"clipitem-{n}\"><name>{}</name><enabled>TRUE</enabled><duration>{}</duration>{r}<start>{}</start><end>{}</end><in>{}</in><out>{}</out>",
                esc(&m.name),
                rate.frames(m.duration_s),
                p.rec_in,
                p.rec_out,
                p.src_in,
                p.src_in + (p.rec_out - p.rec_in)
            );
            match files.iter().position(|f| *f == p.path) {
                Some(i) => {
                    let _ = write!(x, "<file id=\"file-{}\"/>", i + 1);
                }
                None => {
                    files.push(p.path.clone());
                    let _ = write!(
                        x,
                        "<file id=\"file-{}\"><name>{}</name><pathurl>{}</pathurl>{}<duration>{}</duration><media>",
                        files.len(),
                        esc(&m.name),
                        esc(&fcp7_url(&m.path)),
                        rate_xml(m.rate),
                        m.rate.frames(m.duration_s)
                    );
                    if m.has_video {
                        let _ = write!(x, "<video><samplecharacteristics>{}<width>{}</width><height>{}</height></samplecharacteristics></video>", rate_xml(m.rate), m.width, m.height);
                    }
                    if m.has_audio {
                        let _ = write!(x, "<audio><channelcount>{}</channelcount></audio>", m.audio_channels.max(1));
                    }
                    x.push_str("</media></file>");
                }
            }
            if audio {
                let _ = write!(x, "<sourcetrack><mediatype>audio</mediatype><trackindex>{}</trackindex></sourcetrack>", p.source_track);
            }
            x.push_str("</clipitem>\n");
        }
        x.push_str("</track>\n");
    };
    let tracks = |items: &[Placed]| items.iter().map(|p| p.track).max().unwrap_or(0);
    for tr in 1..=tracks(&seq.video).max(1) {
        track_xml(&mut x, seq.video.iter().filter(|p| p.track == tr).collect(), false);
    }
    x.push_str("</video>\n<audio>\n");
    for tr in 1..=tracks(&seq.audio) {
        track_xml(&mut x, seq.audio.iter().filter(|p| p.track == tr).collect(), true);
    }
    x.push_str("</audio>\n</media>\n</sequence>\n</xmeml>\n");
    x
}

/// Media details for the XML, from FFprobe; a plain guess when a file
/// cannot be read (Premiere relinks by path anyway).
pub fn probe_media(ff: Option<&Ffmpeg>, t: &ImportedTimeline) -> impl Fn(&Path) -> SourceMedia {
    let mut known: BTreeMap<PathBuf, SourceMedia> = BTreeMap::new();
    for c in &t.clips {
        if known.contains_key(&c.path) {
            continue;
        }
        let probed = ff.and_then(|f| f.probe(&c.path).ok()).map(|i| SourceMedia::from_info(&i));
        let needed = t
            .clips
            .iter()
            .filter(|o| o.path == c.path)
            .map(|o| o.source_in_s + o.duration_s())
            .fold(0.0, f64::max);
        let m = probed.unwrap_or_else(|| SourceMedia {
            name: crate::util::file_name(&c.path),
            path: c.path.clone(),
            duration_s: needed,
            has_video: t.clips.iter().any(|o| o.path == c.path && o.kind == TrackKind::Video),
            has_audio: true,
            audio_channels: 2,
            width: 1920,
            height: 1080,
            rate: t.rate,
        });
        known.insert(c.path.clone(), m);
    }
    let rate = t.rate;
    move |p: &Path| {
        known.get(p).cloned().unwrap_or_else(|| SourceMedia {
            name: crate::util::file_name(p),
            path: p.to_path_buf(),
            duration_s: 0.0,
            has_video: false,
            has_audio: true,
            audio_channels: 2,
            width: 1920,
            height: 1080,
            rate,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multicam::ShotReason;

    fn clip(kind: TrackKind, track: usize, path: &str, rs: f64, re: f64, src: f64) -> ImportedClip {
        ImportedClip { kind, track, name: path.into(), path: path.into(), record_start_s: rs, record_end_s: re, source_in_s: src, channel: None }
    }

    fn timeline() -> ImportedTimeline {
        ImportedTimeline {
            name: "E1".into(),
            format: "Live timeline".into(),
            rate: FrameRate::new(25, 1),
            duration_s: 60.0,
            clips: vec![
                clip(TrackKind::Video, 1, "/m/wide.mp4", 0.0, 60.0, 2.0),
                clip(TrackKind::Video, 2, "/m/anna.mp4", 0.0, 60.0, 5.0),
                clip(TrackKind::Audio, 1, "/m/zoom.wav", 0.0, 60.0, 0.0),
                clip(TrackKind::Audio, 2, "/m/zoom.wav", 0.0, 60.0, 0.0),
            ],
            warnings: vec![],
        }
    }

    #[test]
    fn cuts_every_track_and_closes_gaps() {
        let s = cut_sequence(&timeline(), &[(0.0, 10.0), (20.0, 30.0)]).unwrap();
        assert_eq!(s.video.len(), 4);
        assert_eq!(s.audio.len(), 4);
        let second_wide = &s.video[2];
        assert_eq!((second_wide.rec_in, second_wide.rec_out), (250, 500));
        assert_eq!(second_wide.src_in, (22.0 * 25.0) as i64);
        // The recorder's channels land on A1/A2 as channel 1 and 2.
        assert_eq!(s.audio.iter().map(|p| p.source_track).collect::<Vec<_>>(), vec![1, 2, 1, 2]);
    }

    #[test]
    fn multicam_switches_on_v1_and_keeps_audio() {
        let shots = vec![
            Shot { start_s: 0.0, end_s: 4.0, camera_id: "v1".into(), reason: ShotReason::Speaker, speaker: None },
            Shot { start_s: 4.0, end_s: 9.0, camera_id: "v2".into(), reason: ShotReason::Speaker, speaker: None },
        ];
        let s = multicam_sequence(&timeline(), &shots).unwrap();
        assert_eq!(s.video.len(), 2);
        assert!(s.video.iter().all(|p| p.track == 1));
        assert_eq!(s.video[1].src_in, 9 * 25);
        assert_eq!(s.audio.len(), 2);
        let xml = to_xml("E1 multicam", FrameRate::new(25, 1), 1920, 1080, &s, &probe_media(None, &timeline()));
        assert!(xml.contains("<start>100</start><end>225</end><in>225</in><out>350</out>"));
        assert_eq!(xml.matches("<pathurl>").count(), 3, "each file written once, then referenced");
        assert!(roxmltree::Document::parse_with_options(&xml, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).is_ok());
    }

    #[test]
    fn mix_graph_splits_shared_files() {
        let (inputs, g) = mix_graph(&timeline()).unwrap();
        assert_eq!(inputs.len(), 1);
        assert!(g.starts_with("[0:a:0]asplit=2[s0_0][s0_1];"));
        assert!(g.ends_with("amix=inputs=2:duration=longest:dropout_transition=0[mix]"));
    }
}
