//! Edit-decision export to editors.
//!
//! * **Premiere Pro** — Final Cut Pro 7 XML (`xmeml` v4), imported via
//!   *File → Import*.
//! * **DaVinci Resolve** — FCPXML 1.9, imported via *File → Import → Timeline*.
//!
//! Exports always reference the **original media**, never proxies, and are
//! frame-accurate: every time is converted to whole sequence frames once and
//! all clip positions are derived from those integers, so there are no gaps or
//! one-frame overlaps from float rounding.

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::multicam::{Camera, Shot};
use crate::timecode::FrameRate;
use crate::transcription::Segment;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceMedia {
    pub name: String,
    pub path: PathBuf,
    pub duration_s: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub audio_channels: u32,
    pub width: u32,
    pub height: u32,
    pub rate: FrameRate,
}

impl SourceMedia {
    pub fn from_info(info: &crate::media::MediaInfo) -> Self {
        let v = info.video.as_ref();
        Self {
            name: info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path: info.path.clone(),
            duration_s: info.duration_s,
            has_video: v.is_some(),
            has_audio: !info.audio.is_empty(),
            audio_channels: info.audio.first().map(|a| a.channels).unwrap_or(0).min(2),
            width: v.map(|v| v.width).unwrap_or(1920),
            height: v.map(|v| v.height).unwrap_or(1080),
            rate: v.map(|v| FrameRate::new(v.fps_num, v.fps_den).normalized()).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Enable {
    Both,
    Video,
    Audio,
}

/// A clip on the timeline, in whole sequence frames.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClipRef {
    pub source: usize,
    pub src_in: i64,
    pub src_out: i64,
    pub rec_in: i64,
    pub enable: Enable,
}

impl ClipRef {
    pub fn len(&self) -> i64 {
        self.src_out - self.src_in
    }
    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }
    pub fn rec_out(&self) -> i64 {
        self.rec_in + self.len()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timeline {
    pub name: String,
    pub rate: FrameRate,
    pub width: u32,
    pub height: u32,
    pub sources: Vec<SourceMedia>,
    /// V1 (clips with video; `Both` clips also carry linked audio).
    pub video: Vec<ClipRef>,
    /// Separate audio (e.g. the master recorder under multicam video).
    pub audio: Vec<ClipRef>,
}

impl Timeline {
    pub fn duration_frames(&self) -> i64 {
        self.video.iter().chain(&self.audio).map(ClipRef::rec_out).max().unwrap_or(0)
    }

    /// Silence-cut timeline: one source, kept ranges laid back to back.
    pub fn from_kept_ranges(name: &str, source: SourceMedia, kept: &[(f64, f64)]) -> Result<Self> {
        let rate = source.rate;
        let max = rate.frames(source.duration_s);
        let mut rec = 0;
        let mut clips = Vec::new();
        for &(a, b) in kept {
            let (i, o) = (rate.frames(a).clamp(0, max), rate.frames(b).clamp(0, max));
            if o <= i {
                continue;
            }
            let enable = if source.has_video { Enable::Both } else { Enable::Audio };
            clips.push(ClipRef { source: 0, src_in: i, src_out: o, rec_in: rec, enable });
            rec += o - i;
        }
        if clips.is_empty() {
            return Err(CoreError::Export("nothing left to export".into()));
        }
        let (video, audio) = if source.has_video { (clips, Vec::new()) } else { (Vec::new(), clips) };
        Ok(Self { name: name.into(), rate, width: source.width, height: source.height, sources: vec![source], video, audio })
    }

    /// Multicam timeline: camera shots on V1, master audio (if any) on A1.
    /// `master_audio` = (media, offset) where media_time = timeline_time + offset.
    pub fn from_multicam(
        name: &str,
        cameras: &[(Camera, SourceMedia)],
        shots: &[Shot],
        master_audio: Option<(SourceMedia, f64)>,
    ) -> Result<Self> {
        let first = cameras.first().ok_or_else(|| CoreError::Export("no cameras".into()))?;
        let rate = first.1.rate;
        let mut sources: Vec<SourceMedia> = cameras.iter().map(|(_, s)| s.clone()).collect();
        let video_enable = if master_audio.is_some() { Enable::Video } else { Enable::Both };
        let mut video = Vec::new();
        for s in shots {
            let idx = cameras
                .iter()
                .position(|(c, _)| c.id == s.camera_id)
                .ok_or_else(|| CoreError::Export(format!("shot uses unknown camera {}", s.camera_id)))?;
            let (cam, media) = &cameras[idx];
            let rec_in = rate.frames(s.start_s);
            let rec_out = rate.frames(s.end_s);
            let src_in = rate.frames(s.start_s + cam.sync_offset_s);
            let len = rec_out - rec_in;
            if len <= 0 {
                continue;
            }
            if src_in < 0 || src_in + len > rate.frames(media.duration_s) + 1 {
                return Err(CoreError::Export(format!(
                    "camera '{}' does not cover {:.2}–{:.2} s (check its sync offset)",
                    cam.name, s.start_s, s.end_s
                )));
            }
            video.push(ClipRef { source: idx, src_in, src_out: src_in + len, rec_in, enable: video_enable });
        }
        let mut audio = Vec::new();
        if let Some((m, offset)) = master_audio {
            let total = video.iter().map(ClipRef::rec_out).max().unwrap_or(0);
            let src_in = rate.frames(offset);
            let avail = rate.frames(m.duration_s) - src_in;
            let len = total.min(avail);
            if src_in < 0 || len <= 0 {
                return Err(CoreError::Export("master audio does not cover the timeline".into()));
            }
            sources.push(m);
            audio.push(ClipRef { source: sources.len() - 1, src_in, src_out: src_in + len, rec_in: 0, enable: Enable::Audio });
        }
        Ok(Self { name: name.into(), rate, width: first.1.width, height: first.1.height, sources, video, audio })
    }
}

// ---------------------------------------------------------------- helpers

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

/// Percent-encode a filesystem path into a URL path ("/C:/My%20Clips/a.mp4").
fn url_path(path: &Path, encode_colon: bool) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = if raw.starts_with('/') { raw } else { format!("/{raw}") };
    let mut o = String::new();
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => o.push(b as char),
            b':' if !encode_colon => o.push(':'),
            _ => {
                let _ = write!(o, "%{b:02X}");
            }
        }
    }
    o
}

