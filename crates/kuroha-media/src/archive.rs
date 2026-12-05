use crate::error::{Error, Result};
use crate::slicer::{self, Tile};
use crate::upscale::UpscalePreset;
use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
const LOCAL_FILE_HEADER: u32 = 0x0403_4b50;
const PREFIX_BYTES: usize = 64;

/// Where one entry's compressed payload lives inside the mapped file.
///
/// Only the central directory is consulted once, at `open` time; from then on this struct is
/// immutable and shared behind an `Arc`, so `readEntry` never takes the registry write lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryMeta {
    pub data_start: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub method: u16,
}

#[derive(Debug)]
enum Storage {
    /// A `memmap2` view of the file. Kept alive for as long as the archive is registered.
    Mapped(Mmap),
    /// A fully decoded payload (gzip-compressed TAR, 7z solid blocks, RAR).
    Owned(Arc<Vec<u8>>),
}

impl Storage {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Mapped(mmap) => mmap,
            Self::Owned(bytes) => bytes,
        }
    }
}

#[derive(Debug)]
enum Backend {
    /// ZIP/CBZ and uncompressed TAR/CTB: random access through byte ranges.
    Ranged(HashMap<String, EntryMeta>),
    /// CB7/7z (solid blocks) and CBR/RAR: decompressed entries cached at open time. 7z solid
    /// blocks cannot be decompressed out of order, so we pay once at `openArchive`.
    Cached(HashMap<String, Arc<Vec<u8>>>),
}

/// A comic archive mapped/indexed once, regardless of container format.
pub struct MappedArchive {
    #[allow(dead_code)] // keeps the handle open for the lifetime of the mapping (Windows)
    file: Option<File>,
    path: PathBuf,
    storage: Option<Storage>,
    backend: Backend,
    names: Vec<String>,
}

impl std::fmt::Debug for MappedArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MappedArchive")
            .field("path", &self.path)
            .field("entries", &self.names.len())
            .finish()
    }
}

impl MappedArchive {
    /// Memory-map `path`, detect its container and build an immutable entry index.
    pub fn open(path: &Path) -> Result<Self> {
        let kind = detect_kind(path)?;
        match kind {
            ArchiveKind::Zip => Self::open_zip(path),
            ArchiveKind::SevenZ => Self::open_7z(path),
            ArchiveKind::Tar { gzip } => Self::open_tar(path, gzip),
            ArchiveKind::Rar => Self::open_rar(path),
        }
    }

    fn open_zip(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() == 0 {
            return Err(Error::Corrupt(format!("{} is empty", path.display())));
        }
        // Safety: the file is not mutated while it is mapped. Callers own the archive and must not
        // replace the file behind our back; `NativeArchive` keeps it open until `close()`.
        let mmap = unsafe { Mmap::map(&file)? };
        let (entries, names) = index_zip(&mmap)?;
        Ok(Self {
            file: Some(file),
            path: path.to_owned(),
            storage: Some(Storage::Mapped(mmap)),
            backend: Backend::Ranged(entries),
            names,
        })
    }

    fn open_tar(path: &Path, gzip: bool) -> Result<Self> {
        let raw = std::fs::read(path)?;
        if raw.is_empty() {
            return Err(Error::Corrupt(format!("{} is empty", path.display())));
        }
        let (bytes, storage, file) = if gzip {
            let mut inflated = Vec::new();
            flate2::read::GzDecoder::new(Cursor::new(raw))
                .read_to_end(&mut inflated)
                .map_err(|error| Error::Corrupt(format!("{}: {error}", path.display())))?;
            (inflated, None, None)
        } else {
            let file = File::open(path)?;
            let mmap = unsafe { Mmap::map(&file)? };
            let len = mmap.len();
            let mut bytes = Vec::with_capacity(len);
            bytes.extend_from_slice(&mmap);
            (bytes, Some(Storage::Mapped(mmap)), Some(file))
        };
        let (entries, names) = index_tar(&bytes)?;
        Ok(Self {
            file,
            path: path.to_owned(),
            storage: storage.map(|storage| match storage {
                // For uncompressed TAR the ranged backend reads through the mapping; the owned copy
                // above only exists to build the index.
                _ => storage,
            }),
            backend: Backend::Ranged(entries),
            names,
        }
        .with_owned_if_missing(bytes))
    }

