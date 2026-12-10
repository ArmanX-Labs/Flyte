use std::sync::Arc;
use tauri::State;

use crate::session;
use crate::sync;
use crate::vfs::node::{FolderEntry, Node};
use crate::AppState;

#[tauri::command]
async fn auth_status(token: String, state: State<'_, Arc<AppState>>) -> Result<bool, String> {
    Ok(state.sessions.get_session(&token).await.is_some())
}

#[tauri::command]
async fn auth_send_code(phone: String, state: State<'_, Arc<AppState>>) -> Result<serde_json::Value, String> {
    state.sessions.start_login(&phone).await?;
    Ok(serde_json::json!({ "requires_code": true }))
}

#[tauri::command]
async fn auth_sign_in(phone: String, code: String, state: State<'_, Arc<AppState>>) -> Result<Option<String>, String> {
    state.sessions.complete_sign_in(&phone, &code).await
}

#[tauri::command]
async fn auth_check_password(phone: String, password: String, state: State<'_, Arc<AppState>>) -> Result<String, String> {
    state.sessions.complete_password(&phone, &password).await
}

#[tauri::command]
async fn auth_logout(token: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.sessions.remove_session(&token).await;
    Ok(())
}

#[tauri::command]
async fn list_directory(token: String, path: String, state: State<'_, Arc<AppState>>) -> Result<Vec<Node>, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let fs = session.fs.lock().unwrap();
    fs.list(&path).map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_folder(token: String, path: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    {
        let mut fs = session.fs.lock().unwrap();
        fs.mkdir(&path).map_err(|e| e.to_string())?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn delete_item(token: String, path: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    {
        let mut fs = session.fs.lock().unwrap();
        fs.delete(&path).map_err(|e| e.to_string())?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn rename_item(token: String, path: String, new_name: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    {
        let mut fs = session.fs.lock().unwrap();
        fs.rename(&path, &new_name)?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn move_item(token: String, source_path: String, dest_parent_path: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    {
        let mut fs = session.fs.lock().unwrap();
        fs.move_node(&source_path, &dest_parent_path)?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn list_folders(token: String, state: State<'_, Arc<AppState>>) -> Result<Vec<FolderEntry>, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let fs = session.fs.lock().unwrap();
    fs.list_all_folders()
}

#[tauri::command]
async fn list_trash(token: String, state: State<'_, Arc<AppState>>) -> Result<Vec<Node>, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let fs = session.fs.lock().unwrap();
    fs.list_trash()
}

#[tauri::command]
async fn restore_item(token: String, id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let node_id = uuid::Uuid::parse_str(&id).map_err(|e| e.to_string())?;
    {
        let mut fs = session.fs.lock().unwrap();
        fs.restore(&node_id)?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn delete_permanently(token: String, id: String, delete_remote: bool, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let node_id = uuid::Uuid::parse_str(&id).map_err(|e| e.to_string())?;
    let remote_ids = {
        let fs = session.fs.lock().unwrap();
        let (_, remotes) = fs.db().collect_subtree_nodes_and_remote_ids(&node_id).map_err(|e| e.to_string())?;
        remotes
    };
    if delete_remote && !remote_ids.is_empty() {
        session.sync_engine.delete_remote_files(&remote_ids).await?;
    }
    {
        let mut fs = session.fs.lock().unwrap();
        fs.prepare_permanent_delete(&node_id)?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn empty_trash(token: String, delete_remote: bool, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let remote_ids = {
        let fs = session.fs.lock().unwrap();
        let trashed = fs.list_trash()?;
        let mut all_remotes = Vec::new();
        for node in trashed {
            let (_, mut remotes) = fs.db().collect_subtree_nodes_and_remote_ids(&node.id).map_err(|e| e.to_string())?;
            all_remotes.append(&mut remotes);
        }
        all_remotes
    };
    if delete_remote && !remote_ids.is_empty() {
        session.sync_engine.delete_remote_files(&remote_ids).await?;
    }
    {
        let mut fs = session.fs.lock().unwrap();
        fs.prepare_empty_trash()?;
    }
    session::spawn_background_sync(session);
    Ok(())
}

#[tauri::command]
async fn sync_now(token: String, state: State<'_, Arc<AppState>>) -> Result<sync::engine::SyncReport, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    session.sync_engine.sync_metadata(&session.fs).await
}

async fn materialize_preview_file(
    session: &Arc<session::UserSession>,
    id: &str,
    name: &str,
) -> Result<std::path::PathBuf, String> {
    let cache_path = session.sync_engine.ensure_cached(&session.fs, id).await?;

    let safe_name = std::path::Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let temp_dir = std::env::temp_dir().join("flyte_preview");
    tokio::fs::create_dir_all(&temp_dir)
        .await
        .map_err(|e| e.to_string())?;

    let temp_file_path = temp_dir.join(format!("{}_{}", id, safe_name));
    if !temp_file_path.exists() {
        tokio::fs::copy(&cache_path, &temp_file_path)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(temp_file_path)
}

#[tauri::command]
async fn upload_physical_file(token: String, source_path: String, file_name: String, parent_path: String, state: State<'_, Arc<AppState>>) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;

    let cache_dir = crate::config::get_cache_dir();
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|e| e.to_string())?;
    let temp_path = cache_dir.join(format!("upload_{}", uuid::Uuid::new_v4()));

    let copy_result: Result<(u64, String), String> = async {
        let mut src = tokio::fs::File::open(&source_path)
            .await
            .map_err(|e| e.to_string())?;
        let mut dst = tokio::fs::File::create(&temp_path)
            .await
            .map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total_size: u64 = 0;

        loop {
            let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            hasher.update(&buf[..n]);
            total_size += n as u64;
        }
        dst.flush().await.map_err(|e| e.to_string())?;
        let hash_hex = hasher
            .finalize()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<String>();
        Ok((total_size, hash_hex))
    }
    .await;

    let (size, hash) = match copy_result {
        Ok(res) => res,
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(e);
        }
    };

    let node = {
        let mut fs = session.fs.lock().unwrap();
        let vfs_path = if parent_path == "/" {
            format!("/{}", file_name)
        } else {
            format!("{}/{}", parent_path, file_name)
        };
        match fs.commit_uploaded_file(&vfs_path, &temp_path, size, &hash) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&temp_path);
                return Err(e);
            }
        }
    };

    let remote_id = session.sync_engine.process_upload(&node).await?;

    {
        let fs = session.fs.lock().unwrap();
        fs.db()
            .mark_file_as_synced(&node.id, &remote_id, node.size, &node.hash)
            .map_err(|e| e.to_string())?;
    }
    session.sync_engine.prune_cache(&session.fs, Some(&node.id.to_string()));
    session::spawn_background_sync(session);

    Ok(node.id.to_string())
}

#[tauri::command]
async fn prepare_thumbnail(
    token: String,
    id: String,
    name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let thumb_path = session
        .sync_engine
        .ensure_thumbnail(&session.fs, &id, &name)
        .await?;
    Ok(thumb_path.to_string_lossy().to_string())
}

#[tauri::command]
async fn save_thumbnail(
    token: String,
    id: String,
    bytes: Vec<u8>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    session.sync_engine.save_thumbnail_bytes(&id, &bytes).await?;
    Ok(())
}

#[tauri::command]
async fn prepare_file_preview(
    token: String,
    id: String,
    name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let temp_file_path = materialize_preview_file(&session, &id, &name).await?;
    let mime_type = crate::config::mime_type_for_name(&name);
    let size = tokio::fs::metadata(&temp_file_path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);

    Ok(serde_json::json!({
        "path": temp_file_path.to_string_lossy().to_string(),
        "mimeType": mime_type,
        "size": size
    }))
}

#[tauri::command]
async fn read_text_preview(token: String, id: String, state: State<'_, Arc<AppState>>) -> Result<String, String> {
    use tokio::io::AsyncReadExt;

    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let cache_path = session.sync_engine.ensure_cached(&session.fs, &id).await?;

    let mut file = tokio::fs::File::open(&cache_path)
        .await
        .map_err(|e| e.to_string())?;
    const MAX_PREVIEW_BYTES: usize = 512 * 1024;
    let mut buf = vec![0u8; MAX_PREVIEW_BYTES + 1];
    let mut read_total = 0;
    while read_total < buf.len() {
        let n = file.read(&mut buf[read_total..]).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        read_total += n;
    }

    let truncated = read_total > MAX_PREVIEW_BYTES;
    let slice = if truncated {
        &buf[..MAX_PREVIEW_BYTES]
    } else {
        &buf[..read_total]
    };
    let mut text = String::from_utf8_lossy(slice).to_string();
    if truncated {
        text.push_str("\n\n--- Preview truncated at 512 KB ---");
    }
    Ok(text)
}

#[tauri::command]
async fn save_file_copy(
    token: String,
    id: String,
    dest_path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let cache_path = session.sync_engine.ensure_cached(&session.fs, &id).await?;
    tokio::fs::copy(&cache_path, &dest_path)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn open_file(token: String, id: String, name: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let session = state.sessions.get_session(&token).await.ok_or("Not logged in")?;
    let temp_file_path = materialize_preview_file(&session, &id, &name).await?;
    let path_str = temp_file_path.to_string_lossy().to_string();

    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg(&path_str).spawn().map_err(|e| e.to_string())?;

    #[cfg(target_os = "linux")]
    std::process::Command::new("xdg-open").arg(&path_str).spawn().map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    std::process::Command::new("cmd").args(["/C", "start", "", &path_str]).spawn().map_err(|e| e.to_string())?;

    Ok(())
}

pub fn run_tauri(state: Arc<AppState>) {
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            list_directory,
            create_folder,
            delete_item,
            rename_item,
            move_item,
            list_folders,
            list_trash,
            restore_item,
            delete_permanently,
            empty_trash,
            upload_physical_file,
            prepare_thumbnail,
            save_thumbnail,
            prepare_file_preview,
            read_text_preview,
            save_file_copy,
            open_file,
            sync_now,
            auth_status,
            auth_send_code,
            auth_sign_in,
            auth_check_password,
            auth_logout
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
