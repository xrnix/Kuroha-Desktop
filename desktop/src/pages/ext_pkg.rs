//! Extension repository index, signing-key verification, and local JAR installer.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const DEFAULT_SIGNING_KEY: &str =
    "9add655a78e96c4ec7a53ef89dccb557cb5d767489fac5e785d671a5a75d4da2";
const INDEX_BYTE_CAP: u64 = 64 * 1024 * 1024;
const ICON_BYTE_CAP: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ExtRepo {
    pub url: String,
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug)]
pub struct ExtBundle {
    pub pkg: String,
    pub name: String,
    pub version: String,
    pub langs: Vec<String>,
    pub nsfw: bool,
    pub mixed: bool,
    pub origin_ids: Vec<String>,
    pub sites: Vec<String>,
    pub site: Option<String>,
    pub badge_url: String,
    jar_url: String,
    pub key: String,
}

impl ExtBundle {
    pub fn rust_source(
        pkg: String,
        origin_ids: Vec<String>,
        name: String,
        langs: Vec<String>,
        nsfw: bool,
        mixed: bool,
        badge_url: String,
        tier_label: &str,
    ) -> Self {
        Self {
            pkg,
            name,
            version: tier_label.to_string(),
            langs,
            nsfw,
            mixed,
            origin_ids,
            sites: Vec::new(),
            site: None,
            badge_url,
            jar_url: String::new(),
            key: String::new(),
        }
    }

    pub fn orphan(pkg: &str, name: &str, version: &str, langs: Vec<String>) -> Self {
        Self {
            pkg: pkg.into(),
            name: name.into(),
            version: version.into(),
            langs,
            nsfw: false,
            mixed: false,
            origin_ids: Vec::new(),
            sites: Vec::new(),
            site: None,
            badge_url: String::new(),
            jar_url: String::new(),
            key: String::new(),
        }
    }

    pub fn rows(&self) -> Vec<ExtBundle> {
        if self.sites.is_empty() {
            vec![self.clone()]
        } else {
            self.sites
                .iter()
                .map(|label| ExtBundle {
                    name: label.clone(),
                    site: Some(label.clone()),
                    ..self.clone()
                })
                .collect()
        }
    }
}

pub fn extract_site_label(raw_name: &str) -> String {
    let Some((prefix, suffix)) = raw_name.rsplit_once(" (") else {
        return raw_name.to_owned();
    };
    let is_id_suffix = suffix
        .strip_suffix(')')
        .is_some_and(|inner| !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()));
    if is_id_suffix { prefix.to_owned() } else { raw_name.to_owned() }
}

fn partition_sites(sources: &[(String, String)]) -> Vec<String> {
    let mut distinct = Vec::new();
    let mut multi_per_lang = false;
    for (lang, name) in sources {
        let base = extract_site_label(name);
        if sources.iter().any(|(l, n)| l == lang && extract_site_label(n) != base) {
            multi_per_lang = true;
        }
        if !distinct.contains(&base) {
            distinct.push(base);
        }
    }
    if multi_per_lang { distinct } else { Vec::new() }
}

fn http_client() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(4)))
                .timeout_global(Some(Duration::from_secs(15)))
                .build(),
        )
    })
}

pub fn download_ext_icon(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = http_client()
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(ICON_BYTE_CAP)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn canonical_index_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let folder = match trimmed.rsplit_once('/') {
        Some((dir, leaf)) if leaf.ends_with(".json") || leaf.ends_with(".pb") => dir,
        _ => trimmed,
    };
    format!("{folder}/index.json")
}

pub fn register_repo(input: &str) -> Result<ExtRepo, String> {
    let url = canonical_index_url(input);
    if !url.starts_with("https://") {
        return Err("Repository URLs must begin with https://".into());
    }
    let body = download_text(&url)?;
    let doc: Value =
        serde_json::from_str(&body).map_err(|_| format!("{url} is not a valid repository index"))?;
    let key = doc["signingKey"]
        .as_str()
        .filter(|k| k.len() == 64)
        .ok_or("This repo doesn't list a signing key")?
        .to_lowercase();
    let name = doc["name"].as_str().unwrap_or("Repo").to_string();
    let exts = decode_index_json(&body, &key)?;
    if exts.is_empty() {
        return Err(
            "This repo has no desktop (.jar) builds, so Kuroha can't use its extensions".into(),
        );
    }
    Ok(ExtRepo { url, name, key })
}

