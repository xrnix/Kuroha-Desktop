//! Design tokens, palette constants, and font registration.

//! Kuroha Studio design tokens, typography helpers, and shared UI primitives.

use gpui::{
    AnyElement, Background, BoxShadow, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, linear_color_stop, linear_gradient,
    point, px,
};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

// Canonical token keys (Basalt & Brass dark values act as semantic token IDs).
// Every color call routes through `themed(hex)` into the active `ColorScheme` + dark/light mode.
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

#[derive(Clone, Copy, Debug)]
pub struct SchemePalette {
    pub bg: u32,
    pub surface: u32,
    pub hover: u32,
    pub rule: u32,
    pub line: u32,
    pub text: u32,
    pub body: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub accent_fg: u32,
    pub on_accent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ColorScheme {
    Basalt = 0,
    Sumi = 1,
    Atelier = 2,
    Cypress = 3,
    Terracotta = 4,
    Amethyst = 5,
    Sakura = 6,
    Monolith = 7,
}

impl ColorScheme {
    pub const ALL: &'static [ColorScheme] = &[
        ColorScheme::Basalt,
        ColorScheme::Sumi,
        ColorScheme::Atelier,
        ColorScheme::Cypress,
        ColorScheme::Terracotta,
        ColorScheme::Amethyst,
        ColorScheme::Sakura,
        ColorScheme::Monolith,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ColorScheme::Basalt => "basalt",
            ColorScheme::Sumi => "sumi",
            ColorScheme::Atelier => "atelier",
            ColorScheme::Cypress => "cypress",
            ColorScheme::Terracotta => "terracotta",
            ColorScheme::Amethyst => "amethyst",
            ColorScheme::Sakura => "sakura",
            ColorScheme::Monolith => "monolith",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "sumi" => ColorScheme::Sumi,
            "atelier" => ColorScheme::Atelier,
            "cypress" => ColorScheme::Cypress,
            "terracotta" => ColorScheme::Terracotta,
            "amethyst" => ColorScheme::Amethyst,
            "sakura" => ColorScheme::Sakura,
            "monolith" => ColorScheme::Monolith,
            _ => ColorScheme::Basalt,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => ColorScheme::Sumi,
            2 => ColorScheme::Atelier,
            3 => ColorScheme::Cypress,
            4 => ColorScheme::Terracotta,
            5 => ColorScheme::Amethyst,
            6 => ColorScheme::Sakura,
            7 => ColorScheme::Monolith,
            _ => ColorScheme::Basalt,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ColorScheme::Basalt => "Basalt & Brass",
            ColorScheme::Sumi => "Sumi & Vermilion",
            ColorScheme::Atelier => "Midnight Atelier",
            ColorScheme::Cypress => "Hinoki & Moss",
            ColorScheme::Terracotta => "Sienne & Clay",
            ColorScheme::Amethyst => "Velvet & Iris",
            ColorScheme::Sakura => "Rose & Obsidian",
            ColorScheme::Monolith => "OLED Monolith",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            ColorScheme::Basalt => "Volcanic stone, silk ivory, burnished brass",
            ColorScheme::Sumi => "Kyoto ink-wash, warm washi, vermilion seal",
            ColorScheme::Atelier => "Obsidian slate, Swiss alabaster, cobalt",
            ColorScheme::Cypress => "Forest obsidian, parchment, celadon sage",
            ColorScheme::Terracotta => "Espresso umber, travertine, kiln terracotta",
            ColorScheme::Amethyst => "Plum velvet, pearl mist, muted iris",
            ColorScheme::Sakura => "Warm rosewood, porcelain blush, dusty rose",
            ColorScheme::Monolith => "True zero-glow black, pure titanium silver",
        }
    }

    pub const fn palette(self, light: bool) -> SchemePalette {
        match (self, light) {
            // 1. Basalt & Brass / Raw Linen
            (ColorScheme::Basalt, false) => SchemePalette {
                bg: 0x0C0C0B, surface: 0x151513, hover: 0x1F1F1C, rule: 0x1B1B18, line: 0x2E2E29,
                text: 0xECE8DF, body: 0xC4BFB4, muted: 0x918C81, faint: 0x635F56,
                accent: 0xD4A145, accent_fg: 0xE6B860, on_accent: 0x110E08,
            },
            (ColorScheme::Basalt, true) => SchemePalette {
                bg: 0xF4F2ED, surface: 0xEAE6DF, hover: 0xDFDAD0, rule: 0xD7D1C6, line: 0xC0B9AC,
                text: 0x1A1916, body: 0x34322D, muted: 0x666158, faint: 0x8E887D,
                accent: 0x9E701B, accent_fg: 0x7D5610, on_accent: 0xF4F2ED,
            },
            // 2. Sumi & Vermilion / Washi & Shu
            (ColorScheme::Sumi, false) => SchemePalette {
                bg: 0x0B0B0D, surface: 0x141418, hover: 0x1E1E24, rule: 0x1A1A20, line: 0x2D2D36,
                text: 0xF1EFEA, body: 0xC8C5BE, muted: 0x8F8C86, faint: 0x5F5D5A,
                accent: 0xE04F3E, accent_fg: 0xF07263, on_accent: 0xFFF9F7,
            },
            (ColorScheme::Sumi, true) => SchemePalette {
                bg: 0xF7F4EE, surface: 0xEDE8DF, hover: 0xE3DDD2, rule: 0xD9D2C5, line: 0xC4BBA9,
                text: 0x171619, body: 0x323035, muted: 0x65615C, faint: 0x918C84,
                accent: 0xC23526, accent_fg: 0x9E261A, on_accent: 0xFAF7F2,
            },
            // 3. Midnight Atelier / Swiss Vellum
            (ColorScheme::Atelier, false) => SchemePalette {
                bg: 0x090B10, surface: 0x11151E, hover: 0x19202D, rule: 0x171D29, line: 0x273142,
                text: 0xEDF1F7, body: 0xC0C8D6, muted: 0x8390A6, faint: 0x546075,
                accent: 0x6B8AFD, accent_fg: 0x92ACFF, on_accent: 0x090D1A,
            },
            (ColorScheme::Atelier, true) => SchemePalette {
                bg: 0xF4F6FA, surface: 0xE9EDF5, hover: 0xDDE3F0, rule: 0xD2DAE8, line: 0xB8C3D6,
                text: 0x101521, body: 0x2C3548, muted: 0x5D6982, faint: 0x8995AD,
                accent: 0x3558D6, accent_fg: 0x2442B0, on_accent: 0xF7F9FC,
            },
            // 4. Hinoki & Moss / Botanical Paper
            (ColorScheme::Cypress, false) => SchemePalette {
                bg: 0x0A0E0C, surface: 0x121916, hover: 0x1B2520, rule: 0x17201C, line: 0x283730,
                text: 0xECEEE8, body: 0xC2C8BE, muted: 0x889386, faint: 0x5A6659,
                accent: 0x76B58B, accent_fg: 0x98CFA9, on_accent: 0x0A140E,
            },
            (ColorScheme::Cypress, true) => SchemePalette {
                bg: 0xF2F4EF, surface: 0xE6EAE1, hover: 0xDAE0D3, rule: 0xCFD7C7, line: 0xB5C1AC,
                text: 0x141B16, body: 0x2E3931, muted: 0x5E6D61, faint: 0x87968A,
                accent: 0x2F7A52, accent_fg: 0x215E3D, on_accent: 0xF4F7F2,
            },
            // 5. Sienne & Clay / Travertine
            (ColorScheme::Terracotta, false) => SchemePalette {
                bg: 0x100C0A, surface: 0x1A1411, hover: 0x261E19, rule: 0x221B17, line: 0x382D26,
                text: 0xF3EAE3, body: 0xCEC1B6, muted: 0x98887C, faint: 0x695B51,
                accent: 0xD97757, accent_fg: 0xEA9578, on_accent: 0x170C08,
            },
            (ColorScheme::Terracotta, true) => SchemePalette {
                bg: 0xF7F1EB, surface: 0xEEE4DB, hover: 0xE4D7CB, rule: 0xDACBBD, line: 0xC4B09E,
                text: 0x201611, body: 0x3D2E25, muted: 0x725D50, faint: 0x9C877A,
                accent: 0xB55032, accent_fg: 0x913B21, on_accent: 0xFAF5F0,
            },
            // 6. Velvet & Iris / Iris Silk
            (ColorScheme::Amethyst, false) => SchemePalette {
                bg: 0x0D0A11, surface: 0x16121C, hover: 0x211B2B, rule: 0x1D1726, line: 0x322940,
                text: 0xF0ECF5, body: 0xC7C0D1, muted: 0x8E859C, faint: 0x60576E,
                accent: 0xA882F5, accent_fg: 0xC1A3FF, on_accent: 0x120B1F,
            },
            (ColorScheme::Amethyst, true) => SchemePalette {
                bg: 0xF5F2F9, surface: 0xEBE5F3, hover: 0xDFD6EB, rule: 0xD5C9E4, line: 0xBCABD1,
                text: 0x191321, body: 0x352B42, muted: 0x675B78, faint: 0x9184A3,
                accent: 0x6C46C9, accent_fg: 0x5230A6, on_accent: 0xF8F5FC,
            },
            // 7. Rose & Obsidian / Porcelain Rose
            (ColorScheme::Sakura, false) => SchemePalette {
                bg: 0x0F0B0D, surface: 0x181215, hover: 0x241B1F, rule: 0x20181C, line: 0x362930,
                text: 0xF3EBEE, body: 0xCCBEC4, muted: 0x95848C, faint: 0x66575E,
                accent: 0xDF7A96, accent_fg: 0xF09BB2, on_accent: 0x180B10,
            },
            (ColorScheme::Sakura, true) => SchemePalette {
                bg: 0xF8F2F4, surface: 0xEFE5E8, hover: 0xE5D7DC, rule: 0xDBCBD0, line: 0xC5B0B7,
                text: 0x1E1418, body: 0x3A2B31, muted: 0x705C64, faint: 0x9A858D,
                accent: 0xB84467, accent_fg: 0x942F4E, on_accent: 0xFAF5F7,
            },
            // 8. Pure OLED Monolith / Gallery White
            (ColorScheme::Monolith, false) => SchemePalette {
                bg: 0x000000, surface: 0x0C0C0D, hover: 0x171719, rule: 0x151517, line: 0x27272B,
                text: 0xF5F5F7, body: 0xC7C7CC, muted: 0x8E8E93, faint: 0x5A5A60,
                accent: 0xE5E5EA, accent_fg: 0xFFFFFF, on_accent: 0x09090A,
            },
            (ColorScheme::Monolith, true) => SchemePalette {
                bg: 0xFAFAFA, surface: 0xF0F0F2, hover: 0xE5E5E8, rule: 0xDCDCE0, line: 0xC4C4CA,
                text: 0x0D0D0F, body: 0x2C2C30, muted: 0x636369, faint: 0x8E8E96,
                accent: 0x18181B, accent_fg: 0x000000, on_accent: 0xFAFAFA,
            },
        }
    }
}

