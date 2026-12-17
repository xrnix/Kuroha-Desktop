//! Optional Kuroha Novel Reader Add-on sidecar manager (LNReader v3 + EPUB 2/3).
//!
//! Zero novel sites are baked into Kuroha Desktop. The optional `kuroha-novel-addon`
//! binary (downloaded from GitHub Releases with SHA-256 verification) runs out-of-process
//! over JSON-RPC stdio and consumes 0 MB RAM when uninstalled or idle.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{LazyLock, Mutex};

pub const ADDON_RELEASES_API: &str =
    "https://api.github.com/repos/xrnix/kuroha-novel-addon/releases/latest";

/// Normalize a source or plugin URL to its lowercase registrable domain (e.g.
/// `https://www.asuracomic.net/series` -> `asuracomic.net`) for pairing
/// manga sources with their LNReader novel counterparts.
pub fn normalize_domain(url: &str) -> String {
    let trimmed = url.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&trimmed);
    let host_port = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = host_port.split(':').next().unwrap_or_default().trim_matches('.');
    if host.is_empty() {
        return String::new();
    }
    let stripped = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .or_else(|| host.strip_prefix("mobile."))
        .unwrap_or(host);
    let parts: Vec<&str> = stripped.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 3 {
        let last = parts[parts.len() - 1];
        let prev = parts[parts.len() - 2];
        if last.len() == 2 && matches!(prev, "co" | "com" | "org" | "net" | "ac" | "gov") {
            return parts[parts.len() - 3..].join(".");
        }
        return parts[parts.len() - 2..].join(".");
    }
    stripped.to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NovelPluginInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub script_url: String,
    #[serde(default)]
    pub is_installed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NovelItem {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub cover: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NovelChapterItem {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub release_time: Option<String>,
    #[serde(default)]
    pub chapter_number: Option<f32>,
    #[serde(default)]
    pub depth: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NovelDetails {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<NovelChapterItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpubChapterRef {
    pub title: String,
    pub href: String,
    #[serde(default)]
    pub depth: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpubBook {
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover_base64: Option<String>,
    #[serde(default)]
    pub chapters: Vec<EpubChapterRef>,
    #[serde(default)]
    pub is_drm_protected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NovelBlock {
    Heading {
        level: u8,
        text: String,
        char_offset: usize,
    },
    Paragraph {
        text: String,
        char_offset: usize,
    },
    Blockquote {
        text: String,
        char_offset: usize,
    },
    Image {
        src: String,
        alt: String,
        char_offset: usize,
    },
    Rule {
        char_offset: usize,
    },
}

pub fn platform_asset_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "kuroha-novel-addon-windows-x86_64.exe"
    }
    #[cfg(target_os = "macos")]
    {
        "kuroha-novel-addon-macos-arm64"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "kuroha-novel-addon-linux-x86_64"
    }
}

pub fn addon_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("kuroha/addons");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/kuroha/addons");
    }
    PathBuf::from("addons")
}

pub fn addon_data_dir() -> PathBuf {
    addon_dir().join("novel-data")
}

pub fn addon_binary_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    let name = "kuroha-novel-addon.exe";
    #[cfg(not(target_os = "windows"))]
    let name = "kuroha-novel-addon";
    addon_dir().join(name)
}

pub fn is_installed() -> bool {
    addon_binary_path().is_file()
}

pub fn uninstall() -> Result<(), String> {
    shutdown_sidecar();
    let bin = addon_binary_path();
    if bin.exists() {
        fs::remove_file(&bin).map_err(|e| format!("Failed to remove add-on binary: {}", e))?;
    }
    Ok(())
}