pub fn download_repo_index(repos: &[ExtRepo], data_dir: &Path) -> (Vec<ExtBundle>, Vec<String>) {
    let mut combined = Vec::new();
    let mut errs = Vec::new();
    for repo in repos {
        let attempt = download_text(&repo.url).and_then(|raw| {
            let exts = decode_index_json(&raw, &repo.key)?;
            persist_repo_index(&repo.url, &exts);
            Ok(exts)
        });
        match attempt {
            Ok(exts) => combined.extend(exts),
            Err(err) => {
                errs.push(format!("{}: {err}", repo.name));
                combined.extend(load_repo_with_fallback(repo, data_dir));
            }
        }
    }
    combined.sort_by_key(|e| e.name.to_lowercase());
    (combined, errs)
}

fn join_lines(items: &[String]) -> String {
    items.join("\n")
}

fn split_lines(raw: String) -> Vec<String> {
    if raw.is_empty() {
        Vec::new()
    } else {
        raw.split('\n').map(str::to_string).collect()
    }
}

fn persist_repo_index(url: &str, exts: &[ExtBundle]) {
    crate::cache_db::with(|conn| {
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM repo_exts WHERE repo = ?1", [url])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO repo_exts(repo, pos, pkg, name, version, langs, nsfw, mixed, origin_ids, sites, site, badge_url, jar_url, key)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?;
            for (pos, ext) in exts.iter().enumerate() {
                stmt.execute(rusqlite::params![
                    url,
                    pos as i64,
                    ext.pkg,
                    ext.name,
                    ext.version,
                    join_lines(&ext.langs),
                    ext.nsfw,
                    ext.mixed,
                    join_lines(&ext.origin_ids),
                    join_lines(&ext.sites),
                    ext.site,
                    ext.badge_url,
                    ext.jar_url,
                    ext.key
                ])?;
            }
        }
        tx.commit()
    });
}

fn query_repo_index(url: &str, key: &str) -> Vec<ExtBundle> {
    crate::cache_db::with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT pkg, name, version, langs, nsfw, mixed, origin_ids, sites, site, badge_url, jar_url, key
             FROM repo_exts WHERE repo = ?1 AND key = ?2 ORDER BY pos",
        )?;
        stmt.query_map([url, key], |r| {
            Ok(ExtBundle {
                pkg: r.get(0)?,
                name: r.get(1)?,
                version: r.get(2)?,
                langs: split_lines(r.get(3)?),
                nsfw: r.get(4)?,
                mixed: r.get(5)?,
                origin_ids: split_lines(r.get(6)?),
                sites: split_lines(r.get(7)?),
                site: r.get(8)?,
                badge_url: r.get(9)?,
                jar_url: r.get(10)?,
                key: r.get(11)?,
            })
        })?
        .collect()
    })
    .unwrap_or_default()
}

fn load_repo_with_fallback(repo: &ExtRepo, data_dir: &Path) -> Vec<ExtBundle> {
    let cached = query_repo_index(&repo.url, &repo.key);
    if !cached.is_empty() {
        return cached;
    }
    let old_file = legacy_cache_file(data_dir, repo);
    let Some(exts) = std::fs::read_to_string(&old_file)
        .ok()
        .and_then(|raw| decode_index_json(&raw, &repo.key).ok())
    else {
        return Vec::new();
    };
    persist_repo_index(&repo.url, &exts);
    let _ = std::fs::remove_file(old_file);
    exts
}

fn legacy_cache_file(data_dir: &Path, repo: &ExtRepo) -> PathBuf {
    data_dir
        .join("repos")
        .join(format!("{:016x}.json", crate::fnv(&repo.url)))
}

pub fn read_cached_catalog(repos: &[ExtRepo], data_dir: &Path) -> Vec<ExtBundle> {
    let mut all: Vec<ExtBundle> = repos
        .iter()
        .flat_map(|r| load_repo_with_fallback(r, data_dir))
        .collect();
    all.sort_by_key(|e| e.name.to_lowercase());
    all
}

