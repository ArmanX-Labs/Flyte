use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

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
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&cache_path) {
                let _ = f.set_modified(SystemTime::now());
            }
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
        self.prune_cache(fs_mutex, Some(id));
        Ok(cache_path)
    }

    /// Returns a cached 360px JPEG thumbnail path, generating one lazily for raster images.
    pub async fn ensure_thumbnail(
        &self,
        fs_mutex: &Mutex<FileSystem>,
        id: &str,
        fallback_name: &str,
    ) -> Result<PathBuf, String> {
        let thumb_path = crate::config::get_thumbnail_path(id)?;
        if thumb_path.exists() {
            return Ok(thumb_path);
        }

        let node_uuid = uuid::Uuid::parse_str(id).map_err(|e| e.to_string())?;
        let (node_name, node_size) = {
            let fs = fs_mutex.lock().unwrap();
            let node = fs
                .db()
                .get_node(&node_uuid)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Item not found".to_string())?;
            (node.name, node.size)
        };

        let effective_name = if node_name.is_empty() { fallback_name } else { node_name.as_str() };
        if !is_raster_thumbnail_supported(effective_name) {
            return Err("Thumbnail not generated yet".to_string());
        }

        let cache_path = crate::config::get_cache_path(id);
        const MAX_LAZY_IMAGE_BYTES: u64 = 35 * 1024 * 1024;
        if !cache_path.exists() && node_size > MAX_LAZY_IMAGE_BYTES {
            return Err("Image too large for automatic background thumbnail".to_string());
        }

        let source_path = self.ensure_cached(fs_mutex, id).await?;
        let target_path = thumb_path.clone();

        tokio::task::spawn_blocking(move || generate_jpeg_thumbnail(&source_path, &target_path))
            .await
            .map_err(|e| e.to_string())??;

        Ok(thumb_path)
    }

    /// Saves client-rendered JPEG thumbnail bytes cleanly for PDFs, videos, or HEIC images.
    pub async fn save_thumbnail_bytes(&self, id: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        if bytes.is_empty() || bytes.len() > 1024 * 1024 {
            return Err("Thumbnail payload must be between 1 byte and 1 MB".to_string());
        }
        let thumb_path = crate::config::get_thumbnail_path(id)?;
        if let Some(parent) = thumb_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }
        let tmp_path = thumb_path.with_extension(format!("tmp_{}", uuid::Uuid::new_v4()));
        tokio::fs::write(&tmp_path, bytes)
            .await
            .map_err(|e| e.to_string())?;
        tokio::fs::rename(&tmp_path, &thumb_path)
            .await
            .map_err(|e| e.to_string())?;
        Ok(thumb_path)
    }

    /// Removes stale `upload_*` staging files (>24h old) and evicts oldest synced cache files
    /// until cache size fits under `get_cache_max_bytes()`. Unsynced files and `protected_id` are never evicted.
    pub fn prune_cache(&self, fs_mutex: &Mutex<FileSystem>, protected_id: Option<&str>) {
        let cache_dir = crate::config::get_cache_dir();
        let max_bytes = crate::config::get_cache_max_bytes();
        let fs = fs_mutex.lock().unwrap();
        prune_cache_dir(&cache_dir, max_bytes, protected_id, |uuid| {
            matches!(fs.db().get_remote_id(uuid), Ok(Some(_)))
        });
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

fn is_raster_thumbnail_supported(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "jpg" | "jpeg" | "png")
}

fn generate_jpeg_thumbnail(source_path: &Path, dest_path: &Path) -> Result<(), String> {
    let img = image::open(source_path).map_err(|e| format!("Failed to decode image: {}", e))?;
    let thumb = img.thumbnail(360, 360).to_rgb8();
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp_path = dest_path.with_extension(format!("tmp_{}", uuid::Uuid::new_v4()));
    let write_res = image::DynamicImage::ImageRgb8(thumb)
        .save_with_format(&tmp_path, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Failed to encode thumbnail: {}", e));
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    std::fs::rename(&tmp_path, dest_path).map_err(|e| e.to_string())
}

fn prune_cache_dir<F>(cache_dir: &Path, max_bytes: Option<u64>, protected_id: Option<&str>, is_synced: F)
where
    F: Fn(&uuid::Uuid) -> bool,
{
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };

    let now = SystemTime::now();
    let stale_staging_age = Duration::from_secs(24 * 60 * 60);
    let mut total_bytes: u64 = 0;
    let mut evictable: Vec<(PathBuf, u64, SystemTime)> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().to_string();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);

        if name.starts_with("upload_") {
            if let Ok(age) = now.duration_since(mtime) {
                if age > stale_staging_age {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
            }
            total_bytes = total_bytes.saturating_add(meta.len());
            continue;
        }

        let len = meta.len();
        total_bytes = total_bytes.saturating_add(len);

        if protected_id == Some(name.as_str()) {
            continue;
        }

        if let Ok(node_uuid) = uuid::Uuid::parse_str(&name) {
            if is_synced(&node_uuid) {
                evictable.push((path, len, mtime));
            }
        }
    }

    let Some(cap) = max_bytes else {
        return;
    };
    if total_bytes <= cap {
        return;
    }

    evictable.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in evictable {
        if total_bytes <= cap {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::prune_cache_dir;

    #[test]
    fn test_prune_cache_evicts_oldest_synced_only() {
        let temp_dir = std::env::temp_dir().join(format!("space_cache_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let synced_old = uuid::Uuid::new_v4();
        let synced_protected = uuid::Uuid::new_v4();
        let unsynced_id = uuid::Uuid::new_v4();

        std::fs::write(temp_dir.join(synced_old.to_string()), vec![1u8; 60]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(temp_dir.join(synced_protected.to_string()), vec![2u8; 60]).unwrap();
        std::fs::write(temp_dir.join(unsynced_id.to_string()), vec![3u8; 60]).unwrap();

        let protected_str = synced_protected.to_string();
        prune_cache_dir(&temp_dir, Some(120), Some(&protected_str), |id| *id != unsynced_id);

        assert!(!temp_dir.join(synced_old.to_string()).exists());
        assert!(temp_dir.join(synced_protected.to_string()).exists());
        assert!(temp_dir.join(unsynced_id.to_string()).exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