    fn open_7z(path: &Path) -> Result<Self> {
        let mut cache = HashMap::new();
        let mut names = Vec::new();
        let mut reader = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
            .map_err(|error| Error::SevenZ(error.to_string()))?;
        reader
            .for_each_entries(|entry, input| {
                if entry.is_directory() {
                    return Ok(true);
                }
                let name = entry.name().to_owned();
                let mut bytes = Vec::with_capacity(entry.size() as usize);
                input
                    .read_to_end(&mut bytes)
                    .map_err(|error| {
                        sevenz_rust2::Error::Other(
                            format!("{name}: {error}").into(),
                        )
                    })?;
                cache.insert(name.clone(), Arc::new(bytes));
                names.push(name);
                Ok(true)
            })
            .map_err(|error| Error::SevenZ(error.to_string()))?;
        Ok(Self {
            file: None,
            path: path.to_owned(),
            storage: None,
            backend: Backend::Cached(cache),
            names,
        })
    }

    fn open_rar(path: &Path) -> Result<Self> {
        #[cfg(feature = "cbr-unrar")]
        {
            let mut cache = HashMap::new();
            let mut names = Vec::new();
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .map_err(|error| Error::Unsupported(format!("RAR: {error}")))?;
            loop {
                match archive
                    .read_header()
                    .map_err(|error| Error::Unsupported(format!("RAR: {error}")))?
                {
                    Some(header) => {
                        let entry = header.entry();
                        let name = entry.filename.to_string_lossy().into_owned();
                        let is_file = entry.is_file();
                        if is_file {
                            let (bytes, next) = header
                                .read()
                                .map_err(|error| Error::Unsupported(format!("RAR: {error}")))?;
                            cache.insert(name.clone(), Arc::new(bytes));
                            names.push(name);
                            archive = next;
                        } else {
                            archive = header
                                .skip()
                                .map_err(|error| Error::Unsupported(format!("RAR: {error}")))?;
                        }
                    }
                    None => break,
                }
            }
            Ok(Self {
                file: None,
                path: path.to_owned(),
                storage: None,
                backend: Backend::Cached(cache),
                names,
            })
        }
        #[cfg(not(feature = "cbr-unrar"))]
        {
            let _ = path;
            Err(Error::Unsupported(
                "CBR/RAR support is not compiled in (build with --features cbr-unrar)".to_owned(),
            ))
        }
    }

