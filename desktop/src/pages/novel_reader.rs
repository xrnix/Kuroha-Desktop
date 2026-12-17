//! Full-Screen GPUI Novel Reader — virtualized 60fps chapter sidebar, background next-chapter
//! prefetch, 7 curated editorial themes, animated tabbed Settings modal with fluid
//! `SegmentControl` toggles & Settings-style animated switches, custom novel-only `.ttf`/`.otf`
//! font loader, full-width expand mode, and `AppPrefs` / `LibraryStore` persistence.

use crate::controls::{InputField, SegmentControl};
use crate::services::novel_addon::{self, NovelBlock};
use crate::SourceHandle;
use crate::store::{LibraryStore, NOVEL_SOURCE_PREFIX, ReadCursor, epoch_ms};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE,
    CLR_SURFACE, CLR_TEXT, ON_ACCENT, R_LG, R_MD, R_SM, R_XS, fonts, hsla, rgb, u,
};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, PathPromptOptions, Render, ScrollHandle, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, svg, uniform_list,
};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub struct CloseNovelReader;

/// Sentinel value in `AppPrefs::novel_column_width` meaning full-width expanded reading canvas.
const EXPAND_WIDTH: u16 = u16::MAX;

static LOADED_CUSTOM_FONTS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Extract the OpenType / TrueType Font Family name (nameID 16 preferred, falling back to nameID 1)
/// directly from a `.ttf` or `.otf` font binary so GPUI's `text_system` matches it reliably.
fn extract_font_family_name(data: &[u8]) -> Option<String> {
    if data.len() < 12 {
        return None;
    }
    let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut name_offset = 0usize;
    let mut name_len = 0usize;
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        if &data[rec..rec + 4] == b"name" {
            name_offset = u32::from_be_bytes([
                data[rec + 8],
                data[rec + 9],
                data[rec + 10],
                data[rec + 11],
            ]) as usize;
            name_len = u32::from_be_bytes([
                data[rec + 12],
                data[rec + 13],
                data[rec + 14],
                data[rec + 15],
            ]) as usize;
            break;
        }
    }
    if name_offset == 0 || name_offset + 6 > data.len() {
        return None;
    }
    let tbl = &data[name_offset..(name_offset + name_len).min(data.len())];
    let count = u16::from_be_bytes([tbl[2], tbl[3]]) as usize;
    let storage_off = u16::from_be_bytes([tbl[4], tbl[5]]) as usize;

    let mut fallback: Option<String> = None;
    for i in 0..count {
        let off = 6 + i * 12;
        if off + 12 > tbl.len() {
            break;
        }
        let platform_id = u16::from_be_bytes([tbl[off], tbl[off + 1]]);
        let name_id = u16::from_be_bytes([tbl[off + 6], tbl[off + 7]]);
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let str_len = u16::from_be_bytes([tbl[off + 8], tbl[off + 9]]) as usize;
        let str_off = storage_off + u16::from_be_bytes([tbl[off + 10], tbl[off + 11]]) as usize;
        if str_off + str_len > tbl.len() || str_len == 0 {
            continue;
        }
        let raw = &tbl[str_off..str_off + str_len];
        let decoded = if platform_id == 3 || platform_id == 0 {
            // UTF-16BE
            let u16s: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&u16s).ok()
        } else if platform_id == 1 {
            // MacRoman / ASCII
            Some(raw.iter().map(|&b| b as char).collect())
        } else {
            None
        };
        if let Some(name) = decoded.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if name_id == 16 && platform_id == 3 {
                return Some(name);
            }
            if name_id == 1 && platform_id == 3 {
                fallback = Some(name);
            } else if fallback.is_none() {
                fallback = Some(name);
            }
        }
    }
    fallback
}

/// Register a custom `.ttf`/`.otf` font file with GPUI's text system (deduplicated per path)
/// and return its resolved family name.
fn register_custom_font_file(path: &Path, cx: &App) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Failed reading font file: {e}"))?;
    let family = extract_font_family_name(&bytes).unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Custom Font")
            .to_string()
    });
    let set = LOADED_CUSTOM_FONTS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = set.lock().unwrap();
    if !guard.contains(path) {
        cx.text_system()
            .add_fonts(vec![Cow::Owned(bytes)])
            .map_err(|e| format!("Could not load font: {e}"))?;
        guard.insert(path.to_path_buf());
    }
    Ok(family)
}

fn clean_paragraph_text(raw: &str) -> String {
    let trimmed = raw.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '\u{00A0}' | '\u{2003}' | '\u{2002}' | '\u{3000}' | '\u{200B}' | '\u{FEFF}')
    });
    trimmed.to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Typography,
    Reading,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NovelTheme {
    App,
    Paper,
    Sepia,
    Parchment,
    Slate,
    Dark,
    Oled,
}

const ALL_THEMES: [NovelTheme; 7] = [
    NovelTheme::App,
    NovelTheme::Paper,
    NovelTheme::Sepia,
    NovelTheme::Parchment,
    NovelTheme::Slate,
    NovelTheme::Dark,
    NovelTheme::Oled,
];

struct ThemePalette {
    canvas_bg: gpui::Rgba,
    sheet_bg: gpui::Rgba,
    bar_bg: gpui::Rgba,
    track_bg: gpui::Rgba,
    text: gpui::Rgba,
    muted: gpui::Rgba,
    rule: gpui::Rgba,
    swatch_hex: u32,
    swatch_ink: u32,
}

impl NovelTheme {
    fn from_key(s: &str) -> Self {
        match s {
            "paper" => Self::Paper,
            "sepia" => Self::Sepia,
            "parchment" => Self::Parchment,
            "slate" => Self::Slate,
            "dark" => Self::Dark,
            "oled" => Self::Oled,
            _ => Self::App,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Paper => "paper",
            Self::Sepia => "sepia",
            Self::Parchment => "parchment",
            Self::Slate => "slate",
            Self::Dark => "dark",
            Self::Oled => "oled",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::App => "App",
            Self::Paper => "Paper",
            Self::Sepia => "Sepia",
            Self::Parchment => "Parchment",
            Self::Slate => "Slate",
            Self::Dark => "Dark",
            Self::Oled => "OLED",
        }
    }

