//! Local archive metadata readers (`ComicInfo.xml`, EPUB OPF), natural sorting,
//! and chapter-number extraction ported from `koma-server`.

use quick_xml::escape::unescape;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::reader::{NsReader, Reader};
use std::cmp::Ordering;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const TACHIYOMI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ComicInfo {
    pub title: Option<String>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub summary: Option<String>,
    pub writer: Option<String>,
    pub penciller: Option<String>,
    pub inker: Option<String>,
    pub colorist: Option<String>,
    pub letterer: Option<String>,
    pub cover_artist: Option<String>,
    pub translator: Option<String>,
    pub genre: Option<String>,
    pub tags: Option<String>,
    pub web: Option<String>,
    pub publishing_status: Option<String>,
    pub categories: Option<String>,
    pub day: Option<i32>,
    pub month: Option<i32>,
    pub year: Option<i32>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MangaEpubMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub publisher: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Series,
    Number,
    Summary,
    Writer,
    Penciller,
    Inker,
    Colorist,
    Letterer,
    CoverArtist,
    Translator,
    Genre,
    Tags,
    Web,
    PublishingStatus,
    Categories,
    Day,
    Month,
    Year,
}

impl Field {
    fn from_element(name: &str, namespace: &ResolveResult<'_>) -> Option<Self> {
        let unbound = matches!(namespace, ResolveResult::Unbound);
        let tachiyomi = matches!(
            namespace,
            ResolveResult::Bound(ns) if ns.0 == TACHIYOMI_NAMESPACE.as_bytes()
        );
        match name {
            "Title" if unbound => Some(Self::Title),
            "Series" if unbound => Some(Self::Series),
            "Number" if unbound => Some(Self::Number),
            "Summary" if unbound => Some(Self::Summary),
            "Writer" if unbound => Some(Self::Writer),
            "Penciller" if unbound => Some(Self::Penciller),
            "Inker" if unbound => Some(Self::Inker),
            "Colorist" if unbound => Some(Self::Colorist),
            "Letterer" if unbound => Some(Self::Letterer),
            "CoverArtist" if unbound => Some(Self::CoverArtist),
            "Translator" if unbound => Some(Self::Translator),
            "Genre" if unbound => Some(Self::Genre),
            "Tags" if unbound => Some(Self::Tags),
            "Web" if unbound => Some(Self::Web),
            "Day" if unbound => Some(Self::Day),
            "Month" if unbound => Some(Self::Month),
            "Year" if unbound => Some(Self::Year),
            "PublishingStatusTachiyomi" if tachiyomi || unbound => Some(Self::PublishingStatus),
            "Categories" if tachiyomi || unbound => Some(Self::Categories),
            _ => None,
        }
    }
}

fn assign_field(info: &mut ComicInfo, field: Field, text: String) {
    match field {
        Field::Title => info.title = Some(text),
        Field::Series => info.series = Some(text),
        Field::Number => info.number = Some(text),
        Field::Summary => info.summary = Some(text),
        Field::Writer => info.writer = Some(text),
        Field::Penciller => info.penciller = Some(text),
        Field::Inker => info.inker = Some(text),
        Field::Colorist => info.colorist = Some(text),
        Field::Letterer => info.letterer = Some(text),
        Field::CoverArtist => info.cover_artist = Some(text),
        Field::Translator => info.translator = Some(text),
        Field::Genre => info.genre = Some(text),
        Field::Tags => info.tags = Some(text),
        Field::Web => info.web = Some(text),
        Field::PublishingStatus => info.publishing_status = Some(text),
        Field::Categories => info.categories = Some(text),
        Field::Day => info.day = text.trim().parse::<i32>().ok(),
        Field::Month => info.month = text.trim().parse::<i32>().ok(),
        Field::Year => info.year = text.trim().parse::<i32>().ok(),
    }
}

