//! Size-bounded LRU disk cache for chapter page payloads backed by SQLite metadata.

use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

static ROOT_DIR: OnceLock<PathBuf> = OnceLock::new();
static LIMIT_BYTES: AtomicU64 = AtomicU64::new(1024 * 1024 * 1024);

pub const CACHE_PRESETS_MB: [u32; 4] = [256, 512, 1024, 2048];
pub const DEFAULT_CACHE_MB: u32 = 1024;

pub fn set_dir(dir: PathBuf) {
    let _ = crate::cache_db::with(|db| import_existing_files(db, &dir));
    let _ = ROOT_DIR.set(dir);
}

fn import_existing_files(db: &Connection, dir: &Path) -> rusqlite::Result<()> {
    let count: i64 = db.query_row("SELECT count(*) FROM pages", [], |row| row.get(0))?;
    if count > 0 {
        return Ok(());
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut insert = db.prepare("INSERT OR IGNORE INTO pages(id, size, used) VALUES(?1, ?2, ?3)")?;
    for item in rd.flatten() {
        let Some(hash_id) = item.file_name().to_str().and_then(|s| u64::from_str_radix(s, 16).ok()) else {
            continue;
        };
        let Ok(meta) = item.metadata() else { continue };
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|ts| ts.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        insert.execute(params![hash_id as i64, meta.len() as i64, mtime_ms])?;
    }
    Ok(())
}

pub fn configure_cache_cap_mb(mb: u32) {
    let cap = mb as u64 * 1024 * 1024;
    LIMIT_BYTES.store(cap, Ordering::Relaxed);
    if let Some(dir) = ROOT_DIR.get() {
        crate::cache_db::with(|db| enforce_budget(db, dir, cap));
    }
}

pub fn clear() {
    if let Some(dir) = ROOT_DIR.get() {
        let _ = std::fs::remove_dir_all(dir);
        crate::cache_db::with(|db| db.execute("DELETE FROM pages", []));
    }
}

/// Stable 64-bit blake3 digest used as on-disk filename and SQLite primary key.
fn digest_key(key: &str) -> u64 {
    let hash = blake3::hash(key.as_bytes());
    u64::from_le_bytes(hash.as_bytes()[..8].try_into().expect("8-byte slice"))
}

fn blob_path(key: &str) -> Option<PathBuf> {
    ROOT_DIR.get().map(|dir| dir.join(format!("{:016x}", digest_key(key))))
}

fn record_access(db: &Connection, id: u64, size: u64) -> rusqlite::Result<usize> {
    db.execute(
        "INSERT INTO pages(id, size, used) VALUES(?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET size = excluded.size, used = excluded.used",
        params![id as i64, size as i64, crate::store::epoch_ms()],
    )
}

pub fn get(key: &str) -> Option<Vec<u8>> {
    let data = std::fs::read(blob_path(key)?).ok()?;
    crate::cache_db::with(|db| record_access(db, digest_key(key), data.len() as u64));
    Some(data)
}

pub fn put(key: &str, downloaded: PathBuf) -> PathBuf {
    let Some(dest) = blob_path(key) else {
        return downloaded;
    };
    let parent = dest.parent().expect("cache blob has parent");
    let stored = std::fs::create_dir_all(parent)
        .and_then(|_| std::fs::rename(&downloaded, &dest).or_else(|_| std::fs::copy(&downloaded, &dest).map(|_| ())));
    if stored.is_err() {
        return downloaded;
    }
    let _ = std::fs::remove_file(&downloaded);
    let byte_len = std::fs::metadata(&dest).map_or(0, |m| m.len());
    let cap = LIMIT_BYTES.load(Ordering::Relaxed);
    crate::cache_db::with(|db| record_access(db, digest_key(key), byte_len).and_then(|_| enforce_budget(db, parent, cap)));
    dest
}

pub fn remove(key: &str) {
    if let Some(path) = blob_path(key) {
        let _ = std::fs::remove_file(path);
        crate::cache_db::with(|db| db.execute("DELETE FROM pages WHERE id = ?1", params![digest_key(key) as i64]));
    }
}

fn enforce_budget(db: &Connection, dir: &Path, cap: u64) -> rusqlite::Result<()> {
    let mut cache_used_bytes: u64 = db.query_row("SELECT COALESCE(SUM(size), 0) FROM pages", [], |row| row.get::<_, i64>(0))? as u64;
    if cache_used_bytes <= cap {
        return Ok(());
    }

    let mut evict_ids = Vec::new();
    {
        let mut query = db.prepare("SELECT id, size FROM pages ORDER BY used ASC")?;
        let iter = query.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? as u64)))?;
        for entry in iter {
            if cache_used_bytes <= cap {
                break;
            }
            let (id, bytes) = entry?;
            cache_used_bytes = cache_used_bytes.saturating_sub(bytes);
            evict_ids.push(id);
        }
    }

    if evict_ids.is_empty() {
        return Ok(());
    }

    let tx = db.unchecked_transaction()?;
    {
        let mut del = tx.prepare("DELETE FROM pages WHERE id = ?1")?;
        for id in evict_ids {
            let _ = std::fs::remove_file(dir.join(format!("{:016x}", id as u64)));
            del.execute(params![id])?;
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_blob(dir: &Path, db: &Connection, id: u64, size: usize, used: i64) {
        std::fs::write(dir.join(format!("{id:016x}")), vec![0u8; size]).unwrap();
        db.execute(
            "INSERT INTO pages(id, size, used) VALUES(?1, ?2, ?3)",
            params![id as i64, size as i64, used],
        )
        .unwrap();
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("kuroha-page-cache-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn test_lru_eviction_order() {
        let (dir, db) = (scratch_dir("evict"), crate::cache_db::memory());
        for (id, ts) in [(1, 10), (2, 20), (3, 30)] {
            write_blob(&dir, &db, id, 100, ts);
        }
        enforce_budget(&db, &dir, 200).unwrap();
        assert!(!dir.join(format!("{:016x}", 1)).exists());
        assert!(dir.join(format!("{:016x}", 2)).exists());
        assert!(dir.join(format!("{:016x}", 3)).exists());
        let remaining: Vec<i64> = db
            .prepare("SELECT id FROM pages ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(remaining, vec![2, 3]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_read_touches_untracked_entry() {
        let (dir, db) = (scratch_dir("touch"), crate::cache_db::memory());
        write_blob(&dir, &db, 1, 100, 10);
        write_blob(&dir, &db, 2, 100, 20);
        record_access(&db, 1, 100).unwrap();
        record_access(&db, 3, 100).unwrap();
        std::fs::write(dir.join(format!("{:016x}", 3)), vec![0u8; 100]).unwrap();
        enforce_budget(&db, &dir, 200).unwrap();
        assert!(!dir.join(format!("{:016x}", 2)).exists(), "least-recently-used goes first");
        assert!(dir.join(format!("{:016x}", 1)).exists());
        assert!(dir.join(format!("{:016x}", 3)).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_adopt_preexisting_cache_files() {
        let (dir, db) = (scratch_dir("adopt"), crate::cache_db::memory());
        std::fs::write(dir.join(format!("{:016x}", 7)), [0u8; 50]).unwrap();
        std::fs::write(dir.join("ignore-me.tmp"), [0u8; 5]).unwrap();
        import_existing_files(&db, &dir).unwrap();
        let rows: Vec<(i64, i64)> = db
            .prepare("SELECT id, size FROM pages")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows, vec![(7, 50)]);
        std::fs::write(dir.join(format!("{:016x}", 8)), [0u8; 50]).unwrap();
        import_existing_files(&db, &dir).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, i64>(0)).unwrap(),
            1,
            "cannot adopt into non-empty cache db"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
