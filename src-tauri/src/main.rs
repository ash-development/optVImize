#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod game;
mod hw;
mod rules;

use serde_json::{json, Value};

/// Read-only scan: hardware, captures, installed games, findings.
#[tauri::command]
async fn scan() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let system = hw::collect();
        let captures = capture::recent(12);
        let games = game::detect();
        let findings = rules::evaluate(&system, &captures, &games);
        // The full profile is internal; the UI only needs the display fields.
        let games_ui: Vec<Value> = games
            .iter()
            .map(|g| {
                json!({
                    "id": g["id"], "name": g["name"], "path_display": g["path_display"],
                    "path": g["path"], "process": g["profile"]["process"],
                    "running": g["running"], "settings": g["settings"],
                })
            })
            .collect();
        json!({ "system": system, "captures": captures, "games": games_ui, "findings": findings })
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn apply_change(path: String, process: String, key: String, value: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || game::apply_change(&path, &process, &key, &value))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_backup(path: String, process: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || game::restore_backup(&path, &process))
        .await
        .map_err(|e| e.to_string())?
}

/// `optvimize --scan` prints the scan as JSON and exits (for testing and scripting).
fn headless_scan() {
    let system = hw::collect();
    let captures = capture::recent(12);
    let games = game::detect();
    let findings = rules::evaluate(&system, &captures, &games);
    let out = json!({ "system": system, "captures": captures, "findings": findings });
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
}

fn main() {
    if std::env::args().any(|a| a == "--scan") {
        headless_scan();
        return;
    }
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![scan, apply_change, restore_backup])
        .run(tauri::generate_context!())
        .expect("failed to run optVImize");
}
