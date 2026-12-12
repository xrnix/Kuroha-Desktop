//! Design tokens, palette constants, and font registration.

//! Kuroha Studio design tokens, typography helpers, and shared UI primitives.

use gpui::{AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// Basalt & Raw Brass: matte volcanic stone, silk-ivory type, burnished brass.
// Dark is the default; the same token names map to Raw Linen in light mode.
pub const CLR_BG: u32 = 0x0C0C0B;
pub const CLR_SURFACE: u32 = 0x151513;
pub const CLR_HOVER: u32 = 0x1F1F1C;
pub const CLR_BORDER: u32 = 0x2E2E29;
pub const CLR_RULE: u32 = 0x1B1B18;
pub const CLR_LINE: u32 = 0x2E2E29;
pub const CLR_TEXT: u32 = 0xECE8DF;
pub const CLR_BODY: u32 = 0xC4BFB4;
pub const CLR_MUTED: u32 = 0x918C81;
pub const CLR_FAINT: u32 = 0x635F56;
pub const CLR_ACCENT: u32 = 0xD4A145;
pub const CLR_ACCENT_FG: u32 = 0xE6B860;
pub const ON_ACCENT: u32 = 0x110E08;

pub const LIGHT_BG: u32 = 0xF4F2ED;
pub const LIGHT_SURFACE: u32 = 0xEAE6DF;
pub const LIGHT_HOVER: u32 = 0xDFDAD0;
pub const LIGHT_RULE: u32 = 0xD7D1C6;
pub const LIGHT_LINE: u32 = 0xC0B9AC;
pub const LIGHT_TEXT: u32 = 0x1A1916;
pub const LIGHT_BODY: u32 = 0x34322D;
pub const LIGHT_MUTED: u32 = 0x666158;
pub const LIGHT_FAINT: u32 = 0x8E887D;
pub const LIGHT_ACCENT: u32 = 0x9E701B;
pub const LIGHT_ACCENT_TEXT: u32 = 0x7D5610;
pub const LIGHT_ON_ACCENT: u32 = 0xF4F2ED;

pub const SUCCESS: u32 = 0x52B788;
pub const WARNING: u32 = 0xE09F3E;
pub const DANGER: u32 = 0xE05A67;
pub const LOCAL_ENGINE: u32 = 0x4EA898;
pub const MIHON_ENGINE: u32 = 0x8E9AAF;

pub const LIGHT_SUCCESS: u32 = 0x2F8F5B;
pub const LIGHT_WARNING: u32 = 0xB8791F;
pub const LIGHT_DANGER: u32 = 0xC23B4A;
pub const LIGHT_LOCAL_ENGINE: u32 = 0x2E8578;
pub const LIGHT_MIHON_ENGINE: u32 = 0x5A63A8;

static LIGHT_THEME: AtomicBool = AtomicBool::new(false);

pub fn is_light() -> bool { LIGHT_THEME.load(Ordering::Relaxed) }
pub fn set_light(v: bool) { LIGHT_THEME.store(v, Ordering::Relaxed); }
pub fn toggle_theme() { set_light(!is_light()); }

fn themed(hex: u32) -> u32 {
    if !is_light() { return hex; }
    match hex {
        CLR_BG => LIGHT_BG,
        CLR_SURFACE => LIGHT_SURFACE,
        CLR_HOVER => LIGHT_HOVER,
        CLR_BORDER => LIGHT_LINE,
        CLR_RULE => LIGHT_RULE,
        CLR_TEXT => LIGHT_TEXT,
        CLR_BODY => LIGHT_BODY,
        CLR_MUTED => LIGHT_MUTED,
        CLR_FAINT => LIGHT_FAINT,
        CLR_ACCENT => LIGHT_ACCENT,
        CLR_ACCENT_FG => LIGHT_ACCENT_TEXT,
        ON_ACCENT => LIGHT_ON_ACCENT,
        SUCCESS => LIGHT_SUCCESS,
        WARNING => LIGHT_WARNING,
        DANGER => LIGHT_DANGER,
        LOCAL_ENGINE => LIGHT_LOCAL_ENGINE,
        MIHON_ENGINE => LIGHT_MIHON_ENGINE,
        _ => hex,
    }
}

/// Theme-aware replacement for gpui::rgb.
pub fn rgb(hex: u32) -> gpui::Rgba { gpui::rgb(themed(hex)) }

/// Convert a themed 24-bit RGB hex + alpha into `gpui::Hsla` (`palette::Hsla`).
pub fn hsla(hex: u32, alpha: f32) -> gpui::Hsla {
    let c = themed(hex);
    let r = ((c >> 16) & 0xff) as f32 / 255.0;
    let g = ((c >> 8) & 0xff) as f32 / 255.0;
    let b = (c & 0xff) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= f32::EPSILON {
        return gpui::hsla(0.0, 0.0, l, alpha);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let mut h = if (max - r).abs() <= f32::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    gpui::hsla(h, s, l, alpha)
}

/// Theme-aware replacement for gpui::rgba (alpha is the low byte).
pub fn rgba(hex: u32) -> gpui::Rgba {
    let alpha = hex & 0xFF;
    gpui::rgba((themed(hex >> 8) << 8) | alpha)
}

/// UI ui_scale. Every UI size goes through `u`. ChapterReader pages use real pixels and don't ui_scale.
static ZOOM_PRESETS: AtomicU32 = AtomicU32::new(1f32.to_bits());

pub fn ui_scale() -> f32 {
    f32::from_bits(ZOOM_PRESETS.load(Ordering::Relaxed))
}

pub fn set_ui_scale(z: f32) {
    ZOOM_PRESETS.store(((z * 10.).round() / 10.).clamp(0.7, 2.0).to_bits(), Ordering::Relaxed);
}

pub fn u(v: f32) -> gpui::Pixels {
    px(v * ui_scale())
}

pub const PAGE_PAD: f32 = 28.;
pub const PAGE_TOP: f32 = 22.;
pub const PAGE_BOTTOM: f32 = 32.;
pub const PAGE_GAP: f32 = 20.;
pub const SUB_RAIL_W: f32 = 228.;
pub const SUB_RAIL_GAP: f32 = 20.;

pub const SHELL_GAP: f32 = 8.;
pub const SHELL_RADIUS: f32 = 12.;

pub const R_XS: f32 = 4.;
pub const R_SM: f32 = 6.;
pub const R_MD: f32 = 8.;
pub const R_LG: f32 = 12.;

pub fn find_ext_icon() -> impl IntoElement {
    gpui::svg().path("icons/search.svg").flex_none().size(u(16.)).text_color(rgb(CLR_FAINT))
}

pub fn icon(path: &'static str, size: f32) -> impl IntoElement {
    gpui::svg().path(path).flex_none().size(u(size)).text_color(rgb(CLR_MUTED))
}

pub fn chevron(left: bool, size: f32) -> impl IntoElement {
    gpui::svg()
        .path("icons/chevron.svg")
        .flex_none()
        .size(u(size))
        .text_color(rgb(CLR_MUTED))
        .with_transformation(gpui::Transformation::rotate(gpui::Radians(if left { std::f32::consts::PI } else { 0.0 })))
}

pub fn check(size: f32, color: u32) -> impl IntoElement {
    gpui::svg().path("icons/check.svg").flex_none().size(u(size)).text_color(rgb(color))
}

pub fn tinted_svg(path: &'static str, size: f32, color: u32) -> impl IntoElement {
    gpui::svg().path(path).flex_none().size(u(size)).text_color(rgb(color))
}

pub fn sort_arrow(up: bool, size: f32) -> impl IntoElement {
    gpui::svg()
        .path("icons/chevron.svg")
        .flex_none()
        .size(u(size))
        .text_color(rgb(CLR_MUTED))
        .with_transformation(gpui::Transformation::rotate(gpui::Radians(if up { -std::f32::consts::FRAC_PI_2 } else { std::f32::consts::FRAC_PI_2 })))
}

pub fn mono_label(text: impl Into<SharedString>) -> impl IntoElement {
    div().font_family(crate::fonts::mono()).text_size(u(10.5)).text_color(rgb(CLR_FAINT)).child(text.into())
}

pub fn status_note(text: impl Into<SharedString>, color: u32) -> impl IntoElement {
    div().text_size(u(13.)).text_color(rgb(color)).child(text.into())
}

pub fn setting_row(title: &'static str, note: impl Into<SharedString>, controls: AnyElement) -> gpui::Div {
    div()
        .w_full()
        .py(u(14.))
        .border_b_1()
        .border_color(rgb(CLR_RULE))
        .flex()
        .items_center()
        .gap(u(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(u(4.))
                .child(div().font_family(crate::fonts::sans()).text_size(u(14.)).font_weight(FontWeight::MEDIUM).text_color(rgb(CLR_TEXT)).child(SharedString::from(title)))
                .child(div().font_family(crate::fonts::sans()).text_size(u(12.5)).text_color(rgb(CLR_MUTED)).child(note.into())),
        )
        .child(div().flex_none().flex().gap(u(6.)).child(controls))
}

pub fn card(title: &'static str, rows: Vec<AnyElement>) -> gpui::Div {
    div()
        .w_full()
        .mb(u(16.))
        .rounded(u(R_MD))
        .border_1()
        .border_color(rgb(CLR_RULE))
        .bg(rgb(CLR_SURFACE))
        .px(u(20.))
        .py(u(18.))
        .child(
            div()
                .mb(u(10.))
                .pb(u(10.))
                .border_b_1()
                .border_color(rgb(CLR_RULE))
                .flex()
                .items_center()
                .gap(u(8.))
                .child(div().w(u(2.)).h(u(11.)).rounded(u(1.)).bg(rgb(CLR_ACCENT)))
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(CLR_ACCENT_FG))
                        .child(title.to_uppercase()),
                ),
        )
        .children(rows)
}

pub fn banner_heading(title: impl Into<SharedString>, note: impl Into<SharedString>) -> impl IntoElement {
    let title: SharedString = title.into();
    let note: SharedString = note.into();
    div()
        .flex()
        .flex_col()
        .gap(u(4.))
        .min_w_0()
        .child(
            div()
                .font_family(crate::fonts::display())
                .text_size(u(23.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CLR_TEXT))
                .child(title),
        )
        .child(
            div()
                .font_family(crate::fonts::sans())
                .text_size(u(12.5))
                .text_color(rgb(CLR_MUTED))
                .child(note),
        )
}

pub fn heading(title: impl Into<SharedString>, note: impl Into<SharedString>) -> impl IntoElement {
    banner_heading(title, note)
}

pub fn screen_frame(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(u(PAGE_PAD))
        .pt(u(PAGE_TOP))
        .pb(u(PAGE_BOTTOM))
        .gap(u(PAGE_GAP))
}

pub fn fixed_frame() -> gpui::Div {
    div()
        .size_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .px(u(PAGE_PAD))
        .pt(u(PAGE_TOP))
        .gap(u(PAGE_GAP))
}

pub fn screen_banner(title: impl Into<SharedString>, note: impl Into<SharedString>, trailing: Vec<AnyElement>) -> gpui::Div {
    div()
        .w_full()
        .pb(u(14.))
        .border_b_1()
        .border_color(rgb(CLR_RULE))
        .flex()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap(u(PAGE_GAP))
        .child(crate::titlebar::drag_handle(div().flex_1().min_w(u(160.)).child(banner_heading(title, note))))
        .children(trailing)
}

pub fn pill(id: &'static str, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<gpui::Div> {
    let d = div()
        .id(id)
        .h(u(32.))
        .px(u(13.))
        .rounded(u(R_SM))
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(u(12.5))
        .cursor_pointer()
        .child(label.into());
    if primary {
        d.bg(rgb(CLR_ACCENT))
            .text_color(rgb(ON_ACCENT))
            .font_weight(FontWeight::SEMIBOLD)
            .shadow_sm()
            .hover(|s| s.bg(rgb(CLR_ACCENT_FG)))
            .active(|s| s.opacity(0.84))
    } else {
        d.bg(rgb(CLR_SURFACE))
            .border_1()
            .border_color(rgb(CLR_LINE))
            .text_color(rgb(CLR_BODY))
            .hover(|s| s.bg(rgb(CLR_HOVER)).border_color(rgb(CLR_MUTED)).text_color(rgb(CLR_TEXT)))
            .active(|s| s.opacity(0.84))
    }
}


pub mod fonts {
    // Typography slot configuration and Google Fonts on-demand installer.

    use gpui::{App, SharedString};
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock, RwLock};
    use std::time::Duration;

pub const FONT_SLOTS: [(&str, &str, &str); 3] = [
    ("display", "Headings", "Geist"),
    ("sans", "Text", "Google Sans"),
    ("mono", "Labels and numbers", "GeistMono Nerd Font Mono"),
];

static FONT_DIR: OnceLock<PathBuf> = OnceLock::new();
static ACTIVE_SLOTS: RwLock<[Option<String>; 3]> = RwLock::new([None, None, None]);
static REGISTERED_PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn set_dir(dir: PathBuf) {
    let _ = FONT_DIR.set(dir);
}

pub fn dir() -> PathBuf {
    FONT_DIR.get().cloned().unwrap_or_default()
}

pub fn choose(chosen: &HashMap<String, String>) {
    let mut guard = ACTIVE_SLOTS.write().unwrap();
    *guard = FONT_SLOTS.map(|(k, ..)| chosen.get(k).cloned());
}

fn slot_family(ix: usize) -> SharedString {
    ACTIVE_SLOTS.read().unwrap()[ix]
        .clone()
        .unwrap_or_else(|| FONT_SLOTS[ix].2.to_string())
        .into()
}

pub fn display() -> SharedString {
    slot_family(0)
}

pub fn sans() -> SharedString {
    slot_family(1)
}

pub fn mono() -> SharedString {
    slot_family(2)
}

pub fn files() -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir()) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .map(|s| s.to_lowercase())
        .filter(|s| s.ends_with(".ttf") || s.ends_with(".otf"))
        .collect()
}

