//! Read timelines exported by editors, so the user never has to pick files
//! by hand.
//!
//! * DaVinci Resolve (also the free version): *File → Export → Timeline →
//!   FCPXML*, or the bundled one-click Resolve script.
//! * Premiere Pro: *File → Export → Final Cut Pro XML*.
//!
//! The user syncs the multicam in the editor as usual; ClipFlow reads which
//! file sits on which track and at which position, and derives cameras,
//! microphones and sync offsets from that.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::multicam::{Camera, CameraRole};
use crate::timecode::FrameRate;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImportedClip {
    pub kind: TrackKind,
    /// 1-based track number as shown in the editor (V1, A2, …).
    pub track: usize,
    pub name: String,
    pub path: PathBuf,
    /// Position on the timeline.
    pub record_start_s: f64,
    pub record_end_s: f64,
    /// Where in the source file the clip starts.
    pub source_in_s: f64,
    /// Source audio channel (0-based) when one file feeds several tracks.
    pub channel: Option<usize>,
}

impl ImportedClip {
    /// `file_time = timeline_time + offset`
    pub fn offset_s(&self) -> f64 {
        self.source_in_s - self.record_start_s
    }
    pub fn duration_s(&self) -> f64 {
        self.record_end_s - self.record_start_s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedTimeline {
    pub name: String,
    pub format: String,
    pub rate: FrameRate,
    pub duration_s: f64,
    pub clips: Vec<ImportedClip>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicSuggestion {
    pub speaker: String,
    pub path: PathBuf,
    pub channel: Option<usize>,
    pub offset_s: f64,
    pub track: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MulticamSuggestion {
    pub timeline: ImportedTimeline,
    pub cameras: Vec<Camera>,
    pub mics: Vec<MicSuggestion>,
    pub warnings: Vec<String>,
}

/// Detect the format and parse.
pub fn read(path: &Path) -> Result<ImportedTimeline> {
    let text = std::fs::read_to_string(path)?;
    parse(&text)
}

pub fn parse(text: &str) -> Result<ImportedTimeline> {
    // Editors write a <!DOCTYPE>; entities are not expanded, so this is safe.
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opts).map_err(|e| CoreError::Invalid(format!("not a valid XML file: {e}")))?;
    match doc.root_element().tag_name().name() {
        "fcpxml" => parse_fcpxml(&doc),
        "xmeml" => parse_fcp7(&doc),
        other => Err(CoreError::Invalid(format!("unsupported timeline format <{other}> — export FCPXML (Resolve) or Final Cut Pro XML (Premiere)"))),
    }
}

// ---------------------------------------------------------------- bridge folder

/// `~/ClipFlow/bridge` — shared with the Resolve scripts.
pub fn bridge_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .unwrap_or_else(std::env::temp_dir)
        .join("ClipFlow")
        .join("bridge")
}

pub fn bridge_inbox() -> PathBuf {
    bridge_dir().join("inbox")
}

pub fn bridge_outbox() -> PathBuf {
    bridge_dir().join("outbox")
}

/// Newest timeline file sent from an editor.
pub fn latest_inbox_file() -> Option<PathBuf> {
    std::fs::read_dir(bridge_inbox())
        .ok()?
        .flatten()
        .filter(|e| {
            let p = e.path();
            matches!(p.extension().and_then(|x| x.to_str()), Some("fcpxml" | "xml"))
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Where Resolve looks for Edit-page scripts on this OS.
pub fn resolve_scripts_dir() -> Option<PathBuf> {
    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    if cfg!(target_os = "windows") {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"));
        Some(appdata.join("Blackmagic Design").join("DaVinci Resolve").join("Support").join("Fusion").join("Scripts").join("Edit"))
    } else if cfg!(target_os = "macos") {
        Some(home.join("Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Scripts/Edit"))
    } else {
        Some(home.join(".local/share/DaVinciResolve/Fusion/Scripts/Edit"))
    }
}

/// The live-link script goes into Resolve's "Utility" scripts, which
/// Workspace › Scripts lists on every page (Edit-page scripts are only
/// listed on the Edit page).
pub fn resolve_utility_dir() -> Option<PathBuf> {
    resolve_scripts_dir().and_then(|d| d.parent().map(|p| p.join("Utility")))
}

const RESOLVE_LIVE_SCRIPT: (&str, &str) = ("ClipFlow.lua", include_str!("../../../integrations/resolve/ClipFlow.lua"));

/// File-bridge scripts (Edit page).
pub const RESOLVE_SCRIPTS: &[(&str, &str)] = &[
    ("ClipFlow - Send Timeline.py", include_str!("../../../integrations/resolve/ClipFlow - Send Timeline.py")),
    ("ClipFlow - Import Result.py", include_str!("../../../integrations/resolve/ClipFlow - Import Result.py")),
];

pub fn install_resolve_scripts() -> Result<PathBuf> {
    let dir = resolve_scripts_dir().ok_or_else(|| CoreError::Invalid("home folder not found".into()))?;
    let util = resolve_utility_dir().ok_or_else(|| CoreError::Invalid("home folder not found".into()))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::create_dir_all(&util)?;
    for (name, body) in RESOLVE_SCRIPTS {
        std::fs::write(dir.join(name), body)?;
    }
    std::fs::write(util.join(RESOLVE_LIVE_SCRIPT.0), RESOLVE_LIVE_SCRIPT.1)?;
    // Older versions put the live script among the Edit-page scripts.
    let _ = std::fs::remove_file(dir.join(RESOLVE_LIVE_SCRIPT.0));
    std::fs::create_dir_all(bridge_inbox())?;
    std::fs::create_dir_all(bridge_outbox())?;
    Ok(util)
}

fn installed_files() -> Vec<(PathBuf, &'static str)> {
    let mut v = Vec::new();
    if let Some(d) = resolve_scripts_dir() {
        v.extend(RESOLVE_SCRIPTS.iter().map(|(n, b)| (d.join(n), *b)));
    }
    if let Some(u) = resolve_utility_dir() {
        v.push((u.join(RESOLVE_LIVE_SCRIPT.0), RESOLVE_LIVE_SCRIPT.1));
    }
    v
}

/// After an app update: if any ClipFlow script is installed and differs from
/// the bundled version (or sits in the old place), rewrite all of them.
/// Returns true when updated.
pub fn refresh_installed_resolve_scripts() -> bool {
    let files = installed_files();
    let old_place = resolve_scripts_dir().map(|d| d.join(RESOLVE_LIVE_SCRIPT.0).exists()).unwrap_or(false);
    let any_installed = old_place || files.iter().any(|(p, _)| p.exists());
    let outdated = old_place || files.iter().any(|(p, body)| std::fs::read_to_string(p).map(|cur| cur != *body).unwrap_or(true));
    any_installed && outdated && install_resolve_scripts().is_ok()
}

pub fn resolve_scripts_installed() -> bool {
    let files = installed_files();
    !files.is_empty() && files.iter().all(|(p, _)| p.exists())
}

// ---------------------------------------------------------------- Premiere extension

/// Where Premiere Pro (CEP) loads per-user extensions from.
pub fn premiere_extension_dir() -> Option<PathBuf> {
    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"))
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        return None;
    };
    Some(base.join("Adobe").join("CEP").join("extensions").join("com.clipflow.premiere"))
}

pub const PREMIERE_EXTENSION: &[(&str, &str)] = &[
    ("CSXS/manifest.xml", include_str!("../../../integrations/premiere/CSXS/manifest.xml")),
    ("bridge.html", include_str!("../../../integrations/premiere/bridge.html")),
    ("panel.html", include_str!("../../../integrations/premiere/panel.html")),
    ("bridge.js", include_str!("../../../integrations/premiere/bridge.js")),
    ("host.jsx", include_str!("../../../integrations/premiere/host.jsx")),
];

/// Copy the extension and allow unsigned extensions (CEP "PlayerDebugMode",
/// per user, for the CEP versions Premiere 2021–2026 use).
pub fn install_premiere_extension() -> Result<PathBuf> {
    let dir = premiere_extension_dir().ok_or_else(|| CoreError::Unsupported("Premiere Pro runs on Windows and macOS only".into()))?;
    for (name, body) in PREMIERE_EXTENSION {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, body)?;
    }
    for v in 9..=14 {
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = std::process::Command::new("reg");
            c.args(["add", &format!("HKCU\\Software\\Adobe\\CSXS.{v}"), "/v", "PlayerDebugMode", "/t", "REG_SZ", "/d", "1", "/f"]);
            c
        } else {
            let mut c = std::process::Command::new("defaults");
            c.args(["write", &format!("com.adobe.CSXS.{v}"), "PlayerDebugMode", "1"]);
            c
        };
        crate::util::hide_window(&mut cmd);
        let ok = cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            return Err(CoreError::Invalid("could not allow the ClipFlow extension in Premiere's settings".into()));
        }
    }
    Ok(dir)
}

pub fn premiere_extension_installed() -> bool {
    premiere_extension_dir().map(|d| d.join("CSXS/manifest.xml").exists()).unwrap_or(false)
}

/// After an app update: rewrite an installed extension that is out of date.
pub fn refresh_installed_premiere_extension() -> bool {
    let Some(dir) = premiere_extension_dir() else { return false };
    let outdated = PREMIERE_EXTENSION
        .iter()
        .any(|(n, body)| std::fs::read_to_string(dir.join(n)).map(|cur| cur != *body).unwrap_or(true));
    premiere_extension_installed() && outdated && install_premiere_extension().is_ok()
}

// ---------------------------------------------------------------- helpers

/// file://localhost/C%3a/My%20Clips/a.mp4 → C:/My Clips/a.mp4
pub fn url_to_path(url: &str) -> PathBuf {
    let rest = url
        .strip_prefix("file://localhost")
        .or_else(|| url.strip_prefix("file://"))
        .unwrap_or(url);
    let mut bytes = Vec::with_capacity(rest.len());
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&bytes).into_owned();
    // "/C:/x" → "C:/x" on Windows-style paths.
    let s = if s.len() > 3 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' { s[1..].to_string() } else { s };
    PathBuf::from(s)
}

