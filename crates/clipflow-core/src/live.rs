//! Live link to the editor: DaVinci Resolve (`ClipFlow.lua` script) or
//! Premiere Pro (the ClipFlow CEP extension).
//!
//! The editor side watches its own folder (`~/ClipFlow/bridge/live` for
//! Resolve, `~/ClipFlow/bridge/premiere` for Premiere). ClipFlow writes
//! `request.json`; the editor answers with `response-<id>.json` and
//! refreshes `heartbeat.json` while connected. Plain files: no network, no
//! extra libraries on either side.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::editor_import::bridge_dir;
use crate::util::unix_now;
use crate::{CoreError, Result};

/// Heartbeats older than this mean the script window was closed.
const STALE_S: u64 = 5;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Editor {
    Resolve,
    Premiere,
}

impl Editor {
    pub const ALL: [Editor; 2] = [Editor::Resolve, Editor::Premiere];

    pub fn dir(self) -> PathBuf {
        bridge_dir().join(match self {
            Editor::Resolve => "live",
            Editor::Premiere => "premiere",
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Editor::Resolve => "Resolve",
            Editor::Premiere => "Premiere Pro",
        }
    }

    fn how_to_connect(self) -> &'static str {
        match self {
            Editor::Resolve => "in Resolve open Workspace › Scripts › ClipFlow",
            Editor::Premiere => "install the Premiere extension in ClipFlow's Settings and restart Premiere Pro",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
    /// Filled in by ClipFlow (the editor does not write it).
    #[serde(default = "default_editor")]
    pub editor: Editor,
    pub time: u64,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub timeline: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub busy: bool,
}

fn default_editor() -> Editor {
    Editor::Resolve
}

/// While an action runs, allow this long without a heartbeat.
const BUSY_STALE_S: u64 = 60;

fn read_heartbeat(editor: Editor) -> Option<Heartbeat> {
    let raw = std::fs::read(editor.dir().join("heartbeat.json")).ok()?;
    let mut hb: Heartbeat = serde_json::from_slice(&raw).ok()?;
    hb.editor = editor;
    Some(hb)
}

fn heartbeat_age(editor: Editor) -> Option<u64> {
    read_heartbeat(editor).map(|hb| unix_now().saturating_sub(hb.time))
}

/// The editor's heartbeat, if it is connected right now.
pub fn status(editor: Editor) -> Option<Heartbeat> {
    let hb = read_heartbeat(editor)?;
    (unix_now().saturating_sub(hb.time) <= STALE_S).then_some(hb)
}

/// The connected editor (the one seen most recently when both are).
pub fn connected() -> Option<Heartbeat> {
    Editor::ALL.into_iter().filter_map(status).max_by_key(|hb| hb.time)
}

fn write_atomic(path: &std::path::Path, body: &[u8]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Tell the script the ClipFlow app is alive (it quits after ~15 min without this).
pub fn touch_app() {
    // Only for people who use a live link (the editor side creates the folder).
    for e in Editor::ALL {
        let dir = e.dir();
        if dir.is_dir() {
            let _ = write_atomic(&dir.join("app.json"), format!("{{\"time\":{}}}", unix_now()).as_bytes());
        }
    }
}

/// A fresh file name in the editor's folder, for files it should pick up.
pub fn work_file(editor: Editor, ext: &str) -> Result<PathBuf> {
    let dir = editor.dir();
    std::fs::create_dir_all(&dir)?;
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    Ok(dir.join(format!("clipflow_{n}.{ext}")))
}

/// Delete timeline renders older than a day (they are large: ~600 MB/hour).
pub fn clean_old_renders() {
    for e in Editor::ALL.into_iter().filter_map(|ed| std::fs::read_dir(ed.dir()).ok()).flat_map(|rd| rd.flatten()) {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs() > 24 * 3600)
            .unwrap_or(false);
        if name.starts_with("clipflow_") && old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Ask the editor side to stop.
pub fn disconnect(editor: Editor) -> Result<()> {
    let dir = editor.dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("stop.flag"), "stop")?;
    Ok(())
}

/// Send one action to the editor and wait for its answer.
pub fn call(editor: Editor, action: &str, params: Value, timeout: Duration, cancel: &AtomicBool) -> Result<Value> {
    let name = editor.label();
    if status(editor).is_none() {
        return Err(CoreError::Unsupported(format!("{name} is not connected — {}", editor.how_to_connect())));
    }
    let dir = editor.dir();
    std::fs::create_dir_all(&dir)?;
    let request = dir.join("request.json");
    let deadline = Instant::now() + timeout;
    // One request at a time: wait until the script picked up the previous one.
    while request.exists() {
        if Instant::now() > deadline || cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Invalid(format!("{name} is busy with another request")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64 / 1000)
        .unwrap_or(0);
    let response = dir.join(format!("response-{id}.json"));
    write_atomic(&request, &serde_json::to_vec(&json!({ "id": id, "action": action, "params": params }))?)?;
    loop {
        if let Ok(raw) = std::fs::read(&response) {
            let _ = std::fs::remove_file(&response);
            let v: Value = serde_json::from_slice(&raw)?;
            return if v["ok"].as_bool() == Some(true) {
                Ok(v["result"].clone())
            } else {
                Err(CoreError::Invalid(format!("{name}: {}", v["error"].as_str().unwrap_or("unknown error"))))
            };
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&request);
            return Err(CoreError::Cancelled);
        }
        if Instant::now() > deadline {
            let _ = std::fs::remove_file(&request);
            return Err(CoreError::Invalid(format!("{name} did not answer '{action}' in time")));
        }
        // While the script still has to pick the request up, a stale heartbeat
        // means it is gone. Once picked up, a long action may block its loop;
        // it refreshes the heartbeat itself, so allow a much longer silence.
        let silence = heartbeat_age(editor).unwrap_or(u64::MAX);
        let limit = if request.exists() { STALE_S } else { BUSY_STALE_S };
        if silence > limit {
            let _ = std::fs::remove_file(&request);
            return Err(CoreError::Invalid(format!("{name} disconnected")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_parses() {
        let hb: Heartbeat = serde_json::from_str(r#"{"time": 5, "timeline": "E42", "busy": false}"#).unwrap();
        assert_eq!(hb.timeline.as_deref(), Some("E42"));
    }
}
