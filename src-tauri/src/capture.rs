//! CapFrameX capture analysis (read-only).

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn floats(v: &Value) -> Vec<f64> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default()
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Find a sensor series by predicate on its key and return its mean.
fn sensor_mean(sd: &Value, pred: impl Fn(&str) -> bool) -> Option<f64> {
    let obj = sd.as_object()?;
    for (k, val) in obj {
        if pred(k) {
            let vals = floats(val.get("Values").unwrap_or(&Value::Null));
            if !vals.is_empty() {
                return Some(mean(&vals));
            }
        }
    }
    None
}

pub fn analyze(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    let j: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let run = j.get("Runs")?.as_array()?.first()?;
    let ms = floats(run.get("CaptureData")?.get("MsBetweenPresents")?);
    if ms.len() < 20 {
        return None;
    }
    let total_ms: f64 = ms.iter().sum();
    let avg_fps = 1000.0 * ms.len() as f64 / total_ms;

    let mut sorted = ms.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let k = ((ms.len() as f64) * 0.01).ceil().max(1.0) as usize;
    let low1 = 1000.0 / mean(&sorted[..k]);
    let k01 = ((ms.len() as f64) * 0.001).ceil().max(1.0) as usize;
    let low01 = 1000.0 / mean(&sorted[..k01]);
    let pct = |t: f64| 100.0 * ms.iter().filter(|x| **x >= t).count() as f64 / ms.len() as f64;

    let sd = run.get("SensorData2").or_else(|| run.get("SensorData")).cloned().unwrap_or(json!({}));
    let cpu_total = sensor_mean(&sd, |k| k.contains("cpu/0/load/0"));
    let cpu_maxthread = sensor_mean(&sd, |k| k.contains("cpu/0/load/1"));
    let gpu_load = sensor_mean(&sd, |k| k.contains("gpu-") && k.ends_with("/load/0"));
    let gpu_temp = sensor_mean(&sd, |k| k.contains("gpu-") && k.ends_with("/temperature/0"));
    let gpu_clock = sensor_mean(&sd, |k| k.contains("gpu-") && k.ends_with("/clock/0"));
    let gpu_power = sensor_mean(&sd, |k| k.contains("gpu-") && k.ends_with("/power/0"));
    // CapFrameX's NVIDIA "data/3" is dedicated VRAM in use (GB).
    let vram_gb = sensor_mean(&sd, |k| k.starts_with("/gpu-nvidia/") && k.ends_with("/data/3"));
    let cpu_clock = sensor_mean(&sd, |k| k.contains("cpu/0/clock/"));

    let info = j.get("Info").cloned().unwrap_or(json!({}));
    let g = |k: &str| info.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();

    Some(json!({
        "file": file,
        "when": g("CreationDate"),
        "process": g("ProcessName"),
        "seconds": round1(total_ms / 1000.0),
        "avg_fps": round1(avg_fps),
        "low1_fps": round1(low1),
        "low01_fps": round1(low01),
        "pct_over_33ms": round1(pct(33.3)),
        "pct_over_50ms": round1(pct(50.0)),
        "cpu_total": cpu_total.map(round1),
        "cpu_max_thread": cpu_maxthread.map(round1),
        "cpu_clock_mhz": cpu_clock.map(|x| x.round()),
        "gpu_load": gpu_load.map(round1),
        "gpu_temp": gpu_temp.map(round1),
        "gpu_clock_mhz": gpu_clock.map(|x| x.round()),
        "gpu_power_w": gpu_power.map(round1),
        "vram_gb": vram_gb.map(|x| round1(x)),
        "env": {
            "resizable_bar": g("ResizableBar"),
            "hags": g("HAGS"),
            "game_mode": g("WinGameMode"),
            "presentation": g("PresentationMode"),
            "ram_summary": g("SystemRam"),
        },
    }))
}

pub fn default_dir() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE").ok()?;
    let p = PathBuf::from(home).join("Documents").join("CapFrameX").join("Captures");
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

/// Newest captures first, at most `limit`.
pub fn recent(limit: usize) -> Vec<Value> {
    let Some(dir) = default_dir() else { return vec![] };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files
        .into_iter()
        .take(limit)
        .filter_map(|(_, p)| analyze(&p))
        .collect()
}