pub fn installed(files: &[String], family: &str) -> bool {
    let normalized = family.replace(' ', "").to_lowercase();
    files
        .iter()
        .any(|fname| fname.split(['-', '[', '.']).next() == Some(&normalized))
}

pub fn load(cx: &App) {
    let Ok(rd) = std::fs::read_dir(dir()) else {
        return;
    };
    let mut seen = REGISTERED_PATHS.lock().unwrap();
    let pending: Vec<(PathBuf, Vec<u8>)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "ttf" || ext == "otf") && !seen.contains(p))
        .filter_map(|p| std::fs::read(&p).ok().map(|raw| (p, raw)))
        .collect();

    if pending.is_empty() {
        return;
    }
    let font_blobs = pending.iter().map(|(_, raw)| Cow::Owned(raw.clone())).collect();
    match cx.text_system().add_fonts(font_blobs) {
        Ok(()) => seen.extend(pending.into_iter().map(|(p, _)| p)),
        Err(err) => eprintln!("fonts: {err}"),
    }
}

fn faces(css: &str) -> Vec<(u32, String)> {
    css.split("@font-face")
        .skip(1)
        .filter_map(|chunk| {
            let wt = chunk
                .split("font-weight:")
                .nth(1)?
                .trim_start()
                .split(';')
                .next()?
                .trim()
                .parse()
                .ok()?;
            let href = chunk.split("url(").nth(1)?.split(')').next()?.to_string();
            Some((wt, href))
        })
        .collect()
}

