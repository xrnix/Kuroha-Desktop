//! Ephemeral SQLite store for cached page ledger and extension repository indexes.

use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub const DDL_V1: &str = "
CREATE TABLE IF NOT EXISTS pages (id INTEGER PRIMARY KEY, size INTEGER NOT NULL, used INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS pages_used ON pages(used);
CREATE TABLE IF NOT EXISTS repo_exts (
    repo CLR_TEXT NOT NULL, pos INTEGER NOT NULL, pkg CLR_TEXT NOT NULL, name CLR_TEXT NOT NULL,
    version CLR_TEXT NOT NULL, langs CLR_TEXT NOT NULL, nsfw INTEGER NOT NULL, mixed INTEGER NOT NULL,
    origin_ids CLR_TEXT NOT NULL, sites CLR_TEXT NOT NULL, site CLR_TEXT, badge_url CLR_TEXT NOT NULL,
    jar_url CLR_TEXT NOT NULL, key CLR_TEXT NOT NULL, PRIMARY KEY (repo, pos)
) WITHOUT ROWID;
";

static HANDLE: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();

fn conn_lock() -> &'static Mutex<Option<Connection>> {
    HANDLE.get_or_init(|| Mutex::new(None))
}

fn migrate_repo_exts_if_needed(db: &Connection) -> rusqlite::Result<()> {
    let mut stmt = db.prepare("PRAGMA table_info(repo_exts)")?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<_, _>>()?;
    if cols.is_empty() || (cols.iter().any(|c| c == "origin_ids") && cols.iter().any(|c| c == "badge_url")) {
        return Ok(());
    }
    let has_legacy = cols.iter().any(|c| c == "source_ids") && cols.iter().any(|c| c == "icon_url");
    let tx = db.unchecked_transaction()?;
    if has_legacy {
        tx.execute_batch(
            "ALTER TABLE repo_exts RENAME TO repo_exts_legacy;
             CREATE TABLE repo_exts (
                 repo CLR_TEXT NOT NULL, pos INTEGER NOT NULL, pkg CLR_TEXT NOT NULL, name CLR_TEXT NOT NULL,
                 version CLR_TEXT NOT NULL, langs CLR_TEXT NOT NULL, nsfw INTEGER NOT NULL, mixed INTEGER NOT NULL,
                 origin_ids CLR_TEXT NOT NULL, sites CLR_TEXT NOT NULL, site CLR_TEXT, badge_url CLR_TEXT NOT NULL,
                 jar_url CLR_TEXT NOT NULL, key CLR_TEXT NOT NULL, PRIMARY KEY (repo, pos)
             ) WITHOUT ROWID;
             INSERT INTO repo_exts(repo, pos, pkg, name, version, langs, nsfw, mixed, origin_ids, sites, site, badge_url, jar_url, key)
             SELECT repo, pos, pkg, name, version, langs, nsfw, mixed, source_ids, sites, site, icon_url, jar_url, key
             FROM repo_exts_legacy;
             DROP TABLE repo_exts_legacy;",
        )?;
    } else {
        tx.execute_batch("DROP TABLE IF EXISTS repo_exts;")?;
        tx.execute_batch(DDL_V1)?;
    }
    tx.commit()
}

fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "synchronous", "NORMAL")?;
    db.execute_batch(DDL_V1)?;
    migrate_repo_exts_if_needed(&db)?;
    Ok(db)
}

fn wipe_db_files(path: &Path) {
    let prefix = path.display();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{prefix}{suffix}"));
    }
}

pub fn open(path: &Path) {
    let conn = open_db(path).ok().or_else(|| {
        wipe_db_files(path);
        open_db(path).ok()
    });
    if let Ok(mut guard) = conn_lock().lock() {
        *guard = conn;
    }
}

pub fn with<T>(op: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
    let guard = conn_lock().lock().ok()?;
    let db = guard.as_ref()?;
    op(db).ok()
}

#[cfg(test)]
pub fn memory() -> Connection {
    let db = Connection::open_in_memory().expect("in-memory sqlite");
    db.execute_batch(DDL_V1).expect("cache schema");
    db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_repo_exts_columns() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE repo_exts (
                repo TEXT NOT NULL, pos INTEGER NOT NULL, pkg TEXT NOT NULL, name TEXT NOT NULL,
                version TEXT NOT NULL, langs TEXT NOT NULL, nsfw INTEGER NOT NULL, mixed INTEGER NOT NULL,
                source_ids TEXT NOT NULL, sites TEXT NOT NULL, site TEXT, icon_url TEXT NOT NULL,
                jar_url TEXT NOT NULL, key TEXT NOT NULL, PRIMARY KEY (repo, pos)
            ) WITHOUT ROWID;
            INSERT INTO repo_exts VALUES ('https://r/index.json', 0, 'pkg.a', 'Alpha', '1.0', 'en', 0, 0, '123', 'Alpha', NULL, 'https://r/icon.png', 'https://r/a.jar', 'k');",
        )
        .unwrap();
        migrate_repo_exts_if_needed(&db).unwrap();
        let (origin_ids, badge_url): (String, String) = db
            .query_row("SELECT origin_ids, badge_url FROM repo_exts WHERE pkg = 'pkg.a'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(origin_ids, "123");
        assert_eq!(badge_url, "https://r/icon.png");
    }
}
