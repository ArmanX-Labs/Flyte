use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use grammers_client::client::{LoginToken, PasswordToken};
use tokio::sync::RwLock;

use crate::config::{get_db_path, get_pending_session_path, get_session_path, get_sessions_json_path, normalize_phone};
use crate::provider::telegram::TelegramProvider;
use crate::sync::engine::SyncEngine;
use crate::vfs::filesystem::FileSystem;

const TOKEN_TTL_SECS: u64 = 7 * 24 * 3600;

pub struct UserSession {
    pub fs: Mutex<FileSystem>,
    pub sync_engine: SyncEngine,
}

pub fn spawn_background_sync(session: Arc<UserSession>) {
    tokio::spawn(async move {
        if let Err(e) = session.sync_engine.sync_metadata(&session.fs).await {
            eprintln!("Background metadata sync error: {}", e);
        }
    });
}

pub struct AuthState {
    pub login_token: Option<LoginToken>,
    pub password_token: Option<PasswordToken>,
    pub provider: TelegramProvider,
    pub phone: String,
    pub pending_session_path: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub struct PersistedTokens {
    #[serde(default)]
    pub phone_to_token: HashMap<String, String>,
    #[serde(default)]
    pub token_to_phone: HashMap<String, String>,
    #[serde(default)]
    pub token_timestamps: HashMap<String, u64>,
}

pub struct SessionManager {
    // Normalized phone number -> active UserSession (one MTProto pool per phone)
    pub phone_sessions: RwLock<HashMap<String, Arc<UserSession>>>,
    // Normalized phone number -> in-progress AuthState
    pub auth_sessions: RwLock<HashMap<String, AuthState>>,
    pub persisted: RwLock<PersistedTokens>,
    pub api_id: i32,
    pub api_hash: String,
}

impl SessionManager {
    pub fn new(api_id: i32, api_hash: String) -> Self {
        let sessions_json = get_sessions_json_path();
        let persisted = if let Ok(data) = fs::read_to_string(&sessions_json) {
            serde_json::from_str(&data).unwrap_or_default()
        } else {
            PersistedTokens::default()
        };

        Self {
            phone_sessions: RwLock::new(HashMap::new()),
            auth_sessions: RwLock::new(HashMap::new()),
            persisted: RwLock::new(persisted),
            api_id,
            api_hash,
        }
    }

    fn current_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    async fn save_persisted(&self) {
        let lock = self.persisted.read().await;
        if let Ok(data) = serde_json::to_string_pretty(&*lock) {
            let sessions_json = get_sessions_json_path();
            if let Some(parent) = sessions_json.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&sessions_json, data);
        }
    }

    /// Starts an authenticated Telegram OTP login using an isolated staging session file.
    /// Never bypasses OTP/2FA even if an authorized session file already exists on disk.
    pub async fn start_login(&self, raw_phone: &str) -> Result<(), String> {
        let phone = normalize_phone(raw_phone)?;
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let pending_path = get_pending_session_path(&phone, &attempt_id);
        let pending_str = pending_path.to_string_lossy().to_string();

        let mut provider = TelegramProvider::new(self.api_id, self.api_hash.clone());
        provider.init(&pending_str).await?;

        let token = match provider.request_login_code(&phone).await {
            Ok(token) => token,
            Err(err) => {
                provider.shutdown();
                let _ = tokio::fs::remove_file(&pending_path).await;
                return Err(err);
            }
        };

        let auth_state = AuthState {
            login_token: Some(token),
            password_token: None,
            provider,
            phone: phone.clone(),
            pending_session_path: pending_path,
        };

        let old_auth = {
            let mut lock = self.auth_sessions.write().await;
            lock.insert(phone, auth_state)
        };
        if let Some(mut stale) = old_auth {
            stale.provider.shutdown();
            let _ = tokio::fs::remove_file(&stale.pending_session_path).await;
        }

        Ok(())
    }

    /// Verifies the OTP code. Returns Ok(None) if 2FA password is required, or Ok(Some(token)) on login.
    pub async fn complete_sign_in(&self, raw_phone: &str, code: &str) -> Result<Option<String>, String> {
        let phone = normalize_phone(raw_phone)?;
        let mut auth_state = self
            .get_auth(&phone)
            .await
            .ok_or_else(|| "No login session".to_string())?;

        let token = auth_state
            .login_token
            .take()
            .ok_or_else(|| "No login session started".to_string())?;

        match auth_state.provider.sign_in(&token, code.trim()).await {
            Ok(Some(password_token)) => {
                auth_state.password_token = Some(password_token);
                self.save_auth(phone, auth_state).await;
                Ok(None)
            }
            Ok(None) => {
                let session_token = self.finalize_auth(&phone, auth_state).await?;
                Ok(Some(session_token))
            }
            Err(e) => {
                // Keep login_token so user can retry a typo'd OTP without restarting
                auth_state.login_token = Some(token);
                self.save_auth(phone, auth_state).await;
                Err(e)
            }
        }
    }

    /// Completes 2FA password verification and issues a session token.
    pub async fn complete_password(&self, raw_phone: &str, password: &str) -> Result<String, String> {
        let phone = normalize_phone(raw_phone)?;
        let mut auth_state = self
            .get_auth(&phone)
            .await
            .ok_or_else(|| "No login session".to_string())?;

        let token = auth_state
            .password_token
            .take()
            .ok_or_else(|| "No password session started".to_string())?;

        if let Err(e) = auth_state.provider.check_password(token, password).await {
            auth_state.provider.shutdown();
            let _ = tokio::fs::remove_file(&auth_state.pending_session_path).await;
            return Err(e);
        }

        self.finalize_auth(&phone, auth_state).await
    }

