//! Game profile discovery, settings reading and safe, opt-in changes.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Profiles are plain JSON files, embedded here so the app is a single exe.
/// Adding a game = adding a file to /profiles and listing it here.
const PROFILES: &[&str] = &[include_str!("../../profiles/vodka.json")];

pub fn profiles() -> Vec<Value> {
    PROFILES.iter().filter_map(|p| serde_json::from_str(p).ok()).collect()
}

fn expand(pattern: &str) -> Vec<PathBuf> {
    // Supports %ENV% prefix and a single "*" path segment. Enough for our profiles.
    let mut p = pattern.to_string();
    for var in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        let token = format!("%{}%", var);
        if p.contains(&token) {
            p = p.replace(&token, &std::env::var(var).unwrap_or_default());
        }
    }
    let parts: Vec<&str> = p.split(['/', '\\']).collect();
    let mut bases: Vec<PathBuf> = vec![PathBuf::new()];
    for (i, part) in parts.iter().enumerate() {
        let mut next = vec![];
        for b in &bases {
            let b = if i == 0 && part.ends_with(':') {
                PathBuf::from(format!("{}\\", part))
            } else {
                b.clone()
            };
            if i == 0 && part.ends_with(':') {
                next.push(b);
            } else if *part == "*" {
                if let Ok(rd) = fs::read_dir(&b) {
                    for e in rd.flatten() {
                        next.push(e.path());
                    }
                }
            } else {
                next.push(b.join(part));
            }
        }
        bases = next;
    }
    bases.into_iter().filter(|p| p.is_file()).collect()
}

pub fn parse_ini(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].to_string();
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            out.entry(section.clone())
                .or_default()
                .insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

/// Replace the user name in a path so reports can be shared.
pub fn redact(path: &Path) -> String {
    let s = path.to_string_lossy().to_string();
    match std::env::var("USERNAME") {
        Ok(u) if !u.is_empty() => s.replace(&u, "%USERNAME%"),
        _ => s,
    }
}

pub fn is_running(process: &str) -> bool {
    crate::hw::run("tasklist", &["/FI", &format!("IMAGENAME eq {}", process), "/NH"])
        .map(|o| o.to_lowercase().contains(&process.to_lowercase()))
        .unwrap_or(false)
}

/// Detect installed games that have a profile and return their current settings.
pub fn detect() -> Vec<Value> {
    let mut found = vec![];
    for prof in profiles() {
        let files: Vec<PathBuf> = prof["settings_files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
            .flat_map(expand)
            .collect();
        let Some(file) = files.first() else { continue };
        let Ok(text) = fs::read_to_string(file) else { continue };
        let ini = parse_ini(&text);
        let mut flat = serde_json::Map::new();
        for (sec, kv) in &ini {
            for (k, v) in kv {
                let _ = sec;
                flat.insert(k.clone(), Value::String(v.clone()));
            }
        }
        let process = prof["process"].as_str().unwrap_or("");
        found.push(json!({
            "id": prof["id"], "name": prof["name"], "notes": prof["notes"],
            "path": file.to_string_lossy(),
            "path_display": redact(file),
            "running": is_running(process),
            "settings": flat,
            "profile": prof,
        }));
    }
    found
}

/// Change one `key = value` line in an ini file, after a one-time backup.
/// Refuses while the game runs. Only touches the single requested line.
pub fn apply_change(path: &str, process: &str, key: &str, value: &str) -> Result<String, String> {
    if is_running(process) {
        return Err(format!("{} is running. Close it first so its settings aren't overwritten.", process));
    }
    let p = Path::new(path);
    // Only files that a profile points at may be edited.
    let allowed = detect().iter().any(|g| g["path"].as_str() == Some(path));
    if !allowed {
        return Err("That file isn't managed by a known game profile.".into());
    }
    if key.contains(['\n', '\r', '=']) || value.contains(['\n', '\r']) {
        return Err("Invalid key or value.".into());
    }
    let text = fs::read_to_string(p).map_err(|e| e.to_string())?;
    let bak = p.with_extension("ini.optvimize.bak");
    if !bak.exists() {
        fs::write(&bak, &text).map_err(|e| format!("Could not write backup: {e}"))?;
    }
    let joined = set_line(&text, key, value);
    fs::write(p, joined).map_err(|e| e.to_string())?;
    Ok(format!("Set {} = {}. Backup: {}", key, value, redact(&bak)))
}

/// Pure helper: set `key = value`, touching only that one line.
pub fn set_line(text: &str, key: &str, value: &str) -> String {
    let mut changed = false;
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        let t = line.trim_start();
        if let Some((k, _)) = t.split_once('=') {
            if k.trim() == key {
                out.push(format!("{} = {}", key, value));
                changed = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !changed {
        // Append inside the [picture] section if present, else at the end.
        let idx = out.iter().position(|l| l.trim() == "[picture]");
        let new_line = format!("{} = {}", key, value);
        match idx {
            Some(i) => out.insert(i + 1, new_line),
            None => out.push(new_line),
        }
    }
    let mut joined = out.join("\r\n");
    joined.push_str("\r\n");
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_only_the_requested_line() {
        let src = "[picture]\nframe_rate = 60\nupscaler_mode = performance\ncrowd_density = 40%\n";
        let out = set_line(src, "crowd_density", "20%");
        assert!(out.contains("crowd_density = 20%"));
        assert!(out.contains("frame_rate = 60"));
        assert!(out.contains("upscaler_mode = performance"));
        assert_eq!(out.lines().count(), 4);
    }

    #[test]
    fn adds_missing_key_inside_picture_section() {
        let out = set_line("[picture]\nframe_rate = 60\n", "reflex", "on");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "[picture]");
        assert_eq!(lines[1], "reflex = on");
    }

    #[test]
    fn ini_parser_reads_sections() {
        let ini = parse_ini("[picture]\nupscaler = dlss\n; comment\nframe_rate=60\n");
        assert_eq!(ini["picture"]["upscaler"], "dlss");
        assert_eq!(ini["picture"]["frame_rate"], "60");
    }
}

pub fn restore_backup(path: &str, process: &str) -> Result<String, String> {
    if is_running(process) {
        return Err(format!("{} is running. Close it first.", process));
    }
    let allowed = detect().iter().any(|g| g["path"].as_str() == Some(path));
    if !allowed {
        return Err("That file isn't managed by a known game profile.".into());
    }
    let p = Path::new(path);
    let bak = p.with_extension("ini.optvimize.bak");
    if !bak.exists() {
        return Err("No backup exists yet.".into());
    }
    fs::copy(&bak, p).map_err(|e| e.to_string())?;
    Ok("Restored the original settings from the backup.".into())
}