/// Premiere expects `file://localhost/C%3a/...` style URLs.
pub fn fcp7_url(path: &Path) -> String {
    format!("file://localhost{}", url_path(path, true).replace("%3A", "%3a"))
}

pub fn fcpxml_url(path: &Path) -> String {
    format!("file://{}", url_path(path, false))
}

fn rate_xml(r: FrameRate) -> String {
    format!("<rate><timebase>{}</timebase><ntsc>{}</ntsc></rate>", r.timebase(), if r.is_ntsc() { "TRUE" } else { "FALSE" })
}

// ---------------------------------------------------------------- FCP7 XML

pub fn to_fcp7_xml(t: &Timeline) -> String {
    let rate = rate_xml(t.rate);
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"4\">\n");
    let _ = writeln!(x, "<sequence id=\"sequence-1\">\n<name>{}</name>\n<duration>{}</duration>\n{rate}", esc(&t.name), t.duration_frames());
    x.push_str("<media>\n<video>\n<format><samplecharacteristics>");
    let _ = write!(x, "{rate}<width>{}</width><height>{}</height><pixelaspectratio>square</pixelaspectratio>", t.width, t.height);
    x.push_str("</samplecharacteristics></format>\n");

    let mut file_written = vec![false; t.sources.len()];
    let mut file_xml = |x: &mut String, idx: usize| {
        let s = &t.sources[idx];
        if file_written[idx] {
            let _ = write!(x, "<file id=\"file-{}\"/>", idx + 1);
            return;
        }
        file_written[idx] = true;
        let _ = write!(
            x,
            "<file id=\"file-{}\"><name>{}</name><pathurl>{}</pathurl>{}<duration>{}</duration><media>",
            idx + 1,
            esc(&s.name),
            esc(&fcp7_url(&s.path)),
            rate_xml(s.rate),
            s.rate.frames(s.duration_s)
        );
        if s.has_video {
            let _ = write!(x, "<video><samplecharacteristics>{}<width>{}</width><height>{}</height></samplecharacteristics></video>", rate_xml(s.rate), s.width, s.height);
        }
        if s.has_audio {
            let _ = write!(x, "<audio><channelcount>{}</channelcount></audio>", s.audio_channels.max(1));
        }
        x.push_str("</media></file>");
    };

    // Ids: video clipitems "v-N", audio "a{track}-N".
    let channels = |c: &ClipRef| t.sources[c.source].audio_channels.clamp(1, 2) as usize;
    let linked: Vec<&ClipRef> = t.video.iter().filter(|c| c.enable == Enable::Both).collect();
    let audio_tracks = t
        .video
        .iter()
        .filter(|c| c.enable == Enable::Both)
        .chain(&t.audio)
        .map(|c| channels(c))
        .max()
        .unwrap_or(0);

    // ---- video track
    x.push_str("<track>\n");
    for (i, c) in t.video.iter().enumerate() {
        let s = &t.sources[c.source];
        let _ = write!(
            x,
            "<clipitem id=\"v-{n}\"><name>{}</name><enabled>TRUE</enabled><duration>{}</duration>{}<start>{}</start><end>{}</end><in>{}</in><out>{}</out>",
            esc(&s.name),
            s.rate.frames(s.duration_s),
            rate,
            c.rec_in,
            c.rec_out(),
            c.src_in,
            c.src_out,
            n = i + 1
        );
        file_xml(&mut x, c.source);
        if c.enable == Enable::Both {
            let li = linked.iter().position(|l| std::ptr::eq(*l, c)).unwrap() + 1;
            let _ = write!(x, "<link><linkclipref>v-{}</linkclipref><mediatype>video</mediatype><trackindex>1</trackindex><clipindex>{}</clipindex></link>", i + 1, i + 1);
            for ch in 0..channels(c) {
                let _ = write!(x, "<link><linkclipref>a{}-{li}</linkclipref><mediatype>audio</mediatype><trackindex>{}</trackindex><clipindex>{li}</clipindex><groupindex>1</groupindex></link>", ch + 1, ch + 1);
            }
        }
        x.push_str("</clipitem>\n");
    }
    x.push_str("</track>\n</video>\n<audio>\n");

    // ---- audio tracks (one per channel; linked audio first, then separate audio)
    for tr in 0..audio_tracks {
        x.push_str("<track>\n");
        let mut n = 0;
        for c in linked.iter().copied().chain(t.audio.iter()) {
            if tr >= channels(c) {
                continue;
            }
            n += 1;
            let s = &t.sources[c.source];
            let id = if c.enable == Enable::Both { format!("a{}-{n}", tr + 1) } else { format!("ax{}-{n}", tr + 1) };
            let _ = write!(
                x,
                "<clipitem id=\"{id}\"><name>{}</name><enabled>TRUE</enabled><duration>{}</duration>{}<start>{}</start><end>{}</end><in>{}</in><out>{}</out>",
                esc(&s.name),
                s.rate.frames(s.duration_s),
                rate,
                c.rec_in,
                c.rec_out(),
                c.src_in,
                c.src_out
            );
            file_xml(&mut x, c.source);
            let _ = write!(x, "<sourcetrack><mediatype>audio</mediatype><trackindex>{}</trackindex></sourcetrack>", tr + 1);
            if c.enable == Enable::Both {
                let vi = t.video.iter().position(|v| std::ptr::eq(v, c)).unwrap() + 1;
                let _ = write!(x, "<link><linkclipref>v-{vi}</linkclipref><mediatype>video</mediatype><trackindex>1</trackindex><clipindex>{vi}</clipindex></link>");
                for ch in 0..channels(c) {
                    let _ = write!(x, "<link><linkclipref>a{}-{n}</linkclipref><mediatype>audio</mediatype><trackindex>{}</trackindex><clipindex>{n}</clipindex><groupindex>1</groupindex></link>", ch + 1, ch + 1);
                }
            }
            x.push_str("</clipitem>\n");
        }
        x.push_str("</track>\n");
    }
    x.push_str("</audio>\n</media>\n</sequence>\n</xmeml>\n");
    x
}

