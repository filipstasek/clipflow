//! Timeline audio for analysis, mixed by FFmpeg straight from the recordings
//! on the editor's timeline (Resolve or Premiere): every audio clip at its
//! timeline position, mono 16 kHz. Nothing is rendered in the editor, so the
//! editor stays responsive and connected, and effects/volume are ignored —
//! which is what silence detection and transcription want anyway.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::editor_import::{ImportedClip, ImportedTimeline, TrackKind};
use crate::media::Ffmpeg;
use crate::{CoreError, Result};

/// Audio tracks of a timeline with the recordings on them, for choosing.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioTrack {
    pub track: usize,
    pub files: Vec<String>,
}

pub fn audio_tracks(t: &ImportedTimeline) -> Vec<AudioTrack> {
    let mut out: Vec<AudioTrack> = Vec::new();
    for c in t.clips.iter().filter(|c| c.kind == TrackKind::Audio) {
        let name = crate::util::file_name(&c.path);
        match out.iter_mut().find(|a| a.track == c.track) {
            Some(a) => {
                if !a.files.contains(&name) {
                    a.files.push(name);
                }
            }
            None => out.push(AudioTrack { track: c.track, files: vec![name] }),
        }
    }
    out.sort_by_key(|a| a.track);
    out
}

/// FFmpeg filter graph that lays every audio clip at its timeline position
/// and mixes them to mono 16 kHz. Returns (inputs, graph).
pub fn mix_graph(t: &ImportedTimeline, tracks: Option<&[usize]>) -> Result<(Vec<PathBuf>, String)> {
    let wanted = |c: &&ImportedClip| tracks.map_or(true, |ts| ts.contains(&c.track));
    let mut clips: Vec<&ImportedClip> = t.clips.iter().filter(|c| c.kind == TrackKind::Audio).filter(wanted).collect();
    if clips.is_empty() && tracks.is_none() {
        // Video-only sequence: use the cameras' own sound.
        clips = t.clips.iter().filter(|c| c.kind == TrackKind::Video).collect();
    }
    clips.retain(|c| c.duration_s() > 0.0);
    if clips.is_empty() {
        return Err(CoreError::Invalid("the timeline has no audio clips with a file (compound or generated clips are skipped)".into()));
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

/// How the filter graph reaches FFmpeg. Long graphs (timelines with
/// hundreds of clips) exceed the Windows command-line limit (32 K chars),
/// so they go through a file; the option for that differs between FFmpeg
/// versions (`-/filter_complex` from 7.1, `-filter_complex_script` before).
#[derive(Clone, Copy, PartialEq)]
enum GraphArg {
    Inline,
    File,
    LegacyFile,
}

const INLINE_LIMIT: usize = 8_000;

/// Mix the timeline's audio into a WAV file (mono 16 kHz, timeline time).
pub fn mix_audio(ff: &Ffmpeg, t: &ImportedTimeline, tracks: Option<&[usize]>, out: &Path, cancel: &AtomicBool) -> Result<()> {
    let (inputs, mut graph) = mix_graph(t, tracks)?;
    // Pad trailing silence so the file is exactly as long as the timeline.
    if t.duration_s > 0.0 {
        graph = graph.replace("[mix]", "[m];[m]apad[mix]");
    }
    if graph.len() <= INLINE_LIMIT {
        return run_mix(ff, &inputs, GraphArg::Inline, &graph, t.duration_s, out, cancel);
    }
    let script = out.with_extension("graph.txt");
    std::fs::write(&script, &graph)?;
    let mut result = run_mix(ff, &inputs, GraphArg::File, &script.to_string_lossy(), t.duration_s, out, cancel);
    if matches!(&result, Err(CoreError::Media(m)) if m.contains("nrecognized option") || m.contains("Option not found")) {
        result = run_mix(ff, &inputs, GraphArg::LegacyFile, &script.to_string_lossy(), t.duration_s, out, cancel);
    }
    let _ = std::fs::remove_file(&script);
    result
}

fn run_mix(ff: &Ffmpeg, inputs: &[PathBuf], how: GraphArg, graph: &str, duration_s: f64, out: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut cmd = ff.command(&ff.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for p in inputs {
        cmd.arg("-i").arg(p);
    }
    let opt = match how {
        GraphArg::Inline => "-filter_complex",
        GraphArg::File => "-/filter_complex",
        GraphArg::LegacyFile => "-filter_complex_script",
    };
    cmd.args([opt, graph, "-map", "[mix]", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"]);
    if duration_s > 0.0 {
        cmd.args(["-t", &format!("{duration_s:.3}")]);
    }
    cmd.arg(out).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    // Drain stderr while FFmpeg runs so a chatty error can never block it.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            use std::io::Read;
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    loop {
        if let Some(status) = child.try_wait()? {
            let err = reader.join().unwrap_or_default();
            if status.success() {
                return Ok(());
            }
            return Err(CoreError::Media(format!("mixing the timeline audio failed: {}", err.trim())));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timecode::FrameRate;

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
                clip(TrackKind::Audio, 1, "/m/zoom.wav", 0.0, 60.0, 0.0),
                clip(TrackKind::Audio, 2, "/m/zoom.wav", 0.0, 60.0, 0.0),
                clip(TrackKind::Audio, 3, "/m/guest.wav", 0.0, 60.0, 0.0),
            ],
            warnings: vec![],
        }
    }

    #[test]
    fn mix_graph_splits_shared_files() {
        let (inputs, g) = mix_graph(&timeline(), None).unwrap();
        assert_eq!(inputs.len(), 2);
        assert!(g.starts_with("[0:a:0]asplit=2[s0_0][s0_1];"));
        assert!(g.ends_with("amix=inputs=3:duration=longest:dropout_transition=0[mix]"));
    }

    #[test]
    fn mixes_only_chosen_tracks() {
        let (inputs, g) = mix_graph(&timeline(), Some(&[3])).unwrap();
        assert_eq!(inputs, vec![PathBuf::from("/m/guest.wav")]);
        assert!(g.ends_with("amix=inputs=1:duration=longest:dropout_transition=0[mix]"));
        assert!(mix_graph(&timeline(), Some(&[9])).is_err());
        let tracks = audio_tracks(&timeline());
        assert_eq!(tracks.iter().map(|t| t.track).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(tracks[0].files, vec!["zoom.wav".to_string()]);
    }

    /// Real FFmpeg, when installed: a long timeline goes through a graph file.
    #[test]
    fn mixes_long_timelines_with_ffmpeg() {
        let Ok(ff) = Ffmpeg::locate(None) else { return };
        let dir = std::env::temp_dir().join(format!("clipflow-mix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("tone.wav");
        let ok = std::process::Command::new(&ff.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=20"])
            .arg(&src)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        // 120 short clips: the graph is far longer than the inline limit.
        let clips = (0..120)
            .map(|i| clip(TrackKind::Audio, 1 + i % 2, src.to_str().unwrap(), i as f64 * 0.1, i as f64 * 0.1 + 0.1, (i % 50) as f64 * 0.1))
            .collect();
        let t = ImportedTimeline { name: "long".into(), format: "Live timeline".into(), rate: FrameRate::new(25, 1), duration_s: 13.0, clips, warnings: vec![] };
        assert!(mix_graph(&t, None).unwrap().1.len() > INLINE_LIMIT);
        let out = dir.join("mix.wav");
        mix_audio(&ff, &t, None, &out, &AtomicBool::new(false)).unwrap();
        let info = ff.probe(&out).unwrap();
        assert!((info.duration_s - 13.0).abs() < 0.1, "{}", info.duration_s);
        assert!(!out.with_extension("graph.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