/// Parse a `ComicInfo.xml` document from raw bytes.
pub fn parse_comic_info(bytes: &[u8]) -> Result<ComicInfo, String> {
    let mut reader = NsReader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    reader.config_mut().allow_dangling_amp = true;

    let mut info = ComicInfo::default();
    let mut depth = 0_usize;
    let mut current: Option<(Field, String)> = None;

    loop {
        let (namespace, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("ComicInfo XML error: {e}"))?;
        match event {
            Event::Start(start) => {
                let local = start.local_name();
                let name = std::str::from_utf8(local.as_ref()).unwrap_or_default();
                if depth == 1 && current.is_none()
                    && let Some(field) = Field::from_element(name, &namespace)
                {
                    current = Some((field, String::new()));
                }
                depth += 1;
            }
            Event::Text(text) => {
                if let Some((_, ref mut buf)) = current {
                    let raw = std::str::from_utf8(text.as_ref()).unwrap_or_default();
                    let decoded = unescape(raw).map_err(|e| format!("XML unescape error: {e}"))?;
                    buf.push_str(&decoded);
                }
            }
            Event::CData(cdata) => {
                if let Some((_, ref mut buf)) = current {
                    buf.push_str(&String::from_utf8_lossy(cdata.as_ref()));
                }
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some((field, text)) = current.take()
                {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() {
                        assign_field(&mut info, field, trimmed);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(info)
}

/// Read `ComicInfo.xml` (case-insensitive) from a `.cbz`/`.zip` archive if present.
pub fn read_cbz_comic_info(path: &Path) -> Result<Option<ComicInfo>, String> {
    let file = File::open(path).map_err(|e| format!("open archive failed: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("zip read failed: {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("zip entry error: {e}"))?;
        let name = entry.name().rsplit('/').next().unwrap_or("");
        if name.eq_ignore_ascii_case("ComicInfo.xml") {
            let mut bytes = Vec::new();
            entry
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read ComicInfo.xml failed: {e}"))?;
            return parse_comic_info(&bytes).map(Some);
        }
    }
    Ok(None)
}

/// Parse OPF (`content.opf` / `package.opf`) metadata from an EPUB archive.
pub fn parse_epub_opf(xml: &[u8]) -> MangaEpubMetadata {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    reader.config_mut().allow_dangling_amp = true;

    let mut out = MangaEpubMetadata::default();
    let mut active_tag: Option<&'static str> = None;
    let mut buf_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
                active_tag = match name.as_str() {
                    "dc:title" | "title" if out.title.is_none() => Some("title"),
                    "dc:creator" | "creator" if out.author.is_none() => Some("creator"),
                    "dc:description" | "description" if out.description.is_none() => Some("description"),
                    "dc:publisher" | "publisher" if out.publisher.is_none() => Some("publisher"),
                    "dc:date" | "date" if out.date.is_none() => Some("date"),
                    _ => None,
                };
                buf_text.clear();
            }
            Ok(Event::Text(text)) => {
                if active_tag.is_some() {
                    let raw = std::str::from_utf8(text.as_ref()).unwrap_or_default();
                    if let Ok(decoded) = unescape(raw) {
                        buf_text.push_str(&decoded);
                    } else {
                        buf_text.push_str(raw);
                    }
                }
            }
            Ok(Event::End(_)) => {
                if let Some(tag) = active_tag.take() {
                    let val = buf_text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !val.is_empty() {
                        match tag {
                            "title" => out.title = Some(val),
                            "creator" => out.author = Some(val),
                            "description" => out.description = Some(val),
                            "publisher" => out.publisher = Some(val),
                            "date" => out.date = Some(val),
                            _ => {}
                        }
                    }
                }
                buf_text.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Read OPF metadata from an `.epub` archive.
pub fn read_epub_metadata(path: &Path) -> Result<Option<MangaEpubMetadata>, String> {
    let file = File::open(path).map_err(|e| format!("open epub failed: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("epub zip failed: {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("epub entry failed: {e}"))?;
        if entry.name().to_ascii_lowercase().ends_with(".opf") {
            let mut bytes = Vec::new();
            entry
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read opf failed: {e}"))?;
            return Ok(Some(parse_epub_opf(&bytes)));
        }
    }
    Ok(None)
}

/// Natural case-insensitive comparison (`"ch 2"` < `"ch 10"`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let i_start = i;
            let j_start = j;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let na = std::str::from_utf8(&ab[i_start..i]).unwrap_or("").trim_start_matches('0');
            let nb = std::str::from_utf8(&bb[j_start..j]).unwrap_or("").trim_start_matches('0');
            let cmp = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if cmp != Ordering::Equal {
                return cmp;
            }
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len())
}

/// Extract chapter number from common local filenames like `"Ch. 12.5 - Title.cbz"` or `"c004.cbz"`.
pub fn extract_chapter_number(name: &str) -> Option<f32> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let mut best: Option<f32> = None;
    let bytes = stem.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut dot_seen = false;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || (!dot_seen && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    dot_seen = true;
                }
                i += 1;
            }
            if let Ok(num) = stem[start..i].trim_end_matches('.').parse::<f32>() {
                best = Some(num);
            }
        } else {
            i += 1;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn parses_comic_info_and_cbz() {
        let xml = br#"<?xml version="1.0"?>
        <ComicInfo xmlns:xsd="http://www.w3.org/2001/XMLSchema">
          <Title>Arrival</Title>
          <Series>Dune</Series>
          <Number>12.5</Number>
          <Writer>Frank &amp; Herbert</Writer>
          <Genre>Sci-Fi, Adventure</Genre>
          <Year>1965</Year>
        </ComicInfo>"#;
        let info = parse_comic_info(xml).unwrap();
        assert_eq!(info.title.as_deref(), Some("Arrival"));
        assert_eq!(info.series.as_deref(), Some("Dune"));
        assert_eq!(info.number.as_deref(), Some("12.5"));
        assert_eq!(info.writer.as_deref(), Some("Frank & Herbert"));
        assert_eq!(info.year, Some(1965));

        let tmp = NamedTempFile::new().unwrap();
        {
            let mut zw = zip::ZipWriter::new(tmp.reopen().unwrap());
            zw.start_file("ComicInfo.xml", zip::write::SimpleFileOptions::default()).unwrap();
            zw.write_all(xml).unwrap();
            zw.finish().unwrap();
        }
        let from_cbz = read_cbz_comic_info(tmp.path()).unwrap().unwrap();
        assert_eq!(from_cbz.series.as_deref(), Some("Dune"));
    }

    #[test]
    fn parses_epub_opf_and_natural_sort() {
        let opf = br#"<package><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
            <dc:title>Book One</dc:title>
            <dc:creator>Author Name</dc:creator>
            <dc:description>Hello   World</dc:description>
        </metadata></package>"#;
        let meta = parse_epub_opf(opf);
        assert_eq!(meta.title.as_deref(), Some("Book One"));
        assert_eq!(meta.author.as_deref(), Some("Author Name"));
        assert_eq!(meta.description.as_deref(), Some("Hello World"));

        let mut names = vec!["ch 10.cbz", "ch 2.cbz", "Ch 1.cbz"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["Ch 1.cbz", "ch 2.cbz", "ch 10.cbz"]);
        assert_eq!(extract_chapter_number("Vol 1 Ch. 12.5.cbz"), Some(12.5));
    }
}