/// FCPXML time: "0s", "10s", "1001/30000s".
fn fcpx_time(s: Option<&str>) -> f64 {
    let Some(s) = s else { return 0.0 };
    let s = s.trim_end_matches('s');
    match s.split_once('/') {
        Some((n, d)) => n.parse::<f64>().unwrap_or(0.0) / d.parse::<f64>().unwrap_or(1.0).max(1e-9),
        None => s.parse().unwrap_or(0.0),
    }
}

fn child<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<roxmltree::Node<'a, 'a>> {
    n.children().find(|c| c.has_tag_name(name))
}

fn child_text<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| c.text()).map(str::trim)
}

// ---------------------------------------------------------------- FCP7 XML (Premiere)

fn fcp7_rate(n: roxmltree::Node) -> Option<FrameRate> {
    let r = child(n, "rate")?;
    let tb: u32 = child_text(r, "timebase")?.parse().ok()?;
    let ntsc = child_text(r, "ntsc").map(|v| v.eq_ignore_ascii_case("true")).unwrap_or(false);
    Some(if ntsc { FrameRate::new(tb * 1000, 1001) } else { FrameRate::new(tb, 1) })
}

fn parse_fcp7(doc: &roxmltree::Document) -> Result<ImportedTimeline> {
    let seq = doc
        .descendants()
        .find(|n| n.has_tag_name("sequence"))
        .ok_or_else(|| CoreError::Invalid("no <sequence> in XML".into()))?;
    let rate = fcp7_rate(seq).unwrap_or_default();
    let name = child_text(seq, "name").unwrap_or("Sequence").to_string();

    // File definitions may appear once and be referenced by id later.
    let mut files: HashMap<String, (PathBuf, String)> = HashMap::new();
    for f in doc.descendants().filter(|n| n.has_tag_name("file")) {
        if let (Some(id), Some(url)) = (f.attribute("id"), child_text(f, "pathurl")) {
            let fname = child_text(f, "name").unwrap_or("").to_string();
            files.insert(id.to_string(), (url_to_path(url), fname));
        }
    }

    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    let media = child(seq, "media").ok_or_else(|| CoreError::Invalid("sequence has no media".into()))?;
    for (kind, tag) in [(TrackKind::Video, "video"), (TrackKind::Audio, "audio")] {
        let Some(m) = child(media, tag) else { continue };
        for (ti, track) in m.children().filter(|n| n.has_tag_name("track")).enumerate() {
            for ci in track.children().filter(|n| n.has_tag_name("clipitem")) {
                if child_text(ci, "enabled").map(|v| v.eq_ignore_ascii_case("false")).unwrap_or(false) {
                    continue;
                }
                let num = |t: &str| child_text(ci, t).and_then(|v| v.parse::<i64>().ok());
                let (Some(start), Some(end), Some(inp)) = (num("start"), num("end"), num("in")) else { continue };
                if start < 0 || end <= start {
                    continue; // transitions use -1
                }
                let Some(file) = child(ci, "file") else { continue };
                let Some((path, fname)) = file.attribute("id").and_then(|id| files.get(id)).cloned() else {
                    warnings.push(format!("clip '{}' has no file path", child_text(ci, "name").unwrap_or("?")));
                    continue;
                };
                let r = fcp7_rate(ci).unwrap_or(rate).fps();
                let channel = child(ci, "sourcetrack")
                    .and_then(|st| child_text(st, "trackindex"))
                    .and_then(|v| v.parse::<usize>().ok())
                    .map(|v| v.saturating_sub(1));
                clips.push(ImportedClip {
                    kind,
                    track: ti + 1,
                    name: child_text(ci, "name").map(String::from).unwrap_or(fname),
                    path,
                    record_start_s: start as f64 / rate.fps(),
                    record_end_s: end as f64 / rate.fps(),
                    source_in_s: inp as f64 / r,
                    channel: if kind == TrackKind::Audio { channel } else { None },
                });
            }
        }
    }
    let duration_s = clips.iter().map(|c| c.record_end_s).fold(0.0, f64::max);
    Ok(ImportedTimeline { name, format: "Final Cut Pro 7 XML (Premiere Pro)".into(), rate, duration_s, clips, warnings })
}

