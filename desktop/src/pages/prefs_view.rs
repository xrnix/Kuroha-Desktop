//! Application preferences organized into seven Kuroha-native sections.

use crate::catalog::chip_button;
use crate::controls::{InputSignal, InputField};
use crate::store::{AppPrefs, LibraryStore, SyncState};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE,
    CLR_SURFACE, CLR_TEXT, ON_ACCENT, R_LG, R_MD, R_SM, R_XS, fonts, rgb, u,
};
use gpui::{
    AnimationExt as _,
    AnyElement, App, AppContext, BoxShadow, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, hsla, point, prelude::FluentBuilder,
};
use std::time::{Duration, Instant};

pub struct OpenNovelsTab;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance = 0,
    Reader = 1,
    Novels = 2,
    Downloads = 3,
    StorageNetwork = 4,
    Services = 5,
    Backups = 6,
    Privacy = 7,
}

impl SettingsTab {
    const ALL: [(Self, &'static str, &'static str); 8] = [
        (Self::Appearance, "icons/palette.svg", "Appearance"),
        (Self::Reader, "icons/book-open.svg", "Reader settings"),
        (Self::Novels, "icons/book-open.svg", "Novels"),
        (Self::Downloads, "icons/download.svg", "Downloads"),
        (Self::StorageNetwork, "icons/globe.svg", "Storage & Network"),
        (Self::Services, "icons/refresh-cw.svg", "Services & Sync"),
        (Self::Backups, "icons/archive.svg", "Backup & Restore"),
        (Self::Privacy, "icons/shield.svg", "Privacy & Content"),
    ];
}

pub struct PreferencesView {
    store: Entity<LibraryStore>,
    registry: Entity<crate::registry::ExtensionRegistry>,
    active_tab: usize,
    covers_cleared: bool,
    pages_cleared: bool,
    http_cache_cleared: bool,
    cookies_cleared: bool,
    explore_reset: bool,
    sync_host: Entity<InputField>,
    sync_key: Entity<InputField>,
    gdrive_auth_busy: bool,
    gdrive_msg: String,
    gdrive_freq_open: bool,
    gdrive_freq_closed_at: Option<Instant>,
    solver_input: Entity<InputField>,
    discord_app_input: Entity<InputField>,
    category_input: Entity<InputField>,
    pending_tracker: Option<i64>,
    tracker_msg: String,
    password_tracker: Option<i64>,
    user_input: Entity<InputField>,
    pass_input: Entity<InputField>,
    backup_msg: String,
    downloads_rebuilt: bool,
    pin_setup_input: Entity<InputField>,
    pin_msg: String,
    addon_busy: bool,
    addon_msg: String,
}

impl gpui::EventEmitter<OpenNovelsTab> for PreferencesView {}