fn decode_index_json(raw: &str, pinned_key: &str) -> Result<Vec<ExtBundle>, String> {
    let doc: Value = serde_json::from_str(raw).map_err(|e| format!("repo index: {e}"))?;
    check_signing_key(doc["signingKey"].as_str(), pinned_key)?;
    let list = doc["extensionList"]["extensions"]
        .as_array()
        .ok_or("repository index contains no extensions")?;
    Ok(list
        .iter()
        .filter_map(|item| parse_ext_record(item, pinned_key))
        .collect())
}

fn parse_ext_record(item: &Value, pinned_key: &str) -> Option<ExtBundle> {
    let sources = item["sources"].as_array()?;
    let mut langs: Vec<String> = sources
        .iter()
        .filter_map(|s| s["language"].as_str().map(str::to_string))
        .collect();
    let pairs: Vec<(String, String)> = sources
        .iter()
        .filter_map(|s| {
            Some((
                s["language"].as_str()?.to_string(),
                s["name"].as_str()?.to_string(),
            ))
        })
        .collect();

    langs.sort();
    langs.dedup();
    if langs.len() > 3 {
        langs = vec!["all".into()];
    }

    Some(ExtBundle {
        pkg: item["packageName"].as_str()?.to_string(),
        name: item["name"]
            .as_str()?
            .trim_start_matches("Tachiyomi: ")
            .to_string(),
        version: item["versionName"].as_str().unwrap_or("0").to_string(),
        langs,
        nsfw: item["contentWarning"] == "CONTENT_WARNING_NSFW",
        mixed: item["contentWarning"] == "CONTENT_WARNING_MIXED",
        origin_ids: sources
            .iter()
            .filter_map(|s| s["id"].as_str().map(str::to_string))
            .collect(),
        sites: partition_sites(&pairs),
        site: None,
        badge_url: item["resources"]["iconUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        jar_url: item["resources"]["jarUrl"].as_str()?.to_string(),
        key: pinned_key.to_string(),
    })
}

fn ext_folder(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions")
}

pub fn install(ext: &ExtBundle, data_dir: &Path) -> Result<PathBuf, String> {
    let dir = ext_folder(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let jar_path = dir.join(format!("{}-{}.jar", ext.pkg, ext.version));
    if !jar_path.exists() {
        let bytes = download_bytes(&ext.jar_url)?;
        let staged = jar_path.with_extension("part");
        std::fs::write(&staged, bytes)
            .and_then(|_| std::fs::rename(&staged, &jar_path))
            .map_err(|e| e.to_string())?;
    }
    std::fs::write(jar_path.with_extension("key"), &ext.key).map_err(|e| e.to_string())?;
    for (pkg, old_jar) in installed(data_dir) {
        if pkg == ext.pkg && old_jar != jar_path {
            remove_jar_pair(&old_jar);
        }
    }
    Ok(jar_path)
}

fn remove_jar_pair(jar: &Path) {
    let _ = std::fs::remove_file(jar);
    let _ = std::fs::remove_file(jar.with_extension("key"));
}

pub fn cache_key_for(jar: &Path) -> String {
    std::fs::read_to_string(jar.with_extension("key"))
        .map(|k| k.trim().to_lowercase())
        .unwrap_or_else(|_| DEFAULT_SIGNING_KEY.into())
}

pub fn parse_version_num(jar: &Path) -> String {
    jar.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once('-'))
        .map_or(String::new(), |(_, ver)| ver.to_string())
}

pub fn uninstall(pkg: &str, data_dir: &Path) {
    for (installed_pkg, jar) in installed(data_dir) {
        if installed_pkg == pkg {
            remove_jar_pair(&jar);
        }
    }
}

pub fn installed(data_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(ext_folder(data_dir)) else {
        return Vec::new();
    };
    let mut jars: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| Some((pkg_from_jar_name(p.file_name()?.to_str()?)?, p)))
        .collect();
    jars.sort();
    jars
}

