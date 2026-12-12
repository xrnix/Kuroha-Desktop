//! Cross-platform Google Drive sync compatible with Kuroha Android (`Replica` schema v3).
//!
//! Each device publishes its own gzipped replica (`replica_<device_id>.json.gz`) inside the hidden
//! Google Drive `appDataFolder` and merges every other device's changed replicas. Because both
//! Android and Desktop target `appDataFolder` within the same Google Cloud project, they sync
//! library entries, categories, reading history, and bookmarks seamlessly without overwriting each
//! other.

use crate::store::{LibraryEntry, ReadCursor, ShelfCategory, epoch_ms};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
const DRIVE_FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
const DRIVE_UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
const SCOPES: &str = "https://www.googleapis.com/auth/drive.appdata email profile";

const KEYRING_SVC: &str = "kuroha-gdrive";
const KEYRING_ACCT: &str = "refresh_token";

pub const REPLICA_SCHEMA: i32 = 3;
const REPLICA_PREFIX: &str = "replica_";
const REPLICA_SUFFIX: &str = ".json.gz";
const LEGACY_NAME: &str = "kuroha_sync.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GDriveContentFlags {
    pub favourites: bool,
    pub history: bool,
    pub categories: bool,
    pub bookmarks: bool,
}

#[derive(Clone, Debug)]
pub struct GDriveAuthResult {
    pub email: String,
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub refresh_token: String,
}

#[derive(Clone, Debug)]
pub struct GDriveSyncOutcome {
    pub merged_series: usize,
    pub merged_categories: usize,
    pub uploaded_series: usize,
    pub remote_replicas: usize,
    pub merged_md5s: HashMap<String, String>,
    pub synced_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Replica {
    #[serde(default = "default_schema")]
    pub schema: i32,
    #[serde(default, rename = "device")]
    pub device_id: String,
    #[serde(default)]
    pub content: Vec<String>,
    #[serde(default)]
    pub manga: Vec<MangaBackup>,
    #[serde(default)]
    pub categories: Vec<RCategory>,
    #[serde(default)]
    pub favourites: Vec<RFavourite>,
    #[serde(default)]
    pub history: Vec<RHistory>,
    #[serde(default)]
    pub bookmarks: Vec<RBookmark>,
    #[serde(default)]
    pub tombstones: Vec<RTombstone>,
}

fn default_schema() -> i32 {
    REPLICA_SCHEMA
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MangaBackup {
    pub id: i64,
    pub title: String,
    #[serde(default, rename = "alt_title")]
    pub alt_titles: Option<String>,
    pub url: String,
    #[serde(default)]
    pub public_url: String,
    #[serde(default = "default_rating")]
    pub rating: f32,
    #[serde(default, rename = "nsfw")]
    pub is_nsfw: bool,
    #[serde(default)]
    pub content_rating: Option<String>,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub large_cover_url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, rename = "author")]
    pub authors: Option<String>,
    #[serde(default)]
    pub source: String,
}

fn default_rating() -> f32 {
    -1.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RCategory {
    pub uid: String,
    pub title: String,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default = "default_order")]
    pub order: String,
    #[serde(default)]
    pub track: bool,
    #[serde(default)]
    pub download_new_chapters: bool,
    #[serde(default = "default_true_val", rename = "show_in_lib")]
    pub is_visible_in_library: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

fn default_order() -> String {
    "NEWEST".into()
}

fn default_true_val() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RFavourite {
    pub manga_id: i64,
    #[serde(rename = "category")]
    pub category_uid: String,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default, rename = "pinned")]
    pub is_pinned: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RHistory {
    pub manga_id: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub chapter_id: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub scroll: f32,
    #[serde(default)]
    pub percent: f32,
    #[serde(default, rename = "chapters")]
    pub chapters_count: i32,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RBookmark {
    pub manga_id: i64,
    #[serde(default)]
    pub page_id: i64,
    #[serde(default)]
    pub chapter_id: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub scroll: i32,
    #[serde(default, rename = "image")]
    pub image_url: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub percent: f32,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RTombstone {
    #[serde(default)]
    pub table: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct DriveFile {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "modifiedTime")]
    modified_time: Option<String>,
    #[serde(default, rename = "md5Checksum")]
    md5: Option<String>,
}

#[derive(Deserialize)]
struct DriveFileList {
    #[serde(default)]
    files: Vec<DriveFile>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct UserInfo {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(45)))
            .build()
            .into()
    })
}

