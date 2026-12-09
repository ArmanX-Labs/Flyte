use rusqlite::{Connection, Result as RusqliteResult, params, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use super::node::{
    MetadataSnapshot, Node, NodeId, NodeType, SnapshotStorageObject, SnapshotTombstone,
};

pub struct MetadataDb {
    conn: Connection,
}

impl MetadataDb {
    pub fn new(db_path: impl AsRef<Path>) -> RusqliteResult<Self> {
        let conn = Connection::open(db_path)?;
        let mut db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    pub fn new_in_memory() -> RusqliteResult<Self> {
        let conn = Connection::open_in_memory()?;
        let mut db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&mut self) -> RusqliteResult<()> {
        // SQLite pragmas for production performance, concurrency, and reliability
        let _ = self.conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;"
        );

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS nodes (
                id TEXT PRIMARY KEY,
                parent_id TEXT,
                name TEXT NOT NULL,
                node_type TEXT NOT NULL,
                size INTEGER NOT NULL,
                hash TEXT NOT NULL,
                version INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                modified_at TEXT NOT NULL,
                trashed_at TEXT
            )",
            [],
        )?;

        // Migration: Add trashed_at column to existing databases if missing
        let has_trashed_at = {
            let mut stmt = self.conn.prepare("PRAGMA table_info(nodes)")?;
            let mut rows = stmt.query([])?;
            let mut found = false;
            while let Some(row) = rows.next()? {
                let col_name: String = row.get(1)?;
                if col_name == "trashed_at" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_trashed_at {
            self.conn.execute("ALTER TABLE nodes ADD COLUMN trashed_at TEXT", [])?;
        }

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS storage_objects (
                node_id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                remote_id TEXT NOT NULL,
                size INTEGER NOT NULL,
                hash TEXT NOT NULL,
                FOREIGN KEY(node_id) REFERENCES nodes(id) ON DELETE CASCADE
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS local_objects (
                node_id TEXT,
                device_id TEXT NOT NULL,
                local_path TEXT NOT NULL,
                state TEXT NOT NULL,
                PRIMARY KEY (node_id, device_id),
                FOREIGN KEY(node_id) REFERENCES nodes(id) ON DELETE CASCADE
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS tombstones (
                node_id TEXT PRIMARY KEY,
                deleted_at TEXT NOT NULL
            )",
            [],
        )?;

        // Migration: Convert legacy BLOB UUIDs to TEXT strings
        let mut to_update = Vec::new();
        {
            let mut stmt = self.conn.prepare("SELECT rowid, id, parent_id FROM nodes WHERE typeof(id) = 'blob' OR typeof(parent_id) = 'blob'")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                
                let id_str = match row.get_ref(1)? {
                    rusqlite::types::ValueRef::Blob(b) => Some(uuid::Uuid::from_slice(b).unwrap().to_string()),
                    _ => None,
                };
                
                let parent_id_str = match row.get_ref(2)? {
                    rusqlite::types::ValueRef::Blob(b) => Some(uuid::Uuid::from_slice(b).unwrap().to_string()),
                    _ => None,
                };
                
                to_update.push((rowid, id_str, parent_id_str));
            }
        }

        if !to_update.is_empty() {
            self.conn.execute("PRAGMA foreign_keys = OFF", [])?;
            for (rowid, id_str, parent_id_str) in to_update {
                if let Some(id) = id_str {
                    // Update child tables if they had the blob
                    self.conn.execute("UPDATE storage_objects SET node_id = ?1 WHERE typeof(node_id) = 'blob' AND node_id = (SELECT id FROM nodes WHERE rowid = ?2)", params![id.clone(), rowid]).ok();
                    self.conn.execute("UPDATE local_objects SET node_id = ?1 WHERE typeof(node_id) = 'blob' AND node_id = (SELECT id FROM nodes WHERE rowid = ?2)", params![id.clone(), rowid]).ok();
                    self.conn.execute("UPDATE nodes SET id = ?1 WHERE rowid = ?2", params![id, rowid])?;
                }
                if let Some(pid) = parent_id_str {
                    self.conn.execute("UPDATE nodes SET parent_id = ?1 WHERE rowid = ?2", params![pid, rowid])?;
                }
            }
            self.conn.execute("PRAGMA foreign_keys = ON", [])?;
        }

        Ok(())
    }

    pub fn insert_node(&self, node: &Node) -> RusqliteResult<()> {
        let node_type_str = match node.node_type {
            NodeType::File => "File",
            NodeType::Directory => "Directory",
        };

        self.conn.execute(
            "INSERT INTO nodes (id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                node.id.to_string(),
                node.parent_id.map(|u| u.to_string()),
                node.name,
                node_type_str,
                node.size as i64,
                node.hash,
                node.version as i64,
                node.created_at.to_rfc3339(),
                node.modified_at.to_rfc3339(),
                node.trashed_at.map(|dt| dt.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    pub fn get_node(&self, id: &NodeId) -> RusqliteResult<Option<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes WHERE id = ?1"
        )?;

        stmt.query_row(params![id.to_string()], |row| Self::map_node_row(row)).optional()
    }
    
    pub fn get_node_by_parent_and_name(&self, parent_id: Option<NodeId>, name: &str) -> RusqliteResult<Option<Node>> {
        if let Some(pid) = parent_id {
            let mut stmt = self.conn.prepare(
                "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes WHERE parent_id = ?1 AND name = ?2 AND trashed_at IS NULL"
            )?;
            stmt.query_row(params![pid.to_string(), name], |row| Self::map_node_row(row)).optional()
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes WHERE parent_id IS NULL AND name = ?1 AND trashed_at IS NULL"
            )?;
            stmt.query_row(params![name], |row| Self::map_node_row(row)).optional()
        }
    }

    fn parse_uuid_value(val: rusqlite::types::ValueRef<'_>, col: usize) -> RusqliteResult<NodeId> {
        match val {
            rusqlite::types::ValueRef::Text(t) => {
                let s = std::str::from_utf8(t).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
                })?;
                uuid::Uuid::parse_str(s).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
                })
            }
            rusqlite::types::ValueRef::Blob(b) => uuid::Uuid::from_slice(b).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Blob, Box::new(e))
            }),
            other => Err(rusqlite::Error::InvalidColumnType(
                col,
                "uuid".to_string(),
                other.data_type(),
            )),
        }
    }

    fn map_node_row(row: &rusqlite::Row) -> RusqliteResult<Node> {
        let node_type_str: String = row.get(3)?;
        let node_type = if node_type_str == "Directory" {
            NodeType::Directory
        } else {
            NodeType::File
        };

        let size_i64: i64 = row.get(4)?;
        let version_i64: i64 = row.get(6)?;

        let id_uuid = Self::parse_uuid_value(row.get_ref(0)?, 0)?;
        let parent_id_uuid = match row.get_ref(1)? {
            rusqlite::types::ValueRef::Null => None,
            val => Some(Self::parse_uuid_value(val, 1)?),
        };

        let created_at_str: String = row.get(7)?;
        let modified_at_str: String = row.get(8)?;
        let trashed_at_str: Option<String> = row.get(9)?;

        let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e)))?
            .with_timezone(&chrono::Utc);
        let modified_at = chrono::DateTime::parse_from_rfc3339(&modified_at_str)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(e)))?
            .with_timezone(&chrono::Utc);
        let trashed_at = match trashed_at_str {
            Some(s) => Some(
                chrono::DateTime::parse_from_rfc3339(&s)
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e)))?
                    .with_timezone(&chrono::Utc),
            ),
            None => None,
        };

        Ok(Node {
            id: id_uuid,
            parent_id: parent_id_uuid,
            name: row.get(2)?,
            node_type,
            size: size_i64 as u64,
            hash: row.get(5)?,
            version: version_i64 as u64,
            created_at,
            modified_at,
            trashed_at,
        })
    }

    pub fn get_children(&self, parent_id: &NodeId) -> RusqliteResult<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes WHERE parent_id = ?1 AND trashed_at IS NULL ORDER BY node_type DESC, name COLLATE NOCASE ASC"
        )?;

        let node_iter = stmt.query_map(params![parent_id.to_string()], |row| Self::map_node_row(row))?;

        let mut children = Vec::new();
        for node in node_iter {
            children.push(node?);
        }
        Ok(children)
    }

    pub fn update_node(&self, node: &Node) -> RusqliteResult<()> {
        let node_type_str = match node.node_type {
            NodeType::File => "File",
            NodeType::Directory => "Directory",
        };

        self.conn.execute(
            "UPDATE nodes SET parent_id = ?2, name = ?3, node_type = ?4, size = ?5, hash = ?6, version = ?7, modified_at = ?8, trashed_at = ?9 WHERE id = ?1",
            params![
                node.id.to_string(),
                node.parent_id.map(|u| u.to_string()),
                node.name,
                node_type_str,
                node.size as i64,
                node.hash,
                node.version as i64,
                node.modified_at.to_rfc3339(),
                node.trashed_at.map(|dt| dt.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    pub fn trash_node(&self, id: &NodeId, trashed_at: &chrono::DateTime<chrono::Utc>) -> RusqliteResult<()> {
        let ts = trashed_at.to_rfc3339();
        self.conn.execute(
            "UPDATE nodes SET trashed_at = ?2, modified_at = ?2 WHERE id = ?1",
            params![id.to_string(), ts],
        )?;
        Ok(())
    }

    pub fn restore_node(&self, id: &NodeId, parent_id: &NodeId, now: &chrono::DateTime<chrono::Utc>) -> RusqliteResult<()> {
        self.conn.execute(
            "UPDATE nodes SET trashed_at = NULL, parent_id = ?2, modified_at = ?3 WHERE id = ?1",
            params![id.to_string(), parent_id.to_string(), now.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_trashed_nodes(&self) -> RusqliteResult<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes WHERE trashed_at IS NOT NULL ORDER BY trashed_at DESC"
        )?;
        let node_iter = stmt.query_map([], |row| Self::map_node_row(row))?;
        let mut nodes = Vec::new();
        for node in node_iter {
            nodes.push(node?);
        }
        Ok(nodes)
    }

    /// Recursively collects all descendant node IDs (including `root_id`) and any Telegram `remote_id`s.
    pub fn collect_subtree_nodes_and_remote_ids(&self, root_id: &NodeId) -> RusqliteResult<(Vec<NodeId>, Vec<String>)> {
        let mut stack = vec![*root_id];
        let mut all_ids = Vec::new();
        let mut remote_ids = Vec::new();

        while let Some(current_id) = stack.pop() {
            if all_ids.contains(&current_id) {
                continue;
            }
            all_ids.push(current_id);

            if let Some(remote_id) = self.get_remote_id(&current_id)? {
                remote_ids.push(remote_id);
            }

            let mut stmt = self.conn.prepare("SELECT id FROM nodes WHERE parent_id = ?1")?;
            let mut rows = stmt.query(params![current_id.to_string()])?;
            while let Some(row) = rows.next()? {
                let child_id = Self::parse_uuid_value(row.get_ref(0)?, 0)?;
                stack.push(child_id);
            }
        }

        Ok((all_ids, remote_ids))
    }

    pub fn delete_nodes(&self, ids: &[NodeId]) -> RusqliteResult<()> {
        let now = chrono::Utc::now().to_rfc3339();
        for id in ids {
            let id_str = id.to_string();
            self.conn.execute(
                "INSERT OR REPLACE INTO tombstones (node_id, deleted_at) VALUES (?1, ?2)",
                params![id_str, now],
            )?;
            self.conn.execute("DELETE FROM nodes WHERE id = ?1", params![id_str])?;
        }
        Ok(())
    }

    pub fn export_snapshot(&self) -> RusqliteResult<MetadataSnapshot> {
        let mut nodes_stmt = self.conn.prepare(
            "SELECT id, parent_id, name, node_type, size, hash, version, created_at, modified_at, trashed_at FROM nodes"
        )?;
        let node_iter = nodes_stmt.query_map([], |row| Self::map_node_row(row))?;
        let mut nodes = Vec::new();
        for node in node_iter {
            nodes.push(node?);
        }

        let mut storage_stmt = self.conn.prepare(
            "SELECT node_id, provider, remote_id, size, hash FROM storage_objects"
        )?;
        let storage_iter = storage_stmt.query_map([], |row| {
            let id_uuid = Self::parse_uuid_value(row.get_ref(0)?, 0)?;
            let size_i64: i64 = row.get(3)?;
            Ok(SnapshotStorageObject {
                node_id: id_uuid,
                provider: row.get(1)?,
                remote_id: row.get(2)?,
                size: size_i64 as u64,
                hash: row.get(4)?,
            })
        })?;
        let mut storage_objects = Vec::new();
        for so in storage_iter {
            storage_objects.push(so?);
        }

        let mut tomb_stmt = self.conn.prepare("SELECT node_id, deleted_at FROM tombstones")?;
        let tomb_iter = tomb_stmt.query_map([], |row| {
            let id_uuid = Self::parse_uuid_value(row.get_ref(0)?, 0)?;
            let deleted_str: String = row.get(1)?;
            let deleted_at = chrono::DateTime::parse_from_rfc3339(&deleted_str)
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?
                .with_timezone(&chrono::Utc);
            Ok(SnapshotTombstone {
                node_id: id_uuid,
                deleted_at,
            })
        })?;
        let mut tombstones = Vec::new();
        for t in tomb_iter {
            tombstones.push(t?);
        }

        Ok(MetadataSnapshot {
            format_version: 1,
            updated_at: chrono::Utc::now(),
            nodes,
            storage_objects,
            tombstones,
        })
    }

    /// Merges a remote `MetadataSnapshot` into the local SQLite database using LWW semantics.
    /// Returns `(local_changed, remote_needs_update)`.
    pub fn merge_snapshot(
        &mut self,
        local_root_id: NodeId,
        remote: &MetadataSnapshot,
    ) -> RusqliteResult<(bool, bool)> {
        let mut local_changed = false;
        let current = self.export_snapshot()?;

        let mut local_nodes: HashMap<NodeId, Node> = current.nodes.into_iter().map(|n| (n.id, n)).collect();
        let local_storage: HashMap<NodeId, SnapshotStorageObject> =
            current.storage_objects.into_iter().map(|s| (s.node_id, s)).collect();
        let mut local_tombstones: HashMap<NodeId, chrono::DateTime<chrono::Utc>> =
            current.tombstones.into_iter().map(|t| (t.node_id, t.deleted_at)).collect();

        let remote_root_id = remote
            .nodes
            .iter()
            .find(|n| n.parent_id.is_none() && n.name == "/")
            .map(|n| n.id);

        // 1. Apply remote tombstones
        for rt in &remote.tombstones {
            if rt.node_id == local_root_id || Some(rt.node_id) == remote_root_id {
                continue;
            }
            let existing_tomb = local_tombstones.get(&rt.node_id).copied();
            if existing_tomb.map(|dt| rt.deleted_at > dt).unwrap_or(true) {
                self.conn.execute(
                    "INSERT OR REPLACE INTO tombstones (node_id, deleted_at) VALUES (?1, ?2)",
                    params![rt.node_id.to_string(), rt.deleted_at.to_rfc3339()],
                )?;
                local_tombstones.insert(rt.node_id, rt.deleted_at);
                local_changed = true;
            }
            if let Some(ln) = local_nodes.get(&rt.node_id) {
                if ln.modified_at <= rt.deleted_at {
                    self.delete_node(&rt.node_id)?;
                    local_nodes.remove(&rt.node_id);
                    local_changed = true;
                }
            }
        }

        // 2. Order remote nodes parents-first via BFS from remote_root_id
        let mut children_map: HashMap<Option<NodeId>, Vec<&Node>> = HashMap::new();
        for rn in &remote.nodes {
            if Some(rn.id) == remote_root_id {
                continue;
            }
            children_map.entry(rn.parent_id).or_default().push(rn);
        }

        let mut ordered_nodes: Vec<&Node> = Vec::new();
        let mut visited: HashSet<NodeId> = HashSet::new();
        let mut queue = Vec::new();
        if let Some(rr) = remote_root_id {
            queue.push(Some(rr));
        }
        while let Some(pid) = queue.pop() {
            if let Some(children) = children_map.get(&pid) {
                for child in children {
                    if visited.insert(child.id) {
                        ordered_nodes.push(child);
                        if child.node_type == NodeType::Directory {
                            queue.push(Some(child.id));
                        }
                    }
                }
            }
        }
        for rn in &remote.nodes {
            if Some(rn.id) != remote_root_id && visited.insert(rn.id) {
                ordered_nodes.push(rn);
            }
        }

        let mut id_remap: HashMap<NodeId, NodeId> = HashMap::new();
        if let Some(rr) = remote_root_id {
            id_remap.insert(rr, local_root_id);
        }

        // 3. Merge remote nodes into local
        for rn in ordered_nodes {
            if let Some(deleted_at) = local_tombstones.get(&rn.id) {
                if *deleted_at >= rn.modified_at {
                    continue;
                }
            }

            let target_parent = rn
                .parent_id
                .map(|p| id_remap.get(&p).copied().unwrap_or(p))
                .or(Some(local_root_id));
            let resolved_parent = match target_parent {
                Some(pid) if local_nodes.contains_key(&pid) => Some(pid),
                _ => Some(local_root_id),
            };

            if let Some(local_existing) = local_nodes.get(&rn.id) {
                let is_newer = rn.modified_at > local_existing.modified_at
                    || (rn.modified_at == local_existing.modified_at && rn.version > local_existing.version);
                if is_newer {
                    let mut updated = rn.clone();
                    updated.parent_id = resolved_parent;
                    self.update_node(&updated)?;
                    local_nodes.insert(updated.id, updated);
                    local_changed = true;
                }
            } else {
                let mut node_to_insert = rn.clone();
                node_to_insert.parent_id = resolved_parent;

                if node_to_insert.trashed_at.is_none() {
                    if let Some(conflict) = self.get_node_by_parent_and_name(resolved_parent, &node_to_insert.name)? {
                        if conflict.node_type == NodeType::Directory && node_to_insert.node_type == NodeType::Directory {
                            id_remap.insert(node_to_insert.id, conflict.id);
                            continue;
                        }
                        if conflict.node_type == NodeType::File && conflict.hash == node_to_insert.hash {
                            id_remap.insert(node_to_insert.id, conflict.id);
                            continue;
                        }
                        node_to_insert.name = format!("{} (synced)", node_to_insert.name);
                    }
                }

                self.insert_node(&node_to_insert)?;
                self.conn.execute(
                    "DELETE FROM tombstones WHERE node_id = ?1",
                    params![node_to_insert.id.to_string()],
                )?;
                local_nodes.insert(node_to_insert.id, node_to_insert);
                local_changed = true;
            }
        }

        // 4. Merge remote storage_objects
        for so in &remote.storage_objects {
            let mapped_id = id_remap.get(&so.node_id).copied().unwrap_or(so.node_id);
            if !local_nodes.contains_key(&mapped_id) {
                continue;
            }
            let needs_insert = match local_storage.get(&mapped_id) {
                None => true,
                Some(existing) => existing.remote_id != so.remote_id && local_changed,
            };
            if needs_insert {
                self.conn.execute(
                    "INSERT OR REPLACE INTO storage_objects (node_id, provider, remote_id, size, hash)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        mapped_id.to_string(),
                        so.provider,
                        so.remote_id,
                        so.size as i64,
                        so.hash
                    ],
                )?;
                local_changed = true;
            }
        }

        // 5. Determine whether local contains anything newer/missing on remote
        let merged = self.export_snapshot()?;
        let remote_nodes_map: HashMap<NodeId, &Node> = remote
            .nodes
            .iter()
            .filter(|n| Some(n.id) != remote_root_id)
            .map(|n| (n.id, n))
            .collect();
        let remote_storage_ids: HashSet<NodeId> = remote
            .storage_objects
            .iter()
            .map(|s| id_remap.get(&s.node_id).copied().unwrap_or(s.node_id))
            .collect();
        let remote_tomb_ids: HashSet<NodeId> = remote.tombstones.iter().map(|t| t.node_id).collect();

        let mut remote_needs_update = !id_remap.is_empty()
            && merged.nodes.len().saturating_sub(1) != remote_nodes_map.len();

        if !remote_needs_update {
            for ln in &merged.nodes {
                if ln.id == local_root_id {
                    continue;
                }
                match remote_nodes_map.get(&ln.id) {
                    None => {
                        remote_needs_update = true;
                        break;
                    }
                    Some(rn) => {
                        if ln.modified_at > rn.modified_at
                            || (ln.modified_at == rn.modified_at && ln.version > rn.version)
                        {
                            remote_needs_update = true;
                            break;
                        }
                    }
                }
            }
        }
        if !remote_needs_update {
            if merged.storage_objects.iter().any(|s| !remote_storage_ids.contains(&s.node_id))
                || merged.tombstones.iter().any(|t| !remote_tomb_ids.contains(&t.node_id))
            {
                remote_needs_update = true;
            }
        }

        Ok((local_changed, remote_needs_update))
    }

    pub fn delete_node(&self, id: &NodeId) -> RusqliteResult<()> {
        self.conn.execute("DELETE FROM nodes WHERE id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn get_unsynced_files(&self) -> RusqliteResult<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.parent_id, n.name, n.node_type, n.size, n.hash, n.version, n.created_at, n.modified_at, n.trashed_at 
             FROM nodes n 
             LEFT JOIN storage_objects s ON n.id = s.node_id 
             WHERE n.node_type = 'File' AND n.trashed_at IS NULL AND s.node_id IS NULL"
        )?;

        let node_iter = stmt.query_map([], |row| Self::map_node_row(row))?;

        let mut unsynced = Vec::new();
        for node in node_iter {
            unsynced.push(node?);
        }
        Ok(unsynced)
    }

    pub fn mark_file_as_synced(&self, node_id: &NodeId, remote_id: &str, size: u64, hash: &str) -> RusqliteResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO storage_objects (node_id, provider, remote_id, size, hash) 
             VALUES (?1, 'Telegram', ?2, ?3, ?4)",
            params![node_id.to_string(), remote_id, size as i64, hash],
        )?;

        self.conn.execute(
            "INSERT OR REPLACE INTO local_objects (node_id, device_id, local_path, state) 
             VALUES (?1, 'laptop-1', '', 'Cached')",
            params![node_id.to_string()],
        )?;

        Ok(())
    }

    pub fn get_remote_id(&self, node_id: &NodeId) -> RusqliteResult<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT remote_id FROM storage_objects WHERE node_id = ?1")?;
        let mut rows = stmt.query(params![node_id.to_string()])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }
}