    fn with_owned_if_missing(mut self, bytes: Vec<u8>) -> Self {
        if self.storage.is_none() {
            self.storage = Some(Storage::Owned(Arc::new(bytes)));
        }
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn list_entries(&self) -> &[String] {
        &self.names
    }

    pub fn contains(&self, name: &str) -> bool {
        match &self.backend {
            Backend::Ranged(entries) => entries.contains_key(name),
            Backend::Cached(entries) => entries.contains_key(name),
        }
    }

    /// Decompress one entry into a fresh buffer. Thread-safe: only `&self` is needed.
    pub fn read_entry(&self, name: &str) -> Result<Vec<u8>> {
        match &self.backend {
            Backend::Cached(entries) => entries
                .get(name)
                .map(|bytes| bytes.as_ref().clone())
                .ok_or_else(|| Error::NotFound(name.to_owned())),
            Backend::Ranged(entries) => {
                let meta = entries.get(name).ok_or_else(|| Error::NotFound(name.to_owned()))?;
                self.read_ranged(meta, None)
            }
        }
    }

    /// Read at most `max` bytes from the beginning of an entry without inflating the whole payload.
    pub fn raw_prefix(&self, name: &str, max: usize) -> Result<Vec<u8>> {
        match &self.backend {
            Backend::Cached(entries) => entries
                .get(name)
                .map(|bytes| bytes.iter().take(max).copied().collect())
                .ok_or_else(|| Error::NotFound(name.to_owned())),
            Backend::Ranged(entries) => {
                let meta = entries.get(name).ok_or_else(|| Error::NotFound(name.to_owned()))?;
                self.read_ranged(meta, Some(max))
            }
        }
    }

    fn read_ranged(&self, meta: &EntryMeta, limit: Option<usize>) -> Result<Vec<u8>> {
        let storage = self
            .storage
            .as_ref()
            .ok_or_else(|| Error::Corrupt("archive has no backing storage".to_owned()))?;
        let bytes = storage.bytes();
        let start = usize::try_from(meta.data_start)
            .map_err(|_| Error::Corrupt("entry offset does not fit into usize".to_owned()))?;
        let len = usize::try_from(meta.compressed_size)
            .map_err(|_| Error::Corrupt("entry size does not fit into usize".to_owned()))?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| Error::Corrupt("entry range overflows".to_owned()))?;
        let raw = bytes.get(start..end).ok_or_else(|| {
            Error::Corrupt(format!("entry range {start}..{end} lies outside the archive"))
        })?;
        let mut out = Vec::new();
        match meta.method {
            METHOD_STORED => {
                if raw.len() as u64 != meta.uncompressed_size {
                    return Err(Error::Corrupt(format!(
                        "stored size {} does not match the index ({})",
                        raw.len(),
                        meta.uncompressed_size,
                    )));
                }
                let take = limit.unwrap_or(raw.len()).min(raw.len());
                out.extend_from_slice(&raw[..take]);
            }
            METHOD_DEFLATED => {
                let reader = flate2::read::DeflateDecoder::new(raw);
                if let Some(limit) = limit {
                    reader.take(limit as u64).read_to_end(&mut out)?;
                } else {
                    reader.take(u64::MAX).read_to_end(&mut out)?;
                    if out.len() as u64 != meta.uncompressed_size {
                        return Err(Error::Corrupt(format!(
                            "inflated {} bytes, index says {}",
                            out.len(),
                            meta.uncompressed_size,
                        )));
                    }
                }
            }
            other => {
                return Err(Error::Unsupported(format!(
                    "compression method {other} is not supported",
                )));
            }
        }
        Ok(out)
    }

    /// Decode and slice an entry without ever materialising the compressed payload on the JVM heap.
    pub fn decode_entry(&self, name: &str, max_tile_height: u32) -> Result<Vec<Tile>> {
        let bytes = self.read_entry(name)?;
        slicer::decode_and_slice(&bytes, max_tile_height)
    }

    /// Decode, upscale and slice in one call. The GPU pass is best-effort; a missing adapter
    /// degrades to the original pixels instead of failing the page.
    pub fn decode_entry_upscaled(
        &self,
        name: &str,
        max_tile_height: u32,
        preset: UpscalePreset,
    ) -> Result<Vec<Tile>> {
        let bytes = self.read_entry(name)?;
        slicer::decode_and_slice_upscaled(&bytes, max_tile_height, preset)
    }