fn read_json_body<T: serde::de::DeserializeOwned>(body: &mut ureq::Body) -> Result<T, String> {
    let text = body
        .read_to_string()
        .map_err(|e| format!("HTTP body read error: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("JSON decode error: {e}"))
}

fn open_system_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

include!(concat!(env!("OUT_DIR"), "/gdrive_secrets.rs"));

fn deobfuscate(enc: &[u8], key: &[u8]) -> String {
    let mut out = Vec::with_capacity(enc.len());
    for (i, &b) in enc.iter().enumerate() {
        let mask = key[i % key.len()] ^ ((i as u8).wrapping_mul(0x9E)).wrapping_add(0x5A);
        out.push(b.rotate_right(3) ^ mask);
    }
    String::from_utf8(out).unwrap_or_default()
}

pub fn resolve_client_id(pref_val: &str) -> String {
    let trimmed = pref_val.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(v) = std::env::var("KUROHA_GOOGLE_CLIENT_ID") {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    deobfuscate(GDRIVE_CID_ENC, GDRIVE_CID_KEY)
}

pub fn resolve_client_secret(pref_val: &str) -> String {
    let trimmed = pref_val.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(v) = std::env::var("KUROHA_GOOGLE_CLIENT_SECRET") {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    deobfuscate(GDRIVE_CSEC_ENC, GDRIVE_CSEC_KEY)
}

fn token_fallback_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("gdrive_refresh.tok")
}

pub fn save_refresh_token(data_dir: &std::path::Path, token: &str) {
    if crate::services::os_keyring::set(KEYRING_SVC, KEYRING_ACCT, token).is_err() {
        let path = token_fallback_path(data_dir);
        if std::fs::write(&path, token).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

pub fn load_refresh_token(data_dir: &std::path::Path) -> Option<String> {
    if let Ok(Some(t)) = crate::services::os_keyring::get(KEYRING_SVC, KEYRING_ACCT) {
        if !t.trim().is_empty() {
            return Some(t);
        }
    }
    std::fs::read_to_string(token_fallback_path(data_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn clear_refresh_token(data_dir: &std::path::Path) {
    let _ = crate::services::os_keyring::delete(KEYRING_SVC, KEYRING_ACCT);
    let _ = std::fs::remove_file(token_fallback_path(data_dir));
}

fn random_url_safe(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
    let mut raw = vec![0u8; len];
    let _ = getrandom::fill(&mut raw);
    raw.into_iter()
        .map(|b| CHARS[(b as usize) % CHARS.len()] as char)
        .collect()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(req_line: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let path = req_line.split_whitespace().nth(1).unwrap_or("");
    let Some((_, q)) = path.split_once('?') else {
        return out;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            out.insert(percent_decode(k), percent_decode(v));
        }
    }
    out
}

/// Interactive Google OAuth 2.0 sign-in using a loopback HTTP server + PKCE.
pub fn sign_in_interactive(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<GDriveAuthResult, String> {
    let cid = resolve_client_id(client_id);
    if cid.is_empty() {
        return Err(
            "Enter your Google Desktop OAuth Client ID first (from the same Google Cloud project as Kuroha Android).".into(),
        );
    }
    let csec = resolve_client_secret(client_secret);

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Could not open local OAuth callback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("OAuth callback addr failed: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let state = random_url_safe(24);
    let verifier = random_url_safe(48);

    let auth_url = format!(
        "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=select_account%20consent&state={}&code_challenge={}&code_challenge_method=plain",
        percent_encode(&cid),
        percent_encode(&redirect_uri),
        percent_encode(SCOPES),
        percent_encode(&state),
        percent_encode(&verifier),
    );

    open_system_browser(&auth_url);

    let _ = listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(180);
    let code = loop {
        if Instant::now() >= deadline {
            return Err("Google sign-in timed out waiting for browser callback.".into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                if !req_path.starts_with("/callback") {
                    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    continue;
                }
                let params = parse_query_params(first_line);

                let (status, html_msg, result) = if let Some(err) = params.get("error") {
                    let safe_err = err
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;");
                    (
                        "400 Bad Request",
                        format!("Google sign-in declined: {safe_err}. You can close this tab."),
                        Err(format!("Google sign-in declined: {err}")),
                    )
                } else if params.get("state").map(|s| s.as_str()) != Some(state.as_str()) {
                    (
                        "400 Bad Request",
                        "Invalid OAuth state. Please try again from Kuroha.".into(),
                        Err("OAuth state mismatch.".into()),
                    )
                } else if let Some(c) = params.get("code") {
                    (
                        "200 OK",
                        "Signed in to Google Drive! You can close this tab and return to Kuroha."
                            .into(),
                        Ok(c.clone()),
                    )
                } else {
                    (
                        "400 Bad Request",
                        "Missing authorization code.".into(),
                        Err("Missing authorization code.".into()),
                    )
                };

                let body = format!(
                    "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:40px;text-align:center'><h2>Kuroha Google Drive Sync</h2><p>{html_msg}</p></body></html>"
                );
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                break result?;
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => return Err(format!("OAuth listener error: {e}")),
        }
    };

    let mut form: Vec<(&str, &str)> = vec![
        ("code", &code),
        ("client_id", &cid),
        ("redirect_uri", &redirect_uri),
        ("grant_type", "authorization_code"),
        ("code_verifier", &verifier),
    ];
    if !csec.is_empty() {
        form.push(("client_secret", &csec));
    }

    let agent = http_agent();
    let mut tok_resp = agent
        .post(TOKEN_URL)
        .send_form(form)
        .map_err(|e| format!("Token exchange failed: {e}"))?;
    let tok: TokenResponse = read_json_body(tok_resp.body_mut())?;

    let refresh = tok
        .refresh_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Google did not return a refresh token. Try signing in again.".to_string())?;
    save_refresh_token(data_dir, &refresh);

    let info: UserInfo = agent
        .get(USERINFO_URL)
        .header("Authorization", &format!("Bearer {}", tok.access_token))
        .call()
        .ok()
        .and_then(|mut r| read_json_body(r.body_mut()).ok())
        .unwrap_or(UserInfo {
            email: None,
            name: None,
        });

    Ok(GDriveAuthResult {
        email: info
            .email
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Google Drive".into()),
        name: info.name.unwrap_or_default(),
        refresh_token: refresh,
    })
}

fn refresh_access_token(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<String, String> {
    let cid = resolve_client_id(client_id);
    if cid.is_empty() {
        return Err("Google OAuth Client ID is missing.".into());
    }
    let csec = resolve_client_secret(client_secret);
    let refresh = load_refresh_token(data_dir)
        .ok_or_else(|| "Not signed in to Google Drive. Sign in again.".to_string())?;

    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &cid),
        ("refresh_token", &refresh),
        ("grant_type", "refresh_token"),
    ];
    if !csec.is_empty() {
        form.push(("client_secret", &csec));
    }

    let mut tok_resp = http_agent()
        .post(TOKEN_URL)
        .send_form(form)
        .map_err(|e| format!("Google token refresh failed (sign in again): {e}"))?;
    let tok: TokenResponse = read_json_body(tok_resp.body_mut())?;
    Ok(tok.access_token)
}

pub fn sign_out(client_id: &str, client_secret: &str, data_dir: &std::path::Path) {
    if let Ok(token) = refresh_access_token(client_id, client_secret, data_dir) {
        let _ = http_agent()
            .post(REVOKE_URL)
            .send_form([("token", token.as_str())]);
    }
    clear_refresh_token(data_dir);
}

fn list_app_data(token: &str) -> Result<Vec<DriveFile>, String> {
    let agent = http_agent();
    let mut all = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut url = format!(
            "{DRIVE_FILES_URL}?spaces=appDataFolder&q={}&fields={}&pageSize=1000",
            percent_encode("trashed = false"),
            percent_encode("nextPageToken,files(id,name,modifiedTime,md5Checksum)")
        );
        if let Some(pt) = &page_token {
            url.push_str(&format!("&pageToken={}", percent_encode(pt)));
        }
        let mut page_resp = agent
            .get(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .map_err(|e| format!("Drive list failed: {e}"))?;
        let page: DriveFileList = read_json_body(page_resp.body_mut())?;
        all.extend(page.files);
        match page.next_page_token {
            Some(next) if !next.is_empty() => page_token = Some(next),
            _ => break,
        }
    }
    Ok(all)
}

fn download_file(token: &str, file_id: &str) -> Result<Vec<u8>, String> {
    let url = format!("{DRIVE_FILES_URL}/{file_id}?alt=media");
    let bytes = http_agent()
        .get(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("Drive download failed: {e}"))?
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Drive read failed: {e}"))?;
    Ok(bytes)
}

fn decode_replica(file: &DriveFile, bytes: &[u8]) -> Option<Replica> {
    let text = if bytes.len() > 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut dec = GzDecoder::new(bytes);
        let mut s = String::new();
        dec.read_to_string(&mut s).ok()?;
        s
    } else {
        String::from_utf8(bytes.to_vec()).ok()?
    };
    let rep: Replica = serde_json::from_str(&text).ok()?;
    if rep.schema > REPLICA_SCHEMA {
        return None;
    }
    let _ = file;
    Some(rep)
}

fn upload_replica(
    token: &str,
    existing_id: Option<&str>,
    name: &str,
    gz_bytes: &[u8],
) -> Result<DriveFile, String> {
    let agent = http_agent();
    if let Some(fid) = existing_id {
        let url = format!(
            "{DRIVE_UPLOAD_URL}/{fid}?uploadType=media&fields=id,name,modifiedTime,md5Checksum"
        );
        let mut resp = agent
            .patch(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/gzip")
            .send(gz_bytes)
            .map_err(|e| format!("Drive update failed: {e}"))?;
        return read_json_body(resp.body_mut());
    }

    let boundary = "kuroha_drive_sync_boundary_v3";
    let meta = json!({
        "name": name,
        "parents": ["appDataFolder"]
    })
    .to_string();

    let mut body = Vec::with_capacity(meta.len() + gz_bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
    body.extend_from_slice(meta.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Type: application/gzip\r\n\r\n");
    body.extend_from_slice(gz_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let url = format!(
        "{DRIVE_UPLOAD_URL}?uploadType=multipart&fields=id,name,modifiedTime,md5Checksum"
    );
    let mut resp = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "Content-Type",
            &format!("multipart/related; boundary={boundary}"),
        )
        .send(&body)
        .map_err(|e| format!("Drive create failed: {e}"))?;
    read_json_body(resp.body_mut())
}

pub fn delete_remote_data(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<usize, String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let files = list_app_data(&token)?;
    let agent = http_agent();
    let mut deleted = 0usize;
    for f in &files {
        let url = format!("{DRIVE_FILES_URL}/{}", f.id);
        if agent
            .delete(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .is_ok()
        {
            deleted += 1;
        }
    }
    Ok(deleted)
}

fn stable_manga_id(source: &str, url: &str) -> i64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(source.as_bytes());
    hasher.update(b"::");
    hasher.update(url.as_bytes());
    let h = hasher.finalize();
    let b = h.as_bytes();
    i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn stable_chapter_id(ch_url: &str) -> i64 {
    let h = blake3::hash(ch_url.as_bytes());
    let b = h.as_bytes();
    i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Build an Android-compatible Schema v3 `Replica` from Desktop's local library & categories.
pub fn build_local_replica(
    device_id: &str,
    flags: &GDriveContentFlags,
    entries: &HashMap<String, LibraryEntry>,
    categories: &[ShelfCategory],
) -> Replica {
    let now = epoch_ms();
    let mut content = Vec::new();
    if flags.favourites {
        content.push("favourites".into());
    }
    if flags.history {
        content.push("history".into());
    }
    if flags.bookmarks {
        content.push("bookmarks".into());
    }

    let mut r_cats = Vec::new();
    let mut cat_uid_by_order: HashMap<i64, String> = HashMap::new();
    if flags.categories || flags.favourites {
        for c in categories {
            let uid = if c.uid != 0 {
                format!("cat_{}", c.uid)
            } else {
                format!("cat_{}", c.order)
            };
            cat_uid_by_order.insert(c.order, uid.clone());
            r_cats.push(RCategory {
                uid,
                title: c.name.clone(),
                sort_key: c.order as i32,
                order: "NEWEST".into(),
                track: !c.skips_feed_updates(),
                download_new_chapters: c.auto_downloads(),
                is_visible_in_library: !c.is_hidden_in_library(),
                created_at: now,
                deleted_at: 0,
                v: c.version.max(now),
            });
        }
        if r_cats.is_empty() {
            r_cats.push(RCategory {
                uid: "cat_default".into(),
                title: "Default".into(),
                sort_key: 0,
                order: "NEWEST".into(),
                track: true,
                download_new_chapters: false,
                is_visible_in_library: true,
                created_at: now,
                deleted_at: 0,
                v: now,
            });
        }
    }

    let mut manga_list = Vec::new();
    let mut favs = Vec::new();
    let mut hist = Vec::new();
    let mut seen_manga = HashSet::new();

    for entry in entries.values() {
        let url = entry
            .manga
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if url.is_empty() {
            continue;
        }
        let title = entry
            .manga
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();
        let cover = entry
            .manga
            .get("thumbnail_url")
            .or_else(|| entry.manga.get("cover_url"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let author = entry
            .manga
            .get("author")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mid = stable_manga_id(&entry.source, &url);

        if seen_manga.insert(mid) {
            manga_list.push(MangaBackup {
                id: mid,
                title,
                alt_titles: None,
                url: url.clone(),
                public_url: url.clone(),
                rating: -1.0,
                is_nsfw: false,
                content_rating: None,
                cover_url: cover,
                large_cover_url: None,
                state: None,
                authors: author,
                source: entry.source.clone(),
            });
        }

        if flags.favourites && entry.pinned {
            let v = entry.added_at.max(now);
            if entry.shelves.is_empty() {
                favs.push(RFavourite {
                    manga_id: mid,
                    category_uid: "cat_default".into(),
                    sort_key: 0,
                    is_pinned: false,
                    created_at: entry.added_at,
                    deleted_at: 0,
                    v,
                });
            } else {
                for &shelf_id in &entry.shelves {
                    let cuid = cat_uid_by_order
                        .get(&shelf_id)
                        .cloned()
                        .unwrap_or_else(|| format!("cat_{shelf_id}"));
                    favs.push(RFavourite {
                        manga_id: mid,
                        category_uid: cuid,
                        sort_key: 0,
                        is_pinned: false,
                        created_at: entry.added_at,
                        deleted_at: 0,
                        v,
                    });
                }
            }
        }

        if flags.history {
            if let Some(cur) = &entry.progress {
                let pct = if cur.pages > 0 {
                    (cur.page as f32 / cur.pages as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                hist.push(RHistory {
                    manga_id: mid,
                    created_at: entry.added_at.max(cur.at),
                    updated_at: cur.at,
                    chapter_id: stable_chapter_id(&cur.ep_url),
                    page: cur.page as i32,
                    scroll: 0.0,
                    percent: pct,
                    chapters_count: entry.chapters.len() as i32,
                    deleted_at: 0,
                    v: cur.at.max(1),
                });
            }
        }
    }

    Replica {
        schema: REPLICA_SCHEMA,
        device_id: device_id.to_string(),
        content,
        manga: manga_list,
        categories: r_cats,
        favourites: favs,
        history: hist,
        bookmarks: Vec::new(),
        tombstones: Vec::new(),
    }
}

pub struct RemoteMergePayload {
    pub replicas: Vec<Replica>,
    pub outcome: GDriveSyncOutcome,
}

/// Full bidirectional sync cycle against Google Drive `appDataFolder`.
pub fn perform_sync(
    client_id: &str,
    client_secret: &str,
    device_id: &str,
    flags: &GDriveContentFlags,
    merged_md5s: &HashMap<String, String>,
    entries: &HashMap<String, LibraryEntry>,
    categories: &[ShelfCategory],
    data_dir: &std::path::Path,
) -> Result<RemoteMergePayload, String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let files = list_app_data(&token)?;

    let own_name = format!("{REPLICA_PREFIX}{device_id}{REPLICA_SUFFIX}");
    let own_file = files
        .iter()
        .filter(|f| f.name == own_name)
        .max_by(|a, b| a.modified_time.cmp(&b.modified_time));

    let mut next_md5s = merged_md5s.clone();
    let mut remote_replicas = Vec::new();
    for f in &files {
        let is_remote_replica =
            (f.name.starts_with(REPLICA_PREFIX) && f.name != own_name) || f.name == LEGACY_NAME;
        if !is_remote_replica {
            continue;
        }
        let unchanged = f
            .md5
            .as_ref()
            .is_some_and(|m| merged_md5s.get(&f.id).map(|s| s.as_str()) == Some(m.as_str()));
        if unchanged {
            continue;
        }
        if let Ok(bytes) = download_file(&token, &f.id) {
            if let Some(rep) = decode_replica(f, &bytes) {
                remote_replicas.push(rep);
                if let Some(m) = &f.md5 {
                    next_md5s.insert(f.id.clone(), m.clone());
                }
            }
        }
    }

    let local_replica = build_local_replica(device_id, flags, entries, categories);
    let uploaded_series = local_replica.manga.len();
    let json_bytes = serde_json::to_vec(&local_replica)
        .map_err(|e| format!("Failed to serialize replica: {e}"))?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&json_bytes)
        .map_err(|e| format!("Gzip error: {e}"))?;
    let gz_bytes = encoder.finish().map_err(|e| format!("Gzip finish: {e}"))?;

    let uploaded = upload_replica(
        &token,
        own_file.map(|f| f.id.as_str()),
        &own_name,
        &gz_bytes,
    )?;
    if let Some(m) = &uploaded.md5 {
        next_md5s.insert(uploaded.id.clone(), m.clone());
    }

    let remote_count = remote_replicas.len();
    Ok(RemoteMergePayload {
        replicas: remote_replicas,
        outcome: GDriveSyncOutcome {
            merged_series: 0,
            merged_categories: 0,
            uploaded_series,
            remote_replicas: remote_count,
            merged_md5s: next_md5s,
            synced_at: epoch_ms(),
        },
    })
}

/// Apply downloaded Android/Desktop replicas into Desktop's library & categories.
/// Returns `(merged_series_count, merged_categories_count)`.
pub fn apply_replicas_to_library(
    replicas: &[Replica],
    flags: &GDriveContentFlags,
    entries: &mut HashMap<String, LibraryEntry>,
    categories: &mut Vec<ShelfCategory>,
) -> (usize, usize) {
    let mut merged_cats = 0usize;
    let mut merged_series = 0usize;

    // 1. Merge categories by title (case-insensitive)
    let mut cat_id_by_remote_uid: HashMap<String, i64> = HashMap::new();
    if flags.categories || flags.favourites {
        for rep in replicas {
            for rc in &rep.categories {
                if rc.deleted_at > 0 || rc.title.trim().is_empty() {
                    continue;
                }
                if let Some(existing) = categories
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&rc.title))
                {
                    cat_id_by_remote_uid.insert(rc.uid.clone(), existing.order);
                } else {
                    let next_order = categories.iter().map(|c| c.order).max().unwrap_or(0) + 1;
                    categories.push(ShelfCategory {
                        name: rc.title.clone(),
                        order: next_order,
                        flags: 0,
                        uid: next_order,
                        version: rc.v,
                    });
                    cat_id_by_remote_uid.insert(rc.uid.clone(), next_order);
                    merged_cats += 1;
                }
            }
        }
    }

    // Build lookup index of existing Desktop entries by (url, normalized title)
    let mut key_by_url: HashMap<String, String> = HashMap::new();
    let mut key_by_title: HashMap<String, String> = HashMap::new();
    for (k, e) in entries.iter() {
        if let Some(u) = e.manga.get("url").and_then(|v| v.as_str()) {
            key_by_url.insert(u.trim_end_matches('/').to_ascii_lowercase(), k.clone());
        }
        if let Some(t) = e.manga.get("title").and_then(|v| v.as_str()) {
            key_by_title.insert(t.trim().to_ascii_lowercase(), k.clone());
        }
    }

    for rep in replicas {
        let manga_by_id: HashMap<i64, &MangaBackup> =
            rep.manga.iter().map(|m| (m.id, m)).collect();

        // 2. Merge favourites
        if flags.favourites {
            for fav in &rep.favourites {
                if fav.deleted_at > 0 {
                    continue;
                }
                let Some(mb) = manga_by_id.get(&fav.manga_id) else {
                    continue;
                };
                let url_norm = mb.url.trim_end_matches('/').to_ascii_lowercase();
                let title_norm = mb.title.trim().to_ascii_lowercase();
                let target_key = key_by_url
                    .get(&url_norm)
                    .or_else(|| key_by_title.get(&title_norm))
                    .cloned()
                    .unwrap_or_else(|| format!("{}::{}", mb.source, mb.url));

                let shelf_id = cat_id_by_remote_uid.get(&fav.category_uid).copied();
                let entry = entries.entry(target_key.clone()).or_insert_with(|| {
                    merged_series += 1;
                    key_by_url.insert(url_norm.clone(), target_key.clone());
                    key_by_title.insert(title_norm.clone(), target_key.clone());
                    LibraryEntry {
                        source: mb.source.clone(),
                        origin_label: mb.source.clone(),
                        manga: json!({
                            "url": mb.url,
                            "title": mb.title,
                            "thumbnail_url": mb.cover_url,
                            "author": mb.authors,
                        }),
                        pinned: true,
                        added_at: fav.created_at.max(epoch_ms()),
                        chapters: std::sync::Arc::new(Vec::new()),
                        progress: None,
                        muted_groups: Vec::new(),
                        groups_locked: false,
                        sync: None,
                        sync1: None,
                        marks: Default::default(),
                        saved_marks: Default::default(),
                        shelves: Vec::new(),
                        track_links: Vec::new(),
                        per_chapter_marks: false,
                        cleared_ts: 0,
                        bookmarked: false,
                        read_later: false,
                    }
                });
                if !entry.pinned {
                    entry.pinned = true;
                    merged_series += 1;
                }
                if let Some(sid) = shelf_id {
                    if !entry.shelves.contains(&sid) {
                        entry.shelves.push(sid);
                    }
                }
            }
        }

        // 3. Merge reading history (newest updated_at wins)
        if flags.history {
            for rh in &rep.history {
                if rh.deleted_at > 0 {
                    continue;
                }
                let Some(mb) = manga_by_id.get(&rh.manga_id) else {
                    continue;
                };
                let url_norm = mb.url.trim_end_matches('/').to_ascii_lowercase();
                let title_norm = mb.title.trim().to_ascii_lowercase();
                let Some(target_key) = key_by_url
                    .get(&url_norm)
                    .or_else(|| key_by_title.get(&title_norm))
                    .cloned()
                else {
                    continue;
                };
                if let Some(entry) = entries.get_mut(&target_key) {
                    let local_at = entry.progress.as_ref().map_or(0, |p| p.at);
                    if rh.updated_at > local_at {
                        let ep_url = entry
                            .progress
                            .as_ref()
                            .map(|p| p.ep_url.clone())
                            .unwrap_or_else(|| format!("{}#ch-{}", mb.url, rh.chapter_id));
                        let ep_title = entry
                            .progress
                            .as_ref()
                            .map(|p| p.ep_title.clone())
                            .unwrap_or_else(|| {
                                if rh.chapters_count > 0 {
                                    format!("Chapter ({}%)", (rh.percent * 100.0).round() as i32)
                                } else {
                                    "Synced chapter".into()
                                }
                            });
                        entry.progress = Some(ReadCursor {
                            ep_url,
                            ep_title,
                            page: rh.page.max(0) as usize,
                            pages: entry.progress.as_ref().map_or(0, |p| p.pages),
                            at: rh.updated_at,
                        });
                        merged_series += 1;
                    }
                }
            }
        }
    }

    (merged_series, merged_cats)
}
