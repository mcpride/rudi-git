//! Rudi desktop app: shows the web user interface (`ui/`) in a Tauri window and answers its
//! calls with the JSON API of `rudi-git` (see `ui/js/backend.js`).
//!
//! `rudi [folder]` opens the given working copy.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rudi_git::Profile;
use rudi_git::api::{self, Reply};
use rudi_git_native::{NativeHost, block_on};

/// Runs a method of the JSON API on a worker thread (git and HTTP block).
#[tauri::command]
async fn rudi_call(method: String, params: serde_json::Value) -> Result<Reply, String> {
    // Git Credential Manager may show its sign-in window for fetch, push and clone.
    tauri::async_runtime::spawn_blocking(move || block_on(api::call(NativeHost::new(true), &Profile::rudi(), &method, params))).await.map_err(|e| e.to_string())
}

/// The folder given on the command line, if any.
#[tauri::command]
fn startup_folder() -> Option<String> {
    let arg = std::env::args_os().nth(1)?;
    let path = std::path::PathBuf::from(arg);
    Some(std::path::absolute(&path).unwrap_or(path).display().to_string())
}

fn main() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![rudi_call, startup_folder])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("Rudi could not start: {e}");
        std::process::exit(1);
    }
}
