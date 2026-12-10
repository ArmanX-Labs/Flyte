use std::env;
use std::fs;
use std::path::PathBuf;

/// Returns the base data directory where SQLite databases,
/// sessions, and caches are stored.
/// Defaults to "data", but can be configured via DATA_DIR environment variable.
pub fn get_data_dir() -> PathBuf {
    if let Ok(dir) = env::var("DATA_DIR") {
        PathBuf::from(dir)
    } else {
        #[cfg(feature = "desktop")]
        if let Some(base_data) = tauri::api::path::data_dir() {
            let space_dir = base_data.join("com.space.app");
            let legacy_dir = base_data.join("com.flyte.app");
            if !space_dir.exists() && legacy_dir.exists() {
                return legacy_dir;
            }
            return space_dir;
        }
        PathBuf::from("data")
    }
}

/// Returns the directory used for caching uploaded and downloaded files.
pub fn get_cache_dir() -> PathBuf {
    get_data_dir().join("cache")
}

/// Validates and normalizes a phone number so it cannot be used for path traversal.
/// Preserves existing `+<digits>` filenames while stripping whitespace/dashes/parentheses.
pub fn normalize_phone(phone: &str) -> Result<String, String> {
    let cleaned: String = phone
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '(' && *c != ')')
        .collect();

    if cleaned.is_empty() {
        return Err("Phone number is required".to_string());
    }

    let digits = cleaned.strip_prefix('+').unwrap_or(&cleaned);
    if digits.len() < 5 || digits.len() > 20 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err("Invalid phone number format".to_string());
    }

    Ok(cleaned)
}

/// Returns the SQLite database file path for a given phone number.
pub fn get_db_path(phone: &str) -> PathBuf {
    let safe_phone = normalize_phone(phone).unwrap_or_else(|_| "invalid".to_string());
    get_data_dir().join(format!("db_{}.sqlite", safe_phone))
}

/// Returns the Telegram MTProto session file path for a given phone number.
pub fn get_session_path(phone: &str) -> PathBuf {
    let safe_phone = normalize_phone(phone).unwrap_or_else(|_| "invalid".to_string());
    get_data_dir().join(format!("session_{}.session", safe_phone))
}

/// Returns a temporary staging session path for an in-progress OTP/2FA login.
pub fn get_pending_session_path(phone: &str, attempt_id: &str) -> PathBuf {
    let safe_phone = normalize_phone(phone).unwrap_or_else(|_| "invalid".to_string());
    get_data_dir().join(format!("pending_{}_{}.session", safe_phone, attempt_id))
}

/// Returns the path to the JSON file storing active session tokens.
pub fn get_sessions_json_path() -> PathBuf {
    get_data_dir().join("sessions.json")
}

/// Returns the local cache path for a specific file node UUID.
pub fn get_cache_path(node_id: &str) -> PathBuf {
    get_cache_dir().join(node_id)
}

/// Validates a UUID node ID and returns its cached JPEG thumbnail path (`thumb_<uuid>.jpg`).
pub fn get_thumbnail_path(node_id: &str) -> Result<PathBuf, String> {
    let parsed = uuid::Uuid::parse_str(node_id)
        .map_err(|_| "Invalid node ID".to_string())?;
    Ok(get_cache_dir().join(format!("thumb_{}.jpg", parsed)))
}

/// Validates a UUID upload ID and returns its staging path inside the cache directory.
pub fn get_upload_staging_path(upload_id: &str) -> Result<PathBuf, String> {
    let parsed = uuid::Uuid::parse_str(upload_id)
        .map_err(|_| "Invalid upload ID".to_string())?;
    Ok(get_cache_dir().join(format!("upload_{}", parsed)))
}

/// Maximum local disk cache size in bytes before oldest synced cache files are evicted.
/// Controlled by `CACHE_MAX_GB` (0 disables pruning; defaults to 18 GB headless / 50 GB desktop).
pub fn get_cache_max_bytes() -> Option<u64> {
    let default_gb: u64 = if env::var("SERVER_ONLY").is_ok() { 18 } else { 50 };
    let gb = env::var("CACHE_MAX_GB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default_gb);
    if gb == 0 {
        None
    } else {
        Some(gb.saturating_mul(1024 * 1024 * 1024))
    }
}

/// Returns the path to the built frontend assets.
/// Defaults to "frontend/dist", configurable via FRONTEND_DIST.
pub fn get_frontend_dist_dir() -> String {
    env::var("FRONTEND_DIST").unwrap_or_else(|_| "frontend/dist".to_string())
}

/// Initializes necessary storage directories on startup.
pub fn init_directories() -> std::io::Result<()> {
    fs::create_dir_all(get_data_dir())?;
    fs::create_dir_all(get_cache_dir())?;
    Ok(())
}

/// Maps common file extensions to MIME types for streaming preview & downloads.
pub fn mime_type_for_name(name: &str) -> &'static str {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "avi" => "video/x-msvideo",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "apk" => "application/vnd.android.package-archive",
        "rtf" => "application/rtf",
        "txt" | "log" | "csv" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "js" | "jsx" | "ts" | "tsx" | "rs" | "py" | "css" | "html" | "xml" | "yaml" | "yml" | "toml" => {
            "text/plain; charset=utf-8"
        }
        _ => "application/octet-stream",
    }
}

/// Percent-encodes a filename according to RFC 5987 (`filename*=UTF-8''...`).
pub fn encode_rfc5987(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let is_attr_char = byte.is_ascii_alphanumeric()
            || matches!(byte, b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~');
        if is_attr_char {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_derived_paths() {
        let db = get_db_path("+1234567890");
        assert!(db.to_string_lossy().ends_with("db_+1234567890.sqlite"));

        let session = get_session_path("+1234567890");
        assert!(session.to_string_lossy().ends_with("session_+1234567890.session"));

        let cache = get_cache_path("some-uuid");
        assert!(cache.to_string_lossy().ends_with("some-uuid"));
    }

    #[test]
    fn test_normalize_phone() {
        assert_eq!(normalize_phone(" +91 979-859-5716 ").unwrap(), "+919798595716");
        assert!(normalize_phone("../etc/passwd").is_err());
        assert!(normalize_phone("").is_err());
        assert!(normalize_phone("123").is_err());
    }
}
