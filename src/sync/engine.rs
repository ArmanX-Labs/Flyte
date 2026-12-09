use std::path::PathBuf;
use std::sync::Mutex;

use tokio::sync::Mutex as AsyncMutex;

use crate::provider::telegram::TelegramProvider;
use crate::vfs::db::MetadataDb;
use crate::vfs::filesystem::FileSystem;
use crate::vfs::node::{MetadataSnapshot, Node};

#[derive(Debug)]
pub enum SyncEvent {
    /// A file exists locally but is not on the remote (needs upload)
    NeedsUpload { node: Node },
    /// A file is on the remote but not cached locally (or changed remotely)
    NeedsDownload { node: Node },
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub pulled: bool,
    pub pushed: bool,
    pub local_changed: bool,
    pub node_count: usize,
}

pub struct SyncEngine {
    telegram: TelegramProvider,
    sync_lock: AsyncMutex<()>,
}

impl SyncEngine {
    pub fn new(telegram: TelegramProvider) -> Self {
        Self {
            telegram,
            sync_lock: AsyncMutex::new(()),
        }
    }

    pub fn telegram(&self) -> &TelegramProvider {
        &self.telegram
    }

    /// Scans the metadata database for files that have no corresponding StorageObject.
    pub fn scan_for_uploads(&self, db: &MetadataDb) -> Result<Vec<SyncEvent>, String> {
        let unsynced_nodes = db.get_unsynced_files().map_err(|e| e.to_string())?;

        let mut events = Vec::new();
        for node in unsynced_nodes {
            events.push(SyncEvent::NeedsUpload { node });
        }

        Ok(events)
    }

    /// Streams the file from local disk cache to Telegram and returns the remote ID.
    pub async fn process_upload(&self, node: &Node) -> Result<String, String> {
        println!("  [SyncEngine] Uploading file '{}' to Telegram...", node.name);

        let cache_path = crate::config::get_cache_path(&node.id.to_string());
        let remote_id = self.telegram.upload_file(&node.name, &cache_path).await?;

        println!("  [SyncEngine] Upload complete! Telegram File ID: {}", remote_id);
        Ok(remote_id)
    }

    pub async fn download_to_file(&self, remote_id: &str, dest_path: &str) -> Result<(), String> {
        let dest = std::path::Path::new(dest_path);
        if let Some(parent) = dest.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        self.telegram.download_to_file(remote_id, dest_path).await
    }

    /// Ensures the file for `id` exists in local disk cache, downloading from Telegram if needed.
    pub async fn ensure_cached(&self, fs_mutex: &Mutex<FileSystem>, id: &str) -> Result<PathBuf, String> {
        let cache_path = crate::config::get_cache_path(id);
        if cache_path.exists() {
            return Ok(cache_path);
        }

        let node_uuid = uuid::Uuid::parse_str(id).map_err(|e| e.to_string())?;
        let remote_id = {
            let fs = fs_mutex.lock().unwrap();
            fs.db()
                .get_remote_id(&node_uuid)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "File is not synced to cloud yet!".to_string())?
        };

        let cache_path_str = cache_path.to_string_lossy().to_string();
        self.download_to_file(&remote_id, &cache_path_str).await?;
        Ok(cache_path)
    }

    pub async fn delete_remote_files(&self, remote_ids: &[String]) -> Result<(), String> {
        self.telegram.delete_messages(remote_ids).await
    }

    /// Pulls the latest metadata snapshot from Telegram Saved Messages, merges it with local SQLite,
    /// and pushes an updated snapshot back if local contains changes or no remote snapshot exists.
    pub async fn sync_metadata(&self, fs_mutex: &Mutex<FileSystem>) -> Result<SyncReport, String> {
        let _guard = self.sync_lock.lock().await;

        let (old_msg_ids, remote_bytes) = self.telegram.fetch_latest_metadata_snapshot().await?;
        let pulled = remote_bytes.is_some();

        let (local_changed, should_push, payload_opt, node_count) = {
            let mut fs = fs_mutex.lock().unwrap();
            let (local_changed, should_push) = if let Some(bytes) = remote_bytes {
                match serde_json::from_slice::<MetadataSnapshot>(&bytes) {
                    Ok(remote_snap) => fs.merge_snapshot(&remote_snap)?,
                    Err(e) => {
                        eprintln!("Warning: ignoring corrupt remote metadata snapshot: {}", e);
                        (false, true)
                    }
                }
            } else {
                // No snapshot on Telegram yet; push if we have any non-root entries or tombstones
                let local_snap = fs.export_snapshot()?;
                let has_data = local_snap.nodes.len() > 1 || !local_snap.tombstones.is_empty();
                (false, has_data)
            };

            let merged_snap = fs.export_snapshot()?;
            let count = merged_snap.nodes.len().saturating_sub(1);
            let payload = if should_push {
                Some(serde_json::to_vec(&merged_snap).map_err(|e| e.to_string())?)
            } else {
                None
            };

            (local_changed, should_push, payload, count)
        };

        if let Some(json_bytes) = payload_opt {
            self.telegram.push_metadata_snapshot(json_bytes, &old_msg_ids).await?;
        }

        Ok(SyncReport {
            pulled,
            pushed: should_push,
            local_changed,
            node_count,
        })
    }
}
