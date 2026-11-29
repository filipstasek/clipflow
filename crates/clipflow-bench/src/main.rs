//! `clipflow-bench` — measure ClipFlow on this machine.
//!
//! ```text
//! clipflow-bench [--profile eco|balanced|performance] [--input FILE]
//!                [--model FILE] [--model-id ID] [--transcribe-s N]
//!                [--synthetic-s N] [--threads N] [--no-gpu] [--label NAME]
//!                [--out DIR]
//! ```
//!
//! Writes `<out>/<label>-<profile>-<timestamp>.json` and `.md`.

use clipflow_core::benchmark::{self, BenchConfig};
use clipflow_core::hardware;
use clipflow_core::profiles::{self, GpuPolicy, PerformanceProfile, ProfileOverrides};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() {
    if let Err(e) = real_main() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut cfg = BenchConfig::default();
    let mut profile: Option<PerformanceProfile> = None;
    let mut ov = ProfileOverrides::default();
    let mut out = PathBuf::from("bench-results");
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--profile" => {
                profile = Some(match val()?.as_str() {
                    "eco" => PerformanceProfile::Eco,
                    "balanced" => PerformanceProfile::Balanced,
                    "performance" => PerformanceProfile::Performance,
                    p => return Err(format!("unknown profile {p}")),
                })
            }
            "--input" => cfg.input = Some(val()?.into()),
            "--model" => cfg.model_path = Some(val()?.into()),
            "--model-id" => cfg.model_id = val()?,
            "--language" => cfg.language = Some(val()?),
            "--transcribe-s" => cfg.transcribe_s = val()?.parse().map_err(|_| "bad number")?,
            "--synthetic-s" => cfg.synthetic_s = val()?.parse().map_err(|_| "bad number")?,
            "--threads" => ov.cpu_threads = Some(val()?.parse().map_err(|_| "bad number")?),
            "--no-gpu" => ov.gpu_policy = Some(GpuPolicy::Off),
            "--ffmpeg" => cfg.ffmpeg = Some(val()?.into()),
            "--label" => cfg.label = val()?,
            "--out" => out = val()?.into(),
            "-h" | "--help" => {
                println!("{}", include_str!("main.rs").lines().skip(3).take(6).map(|l| l.trim_start_matches("//! ")).collect::<Vec<_>>().join("\n"));
                return Ok(());
            }
            other => return Err(format!("unknown argument {other} (try --help)")),
        }
    }

    eprintln!("Detecting hardware…");
    let hw = hardware::detect();
    let profile = profile.unwrap_or_else(|| profiles::recommend(&hw));
    let params = profiles::resolve(profile, &hw, &ov);
    eprintln!("CPU: {} | {} threads | RAM {:.1} GB", hw.cpu.model, hw.cpu.logical_threads, hw.memory.total_bytes as f64 / 1_073_741_824.0);
    for g in &hw.gpus {
        eprintln!("GPU: {}", g.name);
    }
    eprintln!("Profile: {profile:?}");
    for r in &params.reasons {
        eprintln!("  · {r}");
    }

    let report = benchmark::run(&cfg, &params, Some(hw), &Arc::new(AtomicBool::new(false)), |stage, f| {
        eprintln!("[{:>3.0}%] {stage}", f * 100.0);
    })
    .map_err(|e| e.to_string())?;

    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let stem = format!("{}-{:?}-{}", cfg.label, profile, report.created_unix).to_lowercase();
    let json = out.join(format!("{stem}.json"));
    let md = out.join(format!("{stem}.md"));
    std::fs::write(&json, serde_json::to_vec_pretty(&report).unwrap()).map_err(|e| e.to_string())?;
    let text = benchmark::to_markdown(&report);
    std::fs::write(&md, &text).map_err(|e| e.to_string())?;
    println!("{text}");
    eprintln!("Saved {} and {}", json.display(), md.display());
    Ok(())
}