static LIGHT_THEME: AtomicBool = AtomicBool::new(false);
static COLOR_SCHEME: AtomicU8 = AtomicU8::new(0);

pub fn is_light() -> bool { LIGHT_THEME.load(Ordering::Relaxed) }
pub fn set_light(v: bool) { LIGHT_THEME.store(v, Ordering::Relaxed); }
pub fn toggle_theme() { set_light(!is_light()); }

pub fn color_scheme() -> ColorScheme { ColorScheme::from_u8(COLOR_SCHEME.load(Ordering::Relaxed)) }
pub fn set_color_scheme(scheme: ColorScheme) { COLOR_SCHEME.store(scheme as u8, Ordering::Relaxed); }
pub fn next_color_scheme() -> ColorScheme {
    let cur = color_scheme() as usize;
    let next = ColorScheme::ALL[(cur + 1) % ColorScheme::ALL.len()];
    set_color_scheme(next);
    next
}

fn themed(hex: u32) -> u32 {
    let light = is_light();
    let p = color_scheme().palette(light);
    match hex {
        CLR_BG => p.bg,
        CLR_SURFACE => p.surface,
        CLR_HOVER => p.hover,
        CLR_BORDER => p.line,
        CLR_RULE => p.rule,
        CLR_TEXT => p.text,
        CLR_BODY => p.body,
        CLR_MUTED => p.muted,
        CLR_FAINT => p.faint,
        CLR_ACCENT => p.accent,
        CLR_ACCENT_FG => p.accent_fg,
        ON_ACCENT => p.on_accent,
        SUCCESS if light => LIGHT_SUCCESS,
        WARNING if light => LIGHT_WARNING,
        DANGER if light => LIGHT_DANGER,
        LOCAL_ENGINE if light => LIGHT_LOCAL_ENGINE,
        MIHON_ENGINE if light => LIGHT_MIHON_ENGINE,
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
        .rounded(u(R_LG))
        .border_1()
        .border_color(rgb(CLR_RULE))
        .bg(surface_sheen())
        .shadow(shadow_card())
        .px(u(20.))
        .py(u(18.))
        .child(
            div()
                .mb(u(10.))
                .pb(u(10.))
                .border_b_1()
                .border_color(rgb(CLR_RULE))
                .font_family(crate::fonts::mono())
                .text_size(u(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(CLR_MUTED))
                .child(title.to_uppercase()),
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
                .text_size(u(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(CLR_TEXT))
                .child(title),
        )
        .child(
            div()
                .font_family(crate::fonts::sans())
                .text_size(u(13.))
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

pub fn kbd_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_none()
        .px(u(6.0))
        .py(u(2.0))
        .rounded(u(4.5))
        .bg(surface_sheen())
        .border_1()
        .border_color(rgb(CLR_LINE))
        .shadow(shadow_card())
        .font_family(crate::fonts::mono())
        .text_size(u(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(CLR_MUTED))
        .child(label.into())
}

pub fn eyebrow_pill(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_none()
        .font_family(crate::fonts::mono())
        .text_size(u(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(CLR_ACCENT_FG))
        .child(label.into())
}

pub fn pill(id: &'static str, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<gpui::Div> {
    let d = div()
        .id(id)
        .h(u(32.))
        .px(u(14.))
        .rounded(u(R_MD))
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
            .shadow(shadow_accent_glow())
            .hover(|s| s.bg(rgb(CLR_ACCENT_FG)).shadow(shadow_accent_glow_hover()))
            .active(|s| s.bg(rgb(CLR_ACCENT)).opacity(0.88))
    } else {
        d.bg(surface_sheen())
            .border_1()
            .border_color(rgb(CLR_LINE))
            .text_color(rgb(CLR_BODY))
            .hover(|s| {
                s.bg(rgb(CLR_HOVER))
                    .border_color(rgb(CLR_MUTED))
                    .text_color(rgb(CLR_TEXT))
                    .shadow(shadow_card())
            })
            .active(|s| s.bg(rgb(CLR_SURFACE)).opacity(0.86))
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

/// Subtle vertical top-lit sheen gradient for sculptural elevated surfaces.
pub fn surface_sheen() -> Background {
    if is_light() {
        linear_gradient(
            180.0,
            linear_color_stop(hsla(CLR_SURFACE, 1.0), 0.0),
            linear_color_stop(hsla(CLR_BG, 0.96), 1.0),
        )
    } else {
        linear_gradient(
            180.0,
            linear_color_stop(hsla(CLR_HOVER, 0.58), 0.0),
            linear_color_stop(hsla(CLR_SURFACE, 1.0), 1.0),
        )
    }
}

/// Elevated panel gradient with clear contrast against `CLR_BG`.
pub fn surface_elevated() -> Background {
    if is_light() {
        linear_gradient(
            180.0,
            linear_color_stop(hsla(CLR_BG, 1.0), 0.0),
            linear_color_stop(hsla(CLR_SURFACE, 1.0), 1.0),
        )
    } else {
        linear_gradient(
            180.0,
            linear_color_stop(hsla(CLR_HOVER, 0.78), 0.0),
            linear_color_stop(hsla(CLR_SURFACE, 1.0), 1.0),
        )
    }
}

/// Editorial neutral surface wash (zero accent-color pollution).
pub fn hero_atmosphere() -> Background {
    surface_sheen()
}

/// Clean accent fill for primary CTAs.
pub fn accent_pill_bg() -> Background {
    rgb(CLR_ACCENT).into()
}

/// Editorial bottom vignette gradient for cover artwork and hero backdrops.
pub fn vignette_bottom(strength: f32) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(gpui::hsla(0.0, 0.0, 0.0, 0.0), 0.42),
        linear_color_stop(gpui::hsla(0.0, 0.0, 0.0, strength.clamp(0.0, 0.9)), 1.0),
    )
}

/// Volumetric resting card elevation: 1px specular top rim + contact occlusion + soft ambient.
pub fn shadow_card() -> Vec<BoxShadow> {
    if is_light() {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.72),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.07),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.06),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(16.0),
                spread_radius: px(-2.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.075),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.36),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.28),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(20.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    }
}

/// Crisp, natural neutral hover elevation (no colored neon halo).
pub fn shadow_card_hover() -> Vec<BoxShadow> {
    if is_light() {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.85),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.09),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(5.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.11),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(24.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.10),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.45),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.40),
                offset: point(px(0.0), px(14.0)),
                blur_radius: px(30.0),
                spread_radius: px(-6.0),
                inset: false,
            },
        ]
    }
}

