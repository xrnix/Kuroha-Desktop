//! On-demand Adoptium JRE 21 + SHA-256-verified JAR provisioning into `<root>/bin/`.
//!
//! Ported from `koma-server/source-host/src/jvm_runtime.rs`: avoids bundling a ~50 MB JRE
//! in release installers while automatically provisioning JRE 21 on demand with `.part` atomic
//! writes and a single-flight lock.

use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::Mutex;

const JRE_DIR_NAME: &str = "jre-21";
static FLIGHT: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Deserialize)]
struct AdoptiumAsset {
    binary: AdoptiumBinary,
}

#[derive(Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Deserialize)]
struct AdoptiumPackage {
    link: String,
    checksum: String,
}

fn runtime_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into()
}

pub fn adoptium_url() -> Result<String, String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(all(target_os = "linux", target_env = "musl")) {
        "alpine-linux"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        return Err(format!(
            "unsupported JRE platform: {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => {
            return Err(format!(
                "unsupported JRE architecture: {}/{other}",
                std::env::consts::OS
            ));
        }
    };
    Ok(format!(
        "https://api.adoptium.net/v3/assets/latest/21/hotspot?os={os}&architecture={arch}&image_type=jre"
    ))
}

/// Find an existing `java` binary inside `bin_dir/jre-21` or `bin_dir/jre`.
pub fn find_installed_java(bin_dir: &Path) -> Option<PathBuf> {
    for sub in [JRE_DIR_NAME, "jre"] {
        if let Some(p) = find_java(&bin_dir.join(sub)) {
            return Some(p);
        }
    }
    None
}

/// Provision Adoptium JRE 21 into `bin_dir/jre-21` on demand (single-flight, atomic `.part` write).
pub async fn ensure_jre(bin_dir: &Path) -> Result<PathBuf, String> {
    let _guard = FLIGHT.lock().await;
    if let Some(existing) = find_installed_java(bin_dir) {
        return Ok(existing);
    }
    let bin_owned = bin_dir.to_path_buf();
    let api_url = adoptium_url()?;
    tokio::task::spawn_blocking(move || ensure_jre_blocking(&bin_owned, &api_url))
        .await
        .map_err(|e| format!("JRE provisioning task failed: {e}"))?
}

/// Download `url` to `dest` via an atomic `.part` file and verify its lowercase hex SHA-256.
pub fn download_verified_blocking(url: &str, dest: &Path, expected_sha256: &str) -> Result<PathBuf, String> {
    if dest.exists() && sha256_file(dest).is_ok_and(|h| h.eq_ignore_ascii_case(expected_sha256)) {
        return Ok(dest.to_path_buf());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|s| s.to_str()).unwrap_or("tmp")
    ));
    let _ = fs::remove_file(&part);

    let agent = runtime_agent();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("download {url} failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} downloading {url}", resp.status()));
    }

    let mut reader = resp.body_mut().as_reader();
    let mut file = File::create(&part).map_err(|e| format!("create .part failed: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("read stream failed: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| format!("write .part failed: {e}"))?;
    }
    file.flush().map_err(|e| format!("flush .part failed: {e}"))?;
    drop(file);

    let actual = hex_lower(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "checksum mismatch for {}: expected {expected_sha256}, got {actual}",
            dest.display()
        ));
    }
    fs::rename(&part, dest).map_err(|e| {
        let _ = fs::remove_file(&part);
        format!("rename .part failed: {e}")
    })?;
    Ok(dest.to_path_buf())
}

fn ensure_jre_blocking(bin_dir: &Path, api_url: &str) -> Result<PathBuf, String> {
    if let Some(existing) = find_installed_java(bin_dir) {
        return Ok(existing);
    }
    fs::create_dir_all(bin_dir).map_err(|e| format!("create bin_dir failed: {e}"))?;
    let agent = runtime_agent();
    let text = agent
        .get(api_url)
        .call()
        .map_err(|e| format!("Adoptium API error: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Adoptium body error: {e}"))?;
    let assets: Vec<AdoptiumAsset> =
        serde_json::from_str(&text).map_err(|e| format!("Adoptium JSON error: {e}"))?;
    let package = assets
        .into_iter()
        .next()
        .ok_or_else(|| "Adoptium returned no JRE assets".to_string())?
        .binary
        .package;

    let archive_name = package
        .link
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("jre21.tar.gz");
    let archive_path = bin_dir.join(archive_name);
    download_verified_blocking(&package.link, &archive_path, &package.checksum)?;

    let is_zip = Path::new(archive_name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    let staging = tempfile::Builder::new()
        .prefix("jre-21-")
        .tempdir_in(bin_dir)
        .map_err(|e| format!("staging tempdir failed: {e}"))?;

    let extract_res = if is_zip {
        extract_zip(&archive_path, staging.path())
    } else {
        extract_tar_gz(&archive_path, staging.path())
    };
    let _ = fs::remove_file(&archive_path);
    extract_res?;

    let jre_dir = bin_dir.join(JRE_DIR_NAME);
    if jre_dir.exists() {
        fs::remove_dir_all(&jre_dir).map_err(|e| format!("remove old jre failed: {e}"))?;
    }
    let staging_path = staging.keep();
    if let Err(e) = fs::rename(&staging_path, &jre_dir) {
        let _ = fs::remove_dir_all(&staging_path);
        return Err(format!("install jre failed: {e}"));
    }
    find_java(&jre_dir).ok_or_else(|| format!("java binary not found under {}", jre_dir.display()))
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("open tar.gz failed: {e}"))?;
    let dec = GzDecoder::new(file);
    let mut ar = tar::Archive::new(dec);
    ar.unpack(dest).map_err(|e| format!("unpack tar.gz failed: {e}"))
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("open zip failed: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("read zip failed: {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("zip entry error: {e}"))?;
        let Some(rel) = entry.enclosed_name().map(PathBuf::from) else {
            continue;
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("mkdir failed: {e}"))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
            }
            let mut outfile = File::create(&out).map_err(|e| format!("create file failed: {e}"))?;
            io::copy(&mut entry, &mut outfile).map_err(|e| format!("copy zip failed: {e}"))?;
        }
    }
    Ok(())
}

fn find_java(dir: &Path) -> Option<PathBuf> {
    let exe = if cfg!(target_os = "windows") { "java.exe" } else { "java" };
    for entry in walkdir::WalkDir::new(dir).max_depth(4).into_iter().flatten() {
        if entry.file_type().is_file() && entry.file_name() == exe {
            if entry.path().parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new("bin")) {
                return Some(entry.path().to_path_buf());
            }
        }
    }
    None
}