/// Download the latest platform sidecar binary from `xrnix/kuroha-novel-addon`
/// GitHub Releases and verify its SHA-256 against `checksums.sha256`.
pub fn download_and_install() -> Result<String, String> {
    shutdown_sidecar();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .user_agent("Kuroha-Desktop/0.8.5")
        .build()
        .into();

    let mut rel_resp = agent
        .get(ADDON_RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Failed checking latest novel add-on release: {}", e))?;
    let rel_text = rel_resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let rel_json: Value = serde_json::from_str(&rel_text).map_err(|e| e.to_string())?;
    let tag = rel_json
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("latest")
        .to_string();
    let assets = rel_json
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "Release contains no downloadable assets".to_string())?;

    let target_name = platform_asset_name();
    let mut bin_url: Option<String> = None;
    let mut checksums_url: Option<String> = None;

    for a in assets {
        let name = a.get("name").and_then(Value::as_str).unwrap_or("");
        let url = a
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or("");
        if name == target_name {
            bin_url = Some(url.to_string());
        } else if name == "checksums.sha256" {
            checksums_url = Some(url.to_string());
        }
    }

    let bin_url = bin_url.ok_or_else(|| {
        format!(
            "Release {} does not contain desktop asset '{}'",
            tag, target_name
        )
    })?;

    let expected_hash = if let Some(cs_url) = checksums_url {
        let mut cs_resp = agent
            .get(&cs_url)
            .call()
            .map_err(|e| format!("Failed downloading checksums.sha256: {}", e))?;
        let cs_text = cs_resp
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        cs_text.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let fname = parts.next()?;
            if fname.ends_with(target_name) {
                Some(hash.to_ascii_lowercase())
            } else {
                None
            }
        })
    } else {
        None
    };

    let mut bin_resp = agent
        .get(&bin_url)
        .call()
        .map_err(|e| format!("Failed downloading {}: {}", target_name, e))?;
    let bytes = bin_resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Failed reading add-on binary: {}", e))?;

    if let Some(expected) = expected_hash {
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected {
            return Err(format!(
                "SHA-256 verification failed (expected {}, got {})",
                expected, actual
            ));
        }
    }

    let dir = addon_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = addon_binary_path();
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(tag)
}

struct SidecarProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

static SIDECAR: LazyLock<Mutex<Option<SidecarProc>>> = LazyLock::new(|| Mutex::new(None));

pub fn shutdown_sidecar() {
    if let Ok(mut guard) = SIDECAR.lock() {
        if let Some(mut proc) = guard.take() {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
        }
    }
}

fn ensure_sidecar<'a>(guard: &'a mut Option<SidecarProc>) -> Result<&'a mut SidecarProc, String> {
    let alive = guard
        .as_mut()
        .is_some_and(|proc| proc.child.try_wait().ok().flatten().is_none());
    if !alive {
        *guard = None;
    }
    if guard.is_some() {
        return Ok(guard.as_mut().unwrap());
    }

    let bin = addon_binary_path();
    if !bin.is_file() {
        return Err("Kuroha Novel Engine is not installed. Install it in Extensions → Novels or Settings → Novels.".into());
    }
    let data = addon_data_dir();
    let _ = fs::create_dir_all(&data);

    let mut child = Command::new(&bin)
        .arg("--data-dir")
        .arg(&data)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed launching novel add-on sidecar: {}", e))?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Failed opening sidecar stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed opening sidecar stdout".to_string())?;

    *guard = Some(SidecarProc {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        next_id: 1,
    });
    Ok(guard.as_mut().unwrap())
}

pub fn rpc_call(method: &str, params: Value) -> Result<Value, String> {
    let mut guard = SIDECAR
        .lock()
        .map_err(|_| "Novel add-on mutex poisoned".to_string())?;
    let proc = ensure_sidecar(&mut guard)?;
    let id = proc.next_id;
    proc.next_id += 1;

    let req = json!({
        "id": id,
        "method": method,
        "params": params,
    });
    let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    if writeln!(proc.stdin, "{}", line).is_err() || proc.stdin.flush().is_err() {
        *guard = None;
        return Err("Novel add-on sidecar disconnected".into());
    }

    let mut resp_line = String::new();
    match proc.stdout.read_line(&mut resp_line) {
        Ok(0) | Err(_) => {
            *guard = None;
            return Err("Novel add-on sidecar closed unexpectedly".into());
        }
        Ok(_) => {}
    }

    let resp: Value = serde_json::from_str(&resp_line)
        .map_err(|e| format!("Invalid sidecar response JSON: {}", e))?;
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

pub fn get_repo_urls() -> Result<Vec<String>, String> {
    let v = rpc_call("getRepoUrls", json!({}))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn add_repo_url(url: &str) -> Result<Vec<String>, String> {
    let v = rpc_call("addRepoUrl", json!({ "url": url }))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn remove_repo_url(url: &str) -> Result<Vec<String>, String> {
    let v = rpc_call("removeRepoUrl", json!({ "url": url }))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn fetch_repo_plugins(repo_url: &str) -> Result<Vec<NovelPluginInfo>, String> {
    let v = rpc_call("fetchRepoPlugins", json!({ "repoUrl": repo_url }))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[derive(Default)]
struct NovelCache {
    installed: Option<Vec<NovelPluginInfo>>,
    popular: std::collections::HashMap<(String, u32), (std::time::Instant, Vec<NovelItem>)>,
    details: std::collections::HashMap<(String, String), (std::time::Instant, NovelDetails)>,
    chapters: std::collections::HashMap<(String, String), String>,
}

fn novel_cache() -> &'static Mutex<NovelCache> {
    static CACHE: std::sync::OnceLock<Mutex<NovelCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(NovelCache::default()))
}

pub fn invalidate_cache() {
    if let Ok(mut c) = novel_cache().lock() {
        c.installed = None;
        c.popular.clear();
        c.details.clear();
        c.chapters.clear();
    }
}

pub fn install_plugin(plugin: &NovelPluginInfo) -> Result<bool, String> {
    let v = rpc_call("installPlugin", json!({ "plugin": plugin }))?;
    let ok: bool = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        c.installed = None;
    }
    Ok(ok)
}

pub fn uninstall_plugin(plugin_id: &str) -> Result<bool, String> {
    let v = rpc_call("uninstallPlugin", json!({ "pluginId": plugin_id }))?;
    let ok: bool = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        c.installed = None;
        c.popular.retain(|(pid, _), _| pid != plugin_id);
        c.details.retain(|(pid, _), _| pid != plugin_id);
        c.chapters.retain(|(pid, _), _| pid != plugin_id);
    }
    Ok(ok)
}

pub fn get_installed_plugins() -> Result<Vec<NovelPluginInfo>, String> {
    if let Ok(c) = novel_cache().lock() {
        if let Some(ref list) = c.installed {
            return Ok(list.clone());
        }
    }
    let v = rpc_call("getInstalledPlugins", json!({}))?;
    let list: Vec<NovelPluginInfo> = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        c.installed = Some(list.clone());
    }
    Ok(list)
}