/// Deep atmospheric floating elevation for modals, command palette, popovers, and tooltips.
pub fn shadow_floating() -> Vec<BoxShadow> {
    if is_light() {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.85),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.10),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.16),
                offset: point(px(0.0), px(22.0)),
                blur_radius: px(52.0),
                spread_radius: px(-8.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, 0.11),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.56),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.52),
                offset: point(px(0.0), px(24.0)),
                blur_radius: px(56.0),
                spread_radius: px(-8.0),
                inset: false,
            },
        ]
    }
}

/// Subtle luminous glow for accent indicators, dots, and active rails.
pub fn shadow_accent_dot() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(CLR_ACCENT, if is_light() { 0.35 } else { 0.55 }),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(8.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Primary CTA resting glow: inner specular top highlight + occlusion + soft accent bloom.
pub fn shadow_accent_glow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 1.0, 0.28),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        },
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, 0.28),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
            inset: false,
        },
        BoxShadow {
            color: hsla(CLR_ACCENT, if is_light() { 0.24 } else { 0.28 }),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(14.0),
            spread_radius: px(-2.0),
            inset: false,
        },
    ]
}

/// Intensified primary CTA hover glow for tactile magnetic feedback.
pub fn shadow_accent_glow_hover() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 1.0, 0.38),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        },
        BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, 0.32),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(10.0),
            spread_radius: px(0.0),
            inset: false,
        },
        BoxShadow {
            color: hsla(CLR_ACCENT, if is_light() { 0.36 } else { 0.44 }),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(22.0),
            spread_radius: px(-2.0),
            inset: false,
        },
    ]
}