// ---------------------------------------------------------------- FCPXML 1.9

pub fn to_fcpxml(t: &Timeline) -> String {
    let r = t.rate;
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.9\">\n<resources>\n");
    let _ = writeln!(x, "<format id=\"r0\" frameDuration=\"{}\" width=\"{}\" height=\"{}\"/>", r.fcpx_frame_duration(), t.width, t.height);
    // One format per distinct source rate/size.
    let mut formats: Vec<(FrameRate, u32, u32)> = vec![(r, t.width, t.height)];
    for (i, s) in t.sources.iter().enumerate() {
        let fmt = if s.has_video {
            let key = (s.rate, s.width, s.height);
            let idx = match formats.iter().position(|f| *f == key) {
                Some(p) => p,
                None => {
                    formats.push(key);
                    let _ = writeln!(x, "<format id=\"r{}\" frameDuration=\"{}\" width=\"{}\" height=\"{}\"/>", formats.len() - 1, s.rate.fcpx_frame_duration(), s.width, s.height);
                    formats.len() - 1
                }
            };
            format!(" format=\"r{idx}\"")
        } else {
            String::new()
        };
        let _ = writeln!(
            x,
            "<asset id=\"a{}\" name=\"{}\" start=\"0s\" duration=\"{}\" hasVideo=\"{}\" hasAudio=\"{}\"{fmt} audioSources=\"1\" audioChannels=\"{}\" audioRate=\"48000\">\n  <media-rep kind=\"original-media\" src=\"{}\"/>\n</asset>",
            i + 1,
            esc(&s.name),
            r.fcpx_time(r.frames(s.duration_s)),
            s.has_video as u8,
            s.has_audio as u8,
            s.audio_channels.max(1),
            esc(&fcpxml_url(&s.path)),
        );
    }
    x.push_str("</resources>\n<library>\n<event name=\"ClipFlow\">\n");
    let total = t.duration_frames();
    let _ = writeln!(
        x,
        "<project name=\"{}\">\n<sequence format=\"r0\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">\n<spine>",
        esc(&t.name),
        r.fcpx_time(total)
    );
    let clip = |x: &mut String, c: &ClipRef, lane: Option<i32>| {
        let src_enable = match c.enable {
            Enable::Both => "",
            Enable::Video => " srcEnable=\"video\"",
            Enable::Audio => " srcEnable=\"audio\"",
        };
        let lane = lane.map(|l| format!(" lane=\"{l}\"")).unwrap_or_default();
        let _ = writeln!(
            x,
            "<asset-clip ref=\"a{}\"{lane} offset=\"{}\" start=\"{}\" duration=\"{}\" name=\"{}\"{src_enable}/>",
            c.source + 1,
            r.fcpx_time(c.rec_in),
            r.fcpx_time(c.src_in),
            r.fcpx_time(c.len()),
            esc(&t.sources[c.source].name)
        );
    };
    let simple = t.audio.is_empty() && t.video.iter().all(|c| c.enable == Enable::Both);
    if simple {
        for c in &t.video {
            clip(&mut x, c, None);
        }
    } else {
        // Gap as a neutral parent: its local time equals timeline time.
        let _ = writeln!(x, "<gap name=\"Gap\" offset=\"0s\" start=\"0s\" duration=\"{}\">", r.fcpx_time(total));
        for c in &t.video {
            clip(&mut x, c, Some(1));
        }
        for c in &t.audio {
            clip(&mut x, c, Some(-1));
        }
        x.push_str("</gap>\n");
    }
    x.push_str("</spine>\n</sequence>\n</project>\n</event>\n</library>\n</fcpxml>\n");
    x
}