impl PreferencesView {
    pub fn new(
        store: Entity<LibraryStore>,
        registry: Entity<crate::registry::ExtensionRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe(&registry, |_, _, cx| cx.notify()).detach();

        let make_input = |placeholder: &str, initial: &str, cx: &mut Context<Self>| {
            let ph = placeholder.to_string();
            let val = initial.to_string();
            cx.new(|cx| {
                let mut input = InputField::new(ph, cx);
                input.text = val;
                input.icon = false;
                input
            })
        };

        let make_sync_field = |placeholder: &str, initial: &str, cx: &mut Context<Self>| {
            let input = make_input(placeholder, initial, cx);
            cx.subscribe(&input, |this, _, _: &InputSignal, cx| this.trigger_sync(cx))
                .detach();
            input
        };

        let sync_cfg = store.read(cx).sync_account().clone();
        let sync_host = make_sync_field("Server URL, e.g. http://10.0.0.5:8282", &sync_cfg.host, cx);
        let sync_key = make_sync_field("API key", &sync_cfg.key, cx);

        let active_solver_url = store.read(cx).active_solver_url().to_string();
        let solver_input = make_input("Optional, e.g. http://127.0.0.1:8191", &active_solver_url, cx);
        cx.observe(&solver_input, |this, input, cx| {
            let url = input.read(cx).text.clone();
            this.store.update(cx, |s, cx| s.save_solver_url(&url, cx));
        })
        .detach();

        let discord_app_id = store.read(cx).prefs().discord_app_id.clone();
        let discord_app_input = make_input("Discord Application ID", &discord_app_id, cx);
        cx.observe(&discord_app_input, |this, input, cx| {
            let app_id = input.read(cx).text.trim().to_string();
            this.store.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.discord_app_id = app_id.clone());
            });
        })
        .detach();

        let category_input = make_input("New shelf name", "", cx);
        cx.subscribe(&category_input, |this, _, _: &InputSignal, cx| {
            this.create_category(cx);
        })
        .detach();

        let user_input = make_input("Username", "", cx);
        let pass_input = make_input("Password", "", cx);
        pass_input.update(cx, |i, _| i.secret = true);
        for field in [&user_input, &pass_input] {
            cx.subscribe(field, |this, _, _: &InputSignal, cx| {
                this.submit_password_login(cx);
            })
            .detach();
        }



        let pin_setup_input = make_input("New PIN (4+ chars)", "", cx);
        pin_setup_input.update(cx, |i, _| i.secret = true);

        Self {
            store,
            registry,
            active_tab: 0,
            covers_cleared: false,
            pages_cleared: false,
            http_cache_cleared: false,
            cookies_cleared: false,
            explore_reset: false,
            sync_host,
            sync_key,
            gdrive_auth_busy: false,
            gdrive_msg: String::new(),
            gdrive_freq_open: false,
            gdrive_freq_closed_at: None,
            solver_input,
            discord_app_input,
            category_input,
            pending_tracker: None,
            tracker_msg: String::new(),
            password_tracker: None,
            user_input,
            pass_input,
            backup_msg: String::new(),
            downloads_rebuilt: false,
            pin_setup_input,
            pin_msg: String::new(),
            addon_busy: false,
            addon_msg: String::new(),
        }
    }

    fn create_category(&mut self, cx: &mut Context<Self>) {
        let name = self.category_input.read(cx).text.clone();
        self.store.update(cx, |s, cx| s.create_shelf(&name, cx));
        self.category_input.update(cx, |i, cx| {
            i.text.clear();
            cx.notify();
        });
        crate::sync::run(self.store.clone(), cx);
    }

    fn start_gdrive_signin(&mut self, cx: &mut Context<Self>) {
        if self.gdrive_auth_busy {
            return;
        }
        let (cid, csec, data_dir) = {
            let s = self.store.read(cx);
            let p = s.prefs();
            (
                p.gdrive_client_id.clone(),
                p.gdrive_client_secret.clone(),
                s.data_dir(),
            )
        };
        self.gdrive_auth_busy = true;
        self.gdrive_msg = "Opening Google sign-in in your browser…".into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::data::gdrive_sync::sign_in_interactive(&cid, &csec, &data_dir)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.gdrive_auth_busy = false;
                match res {
                    Ok(auth) => {
                        this.gdrive_msg = format!("Connected as {}", auth.email);
                        this.store.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| {
                                if !p.gdrive_email.eq_ignore_ascii_case(&auth.email) {
                                    p.gdrive_merged_md5s.clear();
                                }
                                p.gdrive_email = auth.email;
                                if p.gdrive_auto_sync_mins == 0 {
                                    p.gdrive_auto_sync_mins = 5;
                                }
                            });
                        });
                        this.trigger_gdrive_sync(true, cx);
                    }
                    Err(e) => {
                        this.gdrive_msg = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_gdrive_sync(&mut self, force_full_merge: bool, cx: &mut Context<Self>) {
        let Some(input) = self
            .store
            .update(cx, |s, cx| s.prepare_gdrive_sync(force_full_merge, cx))
        else {
            return;
        };
        let store = self.store.clone();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::data::gdrive_sync::perform_sync(
                        &input.client_id,
                        &input.client_secret,
                        &input.device_id,
                        &input.flags,
                        &input.merged_md5s,
                        &input.last_upload_hash,
                        &input.entries,
                        &input.categories,
                        &input.enabled_sources,
                        &input.tombstones,
                        &input.source_catalog,
                        input.prefer_rust,
                        input.force_full_merge,
                        &input.prefs,
                        &input.data_dir,
                    )
                })
                .await;
            let _ = store.update(cx, |s, cx| s.finish_gdrive_sync(res, cx));
        })
        .detach();
    }

    fn signout_gdrive(&mut self, cx: &mut Context<Self>) {
        let (cid, csec, dir) = {
            let s = self.store.read(cx);
            let p = s.prefs();
            (
                p.gdrive_client_id.clone(),
                p.gdrive_client_secret.clone(),
                s.data_dir(),
            )
        };
        self.store.update(cx, |s, cx| {
            s.gdrive_status = SyncState::Idle;
            s.gdrive_note.clear();
            s.mutate_prefs(cx, |p| {
                p.gdrive_email.clear();
                p.gdrive_last_sync = 0;
                p.gdrive_last_upload_hash.clear();
                p.gdrive_merged_md5s.clear();
                p.gdrive_tombstones.clear();
            });
        });
        self.gdrive_msg = "Signed out of Google Drive.".into();
        cx.notify();
        cx.background_executor()
            .spawn(async move {
                crate::data::gdrive_sync::sign_out(&cid, &csec, &dir);
            })
            .detach();
    }

    fn clear_gdrive_cloud(&mut self, cx: &mut Context<Self>) {
        let (cid, csec, dir) = {
            let s = self.store.read(cx);
            let p = s.prefs();
            (
                p.gdrive_client_id.clone(),
                p.gdrive_client_secret.clone(),
                s.data_dir(),
            )
        };
        self.gdrive_msg = "Deleting cloud sync replicas…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::data::gdrive_sync::delete_remote_data(&cid, &csec, &dir)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(n) => {
                        this.gdrive_msg = format!("Deleted {n} file(s) from Google Drive appDataFolder.");
                        this.store.update(cx, |s, cx| {
                            s.gdrive_status = SyncState::Idle;
                            s.mutate_prefs(cx, |p| {
                                p.gdrive_merged_md5s.clear();
                                p.gdrive_last_upload_hash.clear();
                                p.gdrive_tombstones.clear();
                                p.gdrive_last_sync = 0;
                            });
                        });
                    }
                    Err(e) => this.gdrive_msg = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_password_login(&mut self, cx: &mut Context<Self>) {
        let Some(tracker) = self
            .password_tracker
            .filter(|_| self.pending_tracker.is_none())
        else {
            return;
        };
        let username = self.user_input.read(cx).text.trim().to_string();
        let password = self.pass_input.read(cx).text.clone();
        if username.is_empty() || password.is_empty() {
            return;
        }

        self.pending_tracker = Some(tracker);
        self.tracker_msg = format!("Signing in to {}…", crate::track::service_label(tracker));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { crate::track::sign_in_password(tracker, &username, &password) })
                .await;
            let _ = weak.update(cx, |view, cx| {
                view.pending_tracker = None;
                view.tracker_msg = match outcome {
                    Ok(creds) => {
                        view.store.update(cx, |st, cx| st.store_tracker_login(tracker, Some(creds), cx));
                        view.password_tracker = None;
                        for input in [&view.user_input, &view.pass_input] {
                            input.update(cx, |inp, _| inp.text.clear());
                        }
                        String::new()
                    }
                    Err(err) => err,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn start_oauth_login(&mut self, tracker: i64, cx: &mut Context<Self>) {
        let (auth_url, state_tok, pkce_verifier) = match crate::track::oauth_authorize_url(tracker) {
            Ok(parts) => parts,
            Err(err) => {
                self.tracker_msg = err;
                cx.notify();
                return;
            }
        };

        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::track::complete_oauth(tracker, &state_tok, &pkce_verifier));
        });

        cx.open_url(&auth_url);
        self.pending_tracker = Some(tracker);
        self.tracker_msg = format!("Complete {} sign-in in your browser…", crate::track::service_label(tracker));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let outcome = rx.await.unwrap_or_else(|_| Err("Signing in stopped.".into()));
            let _ = weak.update(cx, |view, cx| {
                view.pending_tracker = None;
                view.tracker_msg = match outcome {
                    Ok(creds) => {
                        view.store.update(cx, |st, cx| st.store_tracker_login(tracker, Some(creds), cx));
                        String::new()
                    }
                    Err(err) => err,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn write_backup_archive(&mut self, cx: &mut Context<Self>) {
        let (payload, total) = match self.store.read(cx).backup() {
            Ok(pair) => pair,
            Err(err) => {
                self.backup_msg = err;
                cx.notify();
                return;
            }
        };
        let home_dir = std::env::home_dir().unwrap_or_default();
        let picker = cx.prompt_for_new_path(&home_dir, Some("kuroha.tachibk"));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(out_path))) = picker.await else {
                return;
            };
            let note = match std::fs::write(&out_path, payload) {
                Ok(()) => format!("Saved {total} series to {}", out_path.display()),
                Err(err) => format!("Couldn't save the backup: {err}"),
            };
            let _ = weak.update(cx, |view, cx| {
                view.backup_msg = note;
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_download_folder(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(dirs))) = picker.await else {
                return;
            };
            let Some(folder) = dirs.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |view, cx| {
                update_download_prefs(&view.store, cx, |cfg| {
                    cfg.download_dir = folder.display().to_string();
                });
            });
        })
        .detach();
    }

    fn load_backup_archive(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(files))) = picker.await else {
                return;
            };
            let Some(file_path) = files.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |view, cx| {
                let outcome = std::fs::read(&file_path)
                    .map_err(|err| format!("Couldn't open the file: {err}"))
                    .and_then(|bytes| view.store.update(cx, |st, cx| st.restore(bytes, cx)));
                view.backup_msg = match outcome {
                    Ok(restored) => {
                        crate::sync::run(view.store.clone(), cx);
                        format!("Restored {restored} series")
                    }
                    Err(err) => err,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_sync(&mut self, cx: &mut Context<Self>) {
        let url = self.sync_host.read(cx).text.clone();
        let token = self.sync_key.read(cx).text.clone();
        self.store.update(cx, |st, cx| st.save_sync_acct(&url, &token, cx));
        crate::sync::run(self.store.clone(), cx);
    }

    fn render_appearance_pane(&self, cx: &App) -> AnyElement {
        let cfg = self.store.read(cx).prefs();
        let show_badges = !cfg.hide_progress_badges;
        let compact_rail = cfg.compact_rail;
        let oldest_first = cfg.chapters_oldest_first;

        let st_badges = self.store.clone();
        let badges_row = prefs_toggle_row(
            "pref-badges",
            "Reading progress indicators",
            "Show reading progress badges on Home and Library cards.",
            show_badges,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            st_badges.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.hide_progress_badges = !p.hide_progress_badges);
            });
        });

        let st_rail = self.store.clone();
        let rail_row = prefs_toggle_row(
            "pref-compact-rail",
            "Compact sidebar",
            "Collapse the sidebar into icon-only navigation for a wider reading view.",
            compact_rail,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_rail.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.compact_rail = !p.compact_rail);
            });
        });

        let st_oldest = self.store.clone();
        let oldest_row = prefs_toggle_row(
            "pref-oldest-first",
            "Sort chapters oldest first",
            "Display chapter lists in ascending order by default on series overview.",
            oldest_first,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_oldest.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.chapters_oldest_first = !p.chapters_oldest_first);
            });
        });

        let light_now = crate::is_light();
        let active_scheme = crate::color_scheme();
        let st_dark = self.store.clone();
        let st_light = self.store.clone();
        let theme_row = setting_row(
            "Appearance mode",
            "Switch between dark studio mode and light editorial paper mode.".into(),
            div()
                .flex()
                .gap(u(6.))
                .child(
                    chip_button("theme-dark", "Dark", !light_now).on_click(move |_, win, cx| {
                        crate::set_light(false);
                        st_dark.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| p.light_theme = false);
                        });
                        win.refresh();
                    }),
                )
                .child(
                    chip_button("theme-light", "Light", light_now).on_click(move |_, win, cx| {
                        crate::set_light(true);
                        st_light.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| p.light_theme = true);
                        });
                        win.refresh();
                    }),
                ),
        );

        let scheme_cards: Vec<AnyElement> = crate::ColorScheme::ALL
            .iter()
            .copied()
            .map(|scheme| {
                let selected = scheme == active_scheme;
                let pal = scheme.palette(light_now);
                let st_pick = self.store.clone();

                div()
                    .id(SharedString::from(format!("scheme-{}", scheme.id())))
                    .cursor_pointer()
                    .rounded(u(R_LG))
                    .border_1()
                    .border_color(if selected {
                        rgb(CLR_ACCENT)
                    } else {
                        rgb(CLR_RULE)
                    })
                    .bg(if selected {
                        rgb(CLR_HOVER)
                    } else {
                        rgb(CLR_BG)
                    })
                    .p(u(12.))
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .hover(|s| {
                        s.border_color(rgb(if selected { CLR_ACCENT } else { CLR_LINE }))
                            .bg(rgb(CLR_HOVER))
                    })
                    .on_click(move |_, win, cx| {
                        crate::set_color_scheme(scheme);
                        st_pick.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| p.color_scheme = scheme.id().to_string());
                        });
                        win.refresh();
                    })
                    // Mini live palette preview window
                    .child(
                        div()
                            .w_full()
                            .h(u(48.))
                            .rounded(u(R_MD))
                            .border_1()
                            .border_color(gpui::rgb(pal.line))
                            .bg(gpui::rgb(pal.bg))
                            .p(u(8.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(u(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .rounded(u(R_SM))
                                    .border_1()
                                    .border_color(gpui::rgb(pal.rule))
                                    .bg(gpui::rgb(pal.surface))
                                    .px(u(8.))
                                    .py(u(6.))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .w(u(54.))
                                            .h(u(5.))
                                            .rounded(u(2.5))
                                            .bg(gpui::rgb(pal.text)),
                                    )
                                    .child(
                                        div()
                                            .w(u(34.))
                                            .h(u(4.))
                                            .rounded(u(2.))
                                            .bg(gpui::rgb(pal.muted)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(u(5.))
                                    .child(
                                        div()
                                            .w(u(18.))
                                            .h(u(18.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(gpui::rgb(pal.line))
                                            .bg(gpui::rgb(pal.accent)),
                                    )
                                    .child(
                                        div()
                                            .w(u(10.))
                                            .h(u(18.))
                                            .rounded(u(R_XS))
                                            .bg(gpui::rgb(pal.accent_fg)),
                                    ),
                            ),
                    )
                    // Name, active pill, and editorial tagline
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(u(8.))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::sans())
                                            .text_size(u(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(if selected {
                                                CLR_ACCENT_FG
                                            } else {
                                                CLR_TEXT
                                            }))
                                            .child(scheme.name()),
                                    )
                                    .when(selected, |d| {
                                        d.child(
                                            div()
                                                .px(u(6.))
                                                .py(u(2.))
                                                .rounded(u(R_XS))
                                                .bg(rgb(CLR_ACCENT))
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(ON_ACCENT))
                                                .child("ACTIVE"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::sans())
                                    .text_size(u(11.5))
                                    .text_color(rgb(CLR_MUTED))
                                    .child(scheme.tagline()),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let schemes_block = div()
            .w_full()
            .pt(u(14.))
            .flex()
            .flex_col()
            .gap(u(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(3.))
                    .child(
                        div()
                            .font_family(crate::fonts::sans())
                            .text_size(u(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(CLR_TEXT))
                            .child("Color scheme"),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::sans())
                            .text_size(u(12.5))
                            .text_color(rgb(CLR_MUTED))
                            .child("Curated editorial palettes with calibrated dark and light counterparts."),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .grid()
                    .grid_cols(2)
                    .gap(u(10.))
                    .children(scheme_cards),
            );

        div()
            .child(section_card(
                "Theme",
                vec![
                    theme_row.into_any_element(),
                    schemes_block.into_any_element(),
                ],
            ))
            .child(section_card(
                "Interface & Lists",
                vec![
                    badges_row.into_any_element(),
                    rail_row.into_any_element(),
                    oldest_row.into_any_element(),
                ],
            ))
            .into_any_element()
    }

    fn render_reading_pane(&self, cx: &App) -> AnyElement {
        let cfg = self.store.read(cx).prefs();
        let active_mode = (cfg.scroll_vertical, cfg.rtl_layout && !cfg.scroll_vertical);
        let mode_btn = |id: &'static str, title: &'static str, target: (bool, bool)| {
            let st = self.store.clone();
            chip_button(id, title, active_mode == target).on_click(move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| {
                        p.scroll_vertical = target.0;
                        if !target.0 {
                            p.rtl_layout = target.1;
                        }
                    });
                });
            })
        };

        let mode_row = setting_row(
            "Default reading mode",
            "Layout used when opening a chapter; press V while reading to switch.".into(),
            div()
                .child(mode_btn("mode-ltr", "Left to right", (false, false)))
                .child(mode_btn("mode-rtl", "Right to left", (false, true)))
                .child(mode_btn("mode-vertical", "Webtoon", (true, false))),
        );

        let st_detect = self.store.clone();
        let detect_row = prefs_toggle_row(
            "pref-detect-mode",
            "Auto-detect reader mode",
            "Automatically switch to Webtoon mode for long-strip manhwa and manhua.",
            cfg.detect_reader_mode,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_detect.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.detect_reader_mode = !p.detect_reader_mode);
            });
        });

        let st_gaps = self.store.clone();
        let gaps_row = prefs_toggle_row(
            "pref-webtoon-gaps",
            "Webtoon page gaps",
            "Insert spacing between pages in Webtoon vertical scroll mode.",
            cfg.webtoon_gaps,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_gaps.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.webtoon_gaps = !p.webtoon_gaps);
            });
        });

        let st_nums = self.store.clone();
        let nums_row = prefs_toggle_row(
            "pref-page-nums",
            "Show page numbers",
            "Display current page position in the reader overlay.",
            !cfg.hide_page_number,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_nums.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.hide_page_number = !p.hide_page_number);
            });
        });

        let st_toast = self.store.clone();
        let toast_row = prefs_toggle_row(
            "pref-ch-toast",
            "Chapter change popup",
            "Briefly show the chapter title when transitioning between chapters.",
            cfg.chapter_change_toast,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_toast.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.chapter_change_toast = !p.chapter_change_toast);
            });
        });

        let st_inv = self.store.clone();
        let inv_row = prefs_toggle_row(
            "pref-invert-nav",
            "Invert navigation controls",
            "Swap left/right and up/down keyboard page-turn directions.",
            cfg.invert_nav_keys,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            st_inv.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.invert_nav_keys = !p.invert_nav_keys);
            });
        });

        let st_fs = self.store.clone();
        let fs_row = prefs_toggle_row(
            "pref-fullscreen",
            "Fullscreen mode",
            "Enter fullscreen automatically when opening a chapter (press F to toggle).",
            cfg.auto_fullscreen,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_fs.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.auto_fullscreen = !p.auto_fullscreen);
            });
        });

        let preload = cfg.preload_pages.unwrap_or(6);
        let preload_presets: [(u8, &'static str); 4] = [
            (0, "Off"),
            (2, "Low (2)"),
            (6, "Normal (6)"),
            (10, "High (10)"),
        ];
        let preload_chips = preload_presets.map(|(n, label)| {
            let st = self.store.clone();
            chip_button(("preload", n as usize), label, preload == n).on_click(move |_, _, cx| {
                st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.preload_pages = Some(n)));
            })
        });
        let preload_row = setting_row(
            "Content preloading",
            "Number of upcoming pages fetched ahead in the background while reading.".into(),
            div().children(preload_chips),
        )
        .border_b_0();

        let reader_bg = cfg.reader_bg;
        let bg_chips = [
            (crate::store::ReaderBg::Default, "Default"),
            (crate::store::ReaderBg::Black, "OLED Black"),
            (crate::store::ReaderBg::Sepia, "Sepia"),
            (crate::store::ReaderBg::White, "White"),
        ]
        .map(|(bg, label)| {
            let st = self.store.clone();
            chip_button(("reader-bg", bg as usize), label, reader_bg == bg).on_click(
                move |_, _, cx| {
                    st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.reader_bg = bg));
                },
            )
        });
        let bg_row = setting_row(
            "Reader background",
            "Canvas color behind manga pages (ported from Kuroha Android).".into(),
            div().children(bg_chips),
        );

        let zoom_out = cfg.webtoon_zoom_out;
        let zoom_chips = [
            (0u8, "Full (0%)"),
            (10, "10%"),
            (20, "20%"),
            (30, "30%"),
        ]
        .map(|(pct, label)| {
            let st = self.store.clone();
            chip_button(("wt-zoom", pct as usize), label, zoom_out == pct).on_click(
                move |_, _, cx| {
                    st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.webtoon_zoom_out = pct));
                },
            )
        });
        let zoom_row = setting_row(
            "Webtoon side margins",
            "Add horizontal padding in vertical scroll mode for comfortable ultrawide reading."
                .into(),
            div().children(zoom_chips),
        );

        let dim_pct = cfg.reader_dim_percent;
        let dim_chips = [
            (0u8, "Off"),
            (20, "20%"),
            (40, "40%"),
            (60, "60%"),
        ]
        .map(|(pct, label)| {
            let st = self.store.clone();
            chip_button(("reader-dim", pct as usize), label, dim_pct == pct).on_click(
                move |_, _, cx| {
                    st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.reader_dim_percent = pct));
                },
            )
        });
        let dim_row = setting_row(
            "Night dimming",
            "Darken manga pages for comfortable late-night reading.".into(),
            div().children(dim_chips),
        );

        let st_warm = self.store.clone();
        let warm_row = prefs_toggle_row(
            "pref-warm-tint",
            "Warm eye-care tint",
            "Apply a subtle amber filter over reader pages to reduce blue light.",
            cfg.reader_warm_tint,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_warm.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.reader_warm_tint = !p.reader_warm_tint);
            });
        });

        let scroll_speed = cfg.webtoon_scroll_speed;
        let speed_chips = [
            (80u8, "Gentle"),
            (100, "Standard"),
            (140, "Fast"),
        ]
        .map(|(px_val, label)| {
            let st = self.store.clone();
            chip_button(("wt-speed", px_val as usize), label, scroll_speed == px_val).on_click(
                move |_, _, cx| {
                    st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.webtoon_scroll_speed = px_val));
                },
            )
        });
        let scroll_speed_row = setting_row(
            "Webtoon scroll speed",
            "Distance scrolled per wheel notch in Webtoon reader mode.".into(),
            div().children(speed_chips),
        );

        let cur_filter = self.store.read(cx).prefs().reader_color_filter.clone();
        let store_flt = self.store.clone();
        let filter_presets = [
            ("none", "None"),
            ("grayscale", "Grayscale"),
            ("invert", "Invert"),
            ("sepia", "Sepia"),
            ("warm_amber", "Amber"),
            ("cool_blue", "Cool"),
        ];
        let filter_chips = div().flex().flex_wrap().gap(u(6.0)).children(
            filter_presets.into_iter().enumerate().map(|(ix, (key, label))| {
                let active = cur_filter == key;
                let st = store_flt.clone();
                let k = key.to_string();
                chip_button(("reader-flt", ix), label, active).on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.reader_color_filter = k.clone()));
                })
            }),
        );
        let filter_row = setting_row(
            "Color filter preset",
            "Tint or tone overlay applied over reader pages".into(),
            filter_chips,
        );

        div()
            .child(section_card(
                "Pages",
                vec![
                    mode_row.into_any_element(),
                    detect_row.into_any_element(),
                    gaps_row.into_any_element(),
                    zoom_row.into_any_element(),
                    nums_row.into_any_element(),
                    toast_row.into_any_element(),
                ],
            ))
            .child(section_card(
                "Display & Color Filter",
                vec![
                    bg_row.into_any_element(),
                    dim_row.into_any_element(),
                    warm_row.into_any_element(),
                    filter_row.into_any_element(),
                ],
            ))
            .child(section_card(
                "Controls & Screen",
                vec![
                    inv_row.into_any_element(),
                    scroll_speed_row.into_any_element(),
                    fs_row.into_any_element(),
                ],
            ))
            .child(section_card("Performance", vec![preload_row.into_any_element()]))
            .into_any_element()
    }

    fn render_downloads_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let (auto_dl, auto_clear_read, dl_slowdown, has_custom_dir, dl_format) = {
            let p = self.store.read(cx).prefs();
            (
                p.auto_download,
                p.auto_clear_read_downloads,
                p.download_slowdown,
                !p.download_dir.is_empty(),
                p.download_format,
            )
        };
        let dl_folder = crate::downloads::dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default();

        let st_auto = self.store.clone();
        let dl_auto_row = prefs_toggle_row(
            "pref-auto-dl",
            "Download new chapters",
            format!("Automatically save newly released chapters to {dl_folder}"),
            auto_dl,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            st_auto.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.auto_download = !p.auto_download);
            });
        });

        let format_btn =
            |id: &'static str, label: &'static str, fmt: crate::downloads::ArchiveFormat| {
                let store = self.store.clone();
                chip_button(id, label, dl_format == fmt).on_click(move |_, _, cx| {
                    update_download_prefs(&store, cx, |p| p.download_format = fmt);
                })
            };

        let location_row = setting_row(
            "Downloads directory",
            format!("{dl_folder}. Existing downloaded chapters stay where they are."),
            div()
                .child(
                    chip_button("folder-change", "Change", false)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_download_folder(cx))),
                )
                .children(has_custom_dir.then(|| {
                    let store = self.store.clone();
                    chip_button("folder-reset", "Default", false).on_click(move |_, _, cx| {
                        update_download_prefs(&store, cx, |p| p.download_dir.clear());
                    })
                })),
        )
        .border_t_1();

        let format_row = setting_row(
            "Download format",
            "Folder of images for fast direct reads, or CBZ for a single portable archive per chapter.".into(),
            div()
                .child(format_btn(
                    "format-pages",
                    "Image folder",
                    crate::downloads::ArchiveFormat::Pages,
                ))
                .child(format_btn(
                    "format-cbz",
                    "CBZ archive",
                    crate::downloads::ArchiveFormat::Cbz,
                )),
        )
        .border_b_0();

        let st_clear = self.store.clone();
        let clear_read_row = prefs_toggle_row(
            "pref-clear-read",
            "Delete read chapters automatically",
            "Remove locally downloaded chapters once marked read to save disk space.",
            auto_clear_read,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_clear.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| {
                    p.auto_clear_read_downloads = !p.auto_clear_read_downloads;
                });
            });
        });

        let st_slow = self.store.clone();
        let slowdown_row = prefs_toggle_row(
            "pref-dl-slowdown",
            "Throttle downloads",
            "Pace chapter page requests to avoid IP rate limits or blocks.",
            dl_slowdown,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            st_slow.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.download_slowdown = !p.download_slowdown);
            });
        });

        let rebuild_row = setting_row(
            "Rebuild Downloads Index",
            "Rescan the local download folder and refresh saved offline chapters.".into(),
            div().child(
                chip_button(
                    "dl-rebuild-idx",
                    if self.downloads_rebuilt {
                        "Rebuilt"
                    } else {
                        "Rebuild"
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let prefs = this.store.read(cx).prefs();
                    crate::downloads::apply(&prefs.download_dir, prefs.download_format);
                    this.downloads_rebuilt = true;
                    cx.notify();
                })),
            ),
        )
        .border_t_1()
        .border_b_0();

        div()
            .child(section_card(
                "Downloads",
                vec![
                    dl_auto_row.into_any_element(),
                    location_row.into_any_element(),
                    format_row.into_any_element(),
                    clear_read_row.into_any_element(),
                    slowdown_row.into_any_element(),
                    rebuild_row.into_any_element(),
                ],
            ))
            .into_any_element()
    }

    fn render_privacy_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let (nsfw, discord_skip_nsfw, surprise_nsfw, incognito_nsfw, incognito_all) = {
            let p = self.store.read(cx).prefs();
            (
                p.nsfw,
                !p.discord_allow_nsfw,
                p.surprise_nsfw,
                p.incognito_nsfw,
                p.incognito_mode,
            )
        };
        let (lib_cnt, read_cnt, hist_cnt, shelf_cnt) = self.store.read(cx).reading_stats();
        let st_incog_all = self.store.clone();
        let incognito_all_row = prefs_toggle_row(
            "global-incognito",
            "Global Incognito mode",
            "Pause reading history and progress updates for all manga while enabled.",
            incognito_all,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            st_incog_all.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.incognito_mode = !p.incognito_mode);
            });
        });

        let stats_row = div()
            .w_full()
            .py(u(12.0))
            .border_t_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(u(13.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .child("Local reading statistics"),
            )
            .child(
                div()
                    .font_family(fonts::mono())
                    .text_size(u(12.0))
                    .text_color(crate::rgb(CLR_TEXT))
                    .child(format!(
                        "{lib_cnt} in library · {read_cnt} chapters read · {hist_cnt} in history · {shelf_cnt} shelves"
                    )),
            );

        let st_incog = self.store.clone();
        let incognito_row = div()
            .flex()
            .flex_col()
            .child(incognito_all_row)
            .child(
                prefs_toggle_row(
                    "nsfw-incognito",
                    "Incognito mode for NSFW manga",
                    "Do not record reading history when opening 18+ titles.",
                    incognito_nsfw,
                    false,
                    false,
                    true,
                )
                .on_click(move |_, _, cx| {
                    st_incog.update(cx, |s, cx| {
                        s.mutate_prefs(cx, |p| p.incognito_nsfw = !p.incognito_nsfw);
                    });
                }),
            )
            .child(stats_row);

        let store_for_discord_nsfw = self.store.clone();
        let discord_nsfw_row = prefs_toggle_row(
            "nsfw-discord",
            "Hide NSFW from Discord",
            "Do not broadcast adult titles to Discord Rich Presence.",
            discord_skip_nsfw,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            store_for_discord_nsfw.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.discord_allow_nsfw = !p.discord_allow_nsfw);
            });
        });

        let store_for_surprise_nsfw = self.store.clone();
        let surprise_nsfw_row = prefs_toggle_row(
            "nsfw-surprise",
            "Include NSFW in Surprise me",
            "Allow 18+ sources when picking a random series with Surprise me.",
            surprise_nsfw,
            false,
            false,
            true,
        )
        .on_click(move |_, _, cx| {
            store_for_surprise_nsfw.update(cx, |s, cx| {
                s.mutate_prefs(cx, |p| p.surprise_nsfw = !p.surprise_nsfw);
            });
        });

        let st_nsfw = self.store.clone();
        let nsfw_all_row = prefs_toggle_row(
            "nsfw-all",
            "Disable NSFW",
            "Hide all 18+ sources and adult titles across the app.",
            nsfw.all,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            st_nsfw.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.nsfw.all = !p.nsfw.all));
        });

        let nsfw_block = div()
            .w_full()
            .flex()
            .flex_col()
            .child(nsfw_all_row)
            .child(incognito_row)
            .child(discord_nsfw_row)
            .child(surprise_nsfw_row);

        let nsfw_note = div()
            .pt(u(10.0))
            .text_size(u(12.0))
            .text_color(crate::rgb(CLR_MUTED))
            .child("Uses repository-supplied content flags; unflagged sources remain visible.");

        let mut cards = vec![
            section_card(
                "Adult Content",
                vec![
                    nsfw_block.into_any_element(),
                    nsfw_note.into_any_element(),
                ],
            )
            .into_any_element(),
        ];

        if crate::update::current().is_some() {
            let store_read = self.store.read(cx);
            let check_on = !store_read.prefs().updates_off;
            let (found, note) = (store_read.update.clone(), store_read.update_note);
            let current_ver = crate::update::current()
                .map(|v| v.to_string())
                .unwrap_or_default();

            let status = match &found {
                Some(upd) => format!("Kuroha {} is available", upd.version),
                None if note.is_empty() => format!("Kuroha {current_ver} — up to date"),
                None => note.to_string(),
            };

            let st_upd = self.store.clone();
            let upd_toggle = prefs_toggle_row(
                "pref-updates",
                "Check for updates",
                "Look for a new Kuroha release on startup (at most once a day).",
                check_on,
                false,
                false,
                false,
            )
            .on_click(move |_, _, cx| {
                st_upd.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.updates_off = !p.updates_off);
                });
            });

            let store_chk = self.store.clone();
            let upd_status_row = div()
                .w_full()
                .pt(u(12.0))
                .border_t_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(fonts::mono())
                        .text_size(u(12.5))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(status),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap(u(8.0))
                        .children(found.map(|u| {
                            chip_button("update-download", "Download", true)
                                .on_click(move |_, _, cx| cx.open_url(&u.url))
                        }))
                        .child(
                            chip_button("update-check", "Check now", false).on_click(
                                move |_, _, cx| crate::update::check(store_chk.clone(), true, cx),
                            ),
                        ),
                );

            cards.push(
                section_card(
                    "App Updates",
                    vec![
                        upd_toggle.into_any_element(),
                        upd_status_row.into_any_element(),
                    ],
                )
                .into_any_element(),
            );
        }

        // Privacy App Lock (PIN)
        {
            let has_pin = !self.store.read(cx).prefs().app_lock_pin_hash.is_empty();
            let pin_msg = self.pin_msg.clone();
            let pin_row = div()
                .flex()
                .flex_col()
                .gap(u(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(10.0))
                        .child(div().flex_1().child(self.pin_setup_input.clone()))
                        .child(
                            chip_button("pin-save-btn", if has_pin { "Update PIN" } else { "Enable Lock" }, true)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let val = this.pin_setup_input.read(cx).text.trim().to_string();
                                    if val.len() < 4 {
                                        this.pin_msg = "PIN must be at least 4 characters.".into();
                                    } else {
                                        let h = crate::store::hash_app_pin(&val);
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.app_lock_pin_hash = h.clone());
                                        });
                                        this.pin_setup_input.update(cx, |i, cx| {
                                            i.text.clear();
                                            cx.notify();
                                        });
                                        this.pin_msg = "App Lock PIN saved. Kuroha will prompt on next launch.".into();
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(has_pin, |d| {
                            d.child(
                                chip_button("pin-clear-btn", "Disable Lock", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.app_lock_pin_hash.clear());
                                        });
                                        this.pin_msg = "App Lock disabled.".into();
                                        cx.notify();
                                    }),
                                ),
                            )
                        }),
                )
                .when(!pin_msg.is_empty(), |d| {
                    d.child(div().text_size(u(12.5)).text_color(rgb(CLR_MUTED)).child(pin_msg))
                });
            cards.push(
                section_card(
                    if has_pin { "App Lock (Enabled)" } else { "App Lock" },
                    vec![pin_row.into_any_element()],
                )
                .into_any_element(),
            );
        }

        div().children(cards).into_any_element()
    }

    fn render_storage_network_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let cover_row = setting_row(
            "Thumbnail cache",
            "Cover thumbnails are cached for a week so sources aren’t re-queried. Clear to re-fetch covers.".into(),
            div().child(
                chip_button(
                    "covers-clear",
                    if self.covers_cleared { "Cleared" } else { "Clear" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    crate::covers::clear_cache();
                    this.covers_cleared = true;
                    cx.notify();
                })),
            ),
        );

        let active_cap = self.store.read(cx).page_cache_limit_mb();
        let cap_buttons = crate::page_cache::CACHE_PRESETS_MB.map(|mb| {
            let label = if mb >= 1024 {
                format!("{} GB", mb / 1024)
            } else {
                format!("{mb} MB")
            };
            let store = self.store.clone();
            chip_button(("page-cap", mb as usize), "", mb == active_cap)
                .child(label)
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.save_page_cache_mb(mb, cx)))
        });

        let page_row = setting_row(
            "Page cache",
            "Decoded reader pages are cached on disk up to this limit.".into(),
            div().children(cap_buttons).child(
                chip_button(
                    "pages-clear",
                    if self.pages_cleared { "Cleared" } else { "Clear" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    crate::page_cache::clear();
                    this.pages_cleared = true;
                    cx.notify();
                })),
            ),
        );

        let http_cache_row = setting_row(
            "Clear network cache",
            "Cached HTTP responses stored by the extension bridge.".into(),
            div().child(
                chip_button(
                    "http-cache-clear",
                    if self.http_cache_cleared { "Cleared" } else { "Clear" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let net_cache = crate::resolve_data_dir().join("host/cache/network");
                    let _ = std::fs::remove_dir_all(&net_cache);
                    this.http_cache_cleared = true;
                    cx.notify();
                })),
            ),
        );

        let cookies_row = setting_row(
            "Cookies & site sessions",
            "Clear stored source cookies and user-agent overrides. Active source logins will be reset.".into(),
            div().child(
                chip_button(
                    "cookies-clear",
                    if self.cookies_cleared { "Cleared" } else { "Clear" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let files_dir = crate::resolve_data_dir().join("host/files");
                    let _ = std::fs::remove_file(files_dir.join("cookies.txt"));
                    let _ = std::fs::remove_file(files_dir.join("useragents.txt"));
                    this.cookies_cleared = true;
                    cx.notify();
                })),
            ),
        )
        .border_b_0();

        let solver_row = div()
            .w_full()
            .py(u(10.0))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .text_size(u(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Challenge solver"),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Optional FlareSolverr or Byparr address used before opening the browser view."),
                    ),
            )
            .child(div().flex_none().w(u(280.0)).child(self.solver_input.clone()));

        let chosen_mb = self.store.read(cx).prefs().host_heap_mb;
        let auto_mb = crate::host::detect_heap_mb();
        let effective_mb = chosen_mb.unwrap_or(auto_mb);
        let needs_restart = crate::host::ACTIVE_HEAP_MB
            .get()
            .is_some_and(|m| *m != effective_mb);

        let heap_btn = |id: (&'static str, usize), label: String, val: Option<u32>| {
            let store = self.store.clone();
            chip_button(id, "", chosen_mb == val)
                .child(label)
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.host_heap_mb = val));
                })
        };

        let heap_chips: Vec<_> =
            std::iter::once(heap_btn(("heap", 0), format!("Auto · {auto_mb} MB"), None))
                .chain(
                    crate::host::HEAP_PRESETS_MB
                        .map(|mb| heap_btn(("heap", mb as usize), format!("{mb} MB"), Some(mb))),
                )
                .collect();

        let heap_row = div()
            .w_full()
            .pt(u(14.0))
            .border_t_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .text_size(u(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Extension memory"),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Memory limit allocated to extension workers."),
                    )
                    .when(needs_restart, |d| {
                        d.child(
                            div()
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child("Restart Kuroha to apply"),
                        )
                    }),
            )
            .child(div().flex_none().flex().gap(u(6.0)).children(heap_chips));

        let active_engine = self.store.read(cx).prefs().source_engine;
        let jvm_running = self.registry.read(cx).host().is_jvm_running();

        let mut runtime_rows = vec![solver_row.into_any_element()];
        if active_engine.uses_jvm() || jvm_running {
            runtime_rows.push(heap_row.into_any_element());
        }

        div()
            .child(section_card(
                "Storage & Data Cleanup",
                vec![
                    cover_row.into_any_element(),
                    page_row.into_any_element(),
                    http_cache_row.into_any_element(),
                    cookies_row.into_any_element(),
                ],
            ))
            .child(section_card("Network & Runtime", runtime_rows))
            .into_any_element()
    }

    fn render_sync_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let tracker_rows = crate::track::ALL_SERVICES
            .into_iter()
            .filter(|t| crate::track::is_configured(*t))
            .map(|tracker| {
                let username = self.store.read(cx).login(tracker).map(|l| l.user.clone());
                let busy = self.pending_tracker == Some(tracker);
                let status = match &username {
                    Some(name) => format!("Connected: {name}"),
                    None if busy && crate::track::requires_password_auth(tracker) => "Signing in…".into(),
                    None if busy => "Awaiting browser callback…".into(),
                    None => "Disconnected".into(),
                };

                let auth_btn = match username {
                    Some(_) => chip_button(("tracker-out", tracker as usize), "Sign out", false)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.store_tracker_login(tracker, None, cx));
                        })),
                    None => chip_button(("tracker-in", tracker as usize), "Sign in", true)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if crate::track::requires_password_auth(tracker) {
                                this.password_tracker = Some(tracker);
                                this.tracker_msg.clear();
                                let hint = if tracker == crate::track::SVC_KITSU {
                                    "Email"
                                } else {
                                    "Username"
                                };
                                this.user_input.update(cx, |i, cx| {
                                    i.placeholder = hint.into();
                                    i.focus(window, cx);
                                });
                                cx.notify();
                            } else {
                                this.start_oauth_login(tracker, cx);
                            }
                        })),
                };

                let login_form = (self.password_tracker == Some(tracker) && username.is_none())
                    .then(|| {
                        div()
                            .pb(u(12.0))
                            .flex()
                            .items_center()
                            .gap(u(10.0))
                            .child(div().flex_1().min_w_0().child(self.user_input.clone()))
                            .child(div().flex_1().min_w_0().child(self.pass_input.clone()))
                            .child(
                                chip_button("tracker-submit", "Sign in", true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_password_login(cx);
                                    })),
                            )
                            .child(
                                chip_button("tracker-cancel", "Cancel", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.password_tracker = None;
                                        cx.notify();
                                    }),
                                ),
                            )
                    });

                div()
                    .border_b_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .child(
                        div()
                            .py(u(12.0))
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(u(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(crate::track::service_label(tracker)),
                            )
                            .child(
                                div()
                                    .font_family(fonts::mono())
                                    .text_size(u(12.0))
                                    .text_color(crate::rgb(CLR_FAINT))
                                    .child(status),
                            )
                            .child(auth_btn),
                    )
                    .children(login_form)
            });

        let tracking_card_body = div()
            .w_full()
            .border_t_1()
            .border_color(crate::rgb(CLR_RULE))
            .children(tracker_rows)
            .when(!self.tracker_msg.is_empty(), |d| {
                d.child(
                    div()
                        .pt(u(10.0))
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_ACCENT_FG))
                        .child(self.tracker_msg.clone()),
                )
            })
            .child(
                div()
                    .pt(u(10.0))
                    .text_size(u(12.5))
                    .text_color(crate::rgb(CLR_MUTED))
                    .child("Link a series from its page under Tracking. Chapters you read in Kuroha then count on your list there."),
            );

        let (sync_label, sync_err) = match &self.store.read(cx).sync_status {
            SyncState::Idle => (
                if self.store.read(cx).sync_account().key.is_empty() {
                    "Not set up".to_string()
                } else {
                    "Not synced yet".to_string()
                },
                false,
            ),
            SyncState::Syncing => ("Syncing…".to_string(), false),
            SyncState::Done(at) => (
                format!("Synced {}", crate::store::ago(*at, crate::store::epoch_ms())),
                false,
            ),
            SyncState::Failed(err) => (err.clone(), true),
        };

        let sync_body = div()
            .w_full()
            .py(u(14.0))
            .border_t_1()
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .flex_col()
            .gap(u(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(4.0))
                            .child(
                                div()
                                    .text_size(u(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Cloud Sync"),
                            )
                            .child(
                                div()
                                    .text_size(u(12.5))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child("Syncs library, shelves, and reading progress with your self-hosted sync server."),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(u(320.0))
                            .truncate()
                            .font_family(fonts::mono())
                            .text_size(u(12.0))
                            .text_color(crate::rgb(if sync_err { CLR_ACCENT_FG } else { CLR_FAINT }))
                            .child(sync_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .child(div().flex_1().min_w_0().child(self.sync_host.clone()))
                    .child(div().w(u(300.0)).child(self.sync_key.clone()))
                    .child(
                        chip_button("sync-now", "Sync now", true)
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_sync(cx))),
                    ),
            );

        let rpc_on = self.store.read(cx).prefs().discord_rpc;
        let st_rpc = self.store.clone();
        let discord_toggle_row = prefs_toggle_row(
            "pref-discord-rpc",
            "Show what I’m reading on Discord",
            "Broadcast current manga title and chapter via Discord Rich Presence.",
            rpc_on,
            false,
            false,
            false,
        )
        .on_click(move |_, _, cx| {
            let next = !rpc_on;
            st_rpc.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.discord_rpc = next));
            if !next {
                let _ = crate::discord::clear();
            }
        });

        let discord_app_row = div()
            .w_full()
            .py(u(12.0))
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .text_size(u(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Discord Application ID"),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Application ID used to connect to the local Discord IPC socket."),
                    ),
            )
            .child(div().flex_none().w(u(280.0)).child(self.discord_app_input.clone()));

        let (gd_email, gd_auto, gd_fav, gd_hist, gd_cat, gd_bm, gd_track, gd_src) = {
            let p = self.store.read(cx).prefs();
            (
                p.gdrive_email.clone(),
                p.gdrive_auto_sync_mins,
                p.gdrive_sync_favourites,
                p.gdrive_sync_history,
                p.gdrive_sync_categories,
                p.gdrive_sync_bookmarks,
                p.gdrive_sync_tracking,
                p.gdrive_sync_sources,
            )
        };
        let gd_signed_in = !gd_email.is_empty();
        let (gd_status_label, gd_is_err) = match &self.store.read(cx).gdrive_status {
            SyncState::Idle => (
                if gd_signed_in {
                    format!("Connected: {gd_email}")
                } else {
                    "Not signed in".to_string()
                },
                false,
            ),
            SyncState::Syncing => ("Syncing with Google Drive…".to_string(), false),
            SyncState::Done(at) => (
                format!(
                    "{gd_email} · Synced {}",
                    crate::store::ago(*at, crate::store::epoch_ms())
                ),
                false,
            ),
            SyncState::Failed(err) => (err.clone(), true),
        };
        let gd_note = if !self.gdrive_msg.is_empty() {
            self.gdrive_msg.clone()
        } else {
            self.store.read(cx).gdrive_note.clone()
        };

        const GD_FREQ_OPTIONS: [(u32, &str, &str); 5] = [
            (0, "Manual", "Only when you click Sync now"),
            (1, "On change", "Syncs shortly after reading or edits"),
            (5, "Every 5 minutes", "Background check every 5 min"),
            (15, "Every 15 minutes", "Background check every 15 min"),
            (60, "Hourly", "Background check once per hour"),
        ];
        let gd_freq_label = GD_FREQ_OPTIONS
            .iter()
            .find(|(m, _, _)| *m == gd_auto)
            .map(|(_, l, _)| *l)
            .unwrap_or("Custom");

        let gd_freq_open = self.gdrive_freq_open;
        let gd_freq_trigger = div()
            .id("gd-freq-trigger")
            .h(u(32.0))
            .px(u(12.0))
            .rounded(u(8.0))
            .bg(crate::rgb(if gd_freq_open { CLR_HOVER } else { CLR_BG }))
            .border_1()
            .border_color(crate::rgb(if gd_freq_open { CLR_ACCENT } else { CLR_LINE }))
            .flex()
            .items_center()
            .gap(u(8.0))
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(CLR_HOVER)).border_color(crate::rgb(CLR_MUTED)))
            .child(
                div()
                    .text_size(u(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(crate::rgb(CLR_TEXT))
                    .child(gd_freq_label),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(13.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(
                        if gd_freq_open {
                            std::f32::consts::FRAC_PI_2
                        } else {
                            -std::f32::consts::FRAC_PI_2
                        },
                    ))),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let recently_closed = this
                    .gdrive_freq_closed_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(200));
                if this.gdrive_freq_open {
                    this.gdrive_freq_open = false;
                    this.gdrive_freq_closed_at = Some(Instant::now());
                } else if !recently_closed {
                    this.gdrive_freq_open = true;
                }
                cx.notify();
            }));

        let gd_freq_menu = div()
            .id("gd-freq-menu")
            .w(u(252.0))
            .p(u(4.0))
            .rounded(u(10.0))
            .bg(crate::rgb(CLR_SURFACE))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.45),
                offset: point(u(0.0), u(8.0)),
                blur_radius: u(24.0),
                spread_radius: u(0.0),
                inset: false,
            }])
            .flex()
            .flex_col()
            .gap(u(2.0))
            .children(GD_FREQ_OPTIONS.into_iter().map(|(mins, label, hint)| {
                let active = gd_auto == mins;
                div()
                    .id(("gd-auto", mins as usize))
                    .px(u(10.0))
                    .py(u(7.0))
                    .rounded(u(6.0))
                    .cursor_pointer()
                    .when(active, |d| d.bg(crate::rgb(CLR_HOVER)))
                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(1.0))
                            .child(
                                div()
                                    .text_size(u(13.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(crate::rgb(if active {
                                        CLR_ACCENT_FG
                                    } else {
                                        CLR_TEXT
                                    }))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(u(11.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(hint),
                            ),
                    )
                    .when(active, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(u(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child("✓"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_prefs(cx, |p| p.gdrive_auto_sync_mins = mins);
                        });
                        this.gdrive_freq_open = false;
                        this.gdrive_freq_closed_at = Some(Instant::now());
                        cx.notify();
                    }))
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.gdrive_freq_open = false;
                this.gdrive_freq_closed_at = Some(Instant::now());
                cx.notify();
            }));

        let gd_freq_picker = div().relative().child(gd_freq_trigger).when(gd_freq_open, |d| {
            d.child(gpui::deferred(gd_freq_menu.absolute().top(u(38.0)).right_0()).with_priority(2))
        });

        let gd_content_chips = [
            ("gd-fav", "Library", gd_fav, 0usize),
            ("gd-hist", "History", gd_hist, 1usize),
            ("gd-cat", "Categories", gd_cat, 2usize),
            ("gd-bm", "Bookmarks", gd_bm, 3usize),
            ("gd-track", "Tracking", gd_track, 4usize),
            ("gd-src", "Sources", gd_src, 5usize),
        ]
        .map(|(id, label, active, idx)| {
            let st = self.store.clone();
            chip_button(id, label, active).on_click(move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| match idx {
                        0 => p.gdrive_sync_favourites = !p.gdrive_sync_favourites,
                        1 => p.gdrive_sync_history = !p.gdrive_sync_history,
                        2 => p.gdrive_sync_categories = !p.gdrive_sync_categories,
                        3 => p.gdrive_sync_bookmarks = !p.gdrive_sync_bookmarks,
                        4 => p.gdrive_sync_tracking = !p.gdrive_sync_tracking,
                        _ => p.gdrive_sync_sources = !p.gdrive_sync_sources,
                    });
                });
            })
        });

        let gdrive_body = div()
            .w_full()
            .py(u(14.0))
            .border_t_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .flex_col()
            .gap(u(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(3.0))
                            .child(
                                div()
                                    .text_size(u(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(crate::rgb(if gd_is_err {
                                        crate::DANGER
                                    } else {
                                        CLR_TEXT
                                    }))
                                    .child(gd_status_label),
                            )
                            .child(
                                div()
                                    .text_size(u(12.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child("Uses the same Google Drive appDataFolder & schema v3 replicas as Kuroha Android."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(8.0))
                            .when(!gd_signed_in, |d| {
                                d.child(
                                    chip_button(
                                        "gd-signin",
                                        if self.gdrive_auth_busy {
                                            "Waiting for browser…"
                                        } else {
                                            "Sign in with Google"
                                        },
                                        true,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_gdrive_signin(cx);
                                    })),
                                )
                            })
                            .when(gd_signed_in, |d| {
                                d.child(
                                    chip_button("gd-sync-now", "Sync now", true).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.trigger_gdrive_sync(true, cx);
                                        }),
                                    ),
                                )
                                .child(
                                    chip_button("gd-clear", "Clear cloud", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.clear_gdrive_cloud(cx);
                                        }),
                                    ),
                                )
                                .child(
                                    chip_button("gd-signout", "Sign out", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.signout_gdrive(cx);
                                        }),
                                    ),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(u(13.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Sync content"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .items_center()
                            .gap(u(6.0))
                            .children(gd_content_chips),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(u(13.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Sync frequency"),
                    )
                    .child(gd_freq_picker),
            )
            .when(!gd_note.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_ACCENT_FG))
                        .child(gd_note),
                )
            });

        div()
            .child(section_card(
                "Google Drive Sync (Cross-Platform)",
                vec![gdrive_body.into_any_element()],
            ))
            .child(section_card("Tracking", vec![tracking_card_body.into_any_element()]))
            .child(section_card(
                "Discord",
                vec![
                    discord_toggle_row.into_any_element(),
                    discord_app_row.into_any_element(),
                ],
            ))
            .child(section_card("SyncYomi (Self-Hosted)", vec![sync_body.into_any_element()]))
            .into_any_element()
    }

    fn render_backups_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let backup_body = div()
            .w_full()
            .py(u(14.0))
            .border_t_1()
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .text_size(u(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Backup & restore"),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Create or restore a .tachibk snapshot of your library, shelves, reading progress, and trackers."),
                    )
                    .when(!self.backup_msg.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child(self.backup_msg.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.0))
                    .child(
                        chip_button("backup-export", "Create backup", false)
                            .on_click(cx.listener(|this, _, _, cx| this.write_backup_archive(cx))),
                    )
                    .child(
                        chip_button("backup-import", "Restore", false)
                            .on_click(cx.listener(|this, _, _, cx| this.load_backup_archive(cx))),
                    ),
            );

        let dismissed_count = self.store.read(cx).prefs().dismissed_explore.len();
        let explore_row = setting_row(
            "Dismissed Explore titles",
            format!("{dismissed_count} title(s) marked Not Interested in Explore. Reset to show them again."),
            div().child(
                chip_button(
                    "explore-reset",
                    if self.explore_reset { "Reset" } else { "Clear list" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_prefs(cx, |p| p.dismissed_explore.clear());
                    });
                    this.explore_reset = true;
                    cx.notify();
                })),
            ),
        )
        .border_t_1();

        div()
            .child(section_card("Backup & Restore", vec![backup_body.into_any_element()]))
            .child(section_card("Explore Data", vec![explore_row.into_any_element()]))
            .into_any_element()
    }

    fn render_novels_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.store.read(cx).prefs().clone();
        let store_f = self.store.clone();
        let font_row = setting_row(
            "Typeface",
            "Default reading typeface for light novels and EPUB books".into(),
            div().flex().flex_wrap().gap(u(6.0)).children(
                [("serif", "Serif"), ("sans", "Sans"), ("mono", "Mono")]
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (k, label))| {
                        let st = store_f.clone();
                        let val = k.to_string();
                        chip_button(("nov-font", ix), label, p.novel_font_family == k).on_click(
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.novel_font_family = val.clone())
                                });
                            },
                        )
                    }),
            ),
        );

        let store_sz = self.store.clone();
        let size_row = setting_row(
            "Font size",
            "Base text size in pixels inside the novel reader".into(),
            div().flex().flex_wrap().gap(u(6.0)).children(
                [14u8, 16, 18, 20, 22, 26].into_iter().enumerate().map(|(ix, sz)| {
                    let st = store_sz.clone();
                    chip_button(("nov-sz", ix), format!("{sz}px"), p.novel_font_size == sz).on_click(
                        move |_, _, cx| {
                            st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.novel_font_size = sz));
                        },
                    )
                }),
            ),
        );

        let store_lh = self.store.clone();
        let lh_row = setting_row(
            "Line spacing",
            "Vertical breathing room between lines of novel text".into(),
            div().flex().flex_wrap().gap(u(6.0)).children(
                [(140u8, "Compact"), (165, "Comfortable"), (190, "Relaxed")]
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (lh, label))| {
                        let st = store_lh.clone();
                        chip_button(("nov-lh", ix), label, p.novel_line_height == lh).on_click(
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.novel_line_height = lh)
                                });
                            },
                        )
                    }),
            ),
        );

        let store_th = self.store.clone();
        let theme_row = setting_row(
            "Reader theme",
            "Paper, Sepia, Dark, OLED, or match your active Kuroha palette".into(),
            div().flex().flex_wrap().gap(u(6.0)).children(
                [
                    ("app", "App"),
                    ("paper", "Paper"),
                    ("sepia", "Sepia"),
                    ("dark", "Dark"),
                    ("oled", "OLED"),
                ]
                .into_iter()
                .enumerate()
                .map(|(ix, (k, label))| {
                    let st = store_th.clone();
                    let val = k.to_string();
                    chip_button(("nov-th", ix), label, p.novel_theme == k).on_click(
                        move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                s.mutate_prefs(cx, |p| p.novel_theme = val.clone())
                            });
                        },
                    )
                }),
            ),
        );

        let store_bio = self.store.clone();
        let bionic_row = setting_row(
            "Bionic reading",
            "Emphasize word prefixes to guide eye movement across long chapters".into(),
            div().flex().gap(u(6.0)).children([
                chip_button("nov-bio-off", "Off", !p.novel_bionic).on_click({
                    let st = store_bio.clone();
                    move |_, _, cx| {
                        st.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.novel_bionic = false));
                    }
                }),
                chip_button("nov-bio-on", "On", p.novel_bionic).on_click(move |_, _, cx| {
                    store_bio.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.novel_bionic = true));
                }),
            ]),
        );

        let installed = crate::services::novel_addon::is_installed();
        let busy = self.addon_busy;
        let msg = self.addon_msg.clone();
        let engine_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(u(12.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .text_size(u(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(CLR_TEXT))
                            .child(if installed {
                                "Novel Engine Active"
                            } else {
                                "Novel Engine Not Installed"
                            }),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(rgb(CLR_MUTED))
                            .child(if installed {
                                "Rust + QuickJS LNReader v3 runtime & EPUB parser. Manage novel plugins in Extensions → Browse / Installed."
                            } else {
                                "Download the optional Rust + QuickJS novel engine to browse LNReader v3 extensions and read local EPUBs."
                            }),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(8.0))
                    .when(installed, |d| {
                        d.child(
                            chip_button("nov-open-reader", "Open Novels", true).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(OpenNovelsTab)),
                            ),
                        )
                        .child(
                            chip_button("nov-uninstall-engine", "Uninstall Engine", false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    match crate::services::novel_addon::uninstall() {
                                        Ok(()) => {
                                            this.addon_msg = "Novel engine uninstalled.".into();
                                        }
                                        Err(e) => {
                                            this.addon_msg = format!("Uninstall failed: {e}");
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!installed, |d| {
                        d.child(
                            chip_button(
                                "nov-install-engine",
                                if busy { "Installing…" } else { "Download & Install" },
                                true,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.addon_busy {
                                    return;
                                }
                                this.addon_busy = true;
                                this.addon_msg = "Downloading & verifying SHA-256…".into();
                                cx.notify();
                                cx.spawn(async move |view, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move {
                                            crate::services::novel_addon::download_and_install()
                                        })
                                        .await;
                                    let _ = view.update(cx, |this, cx| {
                                        this.addon_busy = false;
                                        match res {
                                            Ok(ver) => {
                                                this.addon_msg = format!("Installed novel engine {ver}.");
                                            }
                                            Err(e) => {
                                                this.addon_msg = format!("Install failed: {e}");
                                            }
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                        )
                    }),
            );

        let mut engine_rows = vec![engine_row.into_any_element()];
        if !msg.is_empty() {
            engine_rows.push(
                div()
                    .text_size(u(12.5))
                    .text_color(rgb(CLR_MUTED))
                    .child(msg)
                    .into_any_element(),
            );
        }

        div()
            .child(section_card(
                "Novel Reader Typography & Theme",
                vec![
                    font_row.into_any_element(),
                    size_row.into_any_element(),
                    lh_row.into_any_element(),
                    theme_row.into_any_element(),
                    bionic_row.into_any_element(),
                ],
            ))
            .child(section_card("Novel Engine", engine_rows))
            .into_any_element()
    }
}

impl Render for PreferencesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_rail = div()
            .w(u(crate::SUB_RAIL_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(4.0))
            .children(SettingsTab::ALL.into_iter().map(|(tab, icon, label)| {
                let idx = tab as usize;
                let active = idx == self.active_tab;
                div()
                    .id(("settings-tab", idx))
                    .relative()
                    .h(u(40.0))
                    .px(u(12.0))
                    .rounded(u(crate::R_MD))
                    .flex()
                    .items_center()
                    .gap(u(11.0))
                    .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
                    .when(active, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(u(8.0))
                                    .bottom(u(8.0))
                                    .w(u(2.5))
                                    .rounded_r(u(1.0))
                                    .bg(crate::rgb(CLR_ACCENT)),
                            )
                    })
                    .hover(|d| d.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                    .cursor_pointer()
                    .child(
                        gpui::svg()
                            .path(icon)
                            .flex_none()
                            .size(u(17.0))
                            .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED })),
                    )
                    .child(div().font_family(fonts::sans()).text_size(u(14.5)).child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = idx;
                        cx.notify();
                    }))
                    .into_any_element()
            }));

        let pane = match self.active_tab {
            0 => self.render_appearance_pane(cx),
            1 => self.render_reading_pane(cx),
            2 => self.render_novels_pane(cx),
            3 => self.render_downloads_pane(cx),
            4 => self.render_storage_network_pane(cx),
            5 => self.render_sync_pane(cx),
            6 => self.render_backups_pane(cx),
            _ => self.render_privacy_pane(cx),
        };

        crate::fixed_frame()
            .child(crate::screen_banner(
                "Settings",
                "Appearance, reader, downloads, storage, sync, backups and privacy",
                Vec::new(),
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(u(crate::SUB_RAIL_GAP))
                    .child(nav_rail)
                    .child(
                        div()
                            .id("settings-pane-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pb(u(crate::PAGE_BOTTOM))
                            .child(
                                div()
                                    .w_full()
                                    .child(pane)
                                    .with_animation(
                                        ("prefs-pane", self.active_tab),
                                        crate::snap_anim(),
                                        |d, t| d.pt(u(6.0 * (1.0 - t))).opacity(0.45 + 0.55 * t),
                                    ),
                            ),
                    ),
            )
    }
}

fn section_card(title: &'static str, rows: Vec<AnyElement>) -> gpui::Div {
    div()
        .w_full()
        .mb(u(16.0))
        .rounded(u(crate::R_LG))
        .border_1()
        .border_color(crate::rgb(CLR_LINE))
        .bg(crate::rgb(CLR_SURFACE))
        .shadow(crate::shadow_card())
        .p(u(18.0))
        .flex()
        .flex_col()
        .gap(u(10.0))
        .child(
            div()
                .font_family(fonts::mono())
                .text_size(u(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(crate::rgb(CLR_MUTED))
                .child(title.to_uppercase()),
        )
        .child(
            div()
                .w_full()
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(CLR_RULE))
                .px(u(14.0))
                .flex()
                .flex_col()
                .children(rows),
        )
}

fn setting_row(title: &'static str, note: String, controls: gpui::Div) -> gpui::Div {
    div()
        .w_full()
        .py(u(14.0))
        .border_b_1()
        .border_color(crate::rgb(CLR_RULE))
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(u(4.0))
                .child(
                    div()
                        .text_size(u(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(u(12.5))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(note),
                ),
        )
        .child(controls.flex_none().flex().gap(u(6.0)))
}

fn update_download_prefs(store: &Entity<LibraryStore>, cx: &mut App, f: impl FnOnce(&mut AppPrefs)) {
    store.update(cx, |s, cx| s.mutate_prefs(cx, f));
    let prefs = store.read(cx).prefs();
    crate::downloads::apply(&prefs.download_dir, prefs.download_format);
}

fn prefs_toggle_row(
    id: impl Into<gpui::ElementId>,
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    on: bool,
    locked: bool,
    compact: bool,
    top_divider: bool,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = title.into();
    let knob_key = label.clone();
    let sub: SharedString = note.into();
    div()
        .id(id)
        .w_full()
        .py(u(if compact { 10.0 } else { 14.0 }))
        .when(top_divider, |d| {
            d.border_t_1().border_color(crate::rgb(CLR_RULE))
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(u(16.0))
        .when(locked, |d| d.opacity(0.45))
        .when(!locked, |d| d.cursor_pointer())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(u(2.0))
                .child(
                    div()
                        .text_size(u(if compact { 13.0 } else { 14.0 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(label),
                )
                .when(!sub.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(u(if compact { 11.5 } else { 12.5 }))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(sub),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .relative()
                .w(u(42.0))
                .h(u(24.0))
                .rounded_full()
                .border_1()
                .border_color(crate::rgb(if on { CLR_ACCENT } else { CLR_LINE }))
                .bg(crate::rgb(if on { CLR_ACCENT } else { CLR_BG }))
                .child(
                    div()
                        .absolute()
                        .rounded_full()
                        .bg(crate::rgb(if on { CLR_BG } else { CLR_MUTED }))
                        .with_animation(
                            SharedString::from(format!("pv-knob-{knob_key}-{on}")),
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
}