    async fn finalize_auth(&self, phone: &str, mut auth_state: AuthState) -> Result<String, String> {
        auth_state.provider.shutdown();

        let final_session_path = get_session_path(phone);
        if let Some(parent) = final_session_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }

        // Drop any old MTProto pool on the target session path before swapping the file
        {
            let mut sessions_lock = self.phone_sessions.write().await;
            sessions_lock.remove(phone);
        }

        if let Err(_) = tokio::fs::rename(&auth_state.pending_session_path, &final_session_path).await {
            tokio::fs::copy(&auth_state.pending_session_path, &final_session_path)
                .await
                .map_err(|e| e.to_string())?;
            let _ = tokio::fs::remove_file(&auth_state.pending_session_path).await;
        }

        let session_str = final_session_path.to_string_lossy().to_string();
        let mut provider = TelegramProvider::new(self.api_id, self.api_hash.clone());
        provider.init(&session_str).await?;

        let db_file = get_db_path(phone);
        let fs = FileSystem::new_with_db(&db_file)?;
        let sync_engine = SyncEngine::new(provider);

        let user_session = Arc::new(UserSession {
            fs: Mutex::new(fs),
            sync_engine,
        });

        let session_token = uuid::Uuid::new_v4().to_string();
        self.add_session(phone.to_string(), session_token.clone(), user_session)
            .await;

        Ok(session_token)
    }

    pub async fn get_session(&self, token: &str) -> Option<Arc<UserSession>> {
        if token.is_empty() {
            return None;
        }

        let (phone, expired) = {
            let mut lock = self.persisted.write().await;
            if let Some(&timestamp) = lock.token_timestamps.get(token) {
                let now = Self::current_unix_secs();
                if now.saturating_sub(timestamp) > TOKEN_TTL_SECS {
                    let removed_phone = lock.token_to_phone.remove(token).unwrap_or_default();
                    if lock.phone_to_token.get(&removed_phone).map(|t| t == token).unwrap_or(false) {
                        lock.phone_to_token.remove(&removed_phone);
                    }
                    lock.token_timestamps.remove(token);
                    (None, true)
                } else {
                    (lock.token_to_phone.get(token).cloned(), false)
                }
            } else {
                (None, false)
            }
        };

        if expired {
            self.save_persisted().await;
            return None;
        }

        let raw_phone = phone?;
        let phone = normalize_phone(&raw_phone).ok()?;

        {
            let lock = self.phone_sessions.read().await;
            if let Some(session) = lock.get(&phone) {
                return Some(session.clone());
            }
        }

        // Write-lock while reconstructing so concurrent requests don't open two SenderPools
        let mut write_lock = self.phone_sessions.write().await;
        if let Some(session) = write_lock.get(&phone) {
            return Some(session.clone());
        }

        let mut provider = TelegramProvider::new(self.api_id, self.api_hash.clone());
        let session_file = get_session_path(&phone);
        let session_file_str = session_file.to_string_lossy().to_string();
        if provider.init(&session_file_str).await.is_ok()
            && provider.is_authorized().await.unwrap_or(false)
        {
            let db_file = get_db_path(&phone);
            if let Ok(fs) = FileSystem::new_with_db(&db_file) {
                let sync_engine = SyncEngine::new(provider);
                let user_session = Arc::new(UserSession {
                    fs: Mutex::new(fs),
                    sync_engine,
                });
                write_lock.insert(phone, user_session.clone());
                return Some(user_session);
            }
        }

        None
    }

    pub async fn add_session(&self, phone: String, token: String, session: Arc<UserSession>) {
        let now = Self::current_unix_secs();
        {
            let mut lock = self.persisted.write().await;
            lock.phone_to_token.insert(phone.clone(), token.clone());
            lock.token_to_phone.insert(token.clone(), phone.clone());
            lock.token_timestamps.insert(token, now);
        }

        self.save_persisted().await;

        let mut session_lock = self.phone_sessions.write().await;
        session_lock.insert(phone, session);
    }

    pub async fn remove_session(&self, token: &str) {
        if token.is_empty() {
            return;
        }

        let orphaned_phone = {
            let mut lock = self.persisted.write().await;
            let removed_phone = lock.token_to_phone.remove(token);
            lock.token_timestamps.remove(token);
            if let Some(ref phone) = removed_phone {
                if lock.phone_to_token.get(phone).map(|t| t == token).unwrap_or(false) {
                    lock.phone_to_token.remove(phone);
                }
                let still_has_tokens = lock.token_to_phone.values().any(|p| p == phone);
                if !still_has_tokens {
                    Some(phone.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };

        self.save_persisted().await;

        if let Some(phone) = orphaned_phone {
            let mut session_lock = self.phone_sessions.write().await;
            session_lock.remove(&phone);
        }
    }

    pub async fn get_auth(&self, phone: &str) -> Option<AuthState> {
        let mut lock = self.auth_sessions.write().await;
        lock.remove(phone)
    }

    pub async fn save_auth(&self, phone: String, state: AuthState) {
        let mut lock = self.auth_sessions.write().await;
        lock.insert(phone, state);
    }
}
