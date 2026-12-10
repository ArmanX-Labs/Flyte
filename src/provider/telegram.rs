use grammers_client::{Client, SignInError, message::InputMessage, tl};
use grammers_client::client::{LoginToken, PasswordToken};
use grammers_mtsender::{SenderPool, SenderPoolFatHandle};
use grammers_session::storages::SqliteSession;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Safe per-document ceiling below Telegram's 2,000 MiB standard file limit.
pub const MAX_SINGLE_PART_BYTES: u64 = 1_900 * 1024 * 1024;
const REMOTE_PARTS_PREFIX: &str = "parts:";

/// Expands a stored `remote_id` (`"123"` or `"parts:123,124"`) into individual Telegram message IDs.
pub fn parse_remote_ids(remote_id: &str) -> Vec<String> {
    let raw = remote_id.strip_prefix(REMOTE_PARTS_PREFIX).unwrap_or(remote_id);
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub struct TelegramProvider {
    api_id: i32,
    api_hash: String,
    client: Option<Client>,
    handle: Option<SenderPoolFatHandle>,
}

impl TelegramProvider {
    pub fn new(api_id: i32, api_hash: String) -> Self {
        Self {
            api_id,
            api_hash,
            client: None,
            handle: None,
        }
    }

    fn client(&self) -> Result<&Client, String> {
        self.client.as_ref().ok_or_else(|| "Telegram client not initialized".to_string())
    }

    pub async fn init(&mut self, session_file: &str) -> Result<(), String> {
        self.shutdown();

        let session = Arc::new(SqliteSession::open(session_file).await.map_err(|e| e.to_string())?);
        
        let SenderPool {
            runner,
            updates: _,
            handle,
        } = SenderPool::new(Arc::clone(&session), self.api_id);
        
        let client = Client::new(handle.clone());
        tokio::spawn(runner.run());

        self.client = Some(client);
        self.handle = Some(handle);
        Ok(())
    }

    pub fn shutdown(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.quit();
        }
        self.client = None;
    }

    pub async fn is_authorized(&self) -> Result<bool, String> {
        self.client()?.is_authorized().await.map_err(|e| e.to_string())
    }

    pub async fn request_login_code(&self, phone: &str) -> Result<LoginToken, String> {
        self.client()?.request_login_code(phone, &self.api_hash).await.map_err(|e| e.to_string())
    }

    pub async fn sign_in(&self, token: &LoginToken, code: &str) -> Result<Option<PasswordToken>, String> {
        match self.client()?.sign_in(token, code).await {
            Err(SignInError::PasswordRequired(pt)) => Ok(Some(pt)),
            Err(e) => Err(e.to_string()),
            Ok(_) => Ok(None),
        }
    }

    pub async fn check_password(&self, token: PasswordToken, password: &str) -> Result<(), String> {
        self.client()?.check_password(token, password).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    async fn upload_file_slice(
        client: &Client,
        file_path: &std::path::Path,
        offset: u64,
        len: u64,
        remote_name: &str,
        caption: &str,
    ) -> Result<i32, String> {
        let mut file = tokio::fs::File::open(file_path)
            .await
            .map_err(|e| format!("Failed to open cached file {}: {}", remote_name, e))?;
        if offset > 0 {
            file.seek(std::io::SeekFrom::Start(offset))
                .await
                .map_err(|e| format!("Failed to seek cached file {}: {}", remote_name, e))?;
        }
        let limited = file.take(len);
        let mut reader = tokio::io::BufReader::new(limited);
        let len_usize = usize::try_from(len)
            .map_err(|_| "Upload part exceeds platform addressable size".to_string())?;

        let uploaded = client
            .upload_stream(&mut reader, len_usize, remote_name.to_string())
            .await
            .map_err(|e| format!("Upload stream error: {}", e))?;

        let me = &tl::types::InputPeerSelf {};
        let msg = client
            .send_message(me, InputMessage::new().text(caption).document(uploaded))
            .await
            .map_err(|e| format!("Send message error: {}", e))?;

        Ok(msg.id())
    }

    pub async fn upload_file(&self, filename: &str, file_path: &std::path::Path) -> Result<String, String> {
        let client = self.client()?;
        let total_len = tokio::fs::metadata(file_path)
            .await
            .map_err(|e| format!("Failed to read file metadata for {}: {}", filename, e))?
            .len();

        if total_len <= MAX_SINGLE_PART_BYTES {
            println!("  [MTProto] Streaming upload '{}' ({} bytes)...", filename, total_len);
            let msg_id = Self::upload_file_slice(client, file_path, 0, total_len, filename, filename).await?;
            return Ok(msg_id.to_string());
        }

        let total_parts = total_len.div_ceil(MAX_SINGLE_PART_BYTES);
        println!(
            "  [MTProto] Splitting '{}' ({} bytes) into {} Telegram parts...",
            filename, total_len, total_parts
        );
        let mut uploaded_ids: Vec<String> = Vec::with_capacity(total_parts as usize);

        for part_idx in 0..total_parts {
            let offset = part_idx * MAX_SINGLE_PART_BYTES;
            let part_len = (total_len - offset).min(MAX_SINGLE_PART_BYTES);
            let part_name = format!("{}.part{}", filename, part_idx + 1);
            let caption = format!("{} [part {}/{}]", filename, part_idx + 1, total_parts);

            println!(
                "  [MTProto] Uploading part {}/{} ('{}', {} bytes)...",
                part_idx + 1, total_parts, part_name, part_len
            );

            match Self::upload_file_slice(client, file_path, offset, part_len, &part_name, &caption).await {
                Ok(id) => uploaded_ids.push(id.to_string()),
                Err(e) => {
                    if !uploaded_ids.is_empty() {
                        let _ = self.delete_messages(&uploaded_ids).await;
                    }
                    return Err(e);
                }
            }
        }

        Ok(format!("{}{}", REMOTE_PARTS_PREFIX, uploaded_ids.join(",")))
    }

    pub async fn download_to_file(&self, remote_id: &str, dest_path: &str) -> Result<(), String> {
        let client = self.client()?;
        let part_ids = parse_remote_ids(remote_id);
        if part_ids.is_empty() {
            return Err("Invalid empty remote ID".to_string());
        }

        let me_user = client
            .get_me()
            .await
            .map_err(|e| format!("Failed to resolve Telegram user: {}", e))?;
        let me_ref = me_user
            .to_ref()
            .await
            .map_err(|e| format!("Failed to resolve Saved Messages peer: {}", e))?
            .ok_or_else(|| "Missing Saved Messages peer reference".to_string())?;

        if part_ids.len() == 1 {
            let msg_id: i32 = part_ids[0].parse().map_err(|_| "Invalid remote ID format")?;
            let mut messages = client.get_messages_by_id(me_ref, &[msg_id]).await.map_err(|e| e.to_string())?;
            let msg = messages.pop().flatten().ok_or_else(|| "Message not found in Saved Messages".to_string())?;
            let media = msg.media().ok_or_else(|| "Message has no media attached".to_string())?;

            println!("  [MTProto] Downloading file from message ID {} to {}...", msg_id, dest_path);
            let temp_dest = format!("{}.dl_{}", dest_path, uuid::Uuid::new_v4());
            if let Err(e) = client.download_media(&media, &temp_dest).await {
                let _ = tokio::fs::remove_file(&temp_dest).await;
                return Err(format!("Download error: {}", e));
            }
            tokio::fs::rename(&temp_dest, dest_path)
                .await
                .map_err(|e| format!("Failed to finalize download: {}", e))?;
            return Ok(());
        }

        let parsed_msg_ids: Vec<i32> = part_ids
            .iter()
            .map(|id| id.parse::<i32>().map_err(|_| "Invalid part remote ID format".to_string()))
            .collect::<Result<Vec<_>, _>>()?;

        println!(
            "  [MTProto] Downloading {} Telegram parts sequentially into {}...",
            parsed_msg_ids.len(), dest_path
        );
        let temp_dest = format!("{}.dl_{}", dest_path, uuid::Uuid::new_v4());
        let stream_res: Result<(), String> = async {
            let file = tokio::fs::File::create(&temp_dest)
                .await
                .map_err(|e| format!("Failed to create destination file: {}", e))?;
            let mut writer = tokio::io::BufWriter::new(file);

            for msg_id in parsed_msg_ids {
                let mut messages = client.get_messages_by_id(me_ref, &[msg_id]).await.map_err(|e| e.to_string())?;
                let msg = messages.pop().flatten().ok_or_else(|| format!("Part message {} not found in Saved Messages", msg_id))?;
                let media = msg.media().ok_or_else(|| format!("Part message {} has no media attached", msg_id))?;

                let mut iter = client.iter_download(&media);
                while let Some(chunk) = iter.next().await.map_err(|e| format!("Download chunk error: {}", e))? {
                    writer
                        .write_all(&chunk)
                        .await
                        .map_err(|e| format!("Write error: {}", e))?;
                }
            }

            writer.flush().await.map_err(|e| format!("Flush error: {}", e))?;
            Ok(())
        }
        .await;

        if let Err(e) = stream_res {
            let _ = tokio::fs::remove_file(&temp_dest).await;
            return Err(e);
        }

        tokio::fs::rename(&temp_dest, dest_path)
            .await
            .map_err(|e| format!("Failed to finalize multi-part download: {}", e))?;
        Ok(())
    }

    pub async fn delete_messages(&self, remote_ids: &[String]) -> Result<(), String> {
        let parsed_ids: Vec<i32> = remote_ids
            .iter()
            .flat_map(|id| parse_remote_ids(id))
            .filter_map(|id| id.parse::<i32>().ok())
            .collect();
        if parsed_ids.is_empty() {
            return Ok(());
        }

        let client = self.client()?;
        let me = &tl::types::InputPeerSelf {};

        for chunk in parsed_ids.chunks(100) {
            client
                .delete_messages(me, chunk)
                .await
                .map_err(|e| format!("Failed to delete Telegram messages: {}", e))?;
        }

        Ok(())
    }

    /// Searches Saved Messages for the newest Flyte metadata snapshot document.
    /// Returns `(existing_snapshot_msg_ids, Option<snapshot_json_bytes>)`.
    pub async fn fetch_latest_metadata_snapshot(&self) -> Result<(Vec<i32>, Option<Vec<u8>>), String> {
        const METADATA_TAG: &str = "FLYTE_METADATA_V1";
        let client = self.client()?;
        let me = &tl::types::InputPeerSelf {};

        let mut iter = client.search_messages(me).query(METADATA_TAG);
        let mut found_ids = Vec::new();
        let mut latest_bytes: Option<Vec<u8>> = None;
        let mut checked = 0;

        while let Some(msg) = iter.next().await.map_err(|e| format!("Metadata search failed: {}", e))? {
            checked += 1;
            if msg.text().contains(METADATA_TAG) && msg.media().is_some() {
                found_ids.push(msg.id());
                if latest_bytes.is_none() {
                    let temp_path = std::env::temp_dir().join(format!("flyte_meta_dl_{}.json", uuid::Uuid::new_v4()));
                    if msg.download_media(&temp_path).await.map_err(|e| format!("Metadata download failed: {}", e))? {
                        let bytes = tokio::fs::read(&temp_path).await.map_err(|e| e.to_string())?;
                        let _ = tokio::fs::remove_file(&temp_path).await;
                        latest_bytes = Some(bytes);
                    }
                }
            }
            if checked >= 15 {
                break;
            }
        }

        Ok((found_ids, latest_bytes))
    }

    /// Uploads a new metadata snapshot to Saved Messages and removes superseded snapshot messages.
    pub async fn push_metadata_snapshot(&self, json_bytes: Vec<u8>, old_msg_ids: &[i32]) -> Result<i32, String> {
        const METADATA_TAG: &str = "FLYTE_METADATA_V1";
        const METADATA_FILENAME: &str = "__flyte_metadata_v1__.json";

        let client = self.client()?;
        let size = json_bytes.len();
        let mut cursor = std::io::Cursor::new(json_bytes);
        let uploaded = client
            .upload_stream(&mut cursor, size, METADATA_FILENAME.to_string())
            .await
            .map_err(|e| format!("Metadata upload error: {}", e))?;

        let me = &tl::types::InputPeerSelf {};
        let msg = client
            .send_message(me, InputMessage::new().text(METADATA_TAG).document(uploaded))
            .await
            .map_err(|e| format!("Metadata send error: {}", e))?;

        if !old_msg_ids.is_empty() {
            for chunk in old_msg_ids.chunks(100) {
                let _ = client.delete_messages(me, chunk).await;
            }
        }

        Ok(msg.id())
    }
}

impl Drop for TelegramProvider {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::parse_remote_ids;

    #[test]
    fn test_parse_remote_ids() {
        assert_eq!(parse_remote_ids("12345"), vec!["12345"]);
        assert_eq!(parse_remote_ids("parts:101,102,103"), vec!["101", "102", "103"]);
        assert_eq!(parse_remote_ids("parts: 101 , , 102 "), vec!["101", "102"]);
        assert!(parse_remote_ids("").is_empty());
    }
}
