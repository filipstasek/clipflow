//! Live link to DaVinci Resolve through the `ClipFlow.lua` script.
//!
//! The script runs inside Resolve (free or Studio) and watches
//! `~/ClipFlow/bridge/live`. ClipFlow writes `request.json`; the script
//! answers with `response-<id>.json` and refreshes `heartbeat.json` a few
//! times per second while its window is open. Plain files: no network, no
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

pub fn live_dir() -> PathBuf {
    bridge_dir().join("live")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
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

/// The script's heartbeat, if it is connected right now.
pub fn status() -> Option<Heartbeat> {
    let raw = std::fs::read(live_dir().join("heartbeat.json")).ok()?;
    let hb: Heartbeat = serde_json::from_slice(&raw).ok()?;
    (unix_now().saturating_sub(hb.time) <= STALE_S).then_some(hb)
}

fn write_atomic(path: &std::path::Path, body: &[u8]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Tell the script the ClipFlow app is alive (it quits after ~15 min without this).
pub fn touch_app() {
    let dir = live_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = write_atomic(&dir.join("app.json"), format!("{{\"time\":{}}}", unix_now()).as_bytes());
    }
}

/// Ask the script inside Resolve to stop.
pub fn disconnect() -> Result<()> {
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("stop.flag"), "stop")?;
    Ok(())
}

/// Send one action to Resolve and wait for its answer.
pub fn call(action: &str, params: Value, timeout: Duration, cancel: &AtomicBool) -> Result<Value> {
    if status().is_none() {
        return Err(CoreError::Unsupported(
            "Resolve is not connected — in Resolve open Workspace › Scripts › ClipFlow".into(),
        ));
    }
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    let request = dir.join("request.json");
    let deadline = Instant::now() + timeout;
    // One request at a time: wait until the script picked up the previous one.
    while request.exists() {
        if Instant::now() > deadline || cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Invalid("Resolve is busy with another request".into()));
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
                Err(CoreError::Invalid(format!("Resolve: {}", v["error"].as_str().unwrap_or("unknown error"))))
            };
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&request);
            return Err(CoreError::Cancelled);
        }
        if Instant::now() > deadline {
            let _ = std::fs::remove_file(&request);
            return Err(CoreError::Invalid(format!("Resolve did not answer '{action}' in time")));
        }
        if status().is_none() {
            return Err(CoreError::Invalid("Resolve disconnected (the ClipFlow window in Resolve was closed)".into()));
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
