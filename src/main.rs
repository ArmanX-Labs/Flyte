#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod vfs;
mod sync;
mod provider;
mod server;
mod session;
pub mod config;
#[cfg(feature = "desktop")]
mod desktop;

use dotenvy::dotenv;
use serde::Serialize;
use std::collections::HashMap;
use std::env;
use std::sync::{Arc, Mutex};
use session::SessionManager;

#[derive(Clone, Serialize)]
pub struct UploadJobStatus {
    pub stage: String,
    pub error: Option<String>,
}

pub struct AppState {
    pub sessions: SessionManager,
    pub api_id: i32,
    pub api_hash: String,
    pub upload_jobs: Mutex<HashMap<String, UploadJobStatus>>,
}

fn main() {
    dotenv().ok();

    let api_id: i32 = env::var("TELEGRAM_API_ID")
        .ok()
        .and_then(|v| v.parse().ok())
        .or_else(|| option_env!("DEFAULT_TELEGRAM_API_ID").and_then(|v| v.parse().ok()))
        .unwrap_or(32346266);

    let api_hash: String = env::var("TELEGRAM_API_HASH")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| option_env!("DEFAULT_TELEGRAM_API_HASH").map(String::from))
        .unwrap_or_else(|| "6d60d23fdd12f5b55d74f970ef6f3687".to_string());

    if api_id == 0 || api_hash.is_empty() {
        eprintln!("ERROR: Please set TELEGRAM_API_ID and TELEGRAM_API_HASH.");
        return;
    }

    config::init_directories().unwrap_or_else(|e| {
        println!("Warning: Failed to initialize data directories: {}", e);
    });

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();

    let state = Arc::new(AppState {
        sessions: SessionManager::new(api_id, api_hash.clone()),
        api_id,
        api_hash,
        upload_jobs: Mutex::new(HashMap::new()),
    });

    #[cfg(feature = "desktop")]
    if env::var("SERVER_ONLY").is_err() {
        let server_state = state.clone();
        rt.spawn(async move {
            if let Err(e) = server::start_server(server_state).await {
                eprintln!(
                    "Warning: background HTTP server did not start ({}). Desktop IPC remains active.",
                    e
                );
            }
        });
        desktop::run_tauri(state);
        return;
    }

    println!("Starting Space headless server...");
    rt.block_on(async move {
        if let Err(e) = server::start_server(state).await {
            eprintln!("Server error: {}", e);
            std::process::exit(1);
        }
    });
}
