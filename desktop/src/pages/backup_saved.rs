//! Offline vault grid for downloaded series and chapters stored locally.

use crate::covers::{CARD_COVER_H, TILE_W, CoverStore, CoverSource, cover, grid};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::store::LibraryStore;
use crate::{CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_LINE, CLR_MUTED, CLR_RULE, SourceHandle, CLR_TEXT, u};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, uniform_list,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ops::Range;

const OUTER_PAD: f32 = 22.0;
const TILE_GAP: f32 = 22.0;

struct VaultEntry {
    source: SourceHandle,
    manga: Value,
    chapters: Vec<Value>,
}

pub struct SavedArchive {
    store: Entity<LibraryStore>,
    registry: Entity<ExtensionRegistry>,
    cache: Entity<TextureCache>,
    covers: CoverStore,
    vault: Vec<VaultEntry>,
    filtered_ix: Vec<usize>,
    ready: bool,
    cols: usize,
    tile_w: f32,
    _subs: Vec<Subscription>,
}

pub struct JumpToSeries {
    pub source: SourceHandle,
    pub manga: Value,
    pub chapters: Vec<Value>,
}

impl EventEmitter<JumpToSeries> for SavedArchive {}

impl SavedArchive {
    pub fn new(
        store: Entity<LibraryStore>,
        registry: Entity<ExtensionRegistry>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let dl_entity = crate::downloads::get(cx);
        let subs = vec![
            cx.observe(&dl_entity, |view, _, cx| view.rescan(cx)),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            store,
            registry,
            cache,
            covers: CoverStore::default(),
            vault: Vec::new(),
            filtered_ix: Vec::new(),
            ready: false,
            cols: 1,
            tile_w: TILE_W,
            _subs: subs,
        };
        view.rescan(cx);
        view
    }

    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let scanned = cx
                .background_executor()
                .spawn(async { crate::downloads::scan() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.vault = scanned
                    .into_iter()
                    .map(|item| view.hydrate_vault_entry(item, cx))
                    .collect();
                view.ready = true;
                cx.notify();
            });
        })
        .detach();
    }

    fn hydrate_vault_entry(&self, found: crate::downloads::SearchHit, cx: &Context<Self>) -> VaultEntry {
        let reg = self.registry.read(cx);
        let store = self.store.read(cx);
        let title = found.title.as_str();
        let clean = |s: &str| crate::downloads::sanitize_filename(s, 240);

        let matched = store.entries().iter().find(|s| {
            found.source_dir.starts_with(&format!("{} (", clean(&s.origin_label)))
                && clean(s.title()) == clean(title)
        });

        let source = reg.find_by_folder(&found.source_dir).unwrap_or_else(|| match matched {
            Some(s) => reg.resolve_source_or_stub(&s.source, &s.origin_label),
            None => {
                let raw = found
                    .source_dir
                    .rsplit_once(" (")
                    .map_or(found.source_dir.as_str(), |(n, _)| n);
                reg.resolve_source_or_stub(raw, raw)
            }
        });

        let manga = match (&found.saved["manga"], matched) {
            (m, _) if m.is_object() => m.clone(),
            (_, Some(s)) => s.manga.clone(),
            _ => json!({
                "title": title,
                "url": format!("local:{}/{}", found.source_dir, title),
            }),
        };

        let mut seen = HashSet::new();
        let mut chapters: Vec<Value> = found.saved["chapters"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .chain(matched.map(|s| (*s.chapters).clone()).unwrap_or_default())
            .filter(|ch| {
                let name = crate::downloads::episode_dir_name(ch);
                found.names.contains(&name) && seen.insert(name)
            })
            .collect();

        let mut unindexed: Vec<&String> =
            found.names.iter().filter(|n| !seen.contains(*n)).collect();
        unindexed.sort();
        chapters.extend(unindexed.into_iter().map(|name| {
            json!({
                "name": name,
                "url": format!("local:{}/{}/{}", found.source_dir, title, name),
                "scanlator": "",
            })
        }));

        VaultEntry {
            source,
            manga,
            chapters,
        }
    }

    fn render_tile(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let entry = &self.vault[ix];
        let fetch = entry
            .source
            .installed
            .then(|| CoverSource::Cover(entry.source.clone()));
        let thumb = entry.manga["thumbnailUrl"].as_str().map(str::to_string);
        let title = entry.manga["title"].as_str().unwrap_or_default().to_string();
        let ch_count = entry.chapters.len();
        let image = self.covers.get(
            &self.cache,
            fetch,
            thumb.as_deref(),
            |v: &mut SavedArchive| &mut v.covers,
            cx,
        );
        let w = self.tile_w;

        div()
            .id(("saved", ix))
            .group("saved-card")
            .w(u(w))
            .flex()
            .flex_col()
            .gap(u(6.0))
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .child(cover(image, &title, w, w * CARD_COVER_H / TILE_W, 0))
                    .child(
                        div()
                            .absolute()
                            .top(u(6.0))
                            .left(u(6.0))
                            .h(u(20.0))
                            .px(u(6.0))
                            .rounded(u(5.0))
                            .flex()
                            .items_center()
                            .bg(crate::rgba((CLR_BG << 8) | 0xE0))
                            .border_1()
                            .border_color(crate::rgb(CLR_LINE))
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_ACCENT_FG))
                            .child("OFFLINE"),
                    ),
            )
            .child(
                div()
                    .text_size(u(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(crate::rgb(CLR_TEXT))
                    .truncate()
                    .group_hover("saved-card", |s| s.text_color(crate::rgb(CLR_ACCENT_FG)))
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_family(crate::fonts::mono())
                    .text_size(u(10.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child(format!(
                        "{ch_count} {}",
                        if ch_count == 1 { "CHAPTER" } else { "CHAPTERS" }
                    ))
                    .child("ON DISK"),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                let row = &view.vault[ix];
                cx.emit(JumpToSeries {
                    source: row.source.clone(),
                    manga: row.manga.clone(),
                    chapters: row.chapters.clone(),
                });
            }))
            .into_any_element()
    }
}