pub fn download(name: &str) -> Result<usize, String> {
    let client = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .build(),
    );
    let encoded = name.replace(' ', "+");
    let css = [format!("{encoded}:400,500,600,700"), encoded]
        .iter()
        .find_map(|spec| {
            client
                .get(format!("https://fonts.googleapis.com/css?family={spec}"))
                .call()
                .ok()
        })
        .ok_or("Google Fonts request unreachable")?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;

    let weights = faces(&css);
    if weights.is_empty() {
        return Err("Font family not found in Google Fonts".into());
    }
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    for (wt, url) in &weights {
        let data = client
            .get(url)
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        let dest = dir().join(format!("{}-{wt}.ttf", name.replace(' ', "")));
        std::fs::write(dest, data).map_err(|e| e.to_string())?;
    }
    Ok(weights.len())
}

pub fn folder() -> String {
    Path::new(&dir()).display().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_font_family_matching() {
        let list = vec!["jetbrainsmono-regular.ttf".to_string(), "plusjakartasans[wght].ttf".to_string()];
        assert!(super::installed(&list, "JetBrains Mono") && super::installed(&list, "Plus Jakarta Sans"));
        assert!(!super::installed(&list, "Roboto") && !super::installed(&list, "Google Sans"));
    }

    #[test]
    fn test_google_font_catalog_loaded() {
        assert!(super::google().len() > 1500 && super::google().contains(&"Google Sans"));
    }

    #[test]
    fn test_google_css_face_extraction() {
        let sample = "@font-face {\n  font-weight: 400;\n  src: url(https://cdn.example.org/font-regular.ttf) format('truetype');\n}\n@font-face {\n  font-weight: 700;\n  src: url(https://cdn.example.org/font-bold.ttf) format('truetype');\n}";
        assert_eq!(
            super::faces(sample),
            vec![(400, "https://cdn.example.org/font-regular.ttf".into()), (700, "https://cdn.example.org/font-bold.ttf".into())]
        );
        assert!(super::faces("nope").is_empty());
    }
}
}

/// Strong exponential ease-out (`--ease-out` craft curve: instant response, crisp settle).
pub fn ease_out_expo(t: f32) -> f32 {
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0f32.powf(-10.0 * t.max(0.0))
    }
}

pub fn fast_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_out_expo)
}

pub fn modal_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(260)).with_easing(ease_out_expo)
}

pub fn toggle_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(ease_out_expo)
}
