use axum::{
    routing::{delete, get, post},
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, State, Query, Multipart, Request},
    http::{header, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use std::sync::Arc;
use serde::{Deserialize, Serialize};
use crate::AppState;
use crate::vfs::node::{FolderEntry, Node};

#[derive(Serialize)]
pub struct AuthStatus {
    authorized: bool,
}

#[derive(Deserialize)]
pub struct AuthPhoneRequest {
    phone: String,
}

#[derive(Deserialize)]
pub struct AuthCodeRequest {
    pub phone: String,
    pub code: String,
}

#[derive(Deserialize)]
pub struct AuthPasswordRequest {
    pub phone: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct PathQuery {
    path: String,
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameRequest {
    path: String,
    new_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRequest {
    source_path: String,
    dest_parent_path: String,
}

#[derive(Deserialize)]
pub struct IdRequest {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermanentDeleteRequest {
    id: String,
    #[serde(default = "default_true")]
    delete_remote: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmptyTrashRequest {
    #[serde(default = "default_true")]
    delete_remote: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    id: String,
    name: String,
    #[serde(default)]
    inline: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Deserialize)]
pub struct FilePathQuery {
    #[serde(default)]
    inline: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Deserialize)]
pub struct ThumbnailQuery {
    #[serde(default)]
    name: String,
    #[serde(default)]
    token: Option<String>,
}

fn is_truthy_param(val: &Option<String>) -> bool {
    matches!(
        val.as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1") | Some("true") | Some("yes")
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadInitRequest {
    parent_path: String,
    file_name: String,
    total_size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadChunkQuery {
    upload_id: String,
    offset: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadCompleteRequest {
    upload_id: String,
    parent_path: String,
    file_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAbortQuery {
    upload_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadStatusQuery {
    job_id: String,
}

pub async fn start_server(app_state: Arc<AppState>) -> Result<(), String> {
    let frontend_dist = crate::config::get_frontend_dist_dir();
    let index_file = format!("{}/index.html", frontend_dist);
    let app = Router::new()
        .route("/api/health", get(api_health))
        .route("/api/list", get(api_list))
        .route("/api/folders", get(api_list_folders))
        .route("/api/create_folder", post(api_create_folder))
        .route("/api/rename", post(api_rename))
        .route("/api/move", post(api_move))
        .route("/api/delete", post(api_delete))
        .route("/api/trash", get(api_list_trash))
        .route("/api/trash/restore", post(api_restore))
        .route("/api/trash/delete", post(api_delete_permanently))
        .route("/api/trash/empty", post(api_empty_trash))
        .route("/api/sync", post(api_sync))
        .route("/api/upload", post(api_upload).layer(DefaultBodyLimit::disable()))
        .route("/api/upload/init", post(api_upload_init))
        .route("/api/upload/chunk", post(api_upload_chunk).layer(DefaultBodyLimit::disable()))
        .route("/api/upload/complete", post(api_upload_complete))
        .route("/api/upload/status", get(api_upload_status))
        .route("/api/upload/abort", delete(api_upload_abort))
        .route("/api/download", get(api_download))
        .route("/api/file/{id}/{name}", get(api_download_by_path))
        .route("/api/thumbnail/{id}", get(api_get_thumbnail).post(api_save_thumbnail))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/send_code", post(api_auth_send_code))
        .route("/api/auth/sign_in", post(api_auth_sign_in))
        .route("/api/auth/check_password", post(api_auth_check_password))
        .route("/api/auth/logout", post(api_auth_logout))
        // Serve the frontend build
        .fallback_service(
            ServeDir::new(&frontend_dist)
                .fallback(ServeFile::new(&index_file))
        )
        .with_state(app_state)
        .layer(CorsLayer::permissive());

    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    let addr = format!("0.0.0.0:{}", port);
    println!("Starting Web App server on http://{}", addr);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind {}: {}", addr, e))?;
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("Server error: {}", e))?;
    Ok(())
}

async fn api_health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn api_list(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Query(query): Query<PathQuery>) -> Result<Json<Vec<Node>>, (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;
    
    let fs = session.fs.lock().unwrap();
    fs.list(&query.path).map(Json).map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn api_create_folder(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(query): Json<PathQuery>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    {
        let mut fs = session.fs.lock().unwrap();
        fs.mkdir(&query.path).map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_delete(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(query): Json<DeleteQuery>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    {
        let mut fs = session.fs.lock().unwrap();
        fs.delete(&query.path).map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_list_folders(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Result<Json<Vec<FolderEntry>>, (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let fs = session.fs.lock().unwrap();
    fs.list_all_folders().map(Json).map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn api_rename(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(req): Json<RenameRequest>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    {
        let mut fs = session.fs.lock().unwrap();
        fs.rename(&req.path, &req.new_name).map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_move(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(req): Json<MoveRequest>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    {
        let mut fs = session.fs.lock().unwrap();
        fs.move_node(&req.source_path, &req.dest_parent_path).map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_list_trash(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Result<Json<Vec<Node>>, (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let fs = session.fs.lock().unwrap();
    fs.list_trash().map(Json).map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn api_restore(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(req): Json<IdRequest>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;
    let node_id = uuid::Uuid::parse_str(&req.id).map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?;

    {
        let mut fs = session.fs.lock().unwrap();
        fs.restore(&node_id).map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_delete_permanently(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(req): Json<PermanentDeleteRequest>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;
    let node_id = uuid::Uuid::parse_str(&req.id).map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?;

    let remote_ids = {
        let fs = session.fs.lock().unwrap();
        let (_, remotes) = fs.db().collect_subtree_nodes_and_remote_ids(&node_id)
            .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        remotes
    };

    if req.delete_remote && !remote_ids.is_empty() {
        session.sync_engine.delete_remote_files(&remote_ids).await
            .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }

    {
        let mut fs = session.fs.lock().unwrap();
        fs.prepare_permanent_delete(&node_id)
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_empty_trash(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, Json(req): Json<EmptyTrashRequest>) -> Result<(), (axum::http::StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let remote_ids = {
        let fs = session.fs.lock().unwrap();
        let trashed = fs.list_trash().map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let mut all_remotes = Vec::new();
        for node in trashed {
            let (_, mut remotes) = fs.db().collect_subtree_nodes_and_remote_ids(&node.id)
                .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            all_remotes.append(&mut remotes);
        }
        all_remotes
    };

    if req.delete_remote && !remote_ids.is_empty() {
        session.sync_engine.delete_remote_files(&remote_ids).await
            .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }

    {
        let mut fs = session.fs.lock().unwrap();
        fs.prepare_empty_trash()
            .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    crate::session::spawn_background_sync(session);
    Ok(())
}

async fn api_sync(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Result<Json<crate::sync::engine::SyncReport>, (StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    session.sync_engine.sync_metadata(&session.fs)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn api_upload(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap, mut multipart: Multipart) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;

    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;
    
    let mut parent_path = String::new();
    let mut file_name = String::new();
    let mut temp_path: Option<std::path::PathBuf> = None;
    let mut file_size: u64 = 0;
    let mut file_hash = String::new();

    let cache_dir = crate::config::get_cache_dir();
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    while let Some(mut field) = multipart.next_field().await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))? {
        let name = field.name().unwrap_or("").to_string();
        if name == "parentPath" {
            parent_path = field.text().await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        } else if name == "file" {
            let raw_name = field.file_name().unwrap_or("unknown");
            file_name = std::path::Path::new(raw_name)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown")
                .to_string();

            let staging = cache_dir.join(format!("upload_{}", uuid::Uuid::new_v4()));
            let mut file = tokio::fs::File::create(&staging)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;

            while let Some(chunk) = field.chunk().await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))? {
                file.write_all(&chunk)
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                hasher.update(&chunk);
                total += chunk.len() as u64;
            }
            file.flush()
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

            file_size = total;
            file_hash = hasher
                .finalize()
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect::<String>();
            temp_path = Some(staging);
        }
    }

    let staging_path = match temp_path {
        Some(p) if !file_name.is_empty() && file_size > 0 => p,
        Some(p) => {
            let _ = tokio::fs::remove_file(p).await;
            return Err((StatusCode::BAD_REQUEST, "No file data".into()));
        }
        None => return Err((StatusCode::BAD_REQUEST, "No file data".into())),
    };

    let node = {
        let mut fs = session.fs.lock().unwrap();
        let vfs_path = if parent_path == "/" || parent_path.is_empty() {
            format!("/{}", file_name)
        } else {
            format!("{}/{}", parent_path.trim_end_matches('/'), file_name)
        };

        match fs.commit_uploaded_file(&vfs_path, &staging_path, file_size, &file_hash) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&staging_path);
                return Err((StatusCode::BAD_REQUEST, e));
            }
        }
    };

    // Stream upload to Telegram
    let remote_id = session.sync_engine.process_upload(&node).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    // Mark synced
    {
        let fs = session.fs.lock().unwrap();
        fs.db().mark_file_as_synced(&node.id, &remote_id, node.size, &node.hash)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    session.sync_engine.prune_cache(&session.fs, Some(&node.id.to_string()));
    crate::session::spawn_background_sync(session);

    Ok(Json(serde_json::json!({ "nodeId": node.id.to_string() })))
}

async fn api_upload_init(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Json(req): Json<UploadInitRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let token = extract_token(&headers)?;
    let _session = state.sessions.get_session(&token).await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let safe_name = std::path::Path::new(&req.file_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if safe_name.is_empty() || req.total_size == 0 {
        return Err((StatusCode::BAD_REQUEST, "Valid file name and non-zero size required".into()));
    }
    let _ = &req.parent_path;

    let cache_dir = crate::config::get_cache_dir();
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let upload_id = uuid::Uuid::new_v4().to_string();
    let staging_path = crate::config::get_upload_staging_path(&upload_id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    tokio::fs::File::create(&staging_path)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    const HTTP_CHUNK_SIZE: u64 = 16 * 1024 * 1024;
    Ok(Json(serde_json::json!({
        "uploadId": upload_id,
        "chunkSize": HTTP_CHUNK_SIZE
    })))
}

async fn api_upload_chunk(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<UploadChunkQuery>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    use tokio::io::{AsyncSeekExt, AsyncWriteExt};

    let token = extract_token(&headers)?;
    let _session = state.sessions.get_session(&token).await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let staging_path = crate::config::get_upload_staging_path(&query.upload_id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    if !staging_path.exists() {
        return Err((StatusCode::NOT_FOUND, "Upload session not found".into()));
    }

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&staging_path)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    file.seek(std::io::SeekFrom::Start(query.offset))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    file.write_all(&body)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    file.flush()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let received = query.offset.saturating_add(body.len() as u64);
    Ok(Json(serde_json::json!({ "receivedBytes": received })))
}

async fn api_upload_complete(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Json(req): Json<UploadCompleteRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;

    let token = extract_token(&headers)?;
    let session = state.sessions.get_session(&token).await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let staging_path = crate::config::get_upload_staging_path(&req.upload_id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    if !staging_path.exists() {
        return Err((StatusCode::NOT_FOUND, "Upload session not found".into()));
    }

    let safe_name = std::path::Path::new(&req.file_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    // Stream file in 64 KB blocks to compute SHA-256 without loading huge files into RAM
    let hash_path = staging_path.clone();
    let (file_size, file_hash) = async {
        let mut f = tokio::fs::File::open(&hash_path).await.map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total: u64 = 0;
        loop {
            let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }
        let hex = hasher
            .finalize()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<String>();
        Ok::<(u64, String), String>((total, hex))
    }
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    if file_size == 0 {
        let _ = tokio::fs::remove_file(&staging_path).await;
        return Err((StatusCode::BAD_REQUEST, "Empty upload cannot be committed".into()));
    }

    let node = {
        let mut fs = session.fs.lock().unwrap();
        let vfs_path = if req.parent_path == "/" || req.parent_path.is_empty() {
            format!("/{}", safe_name)
        } else {
            format!("{}/{}", req.parent_path.trim_end_matches('/'), safe_name)
        };

        match fs.commit_uploaded_file(&vfs_path, &staging_path, file_size, &file_hash) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&staging_path);
                return Err((StatusCode::BAD_REQUEST, e));
            }
        }
    };

    let job_id = uuid::Uuid::new_v4().to_string();
    {
        let mut jobs = state.upload_jobs.lock().unwrap();
        jobs.insert(
            job_id.clone(),
            crate::UploadJobStatus {
                stage: "uploading_to_telegram".to_string(),
                error: None,
            },
        );
    }

    let node_id_str = node.id.to_string();
    let job_state = Arc::clone(&state);
    let bg_session = Arc::clone(&session);
    let bg_job_id = job_id.clone();
    tokio::spawn(async move {
        let res: Result<(), String> = async {
            let remote_id = bg_session.sync_engine.process_upload(&node).await?;
            {
                let fs = bg_session.fs.lock().unwrap();
                fs.db()
                    .mark_file_as_synced(&node.id, &remote_id, node.size, &node.hash)
                    .map_err(|e| e.to_string())?;
            }
            bg_session
                .sync_engine
                .prune_cache(&bg_session.fs, Some(&node.id.to_string()));
            crate::session::spawn_background_sync(Arc::clone(&bg_session));
            Ok(())
        }
        .await;

        let mut jobs = job_state.upload_jobs.lock().unwrap();
        if let Some(entry) = jobs.get_mut(&bg_job_id) {
            match res {
                Ok(()) => entry.stage = "done".to_string(),
                Err(e) => {
                    entry.stage = "error".to_string();
                    entry.error = Some(e);
                }
            }
        }
    });

    Ok(Json(serde_json::json!({
        "jobId": job_id,
        "nodeId": node_id_str
    })))
}

async fn api_upload_status(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<UploadStatusQuery>,
) -> Result<Json<crate::UploadJobStatus>, (StatusCode, String)> {
    let token = extract_token(&headers)?;
    let _session = state.sessions.get_session(&token).await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let status = state
        .upload_jobs
        .lock()
        .unwrap()
        .get(&query.job_id)
        .cloned()
        .ok_or((StatusCode::NOT_FOUND, "Upload job not found".to_string()))?;

    Ok(Json(status))
}

async fn api_upload_abort(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<UploadAbortQuery>,
) -> Result<(), (StatusCode, String)> {
    let token = extract_token(&headers)?;
    let _session = state.sessions.get_session(&token).await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    if let Ok(path) = crate::config::get_upload_staging_path(&query.upload_id) {
        let _ = tokio::fs::remove_file(path).await;
    }
    Ok(())
}

async fn api_download(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<DownloadQuery>,
    req: Request,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let inline = is_truthy_param(&query.inline);
    serve_file_response(state, headers, &query.id, &query.name, inline, query.token, req).await
}

async fn api_download_by_path(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    AxumPath((id, name)): AxumPath<(String, String)>,
    Query(query): Query<FilePathQuery>,
    req: Request,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let inline = is_truthy_param(&query.inline);
    serve_file_response(state, headers, &id, &name, inline, query.token, req).await
}

async fn serve_file_response(
    state: Arc<AppState>,
    headers: axum::http::HeaderMap,
    id: &str,
    name: &str,
    inline: bool,
    token_param: Option<String>,
    req: Request,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let token = extract_token(&headers)
        .or_else(|e| token_param.filter(|t| !t.is_empty()).ok_or(e))?;
    let session = state
        .sessions
        .get_session(&token)
        .await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let cache_path = session
        .sync_engine
        .ensure_cached(&session.fs, id)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, e))?;

    let safe_name = std::path::Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .replace('"', "");

    let mime_str = crate::config::mime_type_for_name(&safe_name);
    let disp_kind = if inline { "inline" } else { "attachment" };
    let encoded_name = crate::config::encode_rfc5987(&safe_name);
    let disposition = format!(
        "{}; filename=\"{}\"; filename*=UTF-8''{}",
        disp_kind, safe_name, encoded_name
    );

    let mut res = ServeFile::new(&cache_path)
        .try_call(req)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if res.status().is_success() {
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime_str));
        res.headers_mut().insert(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        if let Ok(disp_val) = HeaderValue::from_str(&disposition) {
            res.headers_mut().insert(header::CONTENT_DISPOSITION, disp_val);
        }
    }

    Ok(res)
}

async fn api_get_thumbnail(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ThumbnailQuery>,
    req: Request,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let token = extract_token(&headers)
        .or_else(|e| query.token.filter(|t| !t.is_empty()).ok_or(e))?;
    let session = state
        .sessions
        .get_session(&token)
        .await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    let thumb_path = session
        .sync_engine
        .ensure_thumbnail(&session.fs, &id, &query.name)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, e))?;

    let mut res = ServeFile::new(&thumb_path)
        .try_call(req)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if res.status().is_success() {
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=604800"),
        );
    }

    Ok(res)
}

async fn api_save_thumbnail(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<(), (StatusCode, String)> {
    let token = extract_token(&headers)?;
    let session = state
        .sessions
        .get_session(&token)
        .await
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid session".to_string()))?;

    session
        .sync_engine
        .save_thumbnail_bytes(&id, &body)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    Ok(())
}

fn extract_token(headers: &axum::http::HeaderMap) -> Result<String, (axum::http::StatusCode, String)> {
    headers.get("Authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer ").map(|s| s.to_string()))
        .ok_or((axum::http::StatusCode::UNAUTHORIZED, "Missing token".to_string()))
}

async fn api_auth_status(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Result<Json<AuthStatus>, (axum::http::StatusCode, String)> {
    if let Ok(token) = extract_token(&headers) {
        let is_auth = state.sessions.get_session(&token).await.is_some();
        Ok(Json(AuthStatus { authorized: is_auth }))
    } else {
        Ok(Json(AuthStatus { authorized: false }))
    }
}

async fn api_auth_send_code(State(state): State<Arc<AppState>>, Json(req): Json<AuthPhoneRequest>) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    state.sessions
        .start_login(&req.phone)
        .await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;

    Ok(Json(serde_json::json!({ "requires_code": true })))
}

async fn api_auth_sign_in(State(state): State<Arc<AppState>>, Json(req): Json<AuthCodeRequest>) -> Result<Json<Option<String>>, (axum::http::StatusCode, String)> {
    let token_or_none = state.sessions
        .complete_sign_in(&req.phone, &req.code)
        .await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;

    Ok(Json(token_or_none))
}

async fn api_auth_check_password(State(state): State<Arc<AppState>>, Json(req): Json<AuthPasswordRequest>) -> Result<Json<String>, (axum::http::StatusCode, String)> {
    let session_token = state.sessions
        .complete_password(&req.phone, &req.password)
        .await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;

    Ok(Json(session_token))
}

async fn api_auth_logout(State(state): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Result<(), (axum::http::StatusCode, String)> {
    if let Ok(token) = extract_token(&headers) {
        state.sessions.remove_session(&token).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_truthy_param;

    #[test]
    fn test_is_truthy_param() {
        assert!(is_truthy_param(&Some("1".to_string())));
        assert!(is_truthy_param(&Some("true".to_string())));
        assert!(is_truthy_param(&Some(" TRUE ".to_string())));
        assert!(!is_truthy_param(&Some("0".to_string())));
        assert!(!is_truthy_param(&Some("false".to_string())));
        assert!(!is_truthy_param(&None));
    }
}
