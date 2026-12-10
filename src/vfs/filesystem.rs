use chrono::Utc;
use super::node::{FolderEntry, MetadataSnapshot, Node, NodeId, NodeType};
use super::db::MetadataDb;
use uuid::Uuid;

fn validate_entry_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("Invalid file or folder name".to_string());
    }
    Ok(trimmed.to_string())
}

pub struct FileSystem {
    db: MetadataDb,
    root_id: NodeId,
}

impl FileSystem {
    pub fn new() -> Self {
        Self::new_in_memory().unwrap()
    }

    pub fn new_in_memory() -> Result<Self, String> {
        let db = MetadataDb::new_in_memory().map_err(|e| e.to_string())?;
        Self::init_with_db(db)
    }

    pub fn new_with_db(db_path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let db = MetadataDb::new(db_path).map_err(|e| e.to_string())?;
        Self::init_with_db(db)
    }

    fn init_with_db(db: MetadataDb) -> Result<Self, String> {
        let root_node_opt = db.get_node_by_parent_and_name(None, "/").map_err(|e| e.to_string())?;
        
        let root_id = if let Some(root_node) = root_node_opt {
            root_node.id
        } else {
            let now = Utc::now();
            let root = Node {
                id: Uuid::new_v4(),
                parent_id: None,
                name: "/".to_string(),
                node_type: NodeType::Directory,
                size: 0,
                hash: "".to_string(),
                version: 1,
                created_at: now,
                modified_at: now,
                trashed_at: None,
            };
            let id = root.id;
            db.insert_node(&root).map_err(|e| e.to_string())?;
            id
        };

        Ok(Self { db, root_id })
    }

    pub fn db(&self) -> &MetadataDb {
        &self.db
    }

    pub fn export_snapshot(&self) -> Result<MetadataSnapshot, String> {
        self.db.export_snapshot().map_err(|e| e.to_string())
    }