    /// Dimensions of every entry, aligned 1:1 with [`Self::list_entries`].
    ///
    /// Only the first 64 bytes of each image entry are touched, so a 200-page CBZ costs a few
    /// kilobytes of reads instead of a full decode.
    pub fn probe_dimensions(&self) -> Vec<i32> {
        let mut out = Vec::with_capacity(self.names.len() * 2);
        for name in &self.names {
            let (width, height) = if is_image_name(name) {
                self.raw_prefix(name, PREFIX_BYTES)
                    .ok()
                    .and_then(|bytes| image_dimensions(&bytes))
                    .unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            out.push(width as i32);
            out.push(height as i32);
        }
        out
    }

    /// Render one entry into a cached 320x480 (by default) WebP cover.
    pub fn thumbnail(&self, name: &str, max_width: u32, max_height: u32) -> Result<Vec<u8>> {
        let bytes = self.read_entry(name)?;
        slicer::thumbnail(&bytes, max_width, max_height)
    }

    /// Render many entries into WebP covers in parallel. Entry order is preserved.
    pub fn thumbnails(
        &self,
        names: &[String],
        max_width: u32,
        max_height: u32,
    ) -> Result<Vec<Vec<u8>>> {
        use rayon::prelude::*;
        names
            .par_iter()
            .map(|name| {
                let bytes = self.read_entry(name)?;
                slicer::thumbnail(&bytes, max_width, max_height)
            })
            .collect()
    }

    /// First image entry in natural order, used by cover generation.
    pub fn first_image_entry(&self) -> Option<&str> {
        self.names
            .iter()
            .filter(|name| is_image_name(name))
            .min_by(|a, b| natural_cmp(a, b))
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    SevenZ,
    Tar { gzip: bool },
    Rar,
}

fn detect_kind(path: &Path) -> Result<ArchiveKind> {
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "cbz" | "zip" => return Ok(ArchiveKind::Zip),
        "cb7" | "7z" => return Ok(ArchiveKind::SevenZ),
        "cbt" | "tar" => return Ok(ArchiveKind::Tar { gzip: false }),
        "tgz" => return Ok(ArchiveKind::Tar { gzip: true }),
        "cbr" | "rar" => return Ok(ArchiveKind::Rar),
        _ => {}
    }

    let mut magic = [0u8; 512];
    let mut file = File::open(path)?;
    let read = file.read(&mut magic)?;
    let magic = &magic[..read];
    if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06") {
        Ok(ArchiveKind::Zip)
    } else if magic.starts_with(b"7z\xBC\xAF\x27\x1C") {
        Ok(ArchiveKind::SevenZ)
    } else if magic.starts_with(b"Rar!") {
        Ok(ArchiveKind::Rar)
    } else if magic.starts_with(b"\x1F\x8B") {
        Ok(ArchiveKind::Tar { gzip: true })
    } else if magic.len() >= 262 && &magic[257..262] == b"ustar" {
        Ok(ArchiveKind::Tar { gzip: false })
    } else {
        Err(Error::Unsupported(format!(
            "{} is not a supported comic archive",
            path.display(),
        )))
    }
}

/// Read the fixed local header to find where the payload starts.
///
/// The central directory stores the local header offset; the payload follows the variable-length
/// file name and extra field, whose lengths only appear in that local header. Computing it here
/// (instead of trusting a crate accessor) also keeps ZIP64 archives working, because the extra
/// field length is already part of the fixed header.
fn local_data_start(bytes: &[u8], header_start: u64) -> Result<u64> {
    let base = usize::try_from(header_start)
        .map_err(|_| Error::Corrupt("local header offset does not fit into usize".to_owned()))?;
    let header = bytes
        .get(base..base + 30)
        .ok_or_else(|| Error::Corrupt(format!("truncated local header at {header_start}")))?;
    let signature = u32::from_le_bytes(header[0..4].try_into().expect("4 bytes"));
    if signature != LOCAL_FILE_HEADER {
        return Err(Error::Corrupt(format!(
            "bad local header signature {signature:#010x} at {header_start}",
        )));
    }
    let name_len = u16::from_le_bytes(header[26..28].try_into().expect("2 bytes")) as u64;
    let extra_len = u16::from_le_bytes(header[28..30].try_into().expect("2 bytes")) as u64;
    Ok(header_start + 30 + name_len + extra_len)
}

fn index_zip(bytes: &[u8]) -> Result<(HashMap<String, EntryMeta>, Vec<String>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut entries = HashMap::with_capacity(zip.len());
    let mut names = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_owned();
        let method = match file.compression() {
            zip::CompressionMethod::Stored => METHOD_STORED,
            zip::CompressionMethod::Deflated => METHOD_DEFLATED,
            other => {
                return Err(Error::Unsupported(format!(
                    "{name}: compression method {other:?} is not supported",
                )));
            }
        };
        let data_start = local_data_start(bytes, file.header_start())?;
        entries.insert(
            name.clone(),
            EntryMeta {
                data_start,
                compressed_size: file.compressed_size(),
                uncompressed_size: file.size(),
                method,
            },
        );
        names.push(name);
    }
    Ok((entries, names))
}