/// Responsive quartic ease-out (`1 - (1 - t)^4`): immediate frame-1 takeoff with a silky settle.
pub fn graceful_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv * inv
}

/// Strong exponential ease-out (`--ease-out` craft curve, normalized to [0, 1]).
pub fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return 1.0;
    }
    let norm = 1.0 - 2.0f32.powf(-10.0);
    (1.0 - 2.0f32.powf(-10.0 * t)) / norm
}

/// Smooth S-curve (`ease-in-out` cubic) for on-screen sliding and morphing transitions.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Critically damped zero-bounce spring (`omega = 9.0`) for pills, toggles, and active indicators.
pub fn spring_snappy(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let omega = 9.0f32;
    let norm = 1.0 - (-omega).exp() * (1.0 + omega);
    ((1.0 - (-omega * t).exp() * (1.0 + omega * t)) / norm).clamp(0.0, 1.0)
}

/// Critically damped gentle spring (`omega = 6.5`) for drawers, modals, command palette, and sheets.
pub fn spring_gentle(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let omega = 6.5f32;
    let norm = 1.0 - (-omega).exp() * (1.0 + omega);
    ((1.0 - (-omega * t).exp() * (1.0 + omega * t)) / norm).clamp(0.0, 1.0)
}

/// Computes a staggered 0..1 sub-progress for domino entrances without layout thrash.
/// Uses an organic decelerating stagger so later items don't feel like a metronome.
pub fn stagger_t(t: f32, index: usize, step: f32) -> f32 {
    let i = index.min(8) as f32;
    let delay = (i * step * (1.0 - 0.04 * i)).clamp(0.0, 0.55);
    let span = (1.0 - delay).max(0.32);
    ease_out_expo(((t - delay) / span).clamp(0.0, 1.0))
}

pub fn snap_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_out_expo)
}

pub fn fast_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(ease_out_expo)
}

pub fn modal_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(240)).with_easing(spring_gentle)
}

pub fn sheet_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(280)).with_easing(spring_gentle)
}

pub fn toggle_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(220)).with_easing(spring_snappy)
}

pub fn reveal_anim() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(280)).with_easing(ease_out_expo)
}
