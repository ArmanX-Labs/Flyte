use grammers_client::{Client, SignInError, message::InputMessage, tl};
use grammers_client::client::{LoginToken, PasswordToken};
use grammers_mtsender::{SenderPool, SenderPoolFatHandle};
use grammers_session::storages::SqliteSession;
use std::sync::Arc;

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

    pub async fn upload_file(&self, filename: &str, file_path: &std::path::Path) -> Result<String, String> {
        let client = self.client()?;
        let file = tokio::fs::File::open(file_path)
            .await
            .map_err(|e| format!("Failed to open cached file {}: {}", filename, e))?;
        let size = file
            .metadata()
            .await
            .map_err(|e| format!("Failed to read file metadata: {}", e))?
            .len() as usize;
        let mut reader = tokio::io::BufReader::new(file);

        println!("  [MTProto] Streaming upload '{}' ({} bytes)...", filename, size);
        let uploaded = client
            .upload_stream(&mut reader, size, filename.to_string())
            .await
            .map_err(|e| format!("Upload stream error: {}", e))?;

        let me = &tl::types::InputPeerSelf {};

        println!("  [MTProto] Sending to Saved Messages...");
        let msg = client.send_message(
            me,
            InputMessage::new().text(filename).document(uploaded)
        ).await.map_err(|e| format!("Send message error: {}", e))?;

        Ok(msg.id().to_string())
    }

    pub async fn download_to_file(&self, remote_id: &str, dest_path: &str) -> Result<(), String> {
        let client = self.client()?;
        let msg_id: i32 = remote_id.parse().map_err(|_| "Invalid remote ID format")?;
        
        let me = &tl::types::InputPeerSelf {};
        
        let mut messages = client.get_messages_by_id(me, &[msg_id]).await.map_err(|e| e.to_string())?;
        
        let msg = messages.pop().flatten().ok_or_else(|| "Message not found in Saved Messages".to_string())?;
        let media = msg.media().ok_or_else(|| "Message has no media attached".to_string())?;
        
        println!("  [MTProto] Downloading file from message ID {} to {}...", msg_id, dest_path);
        
        client.download_media(&media, dest_path).await.map_err(|e| format!("Download error: {}", e))?;
        
        Ok(())
    }

    pub async fn delete_messages(&self, remote_ids: &[String]) -> Result<(), String> {
        let parsed_ids: Vec<i32> = remote_ids
            .iter()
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