fn index_tar(bytes: &[u8]) -> Result<(HashMap<String, EntryMeta>, Vec<String>)> {
    let mut archive = tar::Archive::new(Cursor::new(bytes));
    let mut entries = HashMap::new();
    let mut names = Vec::new();
    let iter = archive
        .entries()
        .map_err(|error| Error::Tar(error.to_string()))?;
    for entry in iter {
        let entry = entry.map_err(|error| Error::Tar(error.to_string()))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry
            .path()
            .map_err(|error| Error::Tar(error.to_string()))?
            .to_string_lossy()
            .into_owned();
        let size = entry.size();
        entries.insert(
            name.clone(),
            EntryMeta {
                data_start: entry.raw_file_position(),
                compressed_size: size,
                uncompressed_size: size,
                method: METHOD_STORED,
            },
        );
        names.push(name);
    }
    Ok((entries, names))
}

fn registry() -> &'static RwLock<HashMap<i64, Arc<MappedArchive>>> {
    static REGISTRY: OnceLock<RwLock<HashMap<i64, Arc<MappedArchive>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

/// Map and index `path`, returning the opaque handle Kotlin stores.
pub fn open_archive(path: &Path) -> Result<i64> {
    let archive = Arc::new(MappedArchive::open(path)?);
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(handle, archive);
    Ok(handle)
}

/// Run `f` against the archive behind `handle`.
///
/// The `Arc` is cloned while the read lock is held and the lock is released before `f` runs, so a
/// concurrent `close_archive` cannot free the mapping underneath an in-flight read.
pub fn with_archive<T>(handle: i64, f: impl FnOnce(&MappedArchive) -> Result<T>) -> Result<T> {
    let archive = {
        let guard = registry().read().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(&handle)
            .cloned()
            .ok_or(Error::UnknownHandle(handle))?
    };
    f(&archive)
}

/// Drop the registry entry. Returns `false` if the handle was already closed.
pub fn close_archive(handle: i64) -> bool {
    registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&handle)
        .is_some()
}

pub fn is_image_name(name: &str) -> bool {
    let extension = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "avif" | "jxl"
    )
}

