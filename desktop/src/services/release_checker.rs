//! GitHub release checker and update notification banner.

use crate::store::{LibraryStore, epoch_ms};
use crate::{CLR_ACCENT, CLR_ACCENT_FG, CLR_FAINT, CLR_LINE, CLR_MUTED, R_LG, CLR_SURFACE, CLR_TEXT, u};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use semver::Version;
use serde::Deserialize;
use std::time::Duration;

const RELEASE_API: &str = "https://api.github.com/repos/xrnix/Kuroha-desktop/releases/latest";
const RELEASES_PREFIX: &str = "https://github.com/xrnix/Kuroha-desktop/";
const DAILY_MS: i64 = 86_400_000;

#[derive(Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub url: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
}

pub fn current() -> Option<Version> {
    option_env!("KUROHA_VERSION").and_then(parse_tag)
}

fn parse_tag(raw: &str) -> Option<Version> {
    Version::parse(raw.trim().trim_start_matches('v')).ok()
}

fn host_target() -> &'static str {
    use std::env::consts::{ARCH, OS};
    match (OS, ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", _) => "macos-x64",
        ("windows", "aarch64") => "windows-arm64",
        ("windows", _) => "windows-x64",
        (_, "aarch64") => "linux-arm64",
        _ => "linux-x64",
    }
}

fn match_newer_release(rel: &GithubRelease, cur: &Version, target: &str) -> Option<ReleaseInfo> {
    let parsed = parse_tag(&rel.tag_name)?;
    let asset_prefix = format!("kuroha-{target}.");
    let has_archive = rel.assets.iter().any(|item| item.name.starts_with(&asset_prefix));
    if parsed > *cur && has_archive && rel.html_url.starts_with(RELEASES_PREFIX) {
        Some(ReleaseInfo { version: parsed.to_string(), url: rel.html_url.clone() })
    } else {
        None
    }
}

fn query_latest_release() -> Result<GithubRelease, String> {
    let client = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .build(),
    );
    let mut resp = client
        .get(RELEASE_API)
        .header("User-Agent", "kuroha-reader")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| err.to_string())?;
    let raw = resp.body_mut().read_to_string().map_err(|err| err.to_string())?;
    serde_json::from_str(&raw).map_err(|err| err.to_string())
}

pub fn check(store: Entity<LibraryStore>, force: bool, cx: &mut App) {
    let Some(installed) = current() else { return };
    let (disabled, prev_ts) = {
        let p = store.read(cx).prefs();
        (p.updates_off, p.last_update_check)
    };
    if !force && (disabled || epoch_ms() - prev_ts < DAILY_MS) {
        return;
    }

    store.update(cx, |st, cx| {
        st.update_note = "Checking…";
        cx.notify();
    });

    cx.spawn(async move |cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                query_latest_release().map(|r| match_newer_release(&r, &installed, host_target()))
            })
            .await;

        store.update(cx, |s, cx| match res {
            Ok(found) => {
                s.update_note = if found.is_some() { "" } else { "Latest version installed." };
                s.update = found;
                s.mutate_prefs(cx, |p| p.last_update_check = epoch_ms());
            }
            Err(err) => {
                eprintln!("update check: {err}");
                s.update_note = "Update check failed; retry later.";
                cx.notify();
            }
        });
    })
    .detach();
}

pub fn pending(s: &LibraryStore) -> Option<ReleaseInfo> {
    s.update
        .clone()
        .filter(|u| u.version != s.prefs().dismissed_update)
}

pub struct NoticeBanner {
    store: Entity<LibraryStore>,
    _sub: Subscription,
}

impl NoticeBanner {
    pub fn new(store: Entity<LibraryStore>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _sub: sub }
    }
}

impl Render for NoticeBanner {
    #[allow(refining_impl_trait)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(upd) = pending(self.store.read(cx)) else {
            return div().absolute().into_any_element();
        };
        let (ver, href) = (upd.version.clone(), upd.url);
        let store = self.store.clone();

        div()
            .id("update-banner")
            .occlude()
            .absolute()
            .bottom(u(22.0))
            .right(u(22.0))
            .h(u(40.0))
            .pl(u(14.0))
            .pr(u(6.0))
            .gap(u(12.0))
            .flex()
            .items_center()
            .rounded(u(R_LG))
            .bg(crate::surface_elevated())
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .shadow(crate::shadow_floating())
            .text_size(u(13.0))
            .text_color(crate::rgb(CLR_MUTED))
            .child(div().size(u(7.0)).rounded_full().bg(crate::rgb(CLR_ACCENT)).shadow(crate::shadow_accent_dot()))
            .child(
                div()
                    .flex()
                    .gap(u(4.0))
                    .child("Kuroha")
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(ver.clone()),
                    )
                    .child("available"),
            )
            .child(
                div()
                    .id("update-download")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(crate::rgb(CLR_ACCENT_FG))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Download")
                    .on_click(move |_, _, cx| cx.open_url(&href)),
            )
            .child(
                div()
                    .id("update-hide")
                    .ml(px(-4.0))
                    .size(u(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(u(6.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .cursor_pointer()
                    .hover(|s| s.bg(crate::rgb(crate::CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                    .child(crate::icon("icons/close.svg", 13.0))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| s.mutate_prefs(cx, |p| p.dismissed_update = ver.clone()))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_release(tag: &str, assets: &[&str]) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            html_url: format!("{RELEASES_PREFIX}releases/tag/{tag}"),
            assets: assets.iter().map(|n| GithubAsset { name: (*n).into() }).collect(),
        }
    }

    fn has_update(tag: &str, cur: &str, assets: &[&str]) -> bool {
        match_newer_release(&mk_release(tag, assets), &Version::parse(cur).unwrap(), "macos-arm64")
            .is_some()
    }

    #[test]
    fn test_semver_comparison_order() {
        let dmg = ["kuroha-macos-arm64.dmg"];
        assert!(has_update("v0.10.0", "0.2.0", &dmg));
        assert!(!has_update("v0.2.0", "0.2.0", &dmg));
        assert!(!has_update("v0.1.9", "0.2.0", &dmg));
        assert!(!has_update("v0.3.0-rc.1", "0.3.0", &dmg));
        assert!(has_update("v0.3.0", "0.3.0-rc.1", &dmg));
    }

    #[test]
    fn waits_for_this_platforms_build() {
        assert!(!has_update("v0.3.0", "0.2.0", &["kuroha-linux-x64.tar.gz"]));
        assert!(has_update("v0.3.0", "0.2.0", &["kuroha-macos-arm64.tar.gz"]));
    }

    #[test]
    fn rejects_links_off_the_repository() {
        let mut r = mk_release("v0.3.0", &["kuroha-macos-arm64.dmg"]);
        r.html_url = "https://example.com/v0.3.0".into();
        assert!(match_newer_release(&r, &Version::parse("0.2.0").unwrap(), "macos-arm64").is_none());
    }
}