fn pkg_from_jar_name(name: &str) -> Option<String> {
    Some(name.strip_suffix(".jar")?.rsplit_once('-')?.0.to_string())
}

fn check_signing_key(listed: Option<&str>, pinned: &str) -> Result<(), String> {
    match listed {
        Some(k) if k.eq_ignore_ascii_case(pinned) => Ok(()),
        Some(k) => Err(format!(
            "this repo now lists a different signing key ({k}), so nothing from it will be installed. \
             It may have changed hands or been tampered with. Remove and re-add it only if you trust the new key."
        )),
        None => Err("repository index missing signingKey".into()),
    }
}

fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = http_client()
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(INDEX_BYTE_CAP)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn download_text(url: &str) -> Result<String, String> {
    let mut resp = http_client()
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(INDEX_BYTE_CAP)
        .read_to_string()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static DB_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn mk_repo() -> ExtRepo {
        ExtRepo {
            url: "https://r.example/index.json".into(),
            name: "R".into(),
            key: "ab".repeat(32),
        }
    }

    fn sample_ext(idx: usize) -> ExtBundle {
        ExtBundle {
            pkg: format!("pkg.{idx}"),
            name: format!("Ext {idx}"),
            version: "1.4.2".into(),
            langs: vec!["en".into(), "ja".into()],
            nsfw: true,
            mixed: true,
            origin_ids: vec!["11".into(), "22".into()],
            sites: vec!["a.example".into(), "b.example".into()],
            site: Some("a.example".into()),
            badge_url: "https://i.example/icon.png".into(),
            jar_url: "https://j.example/ext.jar".into(),
            key: mk_repo().key,
        }
    }

    #[test]
    fn test_repo_index_persistence() {
        let _lock = DB_TEST_LOCK.lock().unwrap();
        let db_path = std::env::temp_dir().join(format!("kuroha-cache-{}-exts.db", std::process::id()));
        crate::cache_db::open(&db_path);
        let items = vec![
            sample_ext(2),
            sample_ext(1),
            ExtBundle {
                langs: vec![],
                origin_ids: vec![],
                sites: vec![],
                site: None,
                nsfw: false,
                mixed: false,
                ..sample_ext(3)
            },
        ];
        persist_repo_index(&mk_repo().url, &items);
        let loaded = query_repo_index(&mk_repo().url, &mk_repo().key);
        assert_eq!(format!("{loaded:?}"), format!("{items:?}"));
        persist_repo_index(&mk_repo().url, &items[..1]);
        assert_eq!(query_repo_index(&mk_repo().url, &mk_repo().key).len(), 1);
        assert!(query_repo_index(&mk_repo().url, &"cd".repeat(32)).is_empty());
    }

    #[test]
    fn test_legacy_repo_json_migration() {
        let _lock = DB_TEST_LOCK.lock().unwrap();
        let root = std::env::temp_dir().join(format!("kuroha-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = ExtRepo {
            url: "https://legacy.example/index.json".into(),
            ..mk_repo()
        };
        std::fs::create_dir_all(root.join("repos")).unwrap();
        let payload = serde_json::json!({
            "signingKey": repo.key,
            "extensionList": {
                "extensions": [{
                    "packageName": "pkg.old",
                    "name": "Tachiyomi: Old",
                    "versionName": "1.0",
                    "sources": [{ "id": "5", "language": "en", "name": "Old" }],
                    "resources": { "jarUrl": "https://j.example/old.jar" }
                }]
            }
        });
        let legacy_path = legacy_cache_file(&root, &repo);
        std::fs::write(&legacy_path, payload.to_string()).unwrap();
        let db_path = std::env::temp_dir().join(format!("kuroha-cache-{}-exts.db", std::process::id()));
        crate::cache_db::open(&db_path);
        let loaded = load_repo_with_fallback(&repo, &root);
        let pkgs: Vec<_> = loaded.iter().map(|e| e.pkg.as_str()).collect();
        assert_eq!(pkgs, ["pkg.old"]);
        assert!(!legacy_path.exists());
        assert_eq!(load_repo_with_fallback(&repo, &root).len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn test_signing_key_pinning() {
        assert!(check_signing_key(Some(DEFAULT_SIGNING_KEY), DEFAULT_SIGNING_KEY).is_ok());
        assert!(check_signing_key(Some(&DEFAULT_SIGNING_KEY.to_uppercase()), DEFAULT_SIGNING_KEY).is_ok());
        let bad = "00".repeat(32);
        assert!(
            check_signing_key(Some(bad.as_str()), DEFAULT_SIGNING_KEY)
                .unwrap_err()
                .contains("different signing key")
        );
        assert!(check_signing_key(None, DEFAULT_SIGNING_KEY).is_err());
    }

    #[test]
    fn test_repo_url_normalization() {
        let expected = "https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json";
        for raw in [
            "https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.min.json",
            "https://raw.githubusercontent.com/keiyoushi/extensions/repo/repo.json",
            "https://raw.githubusercontent.com/keiyoushi/extensions/repo/",
            " https://raw.githubusercontent.com/keiyoushi/extensions/repo ",
        ] {
            assert_eq!(canonical_index_url(raw), expected);
        }
    }

    #[test]
    fn test_index_json_and_jar_pkg() {
        let doc = serde_json::json!({
            "signingKey": DEFAULT_SIGNING_KEY,
            "extensionList": { "extensions": [
                {
                    "name": "Tachiyomi: Zeta", "packageName": "a.zeta", "versionName": "1.4.2",
                    "contentWarning": "CONTENT_WARNING_NSFW", "resources": { "jarUrl": "https://x/z.jar" },
                    "sources": [{ "language": "en", "id": "11" }, { "language": "es" }, { "language": "en" }]
                },
                {
                    "name": "Alpha", "packageName": "a.alpha", "versionName": "1.0",
                    "contentWarning": "CONTENT_WARNING_MIXED", "resources": { "jarUrl": "https://x/a.jar" },
                    "sources": [{ "language": "fr" }, { "language": "de" }, { "language": "it" }, { "language": "pt" }]
                }
            ]}
        });
        let mut parsed = decode_index_json(&doc.to_string(), DEFAULT_SIGNING_KEY).unwrap();
        parsed.sort_by_key(|e| e.name.to_lowercase());
        let names: Vec<_> = parsed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Zeta"]);
        assert_eq!(parsed[0].langs, ["all"]);
        assert_eq!(parsed[1].langs, ["en", "es"]);
        assert_eq!(parsed[1].origin_ids, ["11"]);
        assert!(parsed[1].nsfw && !parsed[0].nsfw && parsed[0].mixed && !parsed[1].mixed);
        assert_eq!(
            pkg_from_jar_name("eu.kanade.tachiyomi.extension.all.mangadex-1.6.4.jar").unwrap(),
            "eu.kanade.tachiyomi.extension.all.mangadex"
        );
        assert_eq!(pkg_from_jar_name("x.part"), None);
    }

    #[test]
    fn test_multi_site_jar_split() {
        let mk_pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(l, n)| (l.to_string(), n.to_string())).collect()
        };
        assert_eq!(
            partition_sites(&mk_pairs(&[("en", "LewdManhwa"), ("en", "Toonx"), ("en", "Toonz")])),
            ["LewdManhwa", "Toonx", "Toonz"]
        );
        assert!(partition_sites(&mk_pairs(&[("all", "Komga"), ("all", "Komga (2)"), ("all", "Komga (3)")])).is_empty());
        assert!(partition_sites(&mk_pairs(&[("en", "MangaToon"), ("es", "MangaToon"), ("fr", "MangaToon")])).is_empty());
        assert!(partition_sites(&mk_pairs(&[("en", "Site"), ("es", "Sitio")])).is_empty());
        assert_eq!(extract_site_label("Shadow Manga (+18)"), "Shadow Manga (+18)");
    }

    #[test]
    #[ignore = "needs the network"]
    fn test_live_keiyoushi_fetch() {
        let repo = register_repo("https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.min.json").unwrap();
        assert_eq!(repo.key, DEFAULT_SIGNING_KEY);
        let tmp = std::env::temp_dir().join("kuroha-repo-test");
        let (exts, errs) = download_repo_index(&[repo], &tmp);
        assert!(errs.is_empty() && exts.len() > 100);
    }
}