impl Render for SavedArchive {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.cols, self.tile_w) = grid(crate::main_pane_width(window), OUTER_PAD, TILE_GAP, TILE_W);
        let store = self.store.read(cx);
        self.filtered_ix = (0..self.vault.len())
            .filter(|&ix| {
                let item = &self.vault[ix];
                let saved = store.get(
                    &item.source.id,
                    item.manga["url"].as_str().unwrap_or_default(),
                );
                !(store.hides(crate::store::ContentArea::Downloaded, &item.source.id)
                    || saved
                        .is_some_and(|s| store.is_entry_hidden(crate::store::ContentArea::Downloaded, s)))
            })
            .collect();

        let visible_total = self.filtered_ix.len();
        let cols = self.cols;
        let chapter_total: usize = self
            .filtered_ix
            .iter()
            .map(|&ix| self.vault[ix].chapters.len())
            .sum();

        crate::screen_frame("downloaded")
            .child(crate::screen_banner(
                "Downloaded",
                format!("{visible_total} series · {chapter_total} chapters"),
                vec![],
            ))
            .children((visible_total == 0 && self.ready).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt(u(24.0))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.5))
                            .text_color(crate::rgb(CLR_FAINT))
                            .child("OFFLINE VAULT"),
                    )
                    .child(
                        div()
                            .text_size(u(15.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("No offline chapters yet; right-click any chapter on a series page to queue it."),
                    )
            }))
            .when(visible_total > 0, |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(u(10.0))
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child("OFFLINE VAULT"),
                        )
                        .child(div().flex_1().h(gpui::px(1.0)).bg(crate::rgb(CLR_RULE)))
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_FAINT))
                                .child(format!("{chapter_total} CHAPTERS")),
                        ),
                )
            })
            .child(
                uniform_list(
                    "saved",
                    visible_total.div_ceil(cols),
                    cx.processor(move |view, range: Range<usize>, _win, cx| {
                        range
                            .map(|row_ix| {
                                let lo = row_ix * cols;
                                let hi = ((row_ix + 1) * cols).min(view.filtered_ix.len());
                                let tiles: Vec<AnyElement> = (lo..hi)
                                    .map(|k| view.render_tile(view.filtered_ix[k], cx))
                                    .collect();
                                div()
                                    .flex()
                                    .gap(u(TILE_GAP))
                                    .py(u(TILE_GAP / 2.0))
                                    .children(tiles)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
    }
}
