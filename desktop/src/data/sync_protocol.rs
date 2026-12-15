//! SyncYomi v1/v2 synchronization and `.tachibk` backup/restore support.
//! Preserves unknown protobuf fields so server-side metadata from other clients survives.

use crate::store::{ShelfCategory, ReadCursor, LibraryEntry, LibraryStore, TrackerLink, epoch_ms};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

fn sync_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into()
    })
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct SyncAccount {
    pub host: String,
    pub key: String,
    pub client_id: String,
    pub cursor: i64,
    pub legacy_etag: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct SyncMeta {
    pub(crate) sent: SyncDigest,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub(crate) struct SyncDigest {
    pub(crate) pinned: bool,
    pub(crate) progress: Option<(String, usize, i64)>,
    #[serde(default)]
    pub(crate) marks: BTreeMap<String, bool>,
    #[serde(default)]
    pub(crate) saved_marks: BTreeSet<String>,
    #[serde(default)]
    pub(crate) shelves: Vec<i64>,
    #[serde(default)]
    pub(crate) track_links: Vec<TrackerLink>,
}

impl SyncDigest {
    fn capture(series: &LibraryEntry) -> Self {
        Self {
            pinned: series.pinned,
            progress: series
                .progress
                .as_ref()
                .map(|p| (p.ep_url.clone(), p.page, p.at)),
            marks: series.marks.clone(),
            saved_marks: series.saved_marks.clone(),
            shelves: series.shelves.clone(),
            track_links: series.track_links.clone(),
        }
    }
}

/// Returns true if the series has local changes since its last v2 sync.
pub fn has_unsent(series: &LibraryEntry) -> bool {
    series
        .sync
        .as_ref()
        .is_some_and(|meta| meta.sent != SyncDigest::capture(series))
}

fn is_dirty(series: &LibraryEntry, meta: &Option<SyncMeta>) -> bool {
    if series.url().is_empty() {
        return false;
    }
    match meta {
        Some(m) => m.sent != SyncDigest::capture(series),
        None => {
            series.pinned
                || series.progress.is_some()
                || !series.marks.is_empty()
                || !series.saved_marks.is_empty()
                || !series.track_links.is_empty()
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal wire-preserving protobuf codec
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum TagValue {
    Varint(u64),
    Fixed64(u64),
    Bytes(Vec<u8>),
    Fixed32(u32),
}

impl TagValue {
    fn wire_type(&self) -> u64 {
        match self {
            Self::Varint(_) => 0,
            Self::Fixed64(_) => 1,
            Self::Bytes(_) => 2,
            Self::Fixed32(_) => 5,
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
struct WireFrame(Vec<(u32, TagValue)>);

fn read_varint(buf: &[u8], cursor: &mut usize) -> Option<u64> {
    let mut acc = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *buf.get(*cursor)?;
        *cursor += 1;
        acc |= ((byte & 0x7f) as u64) << shift;
        if byte < 0x80 {
            return Some(acc);
        }
    }
    None
}

fn write_varint(out: &mut Vec<u8>, mut val: u64) {
    while val >= 0x80 {
        out.push((val as u8) | 0x80);
        val >>= 7;
    }
    out.push(val as u8);
}

#[inline]
fn varint_size(val: u64) -> usize {
    1 + (63 - val.max(1).leading_zeros() as usize) / 7
}

impl WireFrame {
    fn from_bytes(buf: &[u8]) -> Option<Self> {
        let mut idx = 0;
        let mut fields = Vec::new();
        while idx < buf.len() {
            let tag = read_varint(buf, &mut idx)?;
            let wire = tag & 7;
            let field_num = (tag >> 3) as u32;
            let value = match wire {
                0 => TagValue::Varint(read_varint(buf, &mut idx)?),
                1 => {
                    let bytes = buf.get(idx..idx + 8)?.try_into().ok()?;
                    idx += 8;
                    TagValue::Fixed64(u64::from_le_bytes(bytes))
                }
                2 => {
                    let len = read_varint(buf, &mut idx)? as usize;
                    let end = idx.checked_add(len)?;
                    let slice = buf.get(idx..end)?.to_vec();
                    idx = end;
                    TagValue::Bytes(slice)
                }
                5 => {
                    let bytes = buf.get(idx..idx + 4)?.try_into().ok()?;
                    idx += 4;
                    TagValue::Fixed32(u32::from_le_bytes(bytes))
                }
                _ => return None,
            };
            fields.push((field_num, value));
        }
        Some(Self(fields))
    }

    fn byte_len(&self) -> usize {
        self.0
            .iter()
            .map(|(num, val)| {
                let tag_len = varint_size(((*num as u64) << 3) | val.wire_type());
                let payload_len = match val {
                    TagValue::Varint(v) => varint_size(*v),
                    TagValue::Fixed64(_) => 8,
                    TagValue::Bytes(b) => varint_size(b.len() as u64) + b.len(),
                    TagValue::Fixed32(_) => 4,
                };
                tag_len + payload_len
            })
            .sum()
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.byte_len());
        for (num, val) in &self.0 {
            write_varint(&mut out, ((*num as u64) << 3) | val.wire_type());
            match val {
                TagValue::Varint(v) => write_varint(&mut out, *v),
                TagValue::Fixed64(v) => out.extend_from_slice(&v.to_le_bytes()),
                TagValue::Bytes(b) => {
                    write_varint(&mut out, b.len() as u64);
                    out.extend_from_slice(b);
                }
                TagValue::Fixed32(v) => out.extend_from_slice(&v.to_le_bytes()),
            }
        }
        out
    }

    fn last_field(&self, field: u32) -> Option<&TagValue> {
        self.0
            .iter()
            .rev()
            .find(|(f, _)| *f == field)
            .map(|(_, v)| v)
    }

    fn get_i64(&self, field: u32) -> i64 {
        match self.last_field(field) {
            Some(TagValue::Varint(v)) => *v as i64,
            _ => 0,
        }
    }

    fn get_bool(&self, field: u32) -> Option<bool> {
        match self.last_field(field) {
            Some(TagValue::Varint(v)) => Some(*v != 0),
            _ => None,
        }
    }

    fn get_string(&self, field: u32) -> String {
        match self.last_field(field) {
            Some(TagValue::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        }
    }

    fn get_f32(&self, field: u32) -> f32 {
        match self.last_field(field) {
            Some(TagValue::Fixed32(bits)) => f32::from_bits(*bits),
            _ => 0.0,
        }
    }

    fn repeated_bytes(&self, field: u32) -> impl Iterator<Item = &[u8]> {
        self.0
            .iter()
            .filter(move |(f, _)| *f == field)
            .filter_map(|(_, v)| match v {
                TagValue::Bytes(b) => Some(b.as_slice()),
                _ => None,
            })
    }

    fn repeated_i64(&self, field: u32) -> Vec<i64> {
        let mut out = Vec::new();
        for (f, val) in &self.0 {
            if *f != field {
                continue;
            }
            match val {
                TagValue::Varint(v) => out.push(*v as i64),
                TagValue::Bytes(b) => {
                    let mut idx = 0;
                    while idx < b.len() {
                        let Some(v) = read_varint(b, &mut idx) else {
                            break;
                        };
                        out.push(v as i64);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn without_fields(&self, excluded: &[u32]) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(f, _)| !excluded.contains(f))
                .cloned()
                .collect(),
        )
    }

    fn set_val(&mut self, field: u32, val: TagValue) {
        self.0.retain(|(f, _)| *f != field);
        self.0.push((field, val));
    }

    fn put_i64(&mut self, field: u32, val: i64) {
        self.set_val(field, TagValue::Varint(val as u64));
    }

    fn put_str(&mut self, field: u32, val: &str) {
        self.set_val(field, TagValue::Bytes(val.as_bytes().to_vec()));
    }

    fn push_msg(&mut self, field: u32, msg: &WireFrame) {
        self.0.push((field, TagValue::Bytes(msg.to_bytes())));
    }
}

mod wire_tags {
    // Backup root
    pub const ROOT_SERIES: u32 = 1;
    pub const ROOT_SHELVES: u32 = 2;
    pub const ROOT_ORIGINS: u32 = 101;

    // ShelfCategory
    pub const SHELF_TITLE: u32 = 1;
    pub const SHELF_RANK: u32 = 2;
    pub const SHELF_BITS: u32 = 100;
    pub const SHELF_REV: u32 = 601;
    pub const SHELF_ID: u32 = 602;

    // Manga
    pub const SER_ORIGIN: u32 = 1;
    pub const SER_PATH: u32 = 2;
    pub const SER_NAME: u32 = 3;
    pub const SER_ART: u32 = 4;
    pub const SER_WRITER: u32 = 5;
    pub const SER_BLURB: u32 = 6;
    pub const SER_TAGS: u32 = 7;
    pub const SER_STATE: u32 = 8;
    pub const SER_COVER: u32 = 9;
    pub const SER_SAVED_AT: u32 = 13;
    pub const SER_EPISODES: u32 = 16;
    pub const SER_SHELVES: u32 = 17;
    pub const SER_LINKS: u32 = 18;
    pub const SER_PINNED: u32 = 100;
    pub const SER_LOGS: u32 = 104;
    pub const SER_TOUCHED: u32 = 106;
    pub const SER_REV: u32 = 109;

    // Chapter
    pub const EP_PATH: u32 = 1;
    pub const EP_TITLE: u32 = 2;
    pub const EP_GROUP: u32 = 3;
    pub const EP_DONE: u32 = 4;
    pub const EP_MARKED: u32 = 5;
    pub const EP_PAGE_IX: u32 = 6;
    pub const EP_POSTED: u32 = 8;
    pub const EP_NUM: u32 = 9;
    pub const EP_SEQ: u32 = 10;
    pub const EP_TOUCHED: u32 = 11;
    pub const EP_REV: u32 = 12;

    // TrackerPanel
    pub const LNK_SVC: u32 = 1;
    pub const LNK_LIB_ID: u32 = 2;
    pub const LNK_ITEM_I32: u32 = 3;
    pub const LNK_PATH: u32 = 4;
    pub const LNK_NAME: u32 = 5;
    pub const LNK_PROG: u32 = 6;
    pub const LNK_COUNT: u32 = 7;
    pub const LNK_RATING: u32 = 8;
    pub const LNK_STATE: u32 = 9;
    pub const LNK_BEGIN: u32 = 10;
    pub const LNK_END: u32 = 11;
    pub const LNK_HIDDEN: u32 = 12;
    pub const LNK_ITEM_ID: u32 = 100;

    // ReadingLog
    pub const ACT_PATH: u32 = 1;
    pub const ACT_TS: u32 = 2;
}

// ---------------------------------------------------------------------------
// Per-series raw protobuf cache (keeps unknown server fields intact)
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct CachedRemote {
    manga: WireFrame,
    chapters: HashMap<String, WireFrame>,
}

impl CachedRemote {
    fn absorb(&mut self, msg: &WireFrame) {
        self.manga = msg.without_fields(&[wire_tags::SER_EPISODES, wire_tags::SER_LOGS]);
        for ch in msg
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
        {
            self.chapters.insert(ch.get_string(wire_tags::EP_PATH), ch);
        }
    }

    fn cache_file(dir: &Path, source: &str, url: &str) -> PathBuf {
        let hash = crate::fnv(&format!("{source}|{url}"));
        dir.join(format!("{hash:016x}.pb"))
    }

    fn load(dir: &Path, source: &str, url: &str) -> Option<Self> {
        let bytes = std::fs::read(Self::cache_file(dir, source, url)).ok()?;
        let msg = WireFrame::from_bytes(&bytes)?;
        let mut cached = Self::default();
        cached.absorb(&msg);
        Some(cached)
    }

    fn save(&self, dir: &Path, source: &str, url: &str) {
        let mut msg = self.manga.clone();
        for ch in self.chapters.values() {
            msg.push_msg(wire_tags::SER_EPISODES, ch);
        }
        let path = Self::cache_file(dir, source, url);
        let tmp = path.with_extension("tmp");
        let res = std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(&tmp, msg.to_bytes()))
            .and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(err) = res {
            eprintln!("sync: save {}: {err}", path.display());
        }
    }
}

fn build_manga_msg(series: &LibraryEntry) -> WireFrame {
    let mut msg = WireFrame::default();
    msg.put_i64(
        wire_tags::SER_ORIGIN,
        series.source.parse::<u64>().unwrap_or(0) as i64,
    );
    msg.put_str(wire_tags::SER_PATH, series.url());
    msg.put_str(wire_tags::SER_NAME, series.title());

    for (field, key) in [
        (wire_tags::SER_ART, "artist"),
        (wire_tags::SER_WRITER, "author"),
        (wire_tags::SER_BLURB, "description"),
        (wire_tags::SER_COVER, "thumbnailUrl"),
    ] {
        if let Some(val) = series.manga[key].as_str().filter(|v| !v.is_empty()) {
            msg.put_str(field, val);
        }
    }

    if let Some(genre_str) = series.manga["genre"].as_str() {
        for tag in genre_str
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            msg.0
                .push((wire_tags::SER_TAGS, TagValue::Bytes(tag.as_bytes().to_vec())));
        }
    }

    msg.put_i64(
        wire_tags::SER_STATE,
        series.manga["status"].as_i64().unwrap_or(0),
    );
    msg
}

fn build_chapter_msg(chapter: &Value, order: usize) -> WireFrame {
    let mut msg = WireFrame::default();
    msg.put_str(wire_tags::EP_PATH, chapter["url"].as_str().unwrap_or(""));
    msg.put_str(wire_tags::EP_TITLE, chapter["name"].as_str().unwrap_or(""));
    if let Some(scanlator) = chapter["scanlator"].as_str().filter(|s| !s.is_empty()) {
        msg.put_str(wire_tags::EP_GROUP, scanlator);
    }
    msg.put_i64(wire_tags::EP_POSTED, chapter["dateUpload"].as_i64().unwrap_or(0));
    let num = chapter["chapterNumber"].as_f64().unwrap_or(-1.0) as f32;
    msg.set_val(wire_tags::EP_NUM, TagValue::Fixed32(num.to_bits()));
    msg.put_i64(wire_tags::EP_SEQ, order as i64);
    msg
}

fn build_outgoing(series: &LibraryEntry, remote: Option<CachedRemote>, now: i64) -> (WireFrame, CachedRemote) {
    build_outgoing_since(
        series,
        series.sync.as_ref().map(|m| &m.sent),
        remote,
        now,
    )
}

fn build_outgoing_since(
    rec: &LibraryEntry,
    baseline: Option<&SyncDigest>,
    cached_remote: Option<CachedRemote>,
    epoch_ms: i64,
) -> (WireFrame, CachedRemote) {
    let ts_sec = epoch_ms / 1000;
    let mut cached = cached_remote.unwrap_or_else(|| CachedRemote {
        manga: build_manga_msg(rec),
        chapters: HashMap::new(),
    });

    if baseline.is_none_or(|b| b.pinned != rec.pinned) {
        let frame = &mut cached.manga;
        frame.put_i64(wire_tags::SER_PINNED, rec.pinned as i64);
        if rec.pinned && rec.added_at > 0 {
            frame.put_i64(wire_tags::SER_SAVED_AT, rec.added_at);
        }
        frame.put_i64(wire_tags::SER_REV, frame.get_i64(wire_tags::SER_REV) + 1);
        frame.put_i64(wire_tags::SER_TOUCHED, ts_sec);
    }

    if baseline.is_none_or(|b| b.shelves != rec.shelves) {
        let frame = &mut cached.manga;
        *frame = frame.without_fields(&[wire_tags::SER_SHELVES]);
        for &cat_id in &rec.shelves {
            frame.0.push((wire_tags::SER_SHELVES, TagValue::Varint(cat_id as u64)));
        }
        frame.put_i64(wire_tags::SER_REV, frame.get_i64(wire_tags::SER_REV) + 1);
        frame.put_i64(wire_tags::SER_TOUCHED, ts_sec);
    }

    if baseline.map_or(!rec.track_links.is_empty(), |b| b.track_links != rec.track_links) {
        let frame = &mut cached.manga;
        replace_known_tracks(frame, &rec.track_links);
        frame.put_i64(wire_tags::SER_REV, frame.get_i64(wire_tags::SER_REV) + 1);
        frame.put_i64(wire_tags::SER_TOUCHED, ts_sec);
    }

    let mut out = cached.manga.clone();
    let visible = rec.visible();
    let completion_mask = rec.completion_mask(&visible);
    let progress = rec.progress.as_ref();
    let active_idx = progress.and_then(|cur| visible.iter().position(|ch| ch["url"] == cur.ep_url.as_str()));

    let cur_tuple = progress.map(|cur| (cur.ep_url.as_str(), cur.page, cur.at));
    let progress_changed = baseline.is_none_or(|b| {
        b.progress.as_ref().map(|(u, pg, ts)| (u.as_str(), *pg, *ts)) != cur_tuple
    });

    let mut order_by_url: HashMap<&str, usize> = HashMap::with_capacity(rec.chapters.len());
    for (idx, ep) in rec.chapters.iter().enumerate() {
        if let Some(ep_u) = ep["url"].as_str() {
            order_by_url.entry(ep_u).or_insert(idx);
        }
    }

    for (idx, ch_val) in visible.iter().enumerate() {
        let url = ch_val["url"].as_str().unwrap_or_default();
        let is_current = progress_changed && Some(idx) == active_idx;
        let existing = cached.chapters.get(url);
        let (was_read, prev_page, was_bookmarked) = existing.map_or((false, 0, false), |frame| {
            (
                frame.get_bool(wire_tags::EP_DONE).unwrap_or(false),
                frame.get_i64(wire_tags::EP_PAGE_IX),
                frame.get_bool(wire_tags::EP_MARKED).unwrap_or(false),
            )
        });

        let explicit_unread = rec.marks.get(url) == Some(&false);
        let send_read = (completion_mask[idx] && !was_read) || (explicit_unread && was_read);
        let bookmarked = rec.saved_marks.contains(url);
        let page_now = progress.map_or(0, |cur| cur.page as i64);
        let send_page = is_current && (prev_page != page_now || existing.is_none());

        if !send_read && bookmarked == was_bookmarked && !send_page {
            continue;
        }

        let ep_pos = order_by_url.get(url).copied().unwrap_or(idx);
        let mut ep_frame = existing
            .cloned()
            .unwrap_or_else(|| build_chapter_msg(ch_val, ep_pos));

        if send_read {
            ep_frame.put_i64(wire_tags::EP_DONE, completion_mask[idx] as i64);
        }
        if bookmarked != was_bookmarked {
            ep_frame.put_i64(wire_tags::EP_MARKED, bookmarked as i64);
        }
        if send_page {
            ep_frame.put_i64(wire_tags::EP_PAGE_IX, page_now);
        }
        ep_frame.put_i64(wire_tags::EP_REV, ep_frame.get_i64(wire_tags::EP_REV) + 1);
        ep_frame.put_i64(wire_tags::EP_TOUCHED, ts_sec);

        out.push_msg(wire_tags::SER_EPISODES, &ep_frame);
        cached.chapters.insert(url.to_owned(), ep_frame);
    }

    if let Some(cur) = progress.filter(|_| progress_changed) {
        let mut log_frame = WireFrame::default();
        log_frame.put_str(wire_tags::ACT_PATH, &cur.ep_url);
        log_frame.put_i64(wire_tags::ACT_TS, cur.at);
        out.push_msg(wire_tags::SER_LOGS, &log_frame);
    }

    (out, cached)
}

fn replace_known_tracks(msg: &mut WireFrame, track_links: &[TrackerLink]) {
    let existing: Vec<WireFrame> = msg
        .repeated_bytes(wire_tags::SER_LINKS)
        .filter_map(WireFrame::from_bytes)
        .collect();

    let mut updated: Vec<WireFrame> = existing
        .iter()
        .filter(|entry| !crate::track::ALL_SERVICES.contains(&entry.get_i64(wire_tags::LNK_SVC)))
        .cloned()
        .collect();

    for track in track_links {
        let base = existing
            .iter()
            .find(|entry| entry.get_i64(wire_tags::LNK_SVC) == track.tracker)
            .cloned()
            .unwrap_or_default();
        updated.push(encode_track_msg(base, track));
    }

    *msg = msg.without_fields(&[wire_tags::SER_LINKS]);
    for entry in &updated {
        msg.push_msg(wire_tags::SER_LINKS, entry);
    }
}

fn encode_track_msg(base: WireFrame, track: &TrackerLink) -> WireFrame {
    let mut msg = base.without_fields(&[wire_tags::LNK_ITEM_I32]);
    msg.put_i64(wire_tags::LNK_SVC, track.tracker);
    msg.put_i64(wire_tags::LNK_LIB_ID, track.remote_id);
    msg.put_str(wire_tags::LNK_PATH, &track.url);
    msg.put_str(wire_tags::LNK_NAME, &track.title);
    msg.set_val(wire_tags::LNK_PROG, TagValue::Fixed32(track.last_read.to_bits()));
    msg.put_i64(wire_tags::LNK_COUNT, track.total);
    msg.set_val(wire_tags::LNK_RATING, TagValue::Fixed32(track.score.to_bits()));
    msg.put_i64(wire_tags::LNK_STATE, track.status);
    msg.put_i64(wire_tags::LNK_BEGIN, track.started);
    msg.put_i64(wire_tags::LNK_END, track.finished);
    msg.put_i64(wire_tags::LNK_HIDDEN, track.private as i64);
    msg.put_i64(wire_tags::LNK_ITEM_ID, track.media_id);
    msg
}

fn decode_track_msg(msg: &WireFrame) -> TrackerLink {
    let legacy_id = msg.get_i64(wire_tags::LNK_ITEM_I32);
    let media_id = if legacy_id != 0 {
        legacy_id
    } else {
        msg.get_i64(wire_tags::LNK_ITEM_ID)
    };
    TrackerLink {
        tracker: msg.get_i64(wire_tags::LNK_SVC),
        remote_id: msg.get_i64(wire_tags::LNK_LIB_ID),
        media_id,
        url: msg.get_string(wire_tags::LNK_PATH),
        title: msg.get_string(wire_tags::LNK_NAME),
        last_read: msg.get_f32(wire_tags::LNK_PROG),
        total: msg.get_i64(wire_tags::LNK_COUNT),
        score: msg.get_f32(wire_tags::LNK_RATING),
        status: msg.get_i64(wire_tags::LNK_STATE),
        started: msg.get_i64(wire_tags::LNK_BEGIN),
        finished: msg.get_i64(wire_tags::LNK_END),
        private: msg.get_bool(wire_tags::LNK_HIDDEN).unwrap_or(false),
    }
}

// ---------------------------------------------------------------------------
// Applying incoming server / backup records
// ---------------------------------------------------------------------------

fn apply_incoming(
    series_list: &mut Vec<LibraryEntry>,
    msg: &WireFrame,
    cached: Option<CachedRemote>,
    source_names: &HashMap<String, String>,
    include_history_only: bool,
) -> Option<(usize, CachedRemote)> {
    apply_incoming_mode(
        series_list,
        msg,
        cached,
        source_names,
        include_history_only,
        false,
    )
}

fn apply_incoming_mode(
    series_list: &mut Vec<LibraryEntry>,
    msg: &WireFrame,
    cached: Option<CachedRemote>,
    source_names: &HashMap<String, String>,
    include_history_only: bool,
    v1_mode: bool,
) -> Option<(usize, CachedRemote)> {
    let source = (msg.get_i64(wire_tags::SER_ORIGIN) as u64).to_string();
    let url = msg.get_string(wire_tags::SER_PATH);
    let favorite = msg.get_bool(wire_tags::SER_PINNED).unwrap_or(true);

    let idx = match series_list
        .iter()
        .position(|s| s.source == source && s.url() == url)
    {
        Some(i) => i,
        None if favorite
            || (include_history_only && msg.repeated_bytes(wire_tags::SER_LOGS).next().is_some()) =>
        {
            let genres: Vec<String> = msg
                .repeated_bytes(wire_tags::SER_TAGS)
                .map(|g| String::from_utf8_lossy(g).into_owned())
                .collect();
            let manga_json = json!({
                "url": url,
                "title": msg.get_string(wire_tags::SER_NAME),
                "artist": msg.get_string(wire_tags::SER_ART),
                "author": msg.get_string(wire_tags::SER_WRITER),
                "description": msg.get_string(wire_tags::SER_BLURB),
                "genre": genres.join(", "),
                "status": msg.get_i64(wire_tags::SER_STATE),
                "thumbnailUrl": msg.get_string(wire_tags::SER_COVER),
                "initialized": true,
            });
            let src_name = source_names
                .get(&source)
                .cloned()
                .unwrap_or_else(|| format!("Source {source}"));
            series_list.push(LibraryEntry::new(source, src_name, manga_json));
            series_list.len() - 1
        }
        None => return None,
    };

    let mut remote = cached.unwrap_or_default();
    remote.absorb(msg);

    let s = &mut series_list[idx];
    if s.chapters.is_empty() {
        let mut sorted_chapters: Vec<&WireFrame> = remote.chapters.values().collect();
        sorted_chapters.sort_by_key(|c| c.get_i64(wire_tags::EP_SEQ));
        s.chapters = Arc::new(
            sorted_chapters
                .into_iter()
                .map(|c| {
                    json!({
                        "url": c.get_string(wire_tags::EP_PATH),
                        "name": c.get_string(wire_tags::EP_TITLE),
                        "scanlator": c.get_string(wire_tags::EP_GROUP),
                        "chapterNumber": c.get_f32(wire_tags::EP_NUM),
                        "dateUpload": c.get_i64(wire_tags::EP_POSTED),
                    })
                })
                .collect(),
        );
    }

    s.pinned = favorite;
    if favorite && s.added_at == 0 {
        s.added_at = msg.get_i64(wire_tags::SER_SAVED_AT);
    }

    let latest_hist = msg
        .repeated_bytes(wire_tags::SER_LOGS)
        .filter_map(WireFrame::from_bytes)
        .max_by_key(|h| h.get_i64(wire_tags::ACT_TS));

    let server_progress = latest_hist.map(|h| {
        let ch_url = h.get_string(wire_tags::ACT_PATH);
        let ch = remote.chapters.get(&ch_url);
        let page = ch.map_or(0, |c| c.get_i64(wire_tags::EP_PAGE_IX).max(0) as usize);
        let name = ch.map(|c| c.get_string(wire_tags::EP_TITLE)).unwrap_or_default();
        ReadCursor {
            ep_url: ch_url,
            ep_title: name,
            page,
            pages: page + 1,
            at: h.get_i64(wire_tags::ACT_TS),
            scroll: 0.0,
        }
    });

    let visible = s.visible();
    let derived = s.completion_mask(&visible);
    let mut read_by_url: HashMap<&str, bool> = HashMap::with_capacity(visible.len());
    for (i, ch) in visible.iter().enumerate() {
        if let Some(u) = ch["url"].as_str() {
            read_by_url.entry(u).or_insert(derived[i]);
        }
    }

    for ch in msg
        .repeated_bytes(wire_tags::SER_EPISODES)
        .filter_map(WireFrame::from_bytes)
    {
        let ch_url = ch.get_string(wire_tags::EP_PATH);
        match ch.get_bool(wire_tags::EP_MARKED) {
            Some(true) => {
                s.saved_marks.insert(ch_url.clone());
            }
            Some(false) => {
                s.saved_marks.remove(&ch_url);
            }
            None => {}
        }
        let local_read = read_by_url.get(ch_url.as_str()).copied();
        match ch.get_bool(wire_tags::EP_DONE) {
            Some(true) if local_read != Some(true) => {
                s.marks.insert(ch_url, true);
            }
            Some(false) if s.marks.get(&ch_url) == Some(&true) => {
                s.marks.remove(&ch_url);
            }
            _ => {}
        }
    }

    if !v1_mode {
        s.shelves = msg.repeated_i64(wire_tags::SER_SHELVES);
        s.track_links = msg
            .repeated_bytes(wire_tags::SER_LINKS)
            .filter_map(WireFrame::from_bytes)
            .map(|e| decode_track_msg(&e))
            .filter(|t| crate::track::ALL_SERVICES.contains(&t.tracker) && t.media_id != 0)
            .collect();
    }

    let meta = if v1_mode {
        &mut s.sync1
    } else {
        &mut s.sync
    }
    .get_or_insert_with(SyncMeta::default);

    meta.sent.pinned = favorite;
    meta.sent.shelves = s.shelves.clone();
    meta.sent.track_links = s.track_links.clone();
    meta.sent.marks = s.marks.clone();
    meta.sent.saved_marks = s.saved_marks.clone();

    if let Some(p) = server_progress {
        meta.sent.progress = Some((p.ep_url.clone(), p.page, p.at));
        if p.at > s.cleared_ts && s.progress.as_ref().is_none_or(|cur| p.at >= cur.at) {
            s.progress = Some(p);
        }
    }

    Some((idx, remote))
}

// ---------------------------------------------------------------------------
// Compression & wire reply decoding
// ---------------------------------------------------------------------------

struct SyncReply {
    mangas: Vec<WireFrame>,
    shelves: Vec<ShelfCategory>,
    sources: HashMap<String, String>,
    cursor: i64,
    full_requested: bool,
}

fn decode_rpc_reply(backup: &WireFrame, cursor: i64, full_requested: bool) -> SyncReply {
    let sources = backup
        .repeated_bytes(wire_tags::ROOT_ORIGINS)
        .filter_map(WireFrame::from_bytes)
        .map(|s| ((s.get_i64(2) as u64).to_string(), s.get_string(1)))
        .collect();
    let mangas = backup
        .repeated_bytes(wire_tags::ROOT_SERIES)
        .filter_map(WireFrame::from_bytes)
        .collect();
    let shelves = backup
        .repeated_bytes(wire_tags::ROOT_SHELVES)
        .filter_map(WireFrame::from_bytes)
        .map(|c| ShelfCategory {
            name: c.get_string(wire_tags::SHELF_TITLE),
            order: c.get_i64(wire_tags::SHELF_RANK),
            flags: c.get_i64(wire_tags::SHELF_BITS),
            uid: c.get_i64(wire_tags::SHELF_ID),
            version: c.get_i64(wire_tags::SHELF_REV),
            sync_uid: String::new(),
        })
        .filter(|c| !c.name.is_empty())
        .collect();
    SyncReply {
        mangas,
        shelves,
        sources,
        cursor,
        full_requested,
    }
}

fn decode_reply(bytes: Vec<u8>, cursor: i64, full_requested: bool) -> Result<SyncReply, String> {
    let raw = maybe_gunzip(bytes)?;
    let backup = WireFrame::from_bytes(&raw).ok_or("The server's backup couldn't be read")?;
    Ok(decode_rpc_reply(&backup, cursor, full_requested))
}

fn maybe_gunzip(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(bytes);
    }
    let mut out = Vec::new();
    GzDecoder::new(&bytes[..])
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn gzip_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(bytes).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// SyncYomi HTTP transport
// ---------------------------------------------------------------------------

fn format_http_err(err: ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(401) => "That API key was not accepted by the sync server".to_string(),
        ureq::Error::StatusCode(404) => "No SyncYomi v2 endpoint responded at that URL".to_string(),
        other => other.to_string(),
    }
}

fn fetch_v2_snapshot(cfg: &SyncAccount, cursor: i64) -> Result<Option<SyncReply>, String> {
    let base = cfg.host.trim().trim_end_matches('/');
    let call = sync_agent()
        .get(format!("{base}/api/sync/v2/snapshot"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.client_id)
        .header("X-Device-Name", "Kuroha")
        .header("X-Sync-Cursor", cursor.to_string())
        .call();

    let mut res = match call {
        Err(ureq::Error::StatusCode(404)) => {
            return Ok(Some(SyncReply {
                mangas: Vec::new(),
                shelves: Vec::new(),
                sources: HashMap::new(),
                cursor: 0,
                full_requested: false,
            }));
        }
        other => other.map_err(format_http_err)?,
    };

    if res.status() == 304 {
        return Ok(None);
    }

    let cursor_str = res
        .headers()
        .get("ETag")
        .and_then(|val| val.to_str().ok())
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    let next_seq = cursor_str
        .strip_prefix("seq=")
        .and_then(|s| s.parse().ok())
        .ok_or("Missing sync cursor from server")?;

    let payload = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|err| err.to_string())?;
    decode_reply(payload, next_seq, false).map(Some)
}

fn read_hdr(res: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    res.headers()
        .get(name)
        .and_then(|val| val.to_str().ok())
        .map(str::to_owned)
}

fn post_v2_merge(acct: &SyncAccount, frame: &WireFrame, full_sync: bool) -> Result<SyncReply, String> {
    let compressed = gzip_bytes(&frame.to_bytes())?;
    let endpoint = format!("{}/api/sync/v2/merge", acct.host.trim().trim_end_matches('/'));
    let cursor_val = if full_sync { "0".to_string() } else { acct.cursor.to_string() };
    let mut res = sync_agent()
        .post(&endpoint)
        .header("X-API-Token", acct.key.trim())
        .header("X-Device-ID", &acct.client_id)
        .header("X-Device-Name", "Kuroha")
        .header("X-Sync-Cursor", &cursor_val)
        .header("X-Sync-Full", if full_sync { "true" } else { "false" })
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "gzip")
        .send(&compressed[..])
        .map_err(format_http_err)?;

    let next_seq = read_hdr(&res, "X-Sync-Cursor")
        .and_then(|s| s.parse().ok())
        .ok_or("Missing sync cursor from server")?;
    let server_wants_full =
        read_hdr(&res, "X-Sync-Full-Requested").is_some_and(|s| s.eq_ignore_ascii_case("true"));

    let payload = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|err| err.to_string())?;
    decode_reply(payload, next_seq, server_wants_full)
}

enum V1Fetch {
    Missing,
    Unchanged,
    Data(Vec<u8>, String),
}

fn fetch_v1_blob(acct: &SyncAccount, prev_etag: &str) -> Result<V1Fetch, String> {
    let endpoint = format!("{}/api/sync/content", acct.host.trim().trim_end_matches('/'));
    let mut req = sync_agent()
        .get(&endpoint)
        .header("X-API-Token", acct.key.trim())
        .header("X-Device-ID", &acct.client_id)
        .header("X-Device-Name", "Kuroha");
    if !prev_etag.is_empty() {
        req = req.header("If-None-Match", prev_etag);
    }

    let mut res = match req.call() {
        Err(ureq::Error::StatusCode(404)) => return Ok(V1Fetch::Missing),
        other => other.map_err(format_http_err)?,
    };
    if res.status() == 304 {
        return Ok(V1Fetch::Unchanged);
    }

    let new_etag = read_hdr(&res, "ETag")
        .ok_or("The server sent no ETag")?
        .to_string();
    let bytes = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok(V1Fetch::Data(bytes, new_etag))
}

fn put_v1_blob(cfg: &SyncAccount, body: &WireFrame, etag: &str) -> Result<Option<String>, String> {
    let gz = gzip_bytes(&body.to_bytes())?;
    let base = cfg.host.trim().trim_end_matches('/');
    let res = sync_agent()
        .put(format!("{base}/api/sync/content"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.client_id)
        .header("X-Device-Name", "Kuroha")
        .header("If-Match", etag)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "gzip")
        .send(&gz[..]);

    match res {
        Err(ureq::Error::StatusCode(412)) => Ok(None),
        other => {
            let ok = other.map_err(format_http_err)?;
            Ok(Some(
                ok.headers()
                    .get("ETag")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string(),
            ))
        }
    }
}

async fn sync_v1_pass(
    store: &Entity<LibraryStore>,
    cfg: &mut SyncAccount,
    cx: &mut gpui::AsyncApp,
) -> Result<usize, String> {
    let dirty = store.read_with(cx, |s, _| s.has_v1_changes());
    let etag = if dirty {
        String::new()
    } else {
        cfg.legacy_etag.clone()
    };
    let cfg_clone = cfg.clone();

    enum ParsedV1 {
        Skip,
        Loaded {
            bytes: Vec<u8>,
            tag: String,
            remote: WireFrame,
            reply: SyncReply,
        },
    }

    let loaded = cx
        .background_executor()
        .spawn(async move {
            match fetch_v1_blob(&cfg_clone, &etag)? {
                V1Fetch::Data(bytes, tag) => {
                    let raw = maybe_gunzip(bytes.clone())?;
                    let remote = WireFrame::from_bytes(&raw)
                        .ok_or("The server's old library file couldn't be read")?;
                    let reply = decode_rpc_reply(&remote, 0, false);
                    Ok::<_, String>(ParsedV1::Loaded {
                        bytes,
                        tag,
                        remote,
                        reply,
                    })
                }
                V1Fetch::Missing | V1Fetch::Unchanged => Ok(ParsedV1::Skip),
            }
        })
        .await?;

    let ParsedV1::Loaded {
        bytes,
        tag,
        remote,
        reply,
    } = loaded
    else {
        return Ok(0);
    };

    let taken = store.update(cx, |s, cx| s.merge_v1_snapshot(&reply, cx));
    cfg.legacy_etag = tag.clone();

    let (body, sent) = store.read_with(cx, |s, _| s.build_v1_payload(&remote));
    if sent.is_empty() {
        store.update(cx, |s, cx| s.update_legacy_etag(tag, cx));
        return Ok(taken);
    }

    let snapshot_path = store.read_with(cx, |s, _| s.sync_cache_dir().join("v1-before-upload.bin"));
    let cfg_clone = cfg.clone();
    let put_res = cx
        .background_executor()
        .spawn(async move {
            let _ = std::fs::create_dir_all(snapshot_path.parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(snapshot_path, &bytes);
            put_v1_blob(&cfg_clone, &body, &tag)
        })
        .await?;

    match put_res {
        Some(next_tag) => {
            cfg.legacy_etag = next_tag.clone();
            store.update(cx, |s, cx| {
                s.commit_v1_sync(sent, cx);
                s.update_legacy_etag(next_tag, cx);
            });
        }
        None => store.update(cx, |s, cx| s.update_legacy_etag(String::new(), cx)),
    }

    Ok(taken)
}

/// Executes a SyncYomi v2 merge pass followed by an optional v1 snapshot pass.
pub fn run(store: Entity<LibraryStore>, cx: &mut App) {
    let Some(acct) = store.update(cx, |st, cx| st.begin_sync(cx)) else {
        return;
    };

    cx.spawn(async move |cx| {
        let mut acct = acct;
        let outcome: Result<usize, String> = async {
            let mut applied = 0;
            let has_local_delta = store.read_with(cx, |st, _| st.has_v2_changes());
            if acct.cursor == 0 || !has_local_delta {
                let (acct_copy, seq) = (acct.clone(), acct.cursor);
                if let Some(reply) = cx
                    .background_executor()
                    .spawn(async move { fetch_v2_snapshot(&acct_copy, seq) })
                    .await?
                {
                    acct.cursor = reply.cursor;
                    applied = store.update(cx, |st, cx| st.apply_v2_sync(&reply, reply.cursor, cx));
                }
            }

            if store.read_with(cx, |st, _| st.has_v2_changes()) {
                let (frame, sent, cats_modified) = store.read_with(cx, |st, _| st.v2_outgoing());
                let acct_copy = acct.clone();
                let reply = cx
                    .background_executor()
                    .spawn(async move { post_v2_merge(&acct_copy, &frame, false) })
                    .await?;
                applied += store.update(cx, |st, cx| {
                    st.commit_v2_sync(sent, cx);
                    st.apply_remote_shelves(reply.shelves.clone(), cats_modified);
                    let next_seq = if reply.full_requested { 0 } else { reply.cursor };
                    st.apply_v2_sync(&reply, next_seq, cx)
                });
            }

            Ok(applied + sync_v1_pass(&store, &mut acct, cx).await?)
        }
        .await;

        store.update(cx, |st, cx| st.end_sync(outcome, cx));
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Backup & restore (.tachibk)
// ---------------------------------------------------------------------------

fn write_sources_proto(frame: &mut WireFrame, origins: HashMap<String, String>) {
    for (id, label) in origins {
        let mut item = WireFrame::default();
        item.put_str(1, &label);
        item.put_i64(2, id.parse::<u64>().unwrap_or_default() as i64);
        frame.push_msg(wire_tags::ROOT_ORIGINS, &item);
    }
}

fn build_category_msg(shelf: &ShelfCategory, rev: i64) -> WireFrame {
    let mut frame = WireFrame::default();
    frame.put_str(wire_tags::SHELF_TITLE, &shelf.name);
    frame.put_i64(wire_tags::SHELF_RANK, shelf.order);
    if shelf.flags != 0 {
        frame.put_i64(wire_tags::SHELF_BITS, shelf.flags);
    }
    frame.put_i64(wire_tags::SHELF_REV, rev);
    frame.put_i64(wire_tags::SHELF_ID, shelf.uid);
    frame
}

fn build_backup_manga(series: &LibraryEntry, remote: Option<CachedRemote>) -> WireFrame {
    let CachedRemote { manga, chapters } = remote.unwrap_or_else(|| CachedRemote {
        manga: build_manga_msg(series),
        chapters: HashMap::new(),
    });

    let mut msg = manga.without_fields(&[
        wire_tags::SER_SHELVES,
        wire_tags::SER_EPISODES,
        wire_tags::SER_LOGS,
    ]);
    msg.put_i64(wire_tags::SER_PINNED, series.pinned as i64);
    if series.added_at > 0 {
        msg.put_i64(wire_tags::SER_SAVED_AT, series.added_at);
    }
    for cat in &series.shelves {
        msg.0
            .push((wire_tags::SER_SHELVES, TagValue::Varint(*cat as u64)));
    }
    replace_known_tracks(&mut msg, &series.track_links);

    let progress = series.progress.as_ref();
    if series.chapters.is_empty() {
        for ch in chapters.values() {
            msg.push_msg(wire_tags::SER_EPISODES, ch);
        }
    }

    let completion_mask = series.completion_mask(&series.chapters);
    for (idx, ch_val) in series.chapters.iter().enumerate() {
        let url = ch_val["url"].as_str().unwrap_or("");
        let mut ch_msg = chapters
            .get(url)
            .cloned()
            .unwrap_or_else(|| build_chapter_msg(ch_val, idx));
        ch_msg.put_i64(wire_tags::EP_DONE, completion_mask[idx] as i64);
        ch_msg.put_i64(wire_tags::EP_MARKED, series.saved_marks.contains(url) as i64);
        if let Some(p) = progress.filter(|p| p.ep_url == url) {
            ch_msg.put_i64(wire_tags::EP_PAGE_IX, p.page as i64);
        }
        msg.push_msg(wire_tags::SER_EPISODES, &ch_msg);
    }

    if let Some(p) = progress {
        let mut hist = WireFrame::default();
        hist.put_str(wire_tags::ACT_PATH, &p.ep_url);
        hist.put_i64(wire_tags::ACT_TS, p.at);
        msg.push_msg(wire_tags::SER_LOGS, &hist);
    }

    msg
}

fn restore_series_batch(
    series_list: &mut Vec<LibraryEntry>,
    mangas: &[WireFrame],
    sources: &HashMap<String, String>,
) -> usize {
    let mut restored = 0;
    for m in mangas {
        let source = (m.get_i64(wire_tags::SER_ORIGIN) as u64).to_string();
        let url = m.get_string(wire_tags::SER_PATH);
        let prior = series_list
            .iter()
            .find(|s| s.source == source && s.url() == url)
            .cloned();

        if let Some((pos, _)) = apply_incoming(series_list, m, None, sources, true) {
            let entry = &mut series_list[pos];
            if let Some(prev_rec) = prior {
                entry.pinned |= prev_rec.pinned;
                let added_shelves: Vec<i64> = entry
                    .shelves
                    .iter()
                    .copied()
                    .filter(|id| !prev_rec.shelves.contains(id))
                    .collect();
                entry.shelves = prev_rec.shelves.into_iter().chain(added_shelves).collect();
                entry.marks.extend(prev_rec.marks.into_iter().filter(|(_, done)| *done));
                entry.saved_marks.extend(prev_rec.saved_marks);
                entry.sync = prev_rec.sync;
            }
            restored += 1;
        }
    }
    restored
}

impl LibraryStore {
    /// Exports the library and reading history as a gzipped `.tachibk` archive.
    pub fn backup(&self) -> Result<(Vec<u8>, usize), String> {
        let sync_root = self.sync_cache_dir();
        let mut frame = WireFrame::default();
        let mut origin_map = HashMap::new();
        let mut exported = 0;

        for rec in self
            .entries()
            .iter()
            .filter(|rec| !rec.url().is_empty() && (rec.pinned || rec.progress.is_some()))
        {
            let cached = rec.sync.as_ref().and_then(|_| CachedRemote::load(&sync_root, &rec.source, rec.url()));
            frame.push_msg(wire_tags::ROOT_SERIES, &build_backup_manga(rec, cached));
            origin_map.insert(rec.source.clone(), rec.origin_label.clone());
            exported += 1;
        }

        write_sources_proto(&mut frame, origin_map);
        for shelf in self.shelves() {
            frame.push_msg(wire_tags::ROOT_SHELVES, &build_category_msg(&shelf, shelf.version));
        }
        Ok((gzip_bytes(&frame.to_bytes())?, exported))
    }

    /// Merges a `.tachibk` backup into the local library without deleting existing entries.
    pub fn restore(&mut self, archive: Vec<u8>, cx: &mut gpui::Context<Self>) -> Result<usize, String> {
        let decoded = decode_reply(archive, 0, false).map_err(|_| "That file isn't a Kuroha backup".to_owned())?;
        if decoded.mangas.is_empty() {
            return Err("Backup archive contains zero series".into());
        }
        self.merge_shelves(decoded.shelves.clone());
        let mut imported = 0;
        self.mutate_entries(cx, |entries| {
            imported = restore_series_batch(entries, &decoded.mangas, &decoded.sources);
        });
        Ok(imported)
    }
}

pub struct PushedSeries {
    source: String,
    url: String,
    snapshot: SyncDigest,
    remote: CachedRemote,
}

fn merge_v1_remote(entries: &[LibraryEntry], remote: &WireFrame, epoch_ms: i64) -> (WireFrame, Vec<PushedSeries>) {
    let mut frame = remote.clone();
    let mut pushed = Vec::new();
    let mut origins: HashMap<String, String> = HashMap::new();

    for rec in entries.iter().filter(|rec| is_dirty(rec, &rec.sync1)) {
        let slot = frame.0.iter().position(|(tag, val)| {
            matches!(
                (tag, val),
                (&wire_tags::ROOT_SERIES, TagValue::Bytes(raw))
                    if WireFrame::from_bytes(raw).is_some_and(|m| {
                        (m.get_i64(wire_tags::SER_ORIGIN) as u64).to_string() == rec.source
                            && m.get_string(wire_tags::SER_PATH) == rec.url()
                    })
            )
        });

        let remote_rec = slot.and_then(|pos| match &frame.0[pos].1 {
            TagValue::Bytes(raw) => WireFrame::from_bytes(raw),
            _ => None,
        });

        let cached_remote = remote_rec.as_ref().map(|item| {
            let mut cr = CachedRemote::default();
            cr.absorb(item);
            cr
        });

        let (delta_frame, cached_remote) = build_outgoing_since(
            rec,
            rec.sync1.as_ref().map(|meta| &meta.sent),
            cached_remote,
            epoch_ms,
        );

        let mut combined = cached_remote.manga.clone();
        let mut seen_paths = HashSet::new();

        if let Some(ref upstream) = remote_rec {
            for ep in upstream.repeated_bytes(wire_tags::SER_EPISODES).filter_map(WireFrame::from_bytes) {
                let path = ep.get_string(wire_tags::EP_PATH);
                combined.push_msg(wire_tags::SER_EPISODES, cached_remote.chapters.get(&path).unwrap_or(&ep));
                seen_paths.insert(path);
            }
            for log in upstream.repeated_bytes(wire_tags::SER_LOGS).filter_map(WireFrame::from_bytes) {
                combined.push_msg(wire_tags::SER_LOGS, &log);
            }
        }

        let mut new_eps: Vec<&WireFrame> = cached_remote
            .chapters
            .values()
            .filter(|ep| !seen_paths.contains(&ep.get_string(wire_tags::EP_PATH)))
            .collect();
        new_eps.sort_by_key(|ep| ep.get_i64(wire_tags::EP_SEQ));
        for ep in new_eps {
            combined.push_msg(wire_tags::SER_EPISODES, ep);
        }

        for log in delta_frame.repeated_bytes(wire_tags::SER_LOGS).filter_map(WireFrame::from_bytes) {
            combined.push_msg(wire_tags::SER_LOGS, &log);
        }

        match slot {
            Some(pos) => frame.0[pos].1 = TagValue::Bytes(combined.to_bytes()),
            None => frame.push_msg(wire_tags::ROOT_SERIES, &combined),
        }

        origins.insert(rec.source.clone(), rec.origin_label.clone());
        pushed.push(PushedSeries {
            source: rec.source.clone(),
            url: rec.url().to_owned(),
            snapshot: SyncDigest::capture(rec),
            remote: cached_remote,
        });
    }

    let known_origins: HashSet<String> = remote
        .repeated_bytes(wire_tags::ROOT_ORIGINS)
        .filter_map(WireFrame::from_bytes)
        .map(|item| (item.get_i64(2) as u64).to_string())
        .collect();
    origins.retain(|id, _| !known_origins.contains(id));
    write_sources_proto(&mut frame, origins);

    (frame, pushed)
}

impl LibraryStore {
    fn has_v2_changes(&self) -> bool {
        self.shelves_dirty()
            || self
                .entries()
                .iter()
                .any(|s| is_dirty(s, &s.sync))
    }

    fn sync_cache_dir(&self) -> PathBuf {
        self.dir().join("sync")
    }

    fn v2_outgoing(&self) -> (WireFrame, Vec<PushedSeries>, bool) {
        let now = epoch_ms();
        let dir = self.sync_cache_dir();
        let mut body = WireFrame::default();
        let mut sent = Vec::new();
        let mut sources: HashMap<String, String> = HashMap::new();

        for s in self
            .entries()
            .iter()
            .filter(|s| is_dirty(s, &s.sync))
        {
            let remote = s
                .sync
                .as_ref()
                .and_then(|_| CachedRemote::load(&dir, &s.source, s.url()));
            let (msg, updated) = build_outgoing(s, remote, now);
            body.push_msg(wire_tags::ROOT_SERIES, &msg);
            sources.insert(s.source.clone(), s.origin_label.clone());
            sent.push(PushedSeries {
                source: s.source.clone(),
                url: s.url().to_string(),
                snapshot: SyncDigest::capture(s),
                remote: updated,
            });
        }

        write_sources_proto(&mut body, sources);
        let cats_dirty = self.shelves_dirty();
        if cats_dirty {
            for cat in self.shelves() {
                body.push_msg(
                    wire_tags::ROOT_SHELVES,
                    &build_category_msg(&cat, cat.version + 1),
                );
            }
        }
        (body, sent, cats_dirty)
    }

    fn has_v1_changes(&self) -> bool {
        self.entries()
            .iter()
            .any(|s| is_dirty(s, &s.sync1))
    }

    fn build_v1_payload(&self, remote: &WireFrame) -> (WireFrame, Vec<PushedSeries>) {
        merge_v1_remote(self.entries(), remote, epoch_ms())
    }

    fn commit_v1_sync(&mut self, sent: Vec<PushedSeries>, cx: &mut gpui::Context<Self>) {
        self.mutate_entries(cx, |series| {
            for item in sent {
                if let Some(s) = series
                    .iter_mut()
                    .find(|s| s.source == item.source && s.url() == item.url)
                {
                    s.sync1 = Some(SyncMeta {
                        sent: item.snapshot,
                    });
                }
            }
        });
    }

    fn merge_v1_snapshot(&mut self, reply: &SyncReply, cx: &mut gpui::Context<Self>) -> usize {
        let mut count = 0;
        self.mutate_entries(cx, |series| {
            for m in &reply.mangas {
                if apply_incoming_mode(series, m, None, &reply.sources, false, true).is_some() {
                    count += 1;
                }
            }
        });
        count
    }

    pub fn commit_v2_sync(&mut self, sent: Vec<PushedSeries>, cx: &mut gpui::Context<Self>) {
        let dir = self.sync_cache_dir();
        for item in &sent {
            item.remote.save(&dir, &item.source, &item.url);
        }
        self.mutate_entries(cx, |series| {
            for item in sent {
                if let Some(s) = series
                    .iter_mut()
                    .find(|s| s.source == item.source && s.url() == item.url)
                {
                    s.sync = Some(SyncMeta {
                        sent: item.snapshot,
                    });
                }
            }
        });
    }

    fn apply_v2_sync(
        &mut self,
        reply: &SyncReply,
        cursor: i64,
        cx: &mut gpui::Context<Self>,
    ) -> usize {
        self.apply_remote_shelves(reply.shelves.clone(), false);
        let dir = self.sync_cache_dir();
        let mut count = 0;
        self.mutate_entries(cx, |series| {
            for m in &reply.mangas {
                let source = (m.get_i64(wire_tags::SER_ORIGIN) as u64).to_string();
                let url = m.get_string(wire_tags::SER_PATH);
                let known = series.iter().any(|s| s.source == source && s.url() == url);
                let remote = if known {
                    CachedRemote::load(&dir, &source, &url)
                } else {
                    None
                };
                if let Some((_, updated)) =
                    apply_incoming(series, m, remote, &reply.sources, false)
                {
                    updated.save(&dir, &source, &url);
                    count += 1;
                }
            }
        });
        self.update_sync_seq(cursor, cx);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_series() -> LibraryEntry {
        let mut s = LibraryEntry::new(
            "8412093481203941120".into(),
            "Comix".into(),
            json!({ "url": "/m", "title": "T" }),
        );
        s.chapters = Arc::new(
            (0..4)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}"), "name": format!("Ch.{i}") }))
                .collect(),
        );
        s
    }

    fn dirty(s: &LibraryEntry) -> bool {
        is_dirty(s, &s.sync)
    }

    fn dirty1(s: &LibraryEntry) -> bool {
        is_dirty(s, &s.sync1)
    }

    #[test]
    fn test_wire_frame_preserves_unknown_tags() {
        let mut m = WireFrame::default();
        m.put_i64(1, 8412093481203941120);
        m.put_str(2, "/m");
        m.0.push((18, TagValue::Bytes(vec![8, 1])));
        m.set_val(9000, TagValue::Fixed64(42));
        let back = WireFrame::from_bytes(&m.to_bytes()).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.get_i64(1), 8412093481203941120);
    }

    #[test]
    fn test_v2_delta_merge_and_outgoing_bytes() {
        let mut ch0 = WireFrame::default();
        ch0.put_str(wire_tags::EP_PATH, "/c0");
        ch0.put_i64(wire_tags::EP_DONE, 1);
        ch0.put_i64(wire_tags::EP_REV, 5);
        let mut ch1 = WireFrame::default();
        ch1.put_str(wire_tags::EP_PATH, "/c1");
        ch1.put_str(wire_tags::EP_TITLE, "Ch.1");
        ch1.put_i64(wire_tags::EP_PAGE_IX, 3);
        ch1.put_i64(5, 1);
        ch1.put_i64(wire_tags::EP_REV, 2);
        let mut h = WireFrame::default();
        h.put_str(wire_tags::ACT_PATH, "/c1");
        h.put_i64(wire_tags::ACT_TS, 1000);
        let mut m = build_manga_msg(&sample_series());
        m.put_i64(wire_tags::SER_REV, 9);
        m.0.push((18, TagValue::Bytes(vec![8, 1])));
        m.push_msg(wire_tags::SER_EPISODES, &ch0);
        m.push_msg(wire_tags::SER_EPISODES, &ch1);
        m.push_msg(wire_tags::SER_LOGS, &h);

        let mut list = vec![];
        let (_, raw) = apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert!(s.pinned);
        assert_eq!(
            s.progress.as_ref().map(|p| (p.ep_url.as_str(), p.page)),
            Some(("/c1", 3))
        );
        assert!(!dirty(s), "no local delta expected");

        s.chapters = sample_series().chapters;
        s.mark(&["/c1".into()], true);
        s.progress = Some(ReadCursor {
            ep_url: "/c2".into(),
            ep_title: "Ch.2".into(),
            page: 1,
            pages: 10,
            at: 4000,
            scroll: 0.0,
        });
        assert!(dirty(s));
        let (out, _) = build_outgoing(s, Some(raw), 5000);
        assert_eq!(
            out.get_i64(wire_tags::SER_REV),
            9,
            "series metadata unchanged"
        );
        assert!(out.repeated_bytes(18).next().is_some(), "tracker entry preserved");
        let chs: Vec<WireFrame> = out
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
            .collect();
        let by = |u: &str| {
            chs.iter()
                .find(|c| c.get_string(wire_tags::EP_PATH) == u)
                .cloned()
        };
        let c1 = by("/c1").expect("episode 1 marked read");
        assert_eq!(
            (
                c1.get_bool(wire_tags::EP_DONE),
                c1.get_i64(5),
                c1.get_i64(wire_tags::EP_REV)
            ),
            (Some(true), 1, 3),
            "bookmark preserved and rev incremented"
        );
        assert_eq!(by("/c2").map(|c| c.get_i64(wire_tags::EP_PAGE_IX)), Some(1));
        assert!(by("/c0").is_none(), "already marked read remotely");
        assert!(by("/c3").is_none());
        let hist = WireFrame::from_bytes(out.repeated_bytes(wire_tags::SER_LOGS).next().unwrap()).unwrap();
        assert_eq!(
            (hist.get_string(wire_tags::ACT_PATH), hist.get_i64(wire_tags::ACT_TS)),
            ("/c2".into(), 4000)
        );
    }

    #[test]
    fn test_cleared_tombstone_filters_stale_cursors() {
        let mut h = WireFrame::default();
        h.put_str(wire_tags::ACT_PATH, "/c1");
        h.put_i64(wire_tags::ACT_TS, 1000);
        let mut m = build_manga_msg(&sample_series());
        m.push_msg(wire_tags::SER_LOGS, &h);

        let mut list = vec![];
        apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_some());

        crate::store::wipe_series_cursor(&mut list, "8412093481203941120", "/m", 2000);
        assert!(list[0].progress.is_none());

        apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_none());

        let mut newer_h = WireFrame::default();
        newer_h.put_str(wire_tags::ACT_PATH, "/c2");
        newer_h.put_i64(wire_tags::ACT_TS, 3000);
        let mut newer_m = build_manga_msg(&sample_series());
        newer_m.push_msg(wire_tags::SER_LOGS, &newer_h);
        apply_incoming(&mut list, &newer_m, None, &HashMap::new(), false).unwrap();
        assert_eq!(
            list[0].progress.as_ref().map(|p| p.ep_url.as_str()),
            Some("/c2")
        );
    }

    #[test]
    fn test_undo_after_sync_reverts_tombstone() {
        let mut h = WireFrame::default();
        h.put_str(wire_tags::ACT_PATH, "/c1");
        h.put_i64(wire_tags::ACT_TS, 1000);
        let mut m = build_manga_msg(&sample_series());
        m.push_msg(wire_tags::SER_LOGS, &h);

        let mut list = vec![];
        apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let cleared =
            crate::store::wipe_series_cursor(&mut list, "8412093481203941120", "/m", 2000).unwrap();

        apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_none());
        assert_eq!(list[0].cleared_ts, 2000);

        crate::store::restore_wiped_cursors(&mut list, vec![cleared]);
        assert_eq!(
            list[0]
                .progress
                .as_ref()
                .map(|p| (p.ep_url.as_str(), p.at)),
            Some(("/c1", 1000))
        );
        assert_eq!(list[0].cleared_ts, 0);

        let mut mid_h = WireFrame::default();
        mid_h.put_str(wire_tags::ACT_PATH, "/c2");
        mid_h.put_i64(wire_tags::ACT_TS, 1500);
        let mut mid_m = build_manga_msg(&sample_series());
        mid_m.push_msg(wire_tags::SER_LOGS, &mid_h);
        apply_incoming(&mut list, &mid_m, None, &HashMap::new(), false).unwrap();
        assert_eq!(
            list[0]
                .progress
                .as_ref()
                .map(|p| (p.ep_url.as_str(), p.at)),
            Some(("/c2", 1500))
        );
    }

    #[test]
    fn tracks_use_kurohas_tracking_field() {
        let mut mal = WireFrame::default();
        mal.put_i64(wire_tags::LNK_SVC, 1);
        mal.put_i64(wire_tags::LNK_ITEM_ID, 2);
        mal.set_val(wire_tags::LNK_PROG, TagValue::Fixed32(4f32.to_bits()));
        mal.put_i64(wire_tags::LNK_STATE, 1);
        mal.put_i64(500, 7);
        let mut svc_four = WireFrame::default();
        svc_four.put_i64(wire_tags::LNK_SVC, 4);
        svc_four.put_i64(wire_tags::LNK_ITEM_ID, 9);
        let mut m = build_manga_msg(&sample_series());
        m.put_i64(wire_tags::SER_REV, 3);
        m.push_msg(wire_tags::SER_LINKS, &mal);
        m.push_msg(wire_tags::SER_LINKS, &svc_four);
        let mut list = vec![];
        let (_, raw) = apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(s.track_links.len(), 1, "only the trackers Kuroha handles");
        assert_eq!((s.track_links[0].media_id, s.track_links[0].last_read), (2, 4.0));
        assert!(!dirty(s));

        s.track_links[0].last_read = 6.0;
        s.track_links.push(TrackerLink {
            tracker: 2,
            media_id: 30,
            status: 5,
            ..TrackerLink::default()
        });
        let (out, _) = build_outgoing(s, Some(raw), 5000);
        assert_eq!(out.get_i64(wire_tags::SER_REV), 4);
        let sent: Vec<WireFrame> = out
            .repeated_bytes(wire_tags::SER_LINKS)
            .filter_map(WireFrame::from_bytes)
            .collect();
        let by = |id: i64| {
            sent.iter()
                .find(|e| e.get_i64(wire_tags::LNK_SVC) == id)
                .cloned()
                .unwrap()
        };
        assert_eq!(sent.len(), 3);
        assert_eq!(
            (by(1).get_f32(wire_tags::LNK_PROG), by(1).get_i64(500)),
            (6.0, 7),
            "unrecognized proto tag preserved"
        );
        assert_eq!(by(4), svc_four);
        assert_eq!(
            (by(2).get_i64(wire_tags::LNK_ITEM_ID), by(2).get_i64(wire_tags::LNK_STATE)),
            (30, 5)
        );
    }

    #[test]
    fn marks_and_bookmarks_use_kurohas_chapter_fields() {
        let mut ch3 = WireFrame::default();
        ch3.put_str(wire_tags::EP_PATH, "/c3");
        ch3.put_i64(wire_tags::EP_DONE, 1);
        let mut ch2 = WireFrame::default();
        ch2.put_str(wire_tags::EP_PATH, "/c2");
        ch2.put_i64(wire_tags::EP_MARKED, 1);
        let mut m = build_manga_msg(&sample_series());
        m.push_msg(wire_tags::SER_EPISODES, &ch3);
        m.push_msg(wire_tags::SER_EPISODES, &ch2);
        let mut list = vec![sample_series()];
        list[0].pinned = true;
        list[0].progress = Some(ReadCursor {
            ep_url: "/c1".into(),
            ep_title: "".into(),
            page: 0,
            pages: 5,
            at: 1,
            scroll: 0.0,
        });
        let (_, raw) = apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(s.marks.get("/c3"), Some(&true));
        assert!(s.saved_marks.contains("/c2"));

        s.mark(&["/c3".into()], false);
        s.mark(&["/c0".into()], true);
        s.flip_bookmark("/c0");
        s.flip_bookmark("/c2");
        let (out, _) = build_outgoing(s, Some(raw), 9000);
        let chs: Vec<WireFrame> = out
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
            .collect();
        let by = |u: &str| {
            chs.iter()
                .find(|c| c.get_string(wire_tags::EP_PATH) == u)
                .cloned()
        };
        assert_eq!(
            by("/c3").map(|c| (c.get_bool(wire_tags::EP_DONE), c.get_i64(wire_tags::EP_REV))),
            Some((Some(false), 1))
        );
        assert_eq!(by("/c0").and_then(|c| c.get_bool(wire_tags::EP_MARKED)), Some(true));
        assert_eq!(by("/c2").and_then(|c| c.get_bool(wire_tags::EP_MARKED)), Some(false));
        assert_eq!(by("/c0").and_then(|c| c.get_bool(wire_tags::EP_DONE)), Some(true));
    }

    #[test]
    fn test_shelf_varints_packed_and_unpacked() {
        let mut m = build_manga_msg(&sample_series());
        m.0.push((wire_tags::SER_SHELVES, TagValue::Varint(2)));
        m.0.push((wire_tags::SER_SHELVES, TagValue::Bytes(vec![5, 7])));
        assert_eq!(m.repeated_i64(wire_tags::SER_SHELVES), [2, 5, 7]);

        let mut list = vec![];
        let (_, raw) = apply_incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(s.shelves, [2, 5, 7]);
        assert!(!dirty(s));
        s.shelves = vec![3];
        assert!(dirty(s));
        let (out, _) = build_outgoing(s, Some(raw), 1000);
        assert_eq!(out.repeated_i64(wire_tags::SER_SHELVES), [3]);
        assert!(out
            .0
            .iter()
            .all(|(k, v)| *k != wire_tags::SER_SHELVES || matches!(v, TagValue::Varint(_))));
    }

    fn test_prog(url: &str, name: &str, page: usize, pages: usize, at: i64) -> ReadCursor {
        ReadCursor {
            ep_url: url.into(),
            ep_title: name.into(),
            page,
            pages,
            at,
            scroll: 0.0,
        }
    }

    #[test]
    fn test_tachibk_backup_restore_roundtrip() {
        let mut entry = sample_series();
        entry.pinned = true;
        entry.added_at = 1234;
        entry.shelves = vec![2];
        entry.progress = Some(test_prog("/c1", "Ch.1", 4, 9, 777));
        entry.mark(&["/c0".into()], true);
        entry.saved_marks.insert("/c3".into());
        entry.track_links.push(TrackerLink {
            tracker: 2,
            media_id: 30,
            status: 1,
            ..TrackerLink::default()
        });
        let encoded = build_backup_manga(&entry, None);
        let chapter_msgs: Vec<WireFrame> = encoded
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
            .collect();
        assert_eq!(chapter_msgs.len(), 4);
        let find_ch = |target: &str| {
            chapter_msgs
                .iter()
                .find(|msg| msg.get_string(wire_tags::EP_PATH) == target)
                .cloned()
                .unwrap()
        };
        assert_eq!(
            (
                find_ch("/c0").get_bool(wire_tags::EP_DONE),
                find_ch("/c3").get_bool(wire_tags::EP_DONE)
            ),
            (Some(true), Some(false))
        );
        assert_eq!(find_ch("/c1").get_i64(wire_tags::EP_PAGE_IX), 4);

        let mut restored_list = Vec::new();
        apply_incoming(&mut restored_list, &encoded, None, &HashMap::new(), false).unwrap();
        let restored = &restored_list[0];
        assert!(restored.pinned);
        assert_eq!((restored.added_at, restored.shelves.clone()), (1234, vec![2]));
        assert_eq!(
            restored
                .progress
                .as_ref()
                .map(|p| (p.ep_url.as_str(), p.page, p.at)),
            Some(("/c1", 4, 777))
        );
        assert!(restored.saved_marks.contains("/c3"));
        assert_eq!(restored.track_links.len(), 1);
        assert_eq!(restored.chapters.len(), 4);
    }

    #[test]
    fn test_backup_restore_is_additive() {
        let mut legacy = sample_series();
        legacy.shelves = vec![1];
        legacy.progress = Some(test_prog("/c3", "", 0, 5, 10));
        let encoded = build_backup_manga(&legacy, None);

        let mut local = sample_series();
        local.pinned = true;
        local.shelves = vec![2];
        local.progress = Some(test_prog("/c1", "", 2, 5, 99));
        local.marks.insert("/c0".into(), true);
        local.saved_marks.insert("/c2".into());
        let mut target_list = vec![local];
        assert_eq!(restore_series_batch(&mut target_list, &[encoded], &HashMap::new()), 1);
        assert!(target_list[0].pinned);
        assert_eq!(target_list[0].shelves, [2, 1]);
        assert_eq!(target_list[0].progress.as_ref().map(|p| p.ep_url.as_str()), Some("/c1"));
        assert_eq!(target_list[0].marks.get("/c0"), Some(&true));
        assert!(target_list[0].saved_marks.contains("/c2"));
        assert!(target_list[0].sync.is_none());
    }

    #[test]
    fn test_unpinned_history_retained_on_server() {
        let mut msg = build_manga_msg(&sample_series());
        msg.put_i64(wire_tags::SER_PINNED, 0);
        let mut hist = WireFrame::default();
        hist.put_str(wire_tags::ACT_PATH, "/c1");
        hist.put_i64(wire_tags::ACT_TS, 1000);
        msg.push_msg(wire_tags::SER_LOGS, &hist);
        let mut target_list = Vec::new();
        assert!(apply_incoming(&mut target_list, &msg, None, &HashMap::new(), false).is_none());
        assert!(target_list.is_empty());
        let (idx, _) = apply_incoming(&mut target_list, &msg, None, &HashMap::new(), true)
            .expect("restore preserves history");
        assert!(!target_list[idx].pinned && target_list[idx].progress.is_some());
    }

    #[test]
    fn test_v1_merge_preserves_remote_entries() {
        let mut ch0 = WireFrame::default();
        ch0.put_str(wire_tags::EP_PATH, "/c0");
        ch0.put_i64(wire_tags::EP_DONE, 1);
        let mut ch9 = WireFrame::default();
        ch9.put_str(wire_tags::EP_PATH, "/c9");
        let mut mobile = build_manga_msg(&sample_series());
        mobile.put_i64(wire_tags::SER_REV, 4);
        mobile.push_msg(wire_tags::SER_EPISODES, &ch0);
        mobile.push_msg(wire_tags::SER_EPISODES, &ch9);
        let mut extra = WireFrame::default();
        extra.put_i64(wire_tags::SER_ORIGIN, 1);
        extra.put_str(wire_tags::SER_PATH, "/other");
        let mut server_doc = WireFrame::default();
        server_doc.push_msg(wire_tags::ROOT_SERIES, &mobile);
        server_doc.push_msg(wire_tags::ROOT_SERIES, &extra);
        server_doc.0.push((105, TagValue::Bytes(vec![1, 2, 3])));

        let mut local_list = Vec::new();
        apply_incoming_mode(&mut local_list, &mobile, None, &HashMap::new(), false, true).unwrap();
        let entry = &mut local_list[0];
        assert!(!dirty1(entry), "arrived from source");
        entry.chapters = sample_series().chapters;
        entry.mark(&["/c1".into()], true);
        entry.progress = Some(test_prog("/c2", "Ch.2", 1, 10, 4000));
        assert!(dirty1(entry));

        let (body, sent) = merge_v1_remote(&local_list, &server_doc, 5000);
        assert_eq!(sent.len(), 1);
        assert_eq!(body.repeated_bytes(wire_tags::ROOT_SERIES).count(), 2);
        assert_eq!(body.repeated_bytes(105).next(), Some(&[1u8, 2, 3][..]));
        let mine = body
            .repeated_bytes(wire_tags::ROOT_SERIES)
            .filter_map(WireFrame::from_bytes)
            .find(|m| m.get_string(wire_tags::SER_PATH) == "/m")
            .unwrap();
        let urls: Vec<String> = mine
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
            .map(|c| c.get_string(wire_tags::EP_PATH))
            .collect();
        assert!(urls.contains(&"/c0".to_string()) && urls.contains(&"/c9".to_string()));
        let c1 = mine
            .repeated_bytes(wire_tags::SER_EPISODES)
            .filter_map(WireFrame::from_bytes)
            .find(|c| c.get_string(wire_tags::EP_PATH) == "/c1")
            .unwrap();
        assert_eq!(c1.get_bool(wire_tags::EP_DONE), Some(true));
        assert_eq!(mine.repeated_bytes(wire_tags::SER_LOGS).count(), 1);
    }
}