// ---------------------------------------------------------------- FCPXML (Resolve)

struct Asset {
    path: PathBuf,
    has_video: bool,
    name: String,
}

fn parse_fcpxml(doc: &roxmltree::Document) -> Result<ImportedTimeline> {
    let mut formats: HashMap<String, FrameRate> = HashMap::new();
    let mut assets: HashMap<String, Asset> = HashMap::new();
    for n in doc.descendants() {
        if n.has_tag_name("format") {
            if let (Some(id), Some(fd)) = (n.attribute("id"), n.attribute("frameDuration")) {
                let fd = fd.trim_end_matches('s');
                if let Some((a, b)) = fd.split_once('/') {
                    if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                        formats.insert(id.into(), FrameRate::new(b, a).normalized());
                    }
                }
            }
        }
        if n.has_tag_name("asset") {
            let Some(id) = n.attribute("id") else { continue };
            let src = n
                .attribute("src")
                .or_else(|| n.children().find(|c| c.has_tag_name("media-rep")).and_then(|m| m.attribute("src")));
            if let Some(src) = src {
                assets.insert(
                    id.into(),
                    Asset {
                        path: url_to_path(src),
                        has_video: n.attribute("hasVideo") == Some("1"),
                        name: n.attribute("name").unwrap_or("").into(),
                    },
                );
            }
        }
    }
    let seq = doc
        .descendants()
        .find(|n| n.has_tag_name("sequence"))
        .ok_or_else(|| CoreError::Invalid("no <sequence> in FCPXML".into()))?;
    let rate = seq.attribute("format").and_then(|f| formats.get(f)).copied().unwrap_or_default();
    let name = seq
        .ancestors()
        .find(|a| a.has_tag_name("project"))
        .and_then(|p| p.attribute("name"))
        .unwrap_or("Timeline")
        .to_string();
    let spine = child(seq, "spine").ok_or_else(|| CoreError::Invalid("sequence has no spine".into()))?;

    let mut raw: Vec<(i32, ImportedClip)> = Vec::new();
    let mut warnings = Vec::new();
    walk_spine(spine, 0.0, 0.0, 0, &assets, &mut raw, &mut warnings);

    // Lanes → editor tracks: lane 0/positive = V1.., negative = A1..
    let clips = raw
        .into_iter()
        .map(|(lane, mut c)| {
            c.track = if c.kind == TrackKind::Video { (lane.max(0) + 1) as usize } else { lane.unsigned_abs().max(1) as usize };
            c
        })
        .collect::<Vec<_>>();
    let duration_s = fcpx_time(seq.attribute("duration")).max(clips.iter().map(|c| c.record_end_s).fold(0.0, f64::max));
    Ok(ImportedTimeline { name, format: "FCPXML (DaVinci Resolve)".into(), rate, duration_s, clips, warnings })
}