pub fn get_popular(plugin_id: &str, page: u32) -> Result<Vec<NovelItem>, String> {
    let key = (plugin_id.to_string(), page);
    if let Ok(c) = novel_cache().lock() {
        if let Some((at, items)) = c.popular.get(&key) {
            if at.elapsed() < std::time::Duration::from_secs(240) {
                return Ok(items.clone());
            }
        }
    }
    let v = rpc_call("getPopular", json!({ "pluginId": plugin_id, "page": page }))?;
    let items: Vec<NovelItem> = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        if c.popular.len() > 64 {
            c.popular.clear();
        }
        c.popular.insert(key, (std::time::Instant::now(), items.clone()));
    }
    Ok(items)
}

pub fn search(plugin_id: &str, query: &str, page: u32) -> Result<Vec<NovelItem>, String> {
    let v = rpc_call(
        "search",
        json!({ "pluginId": plugin_id, "query": query, "page": page }),
    )?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn get_details(plugin_id: &str, novel_path: &str) -> Result<NovelDetails, String> {
    let key = (plugin_id.to_string(), novel_path.to_string());
    if let Ok(c) = novel_cache().lock() {
        if let Some((at, det)) = c.details.get(&key) {
            if at.elapsed() < std::time::Duration::from_secs(600) {
                return Ok(det.clone());
            }
        }
    }
    let v = rpc_call(
        "getDetails",
        json!({ "pluginId": plugin_id, "novelPath": novel_path }),
    )?;
    let det: NovelDetails = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        if c.details.len() > 48 {
            c.details.clear();
        }
        c.details.insert(key, (std::time::Instant::now(), det.clone()));
    }
    Ok(det)
}

pub fn get_chapter_html(plugin_id: &str, chapter_path: &str) -> Result<String, String> {
    let key = (plugin_id.to_string(), chapter_path.to_string());
    if let Ok(c) = novel_cache().lock() {
        if let Some(html) = c.chapters.get(&key) {
            return Ok(html.clone());
        }
    }
    let v = rpc_call(
        "getChapterHtml",
        json!({ "pluginId": plugin_id, "chapterPath": chapter_path }),
    )?;
    let html: String = serde_json::from_value(v).map_err(|e| e.to_string())?;
    if let Ok(mut c) = novel_cache().lock() {
        if c.chapters.len() > 128 {
            c.chapters.clear();
        }
        c.chapters.insert(key, html.clone());
    }
    Ok(html)
}

pub fn parse_epub(path: &Path) -> Result<EpubBook, String> {
    let v = rpc_call("parseEpub", json!({ "path": path.to_string_lossy() }))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn read_epub_chapter_html(path: &Path, href: &str) -> Result<String, String> {
    let v = rpc_call(
        "readEpubChapterHtml",
        json!({ "path": path.to_string_lossy(), "href": href }),
    )?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub fn parse_html_blocks(html: &str) -> Result<Vec<NovelBlock>, String> {
    let v = rpc_call("parseHtmlBlocks", json!({ "html": html }))?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}