    fn palette(self) -> ThemePalette {
        match self {
            Self::App => ThemePalette {
                canvas_bg: rgb(CLR_BG),
                sheet_bg: rgb(CLR_SURFACE),
                bar_bg: rgb(CLR_SURFACE),
                track_bg: rgb(CLR_BG),
                text: rgb(CLR_TEXT),
                muted: rgb(CLR_MUTED),
                rule: rgb(CLR_RULE),
                swatch_hex: CLR_SURFACE,
                swatch_ink: CLR_TEXT,
            },
            Self::Paper => ThemePalette {
                canvas_bg: gpui::rgb(0xEFECE4),
                sheet_bg: gpui::rgb(0xFCFBF7),
                bar_bg: gpui::rgb(0xF6F3EC),
                track_bg: gpui::rgb(0xE8E4DA),
                text: gpui::rgb(0x1E1C1A),
                muted: gpui::rgb(0x6D675E),
                rule: gpui::rgb(0xDFDAD0),
                swatch_hex: 0xFCFBF7,
                swatch_ink: 0x1E1C1A,
            },
            Self::Sepia => ThemePalette {
                canvas_bg: gpui::rgb(0xE7DCC4),
                sheet_bg: gpui::rgb(0xF6EFE0),
                bar_bg: gpui::rgb(0xEEE4CE),
                track_bg: gpui::rgb(0xDFD3B8),
                text: gpui::rgb(0x3B2E1E),
                muted: gpui::rgb(0x7A664D),
                rule: gpui::rgb(0xD4C7AC),
                swatch_hex: 0xF6EFE0,
                swatch_ink: 0x3B2E1E,
            },
            Self::Parchment => ThemePalette {
                canvas_bg: gpui::rgb(0xD9CAA9),
                sheet_bg: gpui::rgb(0xE9DFC5),
                bar_bg: gpui::rgb(0xE1D4B6),
                track_bg: gpui::rgb(0xD2C2A1),
                text: gpui::rgb(0x2E2316),
                muted: gpui::rgb(0x6E5B43),
                rule: gpui::rgb(0xC5B493),
                swatch_hex: 0xE9DFC5,
                swatch_ink: 0x2E2316,
            },
            Self::Slate => ThemePalette {
                canvas_bg: gpui::rgb(0x13161E),
                sheet_bg: gpui::rgb(0x1B1F2A),
                bar_bg: gpui::rgb(0x171B24),
                track_bg: gpui::rgb(0x10131A),
                text: gpui::rgb(0xDCE1EB),
                muted: gpui::rgb(0x8892A6),
                rule: gpui::rgb(0x2A303E),
                swatch_hex: 0x1B1F2A,
                swatch_ink: 0xDCE1EB,
            },
            Self::Dark => ThemePalette {
                canvas_bg: gpui::rgb(0x0E0E11),
                sheet_bg: gpui::rgb(0x16161A),
                bar_bg: gpui::rgb(0x131317),
                track_bg: gpui::rgb(0x0C0C0F),
                text: gpui::rgb(0xE6E2DA),
                muted: gpui::rgb(0x8F8B84),
                rule: gpui::rgb(0x27272E),
                swatch_hex: 0x16161A,
                swatch_ink: 0xE6E2DA,
            },
            Self::Oled => ThemePalette {
                canvas_bg: gpui::rgb(0x000000),
                sheet_bg: gpui::rgb(0x08080A),
                bar_bg: gpui::rgb(0x050507),
                track_bg: gpui::rgb(0x000000),
                text: gpui::rgb(0xECECEF),
                muted: gpui::rgb(0x84848D),
                rule: gpui::rgb(0x1D1D22),
                swatch_hex: 0x000000,
                swatch_ink: 0xECECEF,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NovelFont {
    Serif,
    Sans,
    Mono,
    Custom,
}

impl NovelFont {
    fn from_key(s: &str) -> Self {
        match s {
            "sans" => Self::Sans,
            "mono" => Self::Mono,
            "custom" => Self::Custom,
            _ => Self::Serif,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Serif => "serif",
            Self::Sans => "sans",
            Self::Mono => "mono",
            Self::Custom => "custom",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Serif => "Serif",
            Self::Sans => "Sans",
            Self::Mono => "Mono",
            Self::Custom => "Custom",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Serif => "Editorial Book",
            Self::Sans => "Clean Modern",
            Self::Mono => "Fixed Width",
            Self::Custom => "Loaded File",
        }
    }

    fn family(self, custom_name: &str) -> SharedString {
        match self {
            Self::Serif => SharedString::from(fonts::display()),
            Self::Sans => SharedString::from(fonts::sans()),
            Self::Mono => SharedString::from(fonts::mono()),
            Self::Custom => {
                if custom_name.trim().is_empty() {
                    SharedString::from(fonts::display())
                } else {
                    SharedString::from(custom_name.to_string())
                }
            }
        }
    }
}

const CONTRAST_VALS: [u8; 4] = [70, 80, 90, 100];
const LINE_HEIGHT_VALS: [u8; 5] = [135, 155, 165, 185, 210];
const PARA_GAP_VALS: [u8; 4] = [8, 16, 22, 30];
const COL_WIDTH_VALS: [u16; 4] = [580, 720, 920, EXPAND_WIDTH];
const BIONIC_STR_VALS: [u8; 3] = [35, 45, 55];

pub struct NovelReaderView {
    source: SourceHandle,
    store: Entity<LibraryStore>,
    manga: Value,
    /// Chapters in SeriesDrawer's newest-first order (0 = latest, len - 1 = Chapter 1).
    chapters: Arc<Vec<Value>>,
    chapter_idx: usize,
    blocks: Vec<NovelBlock>,
    word_count: usize,
    loading: bool,
    status_msg: String,
    toast_msg: Option<String>,
    chapter_search: Entity<InputField>,
    toc_search: Entity<InputField>,
    focus: FocusHandle,
    reader_scroll: ScrollHandle,
    toc_scroll: UniformListScrollHandle,
    // Reader UI states
    chapters_open: bool,
    chapters_closing: bool,
    chapters_anim_epoch: usize,
    toc_newest_first: bool,
    settings_open: bool,
    settings_anim_epoch: usize,
    settings_tab: SettingsTab,
    find_open: bool,
    // Fluid sliding SegmentControls (SS1 & SS2 + all segmented settings)
    tab_seg: SegmentControl,
    contrast_seg: SegmentControl,
    line_height_seg: SegmentControl,
    para_gap_seg: SegmentControl,
    col_width_seg: SegmentControl,
    align_seg: SegmentControl,
    bionic_str_seg: SegmentControl,
    // Persisted typography & reading preferences (synced with AppPrefs)
    font_size: f32,
    line_height: f32,
    font_family: NovelFont,
    custom_font_path: String,
    custom_font_name: String,
    theme: NovelTheme,
    bionic: bool,
    bionic_strength: u8,
    para_spacing: u8,
    column_width: u16,
    text_align: String,
    first_line_indent: bool,
    show_progress_bar: bool,
    show_meta: bool,
    dim_chrome: bool,
    auto_mark_read: bool,
    page_card: bool,
    text_brightness: u8,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CloseNovelReader> for NovelReaderView {}

impl Focusable for NovelReaderView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NovelReaderView {
    fn sync_segments(&mut self) {
        let c_idx = CONTRAST_VALS
            .iter()
            .position(|&v| v == self.text_brightness)
            .unwrap_or(3);
        self.contrast_seg.pick(c_idx);

        let lh_h = (self.line_height * 100.0).round() as u8;
        let lh_idx = LINE_HEIGHT_VALS
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| v.abs_diff(lh_h))
            .map(|(i, _)| i)
            .unwrap_or(2);
        self.line_height_seg.pick(lh_idx);

        let pg_idx = PARA_GAP_VALS
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| v.abs_diff(self.para_spacing))
            .map(|(i, _)| i)
            .unwrap_or(1);
        self.para_gap_seg.pick(pg_idx);

        let cw_idx = if self.column_width == EXPAND_WIDTH || self.column_width >= 1100 {
            3
        } else {
            COL_WIDTH_VALS[..3]
                .iter()
                .enumerate()
                .min_by_key(|(_, v)| v.abs_diff(self.column_width))
                .map(|(i, _)| i)
                .unwrap_or(1)
        };
        self.col_width_seg.pick(cw_idx);

        let al_idx = if self.text_align == "center" { 1 } else { 0 };
        self.align_seg.pick(al_idx);

        let bs_idx = BIONIC_STR_VALS
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| v.abs_diff(self.bionic_strength))
            .map(|(i, _)| i)
            .unwrap_or(1);
        self.bionic_str_seg.pick(bs_idx);
    }

    fn sync_from_prefs(&mut self, p: &crate::data::library_model::AppPrefs) {
        self.font_size = if p.novel_font_size == 0 {
            18.0
        } else {
            f32::from(p.novel_font_size).clamp(12.0, 32.0)
        };
        self.line_height = if p.novel_line_height == 0 {
            1.65
        } else {
            (f32::from(p.novel_line_height) / 100.0).clamp(1.2, 2.4)
        };
        self.custom_font_path = p.novel_custom_font_path.clone();
        self.custom_font_name = p.novel_custom_font_name.clone();
        self.font_family = NovelFont::from_key(&p.novel_font_family);
        if self.font_family == NovelFont::Custom && self.custom_font_name.is_empty() {
            self.font_family = NovelFont::Serif;
        }
        self.theme = NovelTheme::from_key(&p.novel_theme);
        self.bionic = p.novel_bionic;
        self.bionic_strength = if p.novel_bionic_strength == 0 {
            45
        } else {
            p.novel_bionic_strength.clamp(25, 65)
        };
        self.para_spacing = if p.novel_para_spacing == 0 {
            16
        } else {
            p.novel_para_spacing.clamp(4, 36)
        };
        self.column_width = if p.novel_column_width == 0 {
            720
        } else if p.novel_column_width == EXPAND_WIDTH {
            EXPAND_WIDTH
        } else {
            p.novel_column_width.clamp(500, 1200)
        };
        self.text_align = if p.novel_text_align.is_empty() {
            "left".into()
        } else {
            p.novel_text_align.clone()
        };
        self.first_line_indent = p.novel_first_line_indent;
        self.show_progress_bar = p.novel_show_progress_bar;
        self.show_meta = p.novel_show_meta;
        self.dim_chrome = p.novel_dim_chrome;
        self.auto_mark_read = p.novel_auto_mark_read;
        self.page_card = p.novel_page_card;
        self.text_brightness = if p.novel_text_brightness == 0 {
            100
        } else {
            p.novel_text_brightness.clamp(65, 100)
        };
        self.sync_segments();
    }

    pub fn open_from_series(
        source: SourceHandle,
        store: Entity<LibraryStore>,
        manga: Value,
        chapters: Arc<Vec<Value>>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chapter_search = cx.new(|cx| InputField::new("Find in chapter…", cx));
        let toc_search = cx.new(|cx| InputField::new("Filter chapters…", cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let prefs = store.read(cx).prefs().clone();
        // Register previously saved custom novel font file if present
        if !prefs.novel_custom_font_path.is_empty() {
            let p = PathBuf::from(&prefs.novel_custom_font_path);
            if p.is_file() {
                let _ = register_custom_font_file(&p, cx);
            }
        }

        let subs = vec![cx.observe(&store, |this, s, cx| {
            let p = s.read(cx).prefs().clone();
            this.sync_from_prefs(&p);
            cx.notify();
        })];

        let clamped_idx = if chapters.is_empty() {
            0
        } else {
            index.min(chapters.len() - 1)
        };

        let mut view = Self {
            source,
            store,
            manga,
            chapters,
            chapter_idx: clamped_idx,
            blocks: Vec::new(),
            word_count: 0,
            loading: false,
            status_msg: String::new(),
            toast_msg: None,
            chapter_search,
            toc_search,
            focus,
            reader_scroll: ScrollHandle::new(),
            toc_scroll: UniformListScrollHandle::new(),
            chapters_open: false,
            chapters_closing: false,
            chapters_anim_epoch: 0,
            toc_newest_first: false,
            settings_open: false,
            settings_anim_epoch: 0,
            settings_tab: SettingsTab::Appearance,
            find_open: false,
            tab_seg: SegmentControl::new(&["Appearance", "Typography", "Reading & Tools"], 0),
            contrast_seg: SegmentControl::new(&["70%", "80%", "90%", "100%"], 3),
            line_height_seg: SegmentControl::new(&["1.35", "1.55", "1.65", "1.85", "2.10"], 2),
            para_gap_seg: SegmentControl::new(&["Compact", "Normal", "Relaxed", "Airy"], 1),
            col_width_seg: SegmentControl::new(&["Narrow", "Standard", "Wide", "Expand"], 1),
            align_seg: SegmentControl::new(&["Left", "Centered"], 0),
            bionic_str_seg: SegmentControl::new(&["Light", "Medium", "Strong"], 1),
            font_size: 18.0,
            line_height: 1.65,
            font_family: NovelFont::Serif,
            custom_font_path: String::new(),
            custom_font_name: String::new(),
            theme: NovelTheme::App,
            bionic: false,
            bionic_strength: 45,
            para_spacing: 16,
            column_width: 720,
            text_align: "left".into(),
            first_line_indent: false,
            show_progress_bar: true,
            show_meta: true,
            dim_chrome: false,
            auto_mark_read: true,
            page_card: true,
            text_brightness: 100,
            _subs: subs,
        };
        view.sync_from_prefs(&prefs);

        if !view.chapters.is_empty() {
            view.load_chapter(clamped_idx, cx);
        } else {
            view.status_msg = "No chapters available.".into();
        }
        view
    }

    fn plugin_id(&self) -> &str {
        self.source
            .id
            .strip_prefix(NOVEL_SOURCE_PREFIX)
            .unwrap_or(&self.source.id)
    }

    fn book_title(&self) -> &str {
        self.manga["title"].as_str().unwrap_or("Untitled Novel")
    }

    fn book_url(&self) -> &str {
        self.manga["url"].as_str().unwrap_or_default()
    }

    fn has_prev(&self) -> bool {
        self.chapter_idx + 1 < self.chapters.len()
    }

    fn has_next(&self) -> bool {
        self.chapter_idx > 0
    }

    fn go_prev(&mut self, cx: &mut Context<Self>) {
        if self.has_prev() {
            self.load_chapter(self.chapter_idx + 1, cx);
        }
    }

    fn go_next(&mut self, cx: &mut Context<Self>) {
        if self.has_next() {
            self.load_chapter(self.chapter_idx - 1, cx);
        }
    }

    fn open_settings(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !self.settings_open {
            self.settings_anim_epoch += 1;
            self.close_chapters(cx);
        }
        self.settings_open = open;
        cx.notify();
    }

    fn pick_custom_font(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Novel Font (.ttf / .otf)".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                match register_custom_font_file(&path, cx) {
                    Ok(family) => {
                        let path_str = path.to_string_lossy().to_string();
                        this.custom_font_path = path_str.clone();
                        this.custom_font_name = family.clone();
                        this.font_family = NovelFont::Custom;
                        this.store.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| {
                                p.novel_custom_font_path = path_str;
                                p.novel_custom_font_name = family.clone();
                                p.novel_font_family = "custom".into();
                            });
                        });
                        this.show_toast(format!("Loaded novel font: {family}"), cx);
                    }
                    Err(err) => {
                        this.show_toast(err, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn clear_custom_font(&mut self, cx: &mut Context<Self>) {
        self.custom_font_path.clear();
        self.custom_font_name.clear();
        if self.font_family == NovelFont::Custom {
            self.font_family = NovelFont::Serif;
        }
        let fam_key = self.font_family.key().to_string();
        self.store.update(cx, |s, cx| {
            s.mutate_prefs(cx, |p| {
                p.novel_custom_font_path.clear();
                p.novel_custom_font_name.clear();
                p.novel_font_family = fam_key;
            });
        });
        self.show_toast("Cleared custom novel font", cx);
    }

    fn filtered_toc_indices(&self, cx: &Context<Self>) -> Vec<usize> {
        let q = self.toc_search.read(cx).text.trim().to_ascii_lowercase();
        let len = self.chapters.len();
        let iter: Box<dyn Iterator<Item = usize>> = if self.toc_newest_first {
            Box::new(0..len)
        } else {
            Box::new((0..len).rev())
        };
        if q.is_empty() {
            iter.collect()
        } else {
            iter.filter(|&i| {
                self.chapters[i]["name"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .contains(&q)
            })
            .collect()
        }
    }

    fn scroll_toc_to_current(&self, cx: &Context<Self>) {
        let indices = self.filtered_toc_indices(cx);
        if let Some(pos) = indices.iter().position(|&i| i == self.chapter_idx) {
            self.toc_scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
    }

    fn close_chapters(&mut self, cx: &mut Context<Self>) {
        if !self.chapters_open || self.chapters_closing {
            return;
        }
        self.chapters_open = false;
        self.chapters_closing = true;
        self.chapters_anim_epoch = self.chapters_anim_epoch.wrapping_add(1);
        let epoch = self.chapters_anim_epoch;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(190))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.chapters_anim_epoch == epoch && this.chapters_closing {
                    this.chapters_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_chapters(&mut self, cx: &mut Context<Self>) {
        if self.chapters_open {
            self.close_chapters(cx);
        } else {
            self.chapters_open = true;
            self.chapters_closing = false;
            self.chapters_anim_epoch = self.chapters_anim_epoch.wrapping_add(1);
            self.settings_open = false;
            self.scroll_toc_to_current(cx);
            cx.notify();
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_msg = Some(msg.into());
        cx.notify();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.toast_msg = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_chapter_text(&mut self, cx: &mut Context<Self>) {
        let mut out = String::new();
        for b in &self.blocks {
            match b {
                NovelBlock::Heading { text, .. }
                | NovelBlock::Paragraph { text, .. }
                | NovelBlock::Blockquote { text, .. } => {
                    let clean = clean_paragraph_text(text);
                    if !clean.is_empty() {
                        out.push_str(&clean);
                        out.push_str("\n\n");
                    }
                }
                NovelBlock::Rule { .. } => out.push_str("---\n\n"),
                _ => {}
            }
        }
        if !out.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(out.trim().to_string()));
            self.show_toast("Chapter text copied to clipboard", cx);
        }
    }

    fn apply_preset(&mut self, preset: &str, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            s.mutate_prefs(cx, |p| match preset {
                "book" => {
                    p.novel_theme = "sepia".into();
                    p.novel_font_family = "serif".into();
                    p.novel_font_size = 19;
                    p.novel_line_height = 175;
                    p.novel_para_spacing = 16;
                    p.novel_column_width = 720;
                    p.novel_first_line_indent = false;
                    p.novel_page_card = true;
                    p.novel_bionic = false;
                    p.novel_text_brightness = 100;
                }
                "night" => {
                    p.novel_theme = "oled".into();
                    p.novel_font_family = "sans".into();
                    p.novel_font_size = 18;
                    p.novel_line_height = 165;
                    p.novel_para_spacing = 16;
                    p.novel_column_width = 720;
                    p.novel_first_line_indent = false;
                    p.novel_page_card = false;
                    p.novel_dim_chrome = true;
                    p.novel_text_brightness = 80;
                }
                "bionic" => {
                    p.novel_theme = "slate".into();
                    p.novel_font_family = "sans".into();
                    p.novel_font_size = 18;
                    p.novel_line_height = 165;
                    p.novel_para_spacing = 16;
                    p.novel_column_width = 720;
                    p.novel_bionic = true;
                    p.novel_bionic_strength = 45;
                    p.novel_page_card = true;
                    p.novel_text_brightness = 100;
                }
                _ => {
                    // Full-Width Focus
                    p.novel_theme = "app".into();
                    p.novel_font_family = "serif".into();
                    p.novel_font_size = 18;
                    p.novel_line_height = 165;
                    p.novel_para_spacing = 16;
                    p.novel_column_width = EXPAND_WIDTH;
                    p.novel_page_card = false;
                    p.novel_dim_chrome = true;
                    p.novel_first_line_indent = false;
                    p.novel_text_brightness = 90;
                }
            });
        });
        cx.notify();
    }

    fn reset_defaults(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            s.mutate_prefs(cx, |p| {
                p.novel_font_family = "serif".into();
                p.novel_custom_font_path.clear();
                p.novel_custom_font_name.clear();
                p.novel_font_size = 18;
                p.novel_line_height = 165;
                p.novel_theme = "app".into();
                p.novel_bionic = false;
                p.novel_bionic_strength = 45;
                p.novel_para_spacing = 16;
                p.novel_column_width = 720;
                p.novel_text_align = "left".into();
                p.novel_first_line_indent = false;
                p.novel_show_progress_bar = true;
                p.novel_show_meta = true;
                p.novel_dim_chrome = false;
                p.novel_auto_mark_read = true;
                p.novel_page_card = true;
                p.novel_text_brightness = 100;
            });
        });
        self.show_toast("Reader settings reset to defaults", cx);
    }

    fn load_chapter(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(ch) = self.chapters.get(idx) else {
            return;
        };
        let ch_path = ch["url"].as_str().unwrap_or_default().to_string();
        let pid = self.plugin_id().to_string();
        let epub_path = self.book_url().to_string();
        let next_ch_path = if idx > 0 {
            self.chapters
                .get(idx - 1)
                .and_then(|c| c["url"].as_str())
                .map(str::to_string)
        } else {
            None
        };

        self.chapter_idx = idx;
        self.loading = true;
        self.status_msg.clear();
        self.close_chapters(cx);
        self.blocks.clear();
        self.word_count = 0;
        self.reader_scroll.set_offset(gpui::Point::default());
        cx.notify();

        let prefetch_pid = pid.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let html = if pid == "__local_epub__" {
                        novel_addon::read_epub_chapter_html(Path::new(&epub_path), &ch_path)?
                    } else {
                        novel_addon::get_chapter_html(&pid, &ch_path)?
                    };
                    novel_addon::parse_html_blocks(&html)
                })
                .await;

            if res.is_ok() && prefetch_pid != "__local_epub__" {
                if let Some(next_path) = next_ch_path {
                    cx.background_executor()
                        .spawn(async move {
                            let _ = novel_addon::get_chapter_html(&prefetch_pid, &next_path);
                        })
                        .detach();
                }
            }

            let _ = weak.update(cx, |this, cx| {
                this.loading = false;
                match res {
                    Ok(blocks) => {
                        this.word_count = blocks
                            .iter()
                            .map(|b| match b {
                                NovelBlock::Heading { text, .. }
                                | NovelBlock::Paragraph { text, .. }
                                | NovelBlock::Blockquote { text, .. } => {
                                    text.split_whitespace().count()
                                }
                                _ => 0,
                            })
                            .sum();
                        this.blocks = blocks;
                        this.record_progress(idx, cx);
                    }
                    Err(e) => this.status_msg = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn record_progress(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(ch) = self.chapters.get(idx) else {
            return;
        };
        let ch_url = ch["url"].as_str().unwrap_or_default().to_string();
        let ch_title = ch["name"].as_str().unwrap_or("Chapter").to_string();
        let total = self.chapters.len().max(1);
        let source_id = self.source.id.clone();
        let origin = self.source.name.clone();
        let manga = self.manga.clone();
        let chapters = self.chapters.clone();
        let auto_mark = self.auto_mark_read;

        self.store.update(cx, |s, cx| {
            s.update(&source_id, &origin, &manga, cx, |entry| {
                if entry.chapters.is_empty() {
                    entry.chapters = chapters;
                }
                if auto_mark {
                    entry.marks.insert(ch_url.clone(), true);
                }
                entry.progress = Some(ReadCursor {
                    ep_url: ch_url,
                    ep_title: ch_title,
                    page: 0,
                    pages: total,
                    at: epoch_ms(),
                    scroll: 0.0,
                });
            });
        });
    }

    fn is_in_library(&self, cx: &Context<Self>) -> bool {
        self.store
            .read(cx)
            .get(&self.source.id, self.book_url())
            .is_some_and(|e| e.pinned)
    }

    fn toggle_library(&mut self, cx: &mut Context<Self>) {
        let source_id = self.source.id.clone();
        let origin = self.source.name.clone();
        let manga = self.manga.clone();
        let chapters = self.chapters.clone();
        let mut now_pinned = false;
        self.store.update(cx, |s, cx| {
            s.update(&source_id, &origin, &manga, cx, |entry| {
                entry.pinned = !entry.pinned;
                now_pinned = entry.pinned;
                if entry.pinned && entry.added_at == 0 {
                    entry.added_at = epoch_ms();
                }
                if entry.chapters.is_empty() {
                    entry.chapters = chapters;
                }
            });
        });
        self.show_toast(
            if now_pinned {
                "Added to Library"
            } else {
                "Removed from Library"
            },
            cx,
        );
    }

    fn bump_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (self.font_size + delta).clamp(12.0, 32.0);
        self.font_size = next;
        let sz = next.round() as u8;
        self.store.update(cx, |s, cx| {
            s.mutate_prefs(cx, |p| p.novel_font_size = sz);
        });
        cx.notify();
    }

    fn handle_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let typing_in_input = self.find_open || self.chapters_open;
        if typing_in_input && ev.keystroke.key.as_str() != "escape" {
            return;
        }
        match ev.keystroke.key.as_str() {
            "escape" => {
                if self.settings_open {
                    self.open_settings(false, cx);
                } else if self.find_open {
                    self.find_open = false;
                    cx.notify();
                } else if self.chapters_open {
                    self.close_chapters(cx);
                } else {
                    cx.emit(CloseNovelReader);
                }
            }
            "left" => {
                if !self.settings_open {
                    self.go_prev(cx);
                }
            }
            "right" => {
                if !self.settings_open {
                    self.go_next(cx);
                }
            }
            "s" => self.open_settings(!self.settings_open, cx),
            "c" => self.toggle_chapters(cx),
            "f" => {
                self.find_open = !self.find_open;
                cx.notify();
            }
            "=" | "+" => self.bump_font_size(1.0, cx),
            "-" => self.bump_font_size(-1.0, cx),
            _ => {}
        }
    }

    fn render_bionic_text(
        text: &str,
        color: gpui::Hsla,
        strength_pct: u8,
        centered: bool,
    ) -> AnyElement {
        let ratio = (f32::from(strength_pct) / 100.0).clamp(0.25, 0.65);
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .when(centered, |d| d.justify_center())
            .gap_x(u(4.5))
            .children(text.split_whitespace().map(|word| {
                let chars: Vec<char> = word.chars().collect();
                let split = ((chars.len() as f32) * ratio).ceil() as usize;
                let split = split.clamp(1, chars.len());
                let lead: String = chars[..split].iter().collect();
                let rest: String = chars[split..].iter().collect();
                div()
                    .flex()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(color)
                            .child(lead),
                    )
                    .when(!rest.is_empty(), |d| {
                        d.child(div().text_color(color).child(rest))
                    })
            }))
            .into_any_element()
    }

    /// Settings-grade animated on/off toggle row matching Manga Settings (`smooth_toggle_row`).
    fn switch_row(
        id: &'static str,
        title: &'static str,
        subtitle: &'static str,
        on: bool,
        top_divider: bool,
        on_toggle: impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .cursor_pointer()
            .w_full()
            .px(u(10.))
            .py(u(10.))
            .rounded(u(R_SM))
            .when(top_divider, |d| {
                d.border_t_1().border_color(rgb(CLR_RULE))
            })
            .hover(|s| s.bg(rgb(CLR_HOVER)))
            .flex()
            .items_center()
            .justify_between()
            .gap(u(14.))
            .on_click(cx.listener(on_toggle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .child(
                        div()
                            .text_size(u(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(CLR_TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(u(11.5))
                            .text_color(rgb(CLR_MUTED))
                            .child(subtitle),
                    ),
            )
            // Exact Settings animated toggle switch (42x24 track + animated growing/sliding knob)
            .child(
                div()
                    .flex_none()
                    .relative()
                    .w(u(42.0))
                    .h(u(24.0))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if on { CLR_ACCENT } else { CLR_LINE }))
                    .bg(rgb(if on { CLR_ACCENT } else { CLR_SURFACE }))
                    .child(
                        div()
                            .absolute()
                            .rounded_full()
                            .bg(rgb(if on { ON_ACCENT } else { CLR_MUTED }))
                            .with_animation(
                                SharedString::from(format!("nr-knob-{id}-{on}")),
                                crate::toggle_anim(),
                                move |el, t| {
                                    let p = if on { t } else { 1.0 - t };
                                    el.top(u(4.0 - 1.0 * p))
                                        .left(u(4.0 + 17.0 * p))
                                        .size(u(14.0 + 2.0 * p))
                                },
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_chapters_sidebar(
        &self,
        pal: &ThemePalette,
        read_marks: BTreeMap<String, bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filtered = Arc::new(self.filtered_toc_indices(cx));
        let count = filtered.len();
        let total = self.chapters.len();
        let active_idx = self.chapter_idx;
        let read_marks = Arc::new(read_marks);
        let text_c = pal.text;
        let muted_c = pal.muted;
        let rule_c = pal.rule;

        let list_el = uniform_list(
            "novel-toc-uniform",
            count,
            cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let ch_ix = filtered[row];
                        let ch = &view.chapters[ch_ix];
                        let name = ch["name"].as_str().unwrap_or("Chapter").to_string();
                        let url = ch["url"].as_str().unwrap_or_default();
                        let active = ch_ix == active_idx;
                        let read = read_marks.get(url).copied().unwrap_or(false);
                        let ch_num = total.saturating_sub(ch_ix);

                        div()
                            .id(("novel-toc-row", ch_ix))
                            .w_full()
                            .h(u(40.))
                            .px(u(14.))
                            .rounded(u(R_SM))
                            .cursor_pointer()
                            .text_size(u(13.))
                            .when(active, |d| {
                                d.bg(hsla(CLR_ACCENT, 0.14))
                                    .text_color(text_c)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active, |d| {
                                d.text_color(if read { muted_c } else { text_c })
                                    .hover(|s| s.bg(hsla(CLR_ACCENT, 0.10)).text_color(text_c))
                            })
                            .flex()
                            .items_center()
                            .gap(u(10.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.load_chapter(ch_ix, cx);
                            }))
                            .child(
                                div()
                                    .w(u(32.))
                                    .flex_none()
                                    .font_family(fonts::mono())
                                    .text_size(u(10.5))
                                    .text_color(if active {
                                        rgb(CLR_ACCENT_FG)
                                    } else if read {
                                        rule_c
                                    } else {
                                        muted_c
                                    })
                                    .child(format!("{ch_num:02}")),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .when(active, |d| {
                                d.child(
                                    div()
                                        .size(u(6.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(rgb(CLR_ACCENT)),
                                )
                            })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.toc_scroll)
        .size_full();

        let index_label = if count == total {
            format!("INDEX · {total} CHAPTERS")
        } else {
            format!("INDEX · {count}/{total} CHAPTERS")
        };

        let drawer = div()
            .id("novel-chapters-drawer")
            .occlude()
            .absolute()
            .top(u(54.))
            .bottom_0()
            .right_0()
            .w(u(360.))
            .max_w_full()
            .bg(pal.bar_bg)
            .border_l_1()
            .border_color(pal.rule)
            .shadow(crate::shadow_floating())
            .flex()
            .flex_col()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .px(u(20.))
                    .py(u(16.))
                    .border_b_1()
                    .border_color(pal.rule)
                    .flex()
                    .flex_col()
                    .gap(u(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(u(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(u(2.))
                                    .child(
                                        div()
                                            .font_family(fonts::mono())
                                            .text_size(u(10.))
                                            .text_color(pal.muted)
                                            .child(index_label),
                                    )
                                    .child(
                                        div()
                                            .font_family(fonts::display())
                                            .text_size(u(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(pal.text)
                                            .child("Chapters"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(4.))
                                    .child(
                                        div()
                                            .id("novel-toc-sort")
                                            .cursor_pointer()
                                            .h(u(28.))
                                            .px(u(9.))
                                            .rounded(u(R_SM))
                                            .border_1()
                                            .border_color(pal.rule)
                                            .flex()
                                            .items_center()
                                            .font_family(fonts::mono())
                                            .text_size(u(10.))
                                            .text_color(pal.muted)
                                            .hover(|s| {
                                                s.text_color(pal.text)
                                                    .bg(hsla(CLR_ACCENT, 0.12))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toc_newest_first = !this.toc_newest_first;
                                                this.scroll_toc_to_current(cx);
                                                cx.notify();
                                            }))
                                            .child(if self.toc_newest_first {
                                                "Newest"
                                            } else {
                                                "Oldest"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("novel-toc-locate")
                                            .cursor_pointer()
                                            .h(u(28.))
                                            .px(u(9.))
                                            .rounded(u(R_SM))
                                            .border_1()
                                            .border_color(pal.rule)
                                            .flex()
                                            .items_center()
                                            .font_family(fonts::mono())
                                            .text_size(u(10.))
                                            .text_color(pal.muted)
                                            .hover(|s| {
                                                s.text_color(pal.text)
                                                    .bg(hsla(CLR_ACCENT, 0.12))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.scroll_toc_to_current(cx);
                                            }))
                                            .child("Current"),
                                    )
                                    .child(
                                        div()
                                            .id("novel-toc-close")
                                            .cursor_pointer()
                                            .h(u(28.))
                                            .px(u(10.))
                                            .rounded(u(R_SM))
                                            .border_1()
                                            .border_color(pal.rule)
                                            .flex()
                                            .items_center()
                                            .text_size(u(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(pal.muted)
                                            .hover(|s| {
                                                s.text_color(pal.text)
                                                    .bg(hsla(CLR_ACCENT, 0.12))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.close_chapters(cx);
                                            }))
                                            .child("Close"),
                                    ),
                            ),
                    )
                    .child(self.toc_search.clone()),
            )
            .child(div().flex_1().min_h_0().p(u(10.)).child(list_el));

        let anim_epoch = self.chapters_anim_epoch;
        if self.chapters_closing {
            drawer
                .with_animation(
                    ("novel-ch-out", anim_epoch),
                    crate::fast_anim(),
                    |d, t| d.right(u(-36.0 * t)).opacity((1.0 - t).max(0.0)),
                )
                .into_any_element()
        } else {
            drawer
                .with_animation(
                    ("novel-ch-in", anim_epoch),
                    crate::sheet_anim(),
                    |d, t| d.right(u(-36.0 * (1.0 - t))).opacity(t),
                )
                .into_any_element()
        }
    }

    fn render_settings_modal(
        &self,
        pal: &ThemePalette,
        ink_hsla: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fsize = self.font_size.round() as u8;
        let size_frac = ((self.font_size - 12.0) / 20.0).clamp(0.0, 1.0);
        let anim_epoch = self.settings_anim_epoch;
        let active_ffam = self.font_family.family(&self.custom_font_name);
        let has_custom_font = !self.custom_font_name.is_empty();

        let section_label = |label: &'static str| {
            div()
                .font_family(fonts::mono())
                .text_size(u(10.))
                .text_color(rgb(CLR_MUTED))
                .child(label)
        };

        let setting_row = |title: &'static str,
                           subtitle: &'static str,
                           control: AnyElement,
                           top_divider: bool| {
            div()
                .w_full()
                .py(u(11.))
                .when(top_divider, |d| {
                    d.border_t_1().border_color(rgb(CLR_RULE))
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(u(14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(u(2.))
                        .child(
                            div()
                                .text_size(u(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(CLR_TEXT))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(u(11.5))
                                .text_color(rgb(CLR_MUTED))
                                .child(subtitle),
                        ),
                )
                .child(control)
        };

        let shortcut_row = |k: &'static str, desc: &'static str| {
            div()
                .px(u(10.))
                .py(u(7.))
                .rounded(u(R_SM))
                .bg(rgb(CLR_BG))
                .border_1()
                .border_color(rgb(CLR_RULE))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(8.))
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(CLR_TEXT))
                        .child(k),
                )
                .child(div().text_size(u(11.)).text_color(rgb(CLR_MUTED)).child(desc))
        };

        // Fluid full-width SegmentControl for Modal Tabs (matches Manga Settings)
        let tabs_ctrl = self.tab_seg.render_fill(
            "nset-tabs-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                this.tab_seg.pick(*idx);
                this.settings_tab = match *idx {
                    1 => SettingsTab::Typography,
                    2 => SettingsTab::Reading,
                    _ => SettingsTab::Appearance,
                };
                cx.notify();
            }),
        );

        // Fluid SegmentControl for SS2 (Ink Contrast)
        let contrast_ctrl = self.contrast_seg.render_compact(
            "nset-contrast-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = CONTRAST_VALS[*idx.min(&3)];
                this.contrast_seg.pick(*idx);
                this.text_brightness = val;
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_text_brightness = val);
                });
                cx.notify();
            }),
        );

        let lh_ctrl = self.line_height_seg.render_compact(
            "nset-lh-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = LINE_HEIGHT_VALS[*idx.min(&4)];
                this.line_height_seg.pick(*idx);
                this.line_height = f32::from(val) / 100.0;
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_line_height = val);
                });
                cx.notify();
            }),
        );

        let pgap_ctrl = self.para_gap_seg.render_compact(
            "nset-pgap-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = PARA_GAP_VALS[*idx.min(&3)];
                this.para_gap_seg.pick(*idx);
                this.para_spacing = val;
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_para_spacing = val);
                });
                cx.notify();
            }),
        );

