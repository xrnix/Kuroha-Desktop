//! Filesystem watching for the local library folder.
//!
//! The Kotlin side only needs to know *that* something changed and *which* paths, so the Rust
//! debouncer hides the per-OS backends and folds bursts of writes (copying a 40-file folder) into a
//! single callback. The callback is a plain boxed closure; the JNI layer wraps the `GlobalRef`
//! there, which keeps this module free of JVM types and unit testable.

use crate::error::{Error, Result};
use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{new_debouncer, DebounceEventResult, Debouncer};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Callback invoked on the debouncer thread with the unique changed paths.
pub type ChangeCallback = Box<dyn Fn(Vec<PathBuf>) + Send + 'static>;

/// How many bytes from the head/tail of a file go into its fingerprint.
const FINGERPRINT_CHUNK: usize = 64 * 1024;

fn watchers() -> &'static Mutex<HashMap<i64, Debouncer<RecommendedWatcher>>> {
    static WATCHERS: OnceLock<Mutex<HashMap<i64, Debouncer<RecommendedWatcher>>>> = OnceLock::new();
    WATCHERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> MutexGuard<'static, HashMap<i64, Debouncer<RecommendedWatcher>>> {
    watchers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

/// Start a recursive watch on `root`.
///
/// `debounce_ms` is clamped to at least 50 ms so a callback is never fired per individual write
/// syscall, which would otherwise re-scan the whole library dozens of times per copied chapter.
pub fn start(root: &Path, debounce_ms: u64, callback: ChangeCallback) -> Result<i64> {
    if !root.is_dir() {
        return Err(Error::Watch(format!("{} is not a directory", root.display())));
    }
    let timeout = Duration::from_millis(debounce_ms.max(50));
    let mut debouncer = new_debouncer(timeout, move |event: DebounceEventResult| {
        if let Ok(events) = event {
            let paths = deduplicate(events.into_iter().map(|event| event.path));
            if !paths.is_empty() {
                callback(paths);
            }
        }
    })
    .map_err(|error| Error::Watch(error.to_string()))?;
    debouncer
        .watcher()
        .watch(root, RecursiveMode::Recursive)
        .map_err(|error| Error::Watch(error.to_string()))?;

    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    lock().insert(handle, debouncer);
    Ok(handle)
}

/// Stop a watch. Returns `false` when the handle was already stopped.
pub fn stop(handle: i64) -> bool {
    lock().remove(&handle).is_some()
}

fn deduplicate(paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashMap::new();
    for path in paths {
        seen.insert(path, ());
    }
    let mut paths: Vec<PathBuf> = seen.into_keys().collect();
    paths.sort();
    paths
}

/// Stable content fingerprint that survives `mv` and timestamp changes.
///
/// Files hash their size plus the first and last 64 KiB, which is enough to tell two chapters apart
/// while staying cheap for a 400 MB archive. Directories hash their relative entry names and sizes,
/// so a renamed/moved folder still matches the library entry that points at it.
pub fn fingerprint(path: &Path) -> Result<String> {
    let metadata = std::fs::metadata(path)?;
    let mut hasher = blake3::Hasher::new();
    if metadata.is_dir() {
        let mut entries: Vec<PathBuf> = walkdir::WalkDir::new(path)
            .min_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok().map(|entry| entry.into_path()))
            .collect();
        entries.sort();
        for entry in entries {
            let relative = entry.strip_prefix(path).unwrap_or(&entry);
            hasher.update(relative.to_string_lossy().as_bytes());
            hasher.update(&[0]);
            if let Ok(metadata) = std::fs::metadata(&entry) {
                hasher.update(&metadata.len().to_le_bytes());
                if metadata.is_dir() {
                    hasher.update(b"dir");
                }
            }
        }
    } else {
        hasher.update(&metadata.len().to_le_bytes());
        let mut file = File::open(path)?;
        let mut buffer = vec![0u8; FINGERPRINT_CHUNK];
        let read = file.read(&mut buffer)?;
        hasher.update(&buffer[..read]);
        if metadata.len() > FINGERPRINT_CHUNK as u64 {
            let tail_start = metadata.len() - FINGERPRINT_CHUNK as u64;
            if tail_start > read as u64 {
                file.seek(SeekFrom::Start(tail_start))?;
                let read = file.read(&mut buffer)?;
                hasher.update(&buffer[..read]);
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn fingerprint_is_stable_and_content_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbz");
        std::fs::write(&path, b"first payload").unwrap();
        let first = fingerprint(&path).unwrap();
        assert_eq!(first, fingerprint(&path).unwrap());

        let mut file = File::options().append(true).open(&path).unwrap();
        file.write_all(b" plus more").unwrap();
        drop(file);
        assert_ne!(first, fingerprint(&path).unwrap());
    }

    #[test]
    fn fingerprint_survives_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("a.cbz");
        let after = dir.path().join("b.cbz");
        std::fs::write(&before, b"same bytes").unwrap();
        let value = fingerprint(&before).unwrap();
        std::fs::rename(&before, &after).unwrap();
        assert_eq!(value, fingerprint(&after).unwrap());
    }

    #[test]
    fn fingerprint_of_a_directory_tracks_entries() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("manga");
        std::fs::create_dir(&library).unwrap();
        std::fs::write(library.join("001.cbz"), b"page").unwrap();
        let before = fingerprint(&library).unwrap();
        std::fs::write(library.join("002.cbz"), b"page").unwrap();
        assert_ne!(before, fingerprint(&library).unwrap());
    }

    #[test]
    fn stop_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let handle = start(dir.path(), 100, Box::new(|_| {})).unwrap();
        assert!(stop(handle));
        assert!(!stop(handle));
    }

    #[test]
    fn watching_a_missing_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert!(start(&missing, 100, Box::new(|_| {})).is_err());
    }

    #[test]
    fn a_write_triggers_the_debounced_callback() {
        let dir = tempfile::tempdir().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = start(
            dir.path(),
            150,
            Box::new(move |paths| {
                let _ = sender.send(paths);
            }),
        )
        .unwrap();

        std::fs::write(dir.path().join("chapter.cbz"), b"payload").unwrap();
        let paths = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("debounced event");
        assert!(paths.iter().any(|path| path.ends_with("chapter.cbz")));
        assert!(stop(handle));
    }
}