/// Natural ("chapter 2" before "chapter 10") comparison used for page/cover ordering.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let start_a = i;
            let start_b = j;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let num_a = std::str::from_utf8(&a[start_a..i]).unwrap_or("0").trim_start_matches('0');
            let num_b = std::str::from_utf8(&b[start_b..j]).unwrap_or("0").trim_start_matches('0');
            let by_len = num_a.len().cmp(&num_b.len());
            if by_len != std::cmp::Ordering::Equal {
                return by_len;
            }
            let by_value = num_a.cmp(num_b);
            if by_value != std::cmp::Ordering::Equal {
                return by_value;
            }
        } else {
            let by_char = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if by_char != std::cmp::Ordering::Equal {
                return by_char;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// Extract width/height from the header bytes of a JPEG, PNG or WebP image.
///
/// Returns `(0, 0)` for formats this parser does not understand (AVIF/JXL/GIF), which the Kotlin
/// side treats as "unknown, do not use for spread detection".
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((width, height));
    }
    if bytes.starts_with(b"\xFF\xD8") {
        let mut index = 2usize;
        while index + 4 <= bytes.len() {
            if bytes[index] != 0xFF {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
                index += 2;
                continue;
            }
            if index + 4 > bytes.len() {
                break;
            }
            let length = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]) as usize;
            let is_sof = matches!(
                marker,
                0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
            );
            if is_sof && index + 9 <= bytes.len() {
                let height = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
                let width = u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]) as u32;
                return Some((width, height));
            }
            index += 2 + length;
        }
        return None;
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if chunk == b"VP8 " {
            // Key frame start code at 23..26, then 14-bit width/height.
            let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
            let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
            return Some((width, height));
        }
        if chunk == b"VP8L" && bytes.len() >= 25 {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            return Some((width, height));
        }
        if chunk == b"VP8X" && bytes.len() >= 30 {
            let width = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
            let height = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
            return Some((width, height));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::CompressionMethod;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        use image::{ExtendedColorType, ImageEncoder};
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[(x * 32) as u8, (y * 16) as u8, 0x20, 0xFF]);
            }
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&pixels, width, height, ExtendedColorType::Rgba8)
            .unwrap();
        png
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8], CompressionMethod)]) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data, method) in entries {
            let options = zip::write::SimpleFileOptions::default().compression_method(*method);
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn write_tar(path: &Path, entries: &[(&str, &[u8])]) {
        let mut builder = tar::Builder::new(File::create(path).unwrap());
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, *name, *data).unwrap();
        }
        builder.finish().unwrap();
    }

    #[test]
    fn stored_and_deflated_entries_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbz");
        let png = png_bytes(4, 16);
        write_zip(
            &path,
            &[
                ("001.png", &png, CompressionMethod::Stored),
                ("002.png", &png, CompressionMethod::Deflated),
            ],
        );

        let archive = MappedArchive::open(&path).unwrap();
        assert_eq!(archive.list_entries(), ["001.png", "002.png"]);
        assert!(archive.contains("001.png"));
        assert_eq!(archive.read_entry("001.png").unwrap(), png);
        assert_eq!(archive.read_entry("002.png").unwrap(), png);

        let tiles = archive.decode_entry("002.png", 8).unwrap();
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].height, 8);
        assert_eq!(tiles[1].height, 8);
        assert!(archive.read_entry("missing.png").is_err());
    }

    #[test]
    fn probe_reports_unaligned_entries_as_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbz");
        let png = png_bytes(4, 16);
        write_zip(
            &path,
            &[
                ("001.png", &png, CompressionMethod::Stored),
                ("notes.txt", b"not an image", CompressionMethod::Stored),
            ],
        );
        let archive = MappedArchive::open(&path).unwrap();
        assert_eq!(archive.probe_dimensions(), vec![4, 16, 0, 0]);
    }

    #[test]
    fn tar_is_indexed_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbt");
        let png = png_bytes(2, 2);
        write_tar(&path, &[("001.png", &png)]);
        let archive = MappedArchive::open(&path).unwrap();
        assert_eq!(archive.list_entries(), ["001.png"]);
        assert_eq!(archive.read_entry("001.png").unwrap(), png);
    }

    #[test]
    fn registry_handles_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbz");
        let png = png_bytes(2, 2);
        write_zip(&path, &[("page.png", &png, CompressionMethod::Stored)]);

        let handle = open_archive(&path).unwrap();
        assert!(handle > 0);
        let entries = with_archive(handle, |archive| Ok(archive.list_entries().to_vec())).unwrap();
        assert_eq!(entries, ["page.png"]);
        assert!(with_archive(handle, |archive| archive.read_entry("page.png")).is_ok());

        assert!(close_archive(handle));
        assert!(!close_archive(handle));
        assert!(with_archive(handle, |archive| archive.read_entry("page.png")).is_err());
    }

    #[test]
    fn reading_while_closing_keeps_the_mapping_alive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chapter.cbz");
        let png = png_bytes(2, 2);
        write_zip(&path, &[("page.png", &png, CompressionMethod::Stored)]);
        let handle = open_archive(&path).unwrap();

        let archive = {
            let guard = registry().read().unwrap();
            guard.get(&handle).cloned().unwrap()
        };
        assert!(close_archive(handle));
        // The `Arc` we grabbed still owns the mapping, exactly like an in-flight JNI read.
        assert_eq!(archive.read_entry("page.png").unwrap(), png);
    }

    #[test]
    fn non_archive_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-an-archive.bin");
        std::fs::write(&path, b"definitely not an archive").unwrap();
        assert!(MappedArchive::open(&path).is_err());
    }

    #[test]
    fn image_headers_are_parsed() {
        let png = png_bytes(12, 34);
        assert_eq!(image_dimensions(&png), Some((12, 34)));
        assert_eq!(image_dimensions(b"garbage"), None);
    }

    #[test]
    fn natural_order_matches_reader_expectations() {
        let mut values = vec!["10.png", "2.png", "1.png"];
        values.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(values, ["1.png", "2.png", "10.png"]);
    }
}