        let colw_ctrl = self.col_width_seg.render_compact(
            "nset-colw-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = COL_WIDTH_VALS[*idx.min(&3)];
                this.col_width_seg.pick(*idx);
                this.column_width = val;
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_column_width = val);
                });
                cx.notify();
            }),
        );

        let align_ctrl = self.align_seg.render_compact(
            "nset-align-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = if *idx == 1 { "center" } else { "left" };
                this.align_seg.pick(*idx);
                this.text_align = val.into();
                let s_val = val.to_string();
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_text_align = s_val);
                });
                cx.notify();
            }),
        );

        let bionic_str_ctrl = self.bionic_str_seg.render_compact(
            "nset-biostr-fluid",
            cx.listener(|this, idx: &usize, _, cx| {
                let val = BIONIC_STR_VALS[*idx.min(&2)];
                this.bionic_str_seg.pick(*idx);
                this.bionic_strength = val;
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.novel_bionic_strength = val);
                });
                cx.notify();
            }),
        );

        let modal_card = div()
            .id("novel-settings-modal")
            .occlude()
            .w(u(580.))
            .max_w_full()
            .max_h(gpui::relative(0.86))
            .p(u(22.))
            .bg(rgb(CLR_SURFACE))
            .border_1()
            .border_color(rgb(CLR_LINE))
            .rounded(u(R_LG))
            .shadow(crate::shadow_floating())
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(u(14.))
            .on_click(|_, _, cx| cx.stop_propagation())
            // ── Modal Header (Manga Settings design) ──────────────────────────
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .pb(u(12.))
                    .border_b_1()
                    .border_color(rgb(CLR_RULE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(2.))
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(10.))
                                    .text_color(rgb(CLR_MUTED))
                                    .child("NOVEL READER"),
                            )
                            .child(
                                div()
                                    .text_size(u(16.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(CLR_TEXT))
                                    .child("Reading Settings"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(6.))
                            .child(
                                div()
                                    .id("novel-settings-reset-hdr")
                                    .cursor_pointer()
                                    .h(u(30.))
                                    .px(u(12.))
                                    .rounded_full()
                                    .hover(|s| s.bg(rgb(CLR_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(u(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(CLR_MUTED))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.reset_defaults(cx);
                                    }))
                                    .child("Reset"),
                            )
                            .child(
                                div()
                                    .id("novel-settings-close")
                                    .cursor_pointer()
                                    .h(u(30.))
                                    .px(u(14.))
                                    .rounded_full()
                                    .bg(rgb(CLR_ACCENT))
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(u(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(CLR_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_settings(false, cx);
                                    }))
                                    .child("Done"),
                            ),
                    ),
            )
            // ── Full-width Segmented Tabs ─────────────────────────────────────
            .child(div().w_full().flex_none().child(tabs_ctrl))
            // ── Tab Body ──────────────────────────────────────────────────────
            .child(
                div()
                    .id("novel-settings-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr(u(4.))
                    .flex()
                    .flex_col()
                    .gap(u(12.))
                    // Live Preview Strip (recessed dark frame showing actual novel theme)
                    .when(self.settings_tab != SettingsTab::Reading, |d| {
                        let preview_sample = if self.first_line_indent && self.text_align != "center"
                        {
                            "\u{2003}The lantern flickered along the stone corridor as distant bells echoed across the valley."
                        } else {
                            "The lantern flickered along the stone corridor as distant bells echoed across the valley."
                        };
                        d.child(
                            div()
                                .w_full()
                                .p(u(12.))
                                .rounded(u(R_MD))
                                .bg(pal.canvas_bg)
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .child(
                                    div()
                                        .w_full()
                                        .when(self.page_card, |d| {
                                            d.bg(pal.sheet_bg)
                                                .border_1()
                                                .border_color(pal.rule)
                                                .rounded(u(R_SM))
                                                .px(u(14.))
                                                .py(u(10.))
                                        })
                                        .font_family(active_ffam.clone())
                                        .text_size(u((self.font_size * 0.85).clamp(12., 22.)))
                                        .line_height(px(
                                            (self.font_size * 0.85).clamp(12., 22.)
                                                * self.line_height,
                                        ))
                                        .when(self.text_align == "center", |d| d.text_center())
                                        .child(if self.bionic {
                                            Self::render_bionic_text(
                                                preview_sample,
                                                ink_hsla,
                                                self.bionic_strength,
                                                self.text_align == "center",
                                            )
                                        } else {
                                            div()
                                                .w_full()
                                                .text_color(ink_hsla)
                                                .child(preview_sample)
                                                .into_any_element()
                                        }),
                                ),
                        )
                    })
                    // ── TAB 1: APPEARANCE ─────────────────────────────────────
                    .when(self.settings_tab == SettingsTab::Appearance, |d| {
                        d.child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(14.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .py(u(11.))
                                        .flex()
                                        .flex_col()
                                        .gap(u(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(u(2.))
                                                .child(
                                                    div()
                                                        .text_size(u(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(CLR_TEXT))
                                                        .child("Quick presets"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(11.5))
                                                        .text_color(rgb(CLR_MUTED))
                                                        .child("Apply a curated theme and typography bundle"),
                                                ),
                                        )
                                        .child(
                                            div().flex().gap(u(6.)).children(
                                                [
                                                    ("book", "Classic Book"),
                                                    ("night", "Night OLED"),
                                                    ("bionic", "Speed Bionic"),
                                                    ("minimal", "Full Expand"),
                                                ]
                                                .into_iter()
                                                .map(|(id, lbl)| {
                                                    div()
                                                        .id(SharedString::from(format!("nset-preset-{id}")))
                                                        .flex_1()
                                                        .cursor_pointer()
                                                        .py(u(7.))
                                                        .px(u(6.))
                                                        .rounded(u(R_SM))
                                                        .bg(rgb(CLR_SURFACE))
                                                        .border_1()
                                                        .border_color(rgb(CLR_RULE))
                                                        .hover(|s| {
                                                            s.bg(rgb(CLR_HOVER))
                                                                .border_color(rgb(CLR_LINE))
                                                        })
                                                        .text_center()
                                                        .text_size(u(11.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(CLR_TEXT))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.apply_preset(id, cx);
                                                        }))
                                                        .child(lbl)
                                                }),
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .py(u(11.))
                                        .border_t_1()
                                        .border_color(rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .gap(u(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(u(2.))
                                                .child(
                                                    div()
                                                        .text_size(u(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(CLR_TEXT))
                                                        .child("Color theme"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(11.5))
                                                        .text_color(rgb(CLR_MUTED))
                                                        .child("Paper, sepia, slate, or true OLED canvas"),
                                                ),
                                        )
                                        .child(
                                            div().flex().flex_wrap().gap(u(8.)).children(
                                                ALL_THEMES.into_iter().map(|t| {
                                                    let tp = t.palette();
                                                    let active = self.theme == t;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "nset-theme-{}",
                                                            t.key()
                                                        )))
                                                        .w(u(118.))
                                                        .cursor_pointer()
                                                        .p(u(7.))
                                                        .rounded(u(R_SM))
                                                        .bg(if active {
                                                            rgb(CLR_HOVER)
                                                        } else {
                                                            rgb(CLR_SURFACE)
                                                        })
                                                        .border_1()
                                                        .border_color(if active {
                                                            rgb(CLR_ACCENT)
                                                        } else {
                                                            rgb(CLR_RULE)
                                                        })
                                                        .hover(|s| s.border_color(rgb(CLR_LINE)))
                                                        .flex()
                                                        .items_center()
                                                        .gap(u(8.))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.theme = t;
                                                            let key = t.key().to_string();
                                                            this.store.update(cx, |s, cx| {
                                                                s.mutate_prefs(cx, |p| {
                                                                    p.novel_theme = key
                                                                });
                                                            });
                                                            cx.notify();
                                                        }))
                                                        .child(
                                                            div()
                                                                .size(u(22.))
                                                                .flex_none()
                                                                .rounded(u(R_XS))
                                                                .bg(gpui::rgb(tp.swatch_hex))
                                                                .border_1()
                                                                .border_color(rgb(CLR_RULE))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(
                                                                    div()
                                                                        .font_family(fonts::display())
                                                                        .text_size(u(10.5))
                                                                        .font_weight(FontWeight::BOLD)
                                                                        .text_color(gpui::rgb(
                                                                            tp.swatch_ink,
                                                                        ))
                                                                        .child("Aa"),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(u(11.5))
                                                                .font_weight(if active {
                                                                    FontWeight::SEMIBOLD
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_color(if active {
                                                                    rgb(CLR_ACCENT_FG)
                                                                } else {
                                                                    rgb(CLR_TEXT)
                                                                })
                                                                .child(t.label()),
                                                        )
                                                }),
                                            ),
                                        ),
                                )
                                .child(setting_row(
                                    "Ink contrast",
                                    "Lower for glare-free night reading",
                                    contrast_ctrl.into_any_element(),
                                    true,
                                )),
                        )
                        .child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(4.))
                                .py(u(4.))
                                .flex()
                                .flex_col()
                                .child(Self::switch_row(
                                    "nset-page-card",
                                    "Elevated book sheet",
                                    "Frame prose on a crisp page surface with subtle depth",
                                    self.page_card,
                                    false,
                                    |this, _, _, cx| {
                                        this.page_card = !this.page_card;
                                        let v = this.page_card;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_page_card = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::switch_row(
                                    "nset-dim-chrome",
                                    "Dim header while reading",
                                    "Fade the top bar until hovered for zero distractions",
                                    self.dim_chrome,
                                    true,
                                    |this, _, _, cx| {
                                        this.dim_chrome = !this.dim_chrome;
                                        let v = this.dim_chrome;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_dim_chrome = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                    })
                    // ── TAB 2: TYPOGRAPHY & LAYOUT ────────────────────────────
                    .when(self.settings_tab == SettingsTab::Typography, |d| {
                        let mut font_choices =
                            vec![NovelFont::Serif, NovelFont::Sans, NovelFont::Mono];
                        if has_custom_font {
                            font_choices.push(NovelFont::Custom);
                        }
                        d.child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(14.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .py(u(11.))
                                        .flex()
                                        .flex_col()
                                        .gap(u(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(u(2.))
                                                .child(
                                                    div()
                                                        .text_size(u(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(CLR_TEXT))
                                                        .child("Typeface"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(11.5))
                                                        .text_color(rgb(CLR_MUTED))
                                                        .child("Applies to novel prose only"),
                                                ),
                                        )
                                        .child(
                                            div().flex().gap(u(8.)).children(font_choices.into_iter().map(
                                                |ff| {
                                                    let active = self.font_family == ff;
                                                    let sub = if ff == NovelFont::Custom {
                                                        self.custom_font_name.clone()
                                                    } else {
                                                        ff.subtitle().to_string()
                                                    };
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "nset-ff-{}",
                                                            ff.key()
                                                        )))
                                                        .flex_1()
                                                        .min_w_0()
                                                        .cursor_pointer()
                                                        .py(u(8.))
                                                        .px(u(8.))
                                                        .rounded(u(R_SM))
                                                        .bg(if active {
                                                            rgb(CLR_HOVER)
                                                        } else {
                                                            rgb(CLR_SURFACE)
                                                        })
                                                        .border_1()
                                                        .border_color(if active {
                                                            rgb(CLR_ACCENT)
                                                        } else {
                                                            rgb(CLR_RULE)
                                                        })
                                                        .hover(|s| s.border_color(rgb(CLR_LINE)))
                                                        .flex()
                                                        .flex_col()
                                                        .items_center()
                                                        .gap(u(2.))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.font_family = ff;
                                                            let key = ff.key().to_string();
                                                            this.store.update(cx, |s, cx| {
                                                                s.mutate_prefs(cx, |p| {
                                                                    p.novel_font_family = key;
                                                                });
                                                            });
                                                            cx.notify();
                                                        }))
                                                        .child(
                                                            div()
                                                                .font_family(
                                                                    ff.family(&self.custom_font_name),
                                                                )
                                                                .text_size(u(17.))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(rgb(CLR_TEXT))
                                                                .child("Aa"),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(u(11.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(if active {
                                                                    rgb(CLR_ACCENT_FG)
                                                                } else {
                                                                    rgb(CLR_TEXT)
                                                                })
                                                                .child(ff.label()),
                                                        )
                                                        .child(
                                                            div()
                                                                .max_w_full()
                                                                .truncate()
                                                                .text_size(u(10.))
                                                                .text_color(rgb(CLR_MUTED))
                                                                .child(sub),
                                                        )
                                                },
                                            )),
                                        ),
                                )
                                // Custom Novel Font Loader Row
                                .child(
                                    div()
                                        .py(u(11.))
                                        .border_t_1()
                                        .border_color(rgb(CLR_RULE))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(u(10.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(u(2.))
                                                .child(
                                                    div()
                                                        .text_size(u(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(CLR_TEXT))
                                                        .truncate()
                                                        .child(if has_custom_font {
                                                            format!(
                                                                "Custom font: {}",
                                                                self.custom_font_name
                                                            )
                                                        } else {
                                                            "Custom novel font (.ttf / .otf)".into()
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(11.5))
                                                        .text_color(rgb(CLR_MUTED))
                                                        .truncate()
                                                        .child(if has_custom_font {
                                                            self.custom_font_path.clone()
                                                        } else {
                                                            "Load a local font file without changing app UI".into()
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(u(6.))
                                                .when(has_custom_font, |d| {
                                                    d.child(
                                                        div()
                                                            .id("nset-font-clear")
                                                            .cursor_pointer()
                                                            .h(u(26.))
                                                            .px(u(10.))
                                                            .rounded_full()
                                                            .bg(rgb(CLR_SURFACE))
                                                            .border_1()
                                                            .border_color(rgb(CLR_RULE))
                                                            .flex()
                                                            .items_center()
                                                            .text_size(u(11.5))
                                                            .text_color(rgb(CLR_MUTED))
                                                            .hover(|s| {
                                                                s.text_color(rgb(CLR_TEXT))
                                                                    .bg(rgb(CLR_HOVER))
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.clear_custom_font(cx);
                                                                },
                                                            ))
                                                            .child("Clear"),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id("nset-font-load")
                                                        .cursor_pointer()
                                                        .h(u(26.))
                                                        .px(u(12.))
                                                        .rounded_full()
                                                        .bg(rgb(CLR_ACCENT))
                                                        .hover(|s| s.opacity(0.92))
                                                        .flex()
                                                        .items_center()
                                                        .text_size(u(11.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(ON_ACCENT))
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.pick_custom_font(cx);
                                                            },
                                                        ))
                                                        .child(if has_custom_font {
                                                            "Change…"
                                                        } else {
                                                            "Load Font…"
                                                        }),
                                                ),
                                        ),
                                )
                                // Font Size Stepper (matches Manga Settings Zoom stepper)
                                .child(setting_row(
                                    "Font size",
                                    "Adjust novel text size with + / − or shortcuts",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(6.))
                                        .child(
                                            div()
                                                .id("nset-fs-dec")
                                                .size(u(26.))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(rgb(CLR_LINE))
                                                .bg(rgb(CLR_SURFACE))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .text_size(u(13.))
                                                .text_color(rgb(CLR_TEXT))
                                                .hover(|s| s.bg(rgb(CLR_HOVER)))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.bump_font_size(-1.0, cx);
                                                }))
                                                .child("−"),
                                        )
                                        .child(
                                            div()
                                                .min_w(u(48.))
                                                .h(u(26.))
                                                .px(u(8.))
                                                .rounded_full()
                                                .bg(rgb(CLR_SURFACE))
                                                .border_1()
                                                .border_color(rgb(CLR_RULE))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .font_family(fonts::mono())
                                                .text_size(u(11.5))
                                                .text_color(rgb(CLR_TEXT))
                                                .child(format!("{fsize}px")),
                                        )
                                        .child(
                                            div()
                                                .id("nset-fs-inc")
                                                .size(u(26.))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(rgb(CLR_LINE))
                                                .bg(rgb(CLR_SURFACE))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .text_size(u(13.))
                                                .text_color(rgb(CLR_TEXT))
                                                .hover(|s| s.bg(rgb(CLR_HOVER)))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.bump_font_size(1.0, cx);
                                                }))
                                                .child("+"),
                                        )
                                        .into_any_element(),
                                    true,
                                )),
                        )
                        // Fluid Segmented Controls for Spacing & Layout
                        .child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(14.))
                                .flex()
                                .flex_col()
                                .child(setting_row(
                                    "Line height",
                                    "Vertical rhythm between lines of prose",
                                    lh_ctrl.into_any_element(),
                                    false,
                                ))
                                .child(setting_row(
                                    "Paragraph gap",
                                    "Breathing room separating paragraphs",
                                    pgap_ctrl.into_any_element(),
                                    true,
                                ))
                                .child(setting_row(
                                    "Reading width",
                                    "Maximum column measure for comfortable scanning",
                                    colw_ctrl.into_any_element(),
                                    true,
                                ))
                                .child(setting_row(
                                    "Text alignment",
                                    "Left-aligned or centered prose layout",
                                    align_ctrl.into_any_element(),
                                    true,
                                )),
                        )
                        .child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(4.))
                                .py(u(4.))
                                .flex()
                                .flex_col()
                                .child(Self::switch_row(
                                    "nset-indent",
                                    "First-line paragraph indent",
                                    "Add subtle print-book indentation to paragraph openings",
                                    self.first_line_indent,
                                    false,
                                    |this, _, _, cx| {
                                        this.first_line_indent = !this.first_line_indent;
                                        let v = this.first_line_indent;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_first_line_indent = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                    })
                    // ── TAB 3: READING AIDS & TOOLS ───────────────────────────
                    .when(self.settings_tab == SettingsTab::Reading, |d| {
                        d.child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(4.))
                                .py(u(4.))
                                .flex()
                                .flex_col()
                                .child(Self::switch_row(
                                    "nset-bionic",
                                    "Bionic reading",
                                    "Bold word prefixes to guide eye fixation & reading flow",
                                    self.bionic,
                                    false,
                                    |this, _, _, cx| {
                                        this.bionic = !this.bionic;
                                        let v = this.bionic;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_bionic = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .when(self.bionic, |d| {
                                    d.child(
                                        div()
                                            .px(u(10.))
                                            .py(u(9.))
                                            .border_t_1()
                                            .border_color(rgb(CLR_RULE))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(u(12.))
                                                    .text_color(rgb(CLR_MUTED))
                                                    .child("Fixation strength"),
                                            )
                                            .child(bionic_str_ctrl),
                                    )
                                })
                                .child(Self::switch_row(
                                    "nset-prog-bar",
                                    "Chapter progress bar",
                                    "Show subtle progress line below the reader header",
                                    self.show_progress_bar,
                                    true,
                                    |this, _, _, cx| {
                                        this.show_progress_bar = !this.show_progress_bar;
                                        let v = this.show_progress_bar;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_show_progress_bar = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::switch_row(
                                    "nset-show-meta",
                                    "Word count & reading time",
                                    "Display chapter word count and estimated read duration",
                                    self.show_meta,
                                    true,
                                    |this, _, _, cx| {
                                        this.show_meta = !this.show_meta;
                                        let v = this.show_meta;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_show_meta = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::switch_row(
                                    "nset-auto-mark",
                                    "Auto-mark chapters as read",
                                    "Automatically sync opened chapters to your library progress",
                                    self.auto_mark_read,
                                    true,
                                    |this, _, _, cx| {
                                        this.auto_mark_read = !this.auto_mark_read;
                                        let v = this.auto_mark_read;
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.novel_auto_mark_read = v);
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .rounded(u(R_MD))
                                .bg(rgb(CLR_BG))
                                .border_1()
                                .border_color(rgb(CLR_RULE))
                                .px(u(14.))
                                .child(setting_row(
                                    "Chapter utilities",
                                    "Copy the current chapter text or restore defaults",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(6.))
                                        .child(
                                            div()
                                                .id("nset-copy-ch")
                                                .cursor_pointer()
                                                .h(u(28.))
                                                .px(u(11.))
                                                .rounded_full()
                                                .bg(rgb(CLR_SURFACE))
                                                .border_1()
                                                .border_color(rgb(CLR_LINE))
                                                .hover(|s| s.bg(rgb(CLR_HOVER)))
                                                .flex()
                                                .items_center()
                                                .text_size(u(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(CLR_TEXT))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.copy_chapter_text(cx);
                                                }))
                                                .child("Copy Text"),
                                        )
                                        .child(
                                            div()
                                                .id("nset-reset")
                                                .cursor_pointer()
                                                .h(u(28.))
                                                .px(u(11.))
                                                .rounded_full()
                                                .bg(rgb(CLR_SURFACE))
                                                .border_1()
                                                .border_color(rgb(CLR_RULE))
                                                .hover(|s| {
                                                    s.bg(hsla(crate::DANGER, 0.14))
                                                        .text_color(rgb(CLR_TEXT))
                                                })
                                                .flex()
                                                .items_center()
                                                .text_size(u(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(CLR_MUTED))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.reset_defaults(cx);
                                                }))
                                                .child("Reset All"),
                                        )
                                        .into_any_element(),
                                    false,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(8.))
                                .child(section_label("SHORTCUTS & CONTROLS"))
                                .child(
                                    div()
                                        .grid()
                                        .grid_cols(2)
                                        .gap(u(6.))
                                        .child(shortcut_row("← / →", "Prev / Next chapter"))
                                        .child(shortcut_row("C", "Chapters drawer"))
                                        .child(shortcut_row("S", "Reading settings"))
                                        .child(shortcut_row("F", "Find in chapter"))
                                        .child(shortcut_row("+ / −", "Font size"))
                                        .child(shortcut_row("Esc", "Close overlay")),
                                ),
                        )
                    }),
            )
            .with_animation(
                SharedString::from(format!("nset-modal-in-{anim_epoch}")),
                crate::modal_anim(),
                |d, t| d.mt(u(18.0 * (1.0 - t))).opacity(t),
            );

        div()
            .id("novel-settings-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(crate::rgba((CLR_BG << 8) | 0xB4))
            .flex()
            .items_center()
            .justify_center()
            .p(u(24.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_settings(false, cx);
            }))
            .child(modal_card)
            .with_animation(
                SharedString::from(format!("nset-backdrop-in-{anim_epoch}")),
                crate::modal_anim(),
                |d, t| d.opacity(t),
            )
            .into_any_element()
    }
}

impl Render for NovelReaderView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.theme.palette();
        let text_alpha = (f32::from(self.text_brightness) / 100.0).clamp(0.65, 1.0);
        let ink_hsla: gpui::Hsla = {
            let mut h: gpui::Hsla = pal.text.into();
            h.a = text_alpha;
            h
        };

        let total_ch = self.chapters.len();
        let chrono_pos = total_ch.saturating_sub(self.chapter_idx);
        let progress_frac = if total_ch > 0 {
            (chrono_pos as f32 / total_ch as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = (progress_frac * 100.0).round() as u32;

        let ch_title = self
            .chapters
            .get(self.chapter_idx)
            .and_then(|c| c["name"].as_str())
            .unwrap_or("Chapter")
            .to_string();
        let book_title = self.book_title().to_string();
        let est_mins = (self.word_count / 230).max(1);

        let query = if self.find_open {
            self.chapter_search
                .read(cx)
                .text
                .trim()
                .to_ascii_lowercase()
        } else {
            String::new()
        };
        let match_count = if query.is_empty() {
            0
        } else {
            self.blocks
                .iter()
                .filter(|b| match b {
                    NovelBlock::Heading { text, .. }
                    | NovelBlock::Paragraph { text, .. }
                    | NovelBlock::Blockquote { text, .. } => {
                        text.to_ascii_lowercase().contains(&query)
                    }
                    _ => false,
                })
                .count()
        };

        let in_lib = self.is_in_library(cx);
        let expand_full = self.column_width == EXPAND_WIDTH;
        let fsize = self.font_size;
        let line_h = px(fsize * self.line_height.clamp(1.2, 2.4));
        let para_gap = u(f32::from(self.para_spacing));
        let ffam = self.font_family.family(&self.custom_font_name);
        let bionic = self.bionic;
        let bionic_strength = self.bionic_strength;
        let centered = self.text_align == "center";
        let indent = self.first_line_indent && !centered;
        let has_prev = self.has_prev();
        let has_next = self.has_next();

        let prev_title = if has_prev {
            self.chapters
                .get(self.chapter_idx + 1)
                .and_then(|c| c["name"].as_str())
                .unwrap_or("Previous Chapter")
                .to_string()
        } else {
            String::new()
        };
        let next_title = if has_next {
            self.chapters
                .get(self.chapter_idx - 1)
                .and_then(|c| c["name"].as_str())
                .unwrap_or("Next Chapter")
                .to_string()
        } else {
            String::new()
        };

        let read_marks = self
            .store
            .read(cx)
            .get(&self.source.id, self.book_url())
            .map(|e| e.marks.clone())
            .unwrap_or_default();

        let icon_btn = |id: &'static str, icon_path: &'static str, active: bool| {
            div()
                .id(id)
                .cursor_pointer()
                .size(u(32.))
                .rounded(u(R_SM))
                .flex()
                .items_center()
                .justify_center()
                .when(active, |d| d.bg(hsla(CLR_ACCENT, 0.18)))
                .hover(|s| s.bg(hsla(CLR_ACCENT, 0.14)))
                .child(svg().path(icon_path).size(u(15.)).text_color(if active {
                    rgb(CLR_ACCENT)
                } else {
                    pal.muted
                }))
        };

        div()
            .relative()
            .size_full()
            .bg(pal.canvas_bg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key))
            .flex()
            .flex_col()
            // ── Minimal Editorial Top Bar ─────────────────────────────────────
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .bg(pal.bar_bg)
                    .border_b_1()
                    .border_color(pal.rule)
                    .when(
                        self.dim_chrome && !self.find_open && !self.settings_open,
                        |d| d.opacity(0.32).hover(|s| s.opacity(1.0)),
                    )
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .h(u(50.))
                            .px(u(16.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(u(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(u(6.))
                                    .child(
                                        div()
                                            .id("novel-exit-reader")
                                            .cursor_pointer()
                                            .px(u(10.))
                                            .py(u(6.))
                                            .rounded(u(R_SM))
                                            .hover(|s| s.bg(hsla(CLR_ACCENT, 0.14)))
                                            .flex()
                                            .items_center()
                                            .gap(u(6.))
                                            .text_size(u(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(pal.text)
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(CloseNovelReader);
                                            }))
                                            .child("←")
                                            .child("Back"),
                                    )
                                    .child(div().w(px(1.)).h(u(16.)).bg(pal.rule))
                                    .child(
                                        div()
                                            .id("novel-toggle-toc")
                                            .cursor_pointer()
                                            .px(u(9.))
                                            .py(u(6.))
                                            .rounded(u(R_SM))
                                            .when(self.chapters_open, |d| {
                                                d.bg(hsla(CLR_ACCENT, 0.18))
                                            })
                                            .hover(|s| s.bg(hsla(CLR_ACCENT, 0.14)))
                                            .flex()
                                            .items_center()
                                            .gap(u(6.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_chapters(cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path("icons/sidebar.svg")
                                                    .size(u(14.))
                                                    .text_color(if self.chapters_open {
                                                        rgb(CLR_ACCENT)
                                                    } else {
                                                        pal.muted
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .font_family(fonts::mono())
                                                    .text_size(u(11.))
                                                    .text_color(if self.chapters_open {
                                                        rgb(CLR_ACCENT_FG)
                                                    } else {
                                                        pal.muted
                                                    })
                                                    .child(format!(
                                                        "{}/{}",
                                                        chrono_pos,
                                                        total_ch.max(1)
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(
                                        div()
                                            .max_w_full()
                                            .text_size(u(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(pal.text)
                                            .truncate()
                                            .child(ch_title.clone()),
                                    )
                                    .child(
                                        div()
                                            .max_w_full()
                                            .text_size(u(11.))
                                            .text_color(pal.muted)
                                            .truncate()
                                            .child(book_title.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(u(4.))
                                    .child(
                                        icon_btn(
                                            "novel-toggle-find",
                                            "icons/search.svg",
                                            self.find_open,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.find_open = !this.find_open;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        icon_btn("novel-reader-lib", "icons/bookmark.svg", in_lib)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_library(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("novel-open-settings")
                                            .cursor_pointer()
                                            .ml(u(4.))
                                            .px(u(11.))
                                            .py(u(6.))
                                            .rounded(u(R_SM))
                                            .border_1()
                                            .border_color(if self.settings_open {
                                                rgb(CLR_ACCENT)
                                            } else {
                                                pal.rule
                                            })
                                            .bg(if self.settings_open {
                                                rgb(CLR_ACCENT)
                                            } else {
                                                pal.sheet_bg
                                            })
                                            .hover(|s| s.opacity(0.92))
                                            .flex()
                                            .items_center()
                                            .gap(u(6.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_settings(!this.settings_open, cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path("icons/settings.svg")
                                                    .size(u(14.))
                                                    .text_color(if self.settings_open {
                                                        rgb(ON_ACCENT)
                                                    } else {
                                                        pal.text
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(u(12.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if self.settings_open {
                                                        rgb(ON_ACCENT)
                                                    } else {
                                                        pal.text
                                                    })
                                                    .child("Settings"),
                                            ),
                                    ),
                            ),
                    )
                    .when(self.find_open, |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(u(18.))
                                .py(u(8.))
                                .border_t_1()
                                .border_color(pal.rule)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(u(10.))
                                .child(
                                    svg()
                                        .path("icons/search.svg")
                                        .size(u(14.))
                                        .text_color(pal.muted),
                                )
                                .child(div().w(u(280.)).child(self.chapter_search.clone()))
                                .when(!query.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .font_family(fonts::mono())
                                            .text_size(u(11.5))
                                            .text_color(rgb(CLR_ACCENT_FG))
                                            .child(format!(
                                                "{match_count} {}",
                                                if match_count == 1 { "match" } else { "matches" }
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .id("novel-find-close")
                                        .cursor_pointer()
                                        .size(u(24.))
                                        .rounded(u(R_XS))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(hsla(CLR_ACCENT, 0.14)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.find_open = false;
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/close.svg")
                                                .size(u(12.))
                                                .text_color(pal.muted),
                                        ),
                                ),
                        )
                    })
                    .when(self.show_progress_bar, |d| {
                        d.child(
                            div().w_full().h(px(2.0)).bg(pal.rule).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(progress_frac))
                                    .bg(rgb(CLR_ACCENT)),
                            ),
                        )
                    }),
            )
            // ── Main Reader Body (Book Sheet) ─────────────────────────────────
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("novel-reader-scroll")
                            .track_scroll(&self.reader_scroll)
                            .flex_1()
                            .h_full()
                            .overflow_y_scroll()
                            .px(u(if expand_full { 24. } else { 28. }))
                            .py(u(32.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(
                                div()
                                    .w_full()
                                    .when(!expand_full, |d| {
                                        d.max_w(u(f32::from(self.column_width)))
                                    })
                                    .when(self.page_card, |d| {
                                        d.bg(pal.sheet_bg)
                                            .border_1()
                                            .border_color(pal.rule)
                                            .rounded(u(R_LG))
                                            .px(u(if expand_full { 40. } else { 48. }))
                                            .py(u(40.))
                                    })
                                    .when(!self.page_card, |d| d.px(u(16.)).py(u(12.)))
                                    .flex()
                                    .flex_col()
                                    .gap(u(22.))
                                    // Editorial Chapter Masthead
                                    .child(
                                        div()
                                            .w_full()
                                            .pb(u(22.))
                                            .border_b_1()
                                            .border_color(pal.rule)
                                            .flex()
                                            .flex_col()
                                            .when(centered, |d| d.items_center())
                                            .gap(u(8.))
                                            .child(
                                                div()
                                                    .font_family(fonts::mono())
                                                    .text_size(u(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(CLR_ACCENT_FG))
                                                    .child(format!(
                                                        "CHAPTER {} OF {}",
                                                        chrono_pos,
                                                        total_ch.max(1)
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .font_family(fonts::display())
                                                    .text_size(u((fsize + 10.0).min(36.0)))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(pal.text)
                                                    .when(centered, |d| d.text_center())
                                                    .when(!centered, |d| d.text_left())
                                                    .child(ch_title),
                                            )
                                            .when(self.show_meta, |d| {
                                                d.child(
                                                    div()
                                                        .font_family(fonts::mono())
                                                        .text_size(u(11.))
                                                        .text_color(pal.muted)
                                                        .child(if self.word_count > 0 {
                                                            format!(
                                                                "{} · {} words · ~{} min read",
                                                                book_title,
                                                                self.word_count,
                                                                est_mins
                                                            )
                                                        } else {
                                                            book_title.clone()
                                                        }),
                                                )
                                            }),
                                    )
                                    .when(self.loading, |d| {
                                        d.child(
                                            div()
                                                .py(u(48.))
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(u(8.))
                                                .child(
                                                    svg()
                                                        .path("icons/book-open.svg")
                                                        .size(u(22.))
                                                        .text_color(pal.muted),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(13.5))
                                                        .text_color(pal.muted)
                                                        .child("Loading chapter…"),
                                                ),
                                        )
                                    })
                                    .when(!self.status_msg.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .p(u(16.))
                                                .rounded(u(R_MD))
                                                .border_1()
                                                .border_color(hsla(crate::DANGER, 0.45))
                                                .bg(hsla(crate::DANGER, 0.08))
                                                .text_size(u(13.))
                                                .text_color(rgb(crate::DANGER))
                                                .child(self.status_msg.clone()),
                                        )
                                    })
                                    // Prose Content (clean normalized text + rock-solid alignment)
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap(para_gap)
                                            .font_family(ffam)
                                            .text_size(u(fsize))
                                            .line_height(line_h)
                                            .children(self.blocks.iter().map(|block| match block {
                                                NovelBlock::Heading { text, .. } => {
                                                    let clean = clean_paragraph_text(text);
                                                    div()
                                                        .w_full()
                                                        .pt(u(12.))
                                                        .pb(u(2.))
                                                        .font_family(fonts::display())
                                                        .text_size(u(fsize + 5.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(pal.text)
                                                        .when(centered, |d| d.text_center())
                                                        .when(!centered, |d| d.text_left())
                                                        .child(clean)
                                                        .into_any_element()
                                                }
                                                NovelBlock::Paragraph { text, .. } => {
                                                    let clean = clean_paragraph_text(text);
                                                    if clean.is_empty() {
                                                        return div().into_any_element();
                                                    }
                                                    let hit = !query.is_empty()
                                                        && clean
                                                            .to_ascii_lowercase()
                                                            .contains(&query);
                                                    let display_text = if indent {
                                                        format!("\u{2003}{clean}")
                                                    } else {
                                                        clean
                                                    };
                                                    let base = div()
                                                        .w_full()
                                                        .rounded(u(R_XS))
                                                        .when(centered, |d| d.text_center())
                                                        .when(!centered, |d| d.text_left())
                                                        .when(hit, |d| {
                                                            d.bg(hsla(CLR_ACCENT, 0.22))
                                                                .px(u(8.))
                                                                .py(u(4.))
                                                        });
                                                    if bionic {
                                                        base.child(Self::render_bionic_text(
                                                            &display_text,
                                                            ink_hsla,
                                                            bionic_strength,
                                                            centered,
                                                        ))
                                                        .into_any_element()
                                                    } else {
                                                        base.text_color(ink_hsla)
                                                            .child(display_text)
                                                            .into_any_element()
                                                    }
                                                }
                                                NovelBlock::Blockquote { text, .. } => {
                                                    let clean = clean_paragraph_text(text);
                                                    div()
                                                        .w_full()
                                                        .px(u(18.))
                                                        .py(u(10.))
                                                        .rounded_r(u(R_SM))
                                                        .bg(hsla(CLR_ACCENT, 0.06))
                                                        .border_l_2()
                                                        .border_color(rgb(CLR_ACCENT))
                                                        .text_color(pal.muted)
                                                        .child(clean)
                                                        .into_any_element()
                                                }
                                                NovelBlock::Rule { .. } => div()
                                                    .w_full()
                                                    .my(u(14.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(u(14.))
                                                    .child(
                                                        div()
                                                            .w(u(48.))
                                                            .h(px(1.))
                                                            .bg(pal.rule),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(u(10.))
                                                            .text_color(pal.muted)
                                                            .child("✦"),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(u(48.))
                                                            .h(px(1.))
                                                            .bg(pal.rule),
                                                    )
                                                    .into_any_element(),
                                                NovelBlock::Image { alt, src, .. } => div()
                                                    .w_full()
                                                    .px(u(14.))
                                                    .py(u(10.))
                                                    .rounded(u(R_SM))
                                                    .border_1()
                                                    .border_color(pal.rule)
                                                    .text_size(u(12.))
                                                    .text_color(pal.muted)
                                                    .child(if alt.is_empty() {
                                                        format!("Illustration: {src}")
                                                    } else {
                                                        format!("Illustration: {alt}")
                                                    })
                                                    .into_any_element(),
                                            })),
                                    )
                                    // Chapter Footer Navigation
                                    .child(
                                        div()
                                            .w_full()
                                            .pt(u(28.))
                                            .mt(u(20.))
                                            .border_t_1()
                                            .border_color(pal.rule)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(u(12.))
                                            .child(
                                                div()
                                                    .id("novel-prev-ch")
                                                    .flex_1()
                                                    .max_w(u(260.))
                                                    .cursor_pointer()
                                                    .px(u(14.))
                                                    .py(u(10.))
                                                    .rounded(u(R_MD))
                                                    .border_1()
                                                    .border_color(pal.rule)
                                                    .bg(pal.bar_bg)
                                                    .when(has_prev, |d| {
                                                        d.hover(|s| {
                                                            s.bg(hsla(CLR_ACCENT, 0.14))
                                                        })
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.go_prev(cx);
                                                            },
                                                        ))
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .gap(u(2.))
                                                    .child(
                                                        div()
                                                            .font_family(fonts::mono())
                                                            .text_size(u(10.))
                                                            .text_color(if has_prev {
                                                                pal.muted
                                                            } else {
                                                                rgb(CLR_FAINT)
                                                            })
                                                            .child("← PREVIOUS"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(u(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(if has_prev {
                                                                pal.text
                                                            } else {
                                                                rgb(CLR_FAINT)
                                                            })
                                                            .truncate()
                                                            .child(if has_prev {
                                                                prev_title
                                                            } else {
                                                                "Start of book".into()
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .flex_col()
                                                    .items_center()
                                                    .gap(u(2.))
                                                    .child(
                                                        div()
                                                            .font_family(fonts::mono())
                                                            .text_size(u(11.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(pal.text)
                                                            .child(format!(
                                                                "{} / {}",
                                                                chrono_pos,
                                                                total_ch.max(1)
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(fonts::mono())
                                                            .text_size(u(10.))
                                                            .text_color(pal.muted)
                                                            .child(format!("{pct}%")),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("novel-next-ch")
                                                    .flex_1()
                                                    .max_w(u(260.))
                                                    .cursor_pointer()
                                                    .px(u(14.))
                                                    .py(u(10.))
                                                    .rounded(u(R_MD))
                                                    .bg(if has_next {
                                                        rgb(CLR_ACCENT)
                                                    } else {
                                                        pal.bar_bg
                                                    })
                                                    .when(!has_next, |d| {
                                                        d.border_1().border_color(pal.rule)
                                                    })
                                                    .when(has_next, |d| {
                                                        d.hover(|s| s.opacity(0.92)).on_click(
                                                            cx.listener(|this, _, _, cx| {
                                                                this.go_next(cx);
                                                            }),
                                                        )
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .items_end()
                                                    .gap(u(2.))
                                                    .child(
                                                        div()
                                                            .font_family(fonts::mono())
                                                            .text_size(u(10.))
                                                            .text_color(if has_next {
                                                                hsla(ON_ACCENT, 0.78)
                                                            } else {
                                                                rgb(CLR_FAINT).into()
                                                            })
                                                            .child("NEXT →"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(u(12.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if has_next {
                                                                rgb(ON_ACCENT)
                                                            } else {
                                                                rgb(CLR_FAINT)
                                                            })
                                                            .truncate()
                                                            .child(if has_next {
                                                                next_title
                                                            } else {
                                                                "Caught up".into()
                                                            }),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(div().h(u(48.)).flex_none()),
                    ),
            )
            // Subtle bottom toast notification
            .when_some(self.toast_msg.clone(), |d, msg| {
                d.child(
                    div()
                        .absolute()
                        .bottom(u(24.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(u(16.))
                                .py(u(8.))
                                .rounded(px(999.))
                                .bg(rgb(CLR_ACCENT))
                                .text_size(u(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(ON_ACCENT))
                                .child(msg),
                        ),
                )
            })
            // Animated Right-Edge Chapters Slide-Over Drawer (matched with Manga Reader)
            .when(self.chapters_open || self.chapters_closing, |d| {
                d.child(self.render_chapters_sidebar(&pal, read_marks, cx))
            })
            // Animated Tabbed In-Reader Settings Modal Overlay
            .when(self.settings_open, |d| {
                d.child(self.render_settings_modal(&pal, ink_hsla, cx))
            })
            .into_any_element()
    }
}