    pub fn merge_snapshot(&mut self, remote: &MetadataSnapshot) -> Result<(bool, bool), String> {
        self.db.merge_snapshot(self.root_id, remote).map_err(|e| e.to_string())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<NodeId, String> {

        let path = path.trim_matches('/');

        if path.is_empty(){
            return Err("Can't create Root Directory".to_string());
        }

        let mut components = path.rsplitn(2, '/');

        let name = validate_entry_name(components.next().unwrap())?;

        let parent_path = components.next().unwrap_or("");

        let parent_id = self.resolve_path(parent_path)?;

        let parent = self
            .db
            .get_node(&parent_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Parent directory is not found".to_string())?;

        if parent.node_type != NodeType::Directory{
            return Err("Parent is not a Directory".to_string())
        }
           // prevent duplicate
        let existing = self.db.get_node_by_parent_and_name(Some(parent_id), &name).map_err(|e| e.to_string())?;
        if existing.is_some() {
            return Err(format!("Already exists: {path}"))
        }

        let now = Utc::now();
        let node = Node {
            id: Uuid::new_v4(),
            parent_id: Some(parent_id),
            name,
            node_type: NodeType::Directory,
            size: 0,
            hash: "".to_string(),
            version: 1,
            created_at: now,
            modified_at: now,
            trashed_at: None,
        };

        let node_id = node.id;

        self.db.insert_node(&node).map_err(|e| e.to_string())?;
        

       Ok(node_id)
    }

    pub fn create_file(&mut self, path: &str) -> Result<NodeId, String> {
        let path = path.trim_matches('/');

        if path.is_empty(){
            return Err("Can't create Root Directory as a file".to_string());
        }

        let mut components = path.rsplitn(2, '/');
        let name = validate_entry_name(components.next().unwrap())?;
        let parent_path = components.next().unwrap_or("");

        let parent_id = self.resolve_path(parent_path)?;

        let parent = self
            .db
            .get_node(&parent_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Parent directory is not found".to_string())?;

        if parent.node_type != NodeType::Directory{
            return Err("Parent is not a directory".to_string())
        }
        
        // prevent duplicate
        let existing = self.db.get_node_by_parent_and_name(Some(parent_id), &name).map_err(|e| e.to_string())?;
        if existing.is_some() {
            return Err(format!("Already exists: {path}"))
        }

        let now = Utc::now();
        let node = Node {
            id: Uuid::new_v4(),
            parent_id: Some(parent_id),
            name,
            node_type: NodeType::File,
            size: 0,
            hash: "".to_string(),
            version: 1,
            created_at: now,
            modified_at: now,
            trashed_at: None,
        };

        let node_id = node.id;
        self.db.insert_node(&node).map_err(|e| e.to_string())?;
        
        Ok(node_id)
    }
    
    pub fn stat(&self, path: &str) -> Result<Node, String> {
        let node_id = self.resolve_path(path)?;
        self.db.get_node(&node_id).map_err(|e| e.to_string())?.ok_or_else(|| "Node not found".to_string())
    }

    pub fn list(&self, path: &str) -> Result<Vec<Node>, String> {
        let node_id = self.resolve_path(path)?;
        
        let node = self.db.get_node(&node_id).map_err(|e| e.to_string())?.ok_or_else(|| "Node not found".to_string())?;
        if node.node_type != NodeType::Directory {
            return Err("Not a directory".to_string());
        }

        self.db.get_children(&node_id).map_err(|e| e.to_string())
    }

    /// Moves an item (file or folder subtree) to Trash.
    pub fn delete(&mut self, path: &str) -> Result<(), String> {
        let node_id = self.resolve_path(path)?;

        if node_id == self.root_id {
            return Err("Cannot delete root directory".to_string());
        }

        self.db.trash_node(&node_id, &Utc::now()).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_trash(&self) -> Result<Vec<Node>, String> {
        self.db.list_trashed_nodes().map_err(|e| e.to_string())
    }

    pub fn restore(&mut self, id: &NodeId) -> Result<(), String> {
        let node = self
            .db
            .get_node(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Item not found".to_string())?;

        if node.trashed_at.is_none() {
            return Err("Item is not in Trash".to_string());
        }

        // Restore into original parent if it still exists and is active; otherwise restore to root "/"
        let target_parent_id = match node.parent_id {
            Some(pid) => match self.db.get_node(&pid).map_err(|e| e.to_string())? {
                Some(p) if p.trashed_at.is_none() && p.node_type == NodeType::Directory => pid,
                _ => self.root_id,
            },
            None => self.root_id,
        };

        let conflict = self
            .db
            .get_node_by_parent_and_name(Some(target_parent_id), &node.name)
            .map_err(|e| e.to_string())?;
        if conflict.is_some() {
            return Err(format!(
                "An active item named '{}' already exists in the destination folder",
                node.name
            ));
        }

        self.db
            .restore_node(id, &target_parent_id, &Utc::now())
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Permanently deletes a single node (or folder subtree) from SQLite and local cache,
    /// returning any Telegram `remote_id`s that should also be deleted remotely.
    pub fn prepare_permanent_delete(&mut self, id: &NodeId) -> Result<Vec<String>, String> {
        if *id == self.root_id {
            return Err("Cannot delete root directory".to_string());
        }

        let exists = self.db.get_node(id).map_err(|e| e.to_string())?.is_some();
        if !exists {
            return Err("Item not found".to_string());
        }

        let (node_ids, remote_ids) = self
            .db
            .collect_subtree_nodes_and_remote_ids(id)
            .map_err(|e| e.to_string())?;

        self.db.delete_nodes(&node_ids).map_err(|e| e.to_string())?;

        for nid in &node_ids {
            let nid_str = nid.to_string();
            let cache_path = crate::config::get_cache_path(&nid_str);
            if cache_path.exists() {
                let _ = std::fs::remove_file(cache_path);
            }
            if let Ok(thumb_path) = crate::config::get_thumbnail_path(&nid_str) {
                if thumb_path.exists() {
                    let _ = std::fs::remove_file(thumb_path);
                }
            }
        }

        Ok(remote_ids)
    }

    /// Permanently deletes all items currently in Trash and returns their Telegram `remote_id`s.
    pub fn prepare_empty_trash(&mut self) -> Result<Vec<String>, String> {
        let trashed = self.db.list_trashed_nodes().map_err(|e| e.to_string())?;
        let mut all_remote_ids = Vec::new();
        for node in trashed {
            if self.db.get_node(&node.id).map_err(|e| e.to_string())?.is_some() {
                let mut remotes = self.prepare_permanent_delete(&node.id)?;
                all_remote_ids.append(&mut remotes);
            }
        }
        Ok(all_remote_ids)
    }

    /// Returns all active directories with their full virtual paths for the Move picker.
    pub fn list_all_folders(&self) -> Result<Vec<FolderEntry>, String> {
        let mut folders = vec![FolderEntry {
            id: self.root_id,
            path: "/".to_string(),
            name: "My Files".to_string(),
        }];

        let mut queue = vec![(self.root_id, String::new())];
        while let Some((parent_id, prefix)) = queue.pop() {
            let children = self.db.get_children(&parent_id).map_err(|e| e.to_string())?;
            for child in children {
                if child.node_type == NodeType::Directory {
                    let full_path = format!("{}/{}", prefix, child.name);
                    folders.push(FolderEntry {
                        id: child.id,
                        path: full_path.clone(),
                        name: child.name,
                    });
                    queue.push((child.id, full_path));
                }
            }
        }

        folders.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
        Ok(folders)
    }

    pub fn rename(&mut self, path: &str, new_name: &str) -> Result<(), String> {
        let new_name = validate_entry_name(new_name)?;
        let node_id = self.resolve_path(path)?;
        
        if node_id == self.root_id {
            return Err("Cannot rename root directory".to_string());
        }

        let mut node = self
            .db
            .get_node(&node_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Node not found".to_string())?;

        if node.name == new_name {
            return Ok(());
        }

        // Prevent duplicate names in the same parent directory
        let existing = self.db.get_node_by_parent_and_name(node.parent_id, &new_name).map_err(|e| e.to_string())?;
        if existing.is_some() {
            return Err(format!("A file or directory named '{}' already exists here", new_name));
        }

        node.name = new_name;
        node.modified_at = Utc::now();
        
        self.db.update_node(&node).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn move_node(&mut self, source_path: &str, dest_parent_path: &str) -> Result<(), String> {
        let source_id = self.resolve_path(source_path)?;
        
        if source_id == self.root_id {
            return Err("Cannot move root directory".to_string());
        }
        
        let dest_parent_id = self.resolve_path(dest_parent_path)?;
        
        let dest_parent = self.db.get_node(&dest_parent_id).map_err(|e| e.to_string())?.ok_or_else(|| "Destination parent not found".to_string())?;
        if dest_parent.node_type != NodeType::Directory {
            return Err("Destination is not a directory".to_string());
        }

        let mut node = self
            .db
            .get_node(&source_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Source node not found".to_string())?;

        if node.parent_id == Some(dest_parent_id) {
            return Ok(());
        }

        // Prevent duplicate names in the destination directory
        let existing = self.db.get_node_by_parent_and_name(Some(dest_parent_id), &node.name).map_err(|e| e.to_string())?;
        if existing.is_some() {
            return Err(format!("A file or directory named '{}' already exists in the destination", node.name));
        }

        // Prevent moving a directory into itself or its children
        let mut current_parent = Some(dest_parent_id);
        while let Some(parent_id) = current_parent {
            if parent_id == source_id {
                return Err("Cannot move a directory into itself or its descendants".to_string());
            }
            if let Some(parent_node) = self.db.get_node(&parent_id).map_err(|e| e.to_string())? {
                current_parent = parent_node.parent_id;
            } else {
                break;
            }
        }

        node.parent_id = Some(dest_parent_id);
        node.modified_at = Utc::now();
        
        self.db.update_node(&node).map_err(|e| e.to_string())?;
        Ok(())
    }
    
    pub fn resolve_path(&self, path: &str) -> Result<NodeId, String> {
        let path = path.trim_matches('/');

        if path.is_empty(){
            return Ok(self.root_id);
        }

        let mut current_id = self.root_id;

        for component in path.split('/') {
            let child = self.db.get_node_by_parent_and_name(Some(current_id), component).map_err(|e| e.to_string())?;
            if let Some(node) = child {
                current_id = node.id;
            } else {
                return Err(format!("path not found: {path}"));
            }
        }
        Ok(current_id)
    }

    pub fn exists(&self, path: &str) -> bool {
        self.resolve_path(path).is_ok() 
    }

    pub fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        use sha2::{Sha256, Digest};
        use std::fs;

        let node_id = self.resolve_path(path)?;
        let mut node = self.db.get_node(&node_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Node not found".to_string())?;
        
        if node.node_type != NodeType::File {
            return Err("Not a file".to_string());
        }

        // Write to local cache
        let cache_path = crate::config::get_cache_path(&node.id.to_string());
        if let Some(parent) = cache_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&cache_path, data).map_err(|e| e.to_string())?;

        // Update metadata
        node.size = data.len() as u64;
        let mut hasher = Sha256::new();
        hasher.update(data);
        let result = hasher.finalize();
        node.hash = result.iter().map(|b| format!("{:02x}", b)).collect::<String>();
        node.version += 1;
        node.modified_at = Utc::now();

        self.db.update_node(&node).map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Commits a pre-hashed temporary file into the VFS cache without buffering in RAM.
    pub fn commit_uploaded_file(
        &mut self,
        vfs_path: &str,
        temp_path: &std::path::Path,
        size: u64,
        hash: &str,
    ) -> Result<Node, String> {
        if !self.exists(vfs_path) {
            self.create_file(vfs_path)?;
        }

        let node_id = self.resolve_path(vfs_path)?;
        let mut node = self
            .db
            .get_node(&node_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Node not found".to_string())?;

        if node.node_type != NodeType::File {
            return Err("Not a file".to_string());
        }

        let cache_path = crate::config::get_cache_path(&node.id.to_string());
        if let Some(parent) = cache_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if std::fs::rename(temp_path, &cache_path).is_err() {
            std::fs::copy(temp_path, &cache_path).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(temp_path);
        }

        node.size = size;
        node.hash = hash.to_string();
        node.version += 1;
        node.modified_at = Utc::now();
        self.db.update_node(&node).map_err(|e| e.to_string())?;

        Ok(node)
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let node_id = self.resolve_path(path)?;
        
        let node = self.db.get_node(&node_id).map_err(|e| e.to_string())?.ok_or_else(|| "Node not found".to_string())?;
        if node.node_type != NodeType::File {
            return Err("Not a file".to_string());
        }

        // In a real system, we'd read from local cache or fetch from remote.
        // For the simulator, we just return empty bytes representing the "data".
        Ok(vec![0; node.size as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rename_move_trash_restore_and_permanent_delete() {
        let mut fs = FileSystem::new_in_memory().unwrap();
        fs.mkdir("/Docs").unwrap();
        fs.mkdir("/Archive").unwrap();
        let file_id = fs.create_file("/Docs/report.txt").unwrap();
        fs.db().mark_file_as_synced(&file_id, "12345", 10, "abc").unwrap();

        // Rename
        fs.rename("/Docs/report.txt", "final_report.txt").unwrap();
        assert_eq!(fs.list("/Docs").unwrap()[0].name, "final_report.txt");

        // Move
        fs.move_node("/Docs/final_report.txt", "/Archive").unwrap();
        assert!(fs.list("/Docs").unwrap().is_empty());
        assert_eq!(fs.list("/Archive").unwrap()[0].name, "final_report.txt");

        // Prevent moving folder into itself
        assert!(fs.move_node("/Archive", "/Archive").is_err());

        // Soft delete non-empty folder -> appears in Trash, hidden from "/"
        fs.delete("/Archive").unwrap();
        assert_eq!(fs.list("/").unwrap().len(), 1); // only /Docs
        let trashed = fs.list_trash().unwrap();
        assert_eq!(trashed.len(), 1);
        assert_eq!(trashed[0].name, "Archive");

        // Restore
        fs.restore(&trashed[0].id).unwrap();
        assert!(fs.list_trash().unwrap().is_empty());
        assert_eq!(fs.list("/Archive").unwrap()[0].name, "final_report.txt");

        // Permanent delete collects child remote_id and deletes subtree
        fs.delete("/Archive").unwrap();
        let archive_id = fs.list_trash().unwrap()[0].id;
        let remotes = fs.prepare_permanent_delete(&archive_id).unwrap();
        assert_eq!(remotes, vec!["12345".to_string()]);
        assert!(fs.list_trash().unwrap().is_empty());
        assert!(fs.db().get_node(&file_id).unwrap().is_none());
    }

    #[test]
    fn test_list_all_folders() {
        let mut fs = FileSystem::new_in_memory().unwrap();
        fs.mkdir("/Work").unwrap();
        fs.mkdir("/Work/2026").unwrap();
        fs.mkdir("/Personal").unwrap();
        fs.create_file("/Work/notes.txt").unwrap();

        let folders = fs.list_all_folders().unwrap();
        let paths: Vec<String> = folders.into_iter().map(|f| f.path).collect();
        assert_eq!(paths, vec!["/", "/Personal", "/Work", "/Work/2026"]);
    }

    #[test]
    fn test_cross_device_snapshot_merge() {
        let mut mac_fs = FileSystem::new_in_memory().unwrap();
        mac_fs.mkdir("/Photos").unwrap();
        let photo_id = mac_fs.create_file("/Photos/beach.jpg").unwrap();
        mac_fs.db().mark_file_as_synced(&photo_id, "msg-101", 2048, "hash1").unwrap();

        let mut ios_fs = FileSystem::new_in_memory().unwrap();
        ios_fs.mkdir("/Photos").unwrap();
        let doc_id = ios_fs.create_file("/notes.md").unwrap();
        ios_fs.db().mark_file_as_synced(&doc_id, "msg-202", 512, "hash2").unwrap();

        // Merge Mac -> iOS: different root IDs and same-named /Photos directory unify cleanly
        let mac_snap = mac_fs.export_snapshot().unwrap();
        let (local_changed, remote_needs_update) = ios_fs.merge_snapshot(&mac_snap).unwrap();
        assert!(local_changed);
        assert!(remote_needs_update); // iOS also has /notes.md that Mac doesn't have yet

        let ios_photos = ios_fs.list("/Photos").unwrap();
        assert_eq!(ios_photos.len(), 1);
        assert_eq!(ios_photos[0].name, "beach.jpg");
        assert_eq!(ios_fs.db().get_remote_id(&ios_photos[0].id).unwrap().as_deref(), Some("msg-101"));

        // Merge iOS -> Mac
        let ios_snap = ios_fs.export_snapshot().unwrap();
        let (mac_changed, _) = mac_fs.merge_snapshot(&ios_snap).unwrap();
        assert!(mac_changed);
        assert!(mac_fs.exists("/notes.md"));

        // Permanent delete tombstone on Mac propagates to iOS
        mac_fs.delete("/notes.md").unwrap();
        let note_node_id = mac_fs.list_trash().unwrap()[0].id;
        mac_fs.prepare_permanent_delete(&note_node_id).unwrap();

        let mac_snap_after_del = mac_fs.export_snapshot().unwrap();
        let (ios_changed_after_del, _) = ios_fs.merge_snapshot(&mac_snap_after_del).unwrap();
        assert!(ios_changed_after_del);
        assert!(!ios_fs.exists("/notes.md"));
    }
}