/// `base` = timeline time of the parent's local zero; `parent_start` = the
/// parent's own `start` (connected-clip offsets are in the parent's time).
fn walk_spine(
    container: roxmltree::Node,
    base: f64,
    parent_start: f64,
    lane: i32,
    assets: &HashMap<String, Asset>,
    out: &mut Vec<(i32, ImportedClip)>,
    warnings: &mut Vec<String>,
) {
    for n in container.children().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        let own_lane = n.attribute("lane").and_then(|l| l.parse::<i32>().ok()).unwrap_or(lane);
        let offset = fcpx_time(n.attribute("offset"));
        let start = fcpx_time(n.attribute("start"));
        let dur = fcpx_time(n.attribute("duration"));
        let rec = base + (offset - parent_start);
        match tag {
            "asset-clip" | "video" | "audio" => {
                if let Some(a) = n.attribute("ref").and_then(|r| assets.get(r)) {
                    let enable = n.attribute("srcEnable").unwrap_or("all");
                    let is_audio_lane = own_lane < 0 || tag == "audio";
                    let kind = if a.has_video && !is_audio_lane && enable != "audio" && tag != "audio" { TrackKind::Video } else { TrackKind::Audio };
                    out.push((
                        own_lane,
                        ImportedClip {
                            kind,
                            track: 0,
                            name: n.attribute("name").map(String::from).unwrap_or_else(|| a.name.clone()),
                            path: a.path.clone(),
                            record_start_s: rec,
                            record_end_s: rec + dur,
                            source_in_s: start,
                            channel: None,
                        },
                    ));
                }
                walk_spine(n, rec, start, own_lane, assets, out, warnings);
            }
            "clip" | "ref-clip" | "sync-clip" | "gap" | "spine" | "title" => {
                if tag == "ref-clip" {
                    warnings.push("compound clips are not expanded — use plain clips on the timeline".into());
                }
                // Inner <video>/<audio> of a <clip> start where the clip starts.
                let (child_base, child_start) = if tag == "spine" { (base + (offset - parent_start), 0.0) } else { (rec, start) };
                walk_spine(n, child_base, child_start, own_lane, assets, out, warnings);
            }
            "mc-clip" => warnings.push("multicam clips (mc-clip) are not supported yet — put angles on separate tracks".into()),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- Resolve live

/// Convert the `timeline_info` answer of the Resolve script.
pub fn from_live(v: &serde_json::Value) -> Result<ImportedTimeline> {
    let fps = v["fps"].as_f64().filter(|f| *f > 0.0).ok_or_else(|| CoreError::Invalid("timeline has no frame rate".into()))?;
    let start = v["start_frame"].as_f64().unwrap_or(0.0);
    let clips: Vec<ImportedClip> = v["clips"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|c| {
            Some(ImportedClip {
                kind: if c["kind"].as_str()? == "video" { TrackKind::Video } else { TrackKind::Audio },
                track: c["track"].as_u64()? as usize,
                name: c["name"].as_str().unwrap_or("").to_string(),
                path: PathBuf::from(c["path"].as_str()?),
                record_start_s: (c["start_frame"].as_f64()? - start) / fps,
                record_end_s: (c["end_frame"].as_f64()? - start) / fps,
                source_in_s: c["left_offset"].as_f64().unwrap_or(0.0) / fps,
                channel: None,
            })
        })
        .collect();
    let duration_s = v["end_frame"].as_f64().map(|e| (e - start) / fps).unwrap_or(0.0);
    Ok(ImportedTimeline {
        name: v["name"].as_str().unwrap_or("Timeline").to_string(),
        format: "Live timeline".into(),
        rate: FrameRate::new((fps * 1000.0).round() as u32, 1000).normalized(),
        duration_s,
        clips,
        warnings: Vec::new(),
    })
}

// ---------------------------------------------------------------- suggestion

/// Cameras from video tracks, microphones from audio tracks.
pub fn suggest_multicam(t: ImportedTimeline) -> MulticamSuggestion {
    let mut warnings = t.warnings.clone();
    let longest = |kind: TrackKind, track: usize| -> Option<&ImportedClip> {
        t.clips
            .iter()
            .filter(|c| c.kind == kind && c.track == track)
            .max_by(|a, b| a.duration_s().partial_cmp(&b.duration_s()).unwrap())
    };
    let mut vtracks: Vec<usize> = t.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.track).collect();
    vtracks.sort();
    vtracks.dedup();
    let mut atracks: Vec<usize> = t.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.track).collect();
    atracks.sort();
    atracks.dedup();

    for tr in vtracks.iter().chain(&atracks) {
        let n = t.clips.iter().filter(|c| c.track == *tr).count();
        if n > 2 {
            warnings.push(format!("Track {tr} has {n} clips; the longest one is used. One continuous clip per track works best."));
            break;
        }
    }

    // Files that appear on several audio tracks → per-channel microphones.
    let mut mics = Vec::new();
    for (i, tr) in atracks.iter().enumerate() {
        let Some(c) = longest(TrackKind::Audio, *tr) else { continue };
        let shared = atracks.iter().filter(|o| longest(TrackKind::Audio, **o).map(|x| x.path == c.path).unwrap_or(false)).count() > 1;
        let channel = if shared { Some(c.channel.unwrap_or(i)) } else { None };
        mics.push(MicSuggestion { speaker: format!("Speaker {}", i + 1), path: c.path.clone(), channel, offset_s: c.offset_s(), track: *tr });
    }

    let mut cameras = Vec::new();
    for (i, tr) in vtracks.iter().enumerate() {
        let Some(c) = longest(TrackKind::Video, *tr) else { continue };
        // V1 = wide; further tracks = close-ups of speakers in mic order.
        let role = if i == 0 && vtracks.len() > 1 {
            CameraRole::Wide
        } else {
            let k = if vtracks.len() > 1 { i - 1 } else { i };
            CameraRole::Closeup { speakers: mics.get(k).map(|m| vec![m.speaker.clone()]).unwrap_or_default() }
        };
        cameras.push(Camera {
            id: format!("v{tr}"),
            name: format!("V{tr} · {}", c.name.rsplit(['/', '\\']).next().unwrap_or(&c.name)),
            media_path: c.path.clone(),
            role,
            sync_offset_s: (c.offset_s() * 1000.0).round() / 1000.0,
        });
    }
    if cameras.is_empty() {
        warnings.push("No video tracks found.".into());
    }
    if mics.is_empty() {
        warnings.push("No audio tracks found — add microphones manually.".into());
    }
    MulticamSuggestion { timeline: t, cameras, mics, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREMIERE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xmeml>
<xmeml version="4"><sequence id="s1"><name>Podcast E42</name><rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
<media><video><track>
  <clipitem id="c1"><name>wide.mp4</name><start>0</start><end>15000</end><in>50</in><out>15050</out>
    <file id="f1"><name>wide.mp4</name><pathurl>file://localhost/D%3a/Podcast/wide%20cam.mp4</pathurl></file></clipitem>
</track><track>
  <clipitem id="c2"><name>anna.mp4</name><start>0</start><end>15000</end><in>125</in><out>15125</out>
    <file id="f2"><name>anna.mp4</name><pathurl>file://localhost/D%3a/Podcast/anna.mp4</pathurl></file></clipitem>
</track></video>
<audio><track>
  <clipitem id="a1"><name>zoom.wav</name><start>0</start><end>15000</end><in>0</in><out>15000</out>
    <file id="f3"><name>zoom.wav</name><pathurl>file://localhost/D%3a/Podcast/zoom.wav</pathurl></file>
    <sourcetrack><mediatype>audio</mediatype><trackindex>1</trackindex></sourcetrack></clipitem>
</track><track>
  <clipitem id="a2"><name>zoom.wav</name><start>0</start><end>15000</end><in>0</in><out>15000</out>
    <file id="f3"/><sourcetrack><mediatype>audio</mediatype><trackindex>2</trackindex></sourcetrack></clipitem>
</track></audio></media></sequence></xmeml>"#;

    const RESOLVE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10"><resources>
  <format id="r0" frameDuration="1/25s" width="1920" height="1080"/>
  <asset id="r1" name="wide.mp4" start="0s" duration="700s" hasVideo="1" hasAudio="1" format="r0"><media-rep kind="original-media" src="file:///Users/me/Podcast/wide.mp4"/></asset>
  <asset id="r2" name="anna.mp4" start="0s" duration="700s" hasVideo="1" hasAudio="1" format="r0"><media-rep kind="original-media" src="file:///Users/me/Podcast/anna.mp4"/></asset>
  <asset id="r3" name="mic_anna.wav" start="0s" duration="700s" hasVideo="0" hasAudio="1"><media-rep kind="original-media" src="file:///Users/me/Podcast/mic_anna.wav"/></asset>
</resources><library><event name="E"><project name="Podcast E42">
<sequence format="r0" duration="600s"><spine>
  <asset-clip ref="r1" offset="0s" start="2s" duration="600s" name="wide.mp4">
    <asset-clip ref="r2" lane="1" offset="2s" start="5s" duration="600s" name="anna.mp4"/>
    <asset-clip ref="r3" lane="-1" offset="2s" start="0s" duration="600s" name="mic_anna.wav"/>
  </asset-clip>
</spine></sequence></project></event></library></fcpxml>"#;

    #[test]
    fn reads_premiere_xml() {
        let t = parse(PREMIERE).unwrap();
        assert_eq!(t.name, "Podcast E42");
        assert_eq!(t.clips.len(), 4);
        assert_eq!(t.clips[0].path, PathBuf::from("D:/Podcast/wide cam.mp4"));
        assert!((t.clips[1].offset_s() - 5.0).abs() < 1e-9);
        let s = suggest_multicam(t);
        assert_eq!(s.cameras.len(), 2);
        assert_eq!(s.cameras[0].role, CameraRole::Wide);
        assert_eq!(s.cameras[1].role, CameraRole::Closeup { speakers: vec!["Speaker 1".into()] });
        assert!((s.cameras[0].sync_offset_s - 2.0).abs() < 1e-9);
        // Same poly-WAV on two tracks → channel 0 and 1.
        assert_eq!(s.mics.iter().map(|m| m.channel).collect::<Vec<_>>(), vec![Some(0), Some(1)]);
    }

    #[test]
    fn reads_resolve_fcpxml_with_connected_clips() {
        let t = parse(RESOLVE).unwrap();
        assert_eq!(t.name, "Podcast E42");
        let anna = t.clips.iter().find(|c| c.name == "anna.mp4").unwrap();
        // Connected at parent-local 2 s, parent starts at source 2 s → timeline 0 s.
        assert!((anna.record_start_s - 0.0).abs() < 1e-9);
        assert_eq!((anna.kind, anna.track), (TrackKind::Video, 2));
        let mic = t.clips.iter().find(|c| c.name == "mic_anna.wav").unwrap();
        assert_eq!((mic.kind, mic.track), (TrackKind::Audio, 1));
        assert_eq!(mic.path, PathBuf::from("/Users/me/Podcast/mic_anna.wav"));
        let s = suggest_multicam(t);
        assert_eq!(s.cameras.len(), 2);
        assert!((s.cameras[1].sync_offset_s - 5.0).abs() < 1e-9);

    }

    #[test]
    fn reads_resolve_live_info() {
        let v = serde_json::json!({
            "name": "E42", "fps": 25.0, "start_frame": 86400, "end_frame": 87900,
            "clips": [
                {"kind": "video", "track": 1, "name": "wide.mp4", "path": "/m/wide.mp4", "start_frame": 86400, "end_frame": 87900, "left_offset": 50},
                {"kind": "video", "track": 2, "name": "anna.mp4", "path": "/m/anna.mp4", "start_frame": 86400, "end_frame": 87900, "left_offset": 125},
                {"kind": "audio", "track": 1, "name": "zoom.wav", "path": "/m/zoom.wav", "start_frame": 86413, "end_frame": 87900, "left_offset": 0}
            ]
        });
        let t = from_live(&v).unwrap();
        assert_eq!(t.duration_s, 60.0);
        let s = suggest_multicam(t);
        assert_eq!(s.cameras.len(), 2);
        assert!((s.cameras[1].sync_offset_s - 5.0).abs() < 1e-9);
        assert!((s.mics[0].offset_s + 0.52).abs() < 1e-9, "{}", s.mics[0].offset_s);
    }

    #[test]
    fn rejects_other_xml() {
        assert!(parse("<html></html>").is_err());
        assert!(parse("not xml").is_err());
    }

    #[test]
    fn roundtrips_our_own_export() {
        use crate::export::{to_fcp7_xml, to_fcpxml, SourceMedia, Timeline};
        let src = SourceMedia {
            name: "cam.mp4".into(),
            path: PathBuf::from("C:/Clips/cam a.mp4"),
            duration_s: 100.0,
            has_video: true,
            has_audio: true,
            audio_channels: 2,
            width: 1920,
            height: 1080,
            rate: FrameRate::new(25, 1),
        };
        let tl = Timeline::from_kept_ranges("t", src, &[(0.0, 10.0), (20.0, 30.0)]).unwrap();
        for xml in [to_fcp7_xml(&tl), to_fcpxml(&tl)] {
            let t = parse(&xml).unwrap();
            let v: Vec<_> = t.clips.iter().filter(|c| c.kind == TrackKind::Video).collect();
            assert_eq!(v.len(), 2, "{}", t.format);
            assert_eq!(v[0].path, PathBuf::from("C:/Clips/cam a.mp4"));
            assert!((v[1].record_start_s - 10.0).abs() < 1e-9 && (v[1].source_in_s - 20.0).abs() < 1e-9);
        }
    }
}