// ---------------------------------------------------------------- subtitles

pub fn to_srt(segments: &[Segment]) -> String {
    fn ts(t: f64) -> String {
        let ms = (t.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    }
    let mut out = String::new();
    for (i, s) in segments.iter().enumerate() {
        let text = match &s.speaker {
            Some(sp) => format!("[{sp}] {}", s.text),
            None => s.text.clone(),
        };
        let _ = write!(out, "{}\n{} --> {}\n{}\n\n", i + 1, ts(s.start_s), ts(s.end_s), text);
    }
    out
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExportTarget {
    PremierePro,
    DavinciResolve,
}

impl ExportTarget {
    pub fn extension(self) -> &'static str {
        match self {
            ExportTarget::PremierePro => "xml",
            ExportTarget::DavinciResolve => "fcpxml",
        }
    }

    pub fn render(self, t: &Timeline) -> String {
        match self {
            ExportTarget::PremierePro => to_fcp7_xml(t),
            ExportTarget::DavinciResolve => to_fcpxml(t),
        }
    }
}

pub fn write(target: ExportTarget, t: &Timeline, path: &Path) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, target.render(t))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multicam::{CameraRole, ShotReason};

    fn src(name: &str, video: bool) -> SourceMedia {
        SourceMedia {
            name: name.into(),
            path: PathBuf::from(format!("C:\\Projekty\\Podcast diel 1\\{name}")),
            duration_s: 600.0,
            has_video: video,
            has_audio: true,
            audio_channels: 2,
            width: 1920,
            height: 1080,
            rate: FrameRate::new(25, 1),
        }
    }

    fn well_formed(xml: &str) {
        // Minimal tag-balance check (no XML parser dependency).
        let mut stack: Vec<String> = Vec::new();
        let mut rest = xml;
        while let Some(i) = rest.find('<') {
            rest = &rest[i + 1..];
            let end = rest.find('>').unwrap();
            let tag = &rest[..end];
            rest = &rest[end + 1..];
            if tag.starts_with('?') || tag.starts_with('!') || tag.ends_with('/') {
                continue;
            }
            let name = tag.split_whitespace().next().unwrap();
            if let Some(n) = name.strip_prefix('/') {
                assert_eq!(stack.pop().as_deref(), Some(n), "mismatched </{n}>");
            } else {
                stack.push(name.to_string());
            }
        }
        assert!(stack.is_empty(), "unclosed: {stack:?}");
    }

    #[test]
    fn silence_timeline_is_contiguous_and_frame_exact() {
        let t = Timeline::from_kept_ranges("Ep 1", src("cam.mp4", true), &[(0.0, 1.1), (1.9, 3.0), (10.02, 20.0)]).unwrap();
        assert_eq!(t.video.len(), 3);
        for w in t.video.windows(2) {
            assert_eq!(w[0].rec_out(), w[1].rec_in);
        }
        assert_eq!(t.video[2].src_in, 251); // 10.02 s * 25 = 250.5 → 251
        let p = to_fcp7_xml(&t);
        well_formed(&p);
        assert!(p.contains("file://localhost/C%3a/Projekty/Podcast%20diel%201/cam.mp4"));
        assert!(p.contains("<ntsc>FALSE</ntsc>"));
        let f = to_fcpxml(&t);
        well_formed(&f);
        assert!(f.contains("src=\"file:///C:/Projekty/Podcast%20diel%201/cam.mp4\""));
        assert!(f.contains("<asset-clip ref=\"a1\" offset=\"0s\""));
    }

    #[test]
    fn multicam_timeline_uses_offsets_and_master_audio() {
        let cam = |id: &str, off: f64| Camera {
            id: id.into(),
            name: id.into(),
            media_path: format!("{id}.mp4").into(),
            role: CameraRole::Wide,
            sync_offset_s: off,
        };
        let cams = vec![(cam("A", 2.0), src("A.mp4", true)), (cam("B", -1.0), src("B.mp4", true))];
        let shots = vec![
            Shot { start_s: 0.0, end_s: 0.0, camera_id: "A".into(), reason: ShotReason::Start, speaker: None },
            Shot { start_s: 0.0, end_s: 10.0, camera_id: "A".into(), reason: ShotReason::Start, speaker: None },
            Shot { start_s: 10.0, end_s: 20.0, camera_id: "B".into(), reason: ShotReason::Speaker, speaker: None },
        ];
        let mut audio = src("recorder.wav", false);
        audio.audio_channels = 2;
        let t = Timeline::from_multicam("MC", &cams, &shots, Some((audio, 0.5))).unwrap();
        assert_eq!(t.video.len(), 2);
        assert_eq!(t.video[0].src_in, 50);
        assert_eq!(t.video[1].src_in, 225);
        assert_eq!(t.audio[0].src_in, 13);
        let p = to_fcp7_xml(&t);
        well_formed(&p);
        let f = to_fcpxml(&t);
        well_formed(&f);
        assert!(f.contains("srcEnable=\"video\"") && f.contains("lane=\"-1\""));

        // Camera B shifted so it does not cover the shot → helpful error.
        let bad = vec![(cam("A", 0.0), src("A.mp4", true)), (cam("B", -15.0), src("B.mp4", true))];
        assert!(Timeline::from_multicam("MC", &bad, &shots, None).is_err());
    }

    #[test]
    fn escapes_and_srt() {
        let mut s = src("a&b <1>.mp4", true);
        s.path = PathBuf::from("/Users/me/a&b <1>.mp4");
        let t = Timeline::from_kept_ranges("x&y", s, &[(0.0, 1.0)]).unwrap();
        let p = to_fcp7_xml(&t);
        well_formed(&p);
        assert!(p.contains("a&amp;b &lt;1&gt;.mp4") && p.contains("a%26b%20%3C1%3E.mp4"));
        let srt = to_srt(&[Segment { start_s: 3661.5, end_s: 3662.0, text: "Ahoj".into(), confidence: None, speaker: Some("Anna".into()), words: vec![] }]);
        assert_eq!(srt, "1\n01:01:01,500 --> 01:01:02,000\n[Anna] Ahoj\n\n");
    }
}
