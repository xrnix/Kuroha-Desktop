use kuroha_sources::model::{Page, SearchFilters, SignedIndex};
use kuroha_sources::{MangaSource, SourceRegistry};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

const PUB_KEY: &str = "EG2W/egtclLiX7eOmdGYz5vf/HNIqqrIKDJIp6KAaqY=";
const STEP_TIMEOUT: Duration = Duration::from_secs(12);

fn fmt_ms(ms: u128) -> String {
    if ms >= 1000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        format!("{ms} ms")
    }
}

#[derive(Debug, Clone, Serialize)]
struct SourceReport {
    id: String,
    name: String,
    lang: String,
    engine: String,
    base_url: String,
    ok: bool,
    popular_ok: bool,
    listing_unique_ok: bool,
    latest_ok: bool,
    pagination_ok: bool,
    pagination_repeats: bool,
    cover_ok: bool,
    search_ok: bool,
    details_ok: bool,
    chapters_ok: bool,
    chapters_valid_ok: bool,
    pages_ok: bool,
    page_image_ok: bool,
    first_error: Option<String>,
    elapsed_ms: u128,
}

fn norm_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_lowercase()
}

fn is_bogus_chapter(ch: &kuroha_sources::model::Chapter, base_url: &str) -> bool {
    let u = norm_url(&ch.url);
    let b = norm_url(base_url);
    if u.is_empty() || u == b || u.starts_with('#') || u.starts_with("javascript:") {
        return true;
    }
    let bad_paths = [
        "/login", "/register", "/signup", "/bookmark", "/genre/", "/genres/",
        "/tag/", "/tags/", "/category/", "/author/", "/search", "/contact",
        "/dmca", "/privacy", "/terms", "/about", "/discord", "/faq",
        "/manga-list", "/popular", "/latest", "/history", "/profile",
    ];
    if bad_paths.iter().any(|p| u.contains(p)) {
        return true;
    }
    let name = ch.name.trim().to_lowercase();
    let bad_names = [
        "home", "login", "sign in", "register", "sign up", "bookmark",
        "bookmarks", "next", "prev", "previous", "manga list", "latest",
        "popular", "comments", "discord", "contact", "dmca", "privacy",
        "about", "search", "genres", "random", "filter",
    ];
    bad_names.iter().any(|bn| name == *bn)
}

async fn check_one(reg: &SourceRegistry, id: &str, verbose: bool) -> SourceReport {
    let start = Instant::now();
    let Some(src) = reg.instantiate(id) else {
        if verbose {
            println!("✗ Extension loading: {id} (not found)");
        }
        return SourceReport {
            id: id.to_string(),
            name: id.to_string(),
            lang: String::new(),
            engine: "missing".into(),
            base_url: String::new(),
            ok: false,
            popular_ok: false,
            listing_unique_ok: false,
            latest_ok: false,
            pagination_ok: false,
            pagination_repeats: false,
            cover_ok: false,
            search_ok: false,
            details_ok: false,
            chapters_ok: false,
            chapters_valid_ok: false,
            pages_ok: false,
            page_image_ok: false,
            first_error: Some("not found".into()),
            elapsed_ms: 0,
        };
    };
    let cfg = src.config();
    let engine_str = if cfg.script.is_some() {
        "quickjs".to_string()
    } else if cfg.declarative.is_some() {
        "declarative".to_string()
    } else {
        format!("{:?}", cfg.engine)
    };
    let mut rep = SourceReport {
        id: id.to_string(),
        name: cfg.name.clone(),
        lang: cfg.lang.clone(),
        engine: engine_str,
        base_url: cfg.base_url.clone(),
        ok: false,
        popular_ok: false,
        listing_unique_ok: false,
        latest_ok: false,
        pagination_ok: false,
        pagination_repeats: false,
        cover_ok: false,
        search_ok: false,
        details_ok: false,
        chapters_ok: false,
        chapters_valid_ok: false,
        pages_ok: false,
        page_image_ok: false,
        first_error: None,
        elapsed_ms: 0,
    };

    if verbose {
        println!("\n──────────────────────────────────────────────────────");
        println!("✓ Extension loading   {} ({}) [{}]", cfg.name, cfg.lang, id);
    }

    let mut set_err = |msg: String| {
        if rep.first_error.is_none() {
            rep.first_error = Some(msg);
        }
    };

    // 1. Popular listing
    let t0 = Instant::now();
    let popular = match tokio::time::timeout(STEP_TIMEOUT, src.popular(1)).await {
        Ok(Ok(list)) if !list.is_empty() => {
            rep.popular_ok = true;
            if verbose {
                println!(
                    "✓ Popular listing     {:>8}  ({} items, #1: {:?})",
                    fmt_ms(t0.elapsed().as_millis()),
                    list.len(),
                    list[0].title
                );
            }
            Some(list)
        }
        Ok(Ok(_)) => {
            set_err("popular: 0 items".into());
            if verbose {
                println!("✗ Popular listing     {:>8}  (0 items)", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
        Ok(Err(e)) => {
            set_err(format!("popular: {e}"));
            if verbose {
                println!("✗ Popular listing     {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
        Err(_) => {
            set_err("popular: timeout".into());
            if verbose {
                println!("✗ Popular listing     {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
    };

    let Some(pop_list) = popular else {
        rep.elapsed_ms = start.elapsed().as_millis();
        return rep;
    };

    // 1b. Listing uniqueness (catch repeated single manga or heavy duplicate cards)
    let p1_urls: std::collections::HashSet<String> =
        pop_list.iter().map(|m| norm_url(&m.url)).collect();
    let unique_ok = if pop_list.len() >= 2 {
        p1_urls.len() >= 2 && p1_urls.len() * 4 >= pop_list.len() * 3
    } else {
        true
    };
    rep.listing_unique_ok = unique_ok;
    if !unique_ok {
        set_err(format!(
            "listing_dupes: only {}/{} unique URLs in page 1",
            p1_urls.len(),
            pop_list.len()
        ));
        if verbose {
            println!(
                "✗ Listing uniqueness       —  (only {}/{} unique URLs in page 1)",
                p1_urls.len(),
                pop_list.len()
            );
        }
    }

    // 2. Latest listing
    let t0 = Instant::now();
    let latest_f = SearchFilters {
        sort: Some("latest".into()),
        ..Default::default()
    };
    if let Ok(Ok(list)) = tokio::time::timeout(STEP_TIMEOUT, src.search("", 1, &latest_f)).await {
        if !list.is_empty() {
            rep.latest_ok = true;
            if verbose {
                println!("✓ Latest listing      {:>8}  ({} items)", fmt_ms(t0.elapsed().as_millis()), list.len());
            }
        }
    }
    if !rep.latest_ok && verbose {
        println!("✗ Latest listing      {:>8}  (empty/err)", fmt_ms(t0.elapsed().as_millis()));
    }

    // 3. Pagination (page 2) — verify page 2 does NOT repeat page 1!
    let t0 = Instant::now();
    if let Ok(Ok(list)) = tokio::time::timeout(STEP_TIMEOUT, src.popular(2)).await {
        if !list.is_empty() {
            let p2_urls: std::collections::HashSet<String> =
                list.iter().map(|m| norm_url(&m.url)).collect();
            let overlap = p2_urls.iter().filter(|u| p1_urls.contains(*u)).count();
            let repeats = !p2_urls.is_empty() && overlap * 10 >= p2_urls.len() * 7;
            if repeats {
                rep.pagination_repeats = true;
                set_err(format!(
                    "pagination_repeats: page 2 overlaps {}/{} items with page 1",
                    overlap,
                    p2_urls.len()
                ));
                if verbose {
                    println!(
                        "✗ Pagination          {:>8}  (REPEATS page 1: {}/{} overlap)",
                        fmt_ms(t0.elapsed().as_millis()),
                        overlap,
                        p2_urls.len()
                    );
                }
            } else {
                rep.pagination_ok = true;
                if verbose {
                    println!(
                        "✓ Pagination          {:>8}  (page 2: {} items, {}/{} overlap)",
                        fmt_ms(t0.elapsed().as_millis()),
                        list.len(),
                        overlap,
                        p2_urls.len()
                    );
                }
            }
        }
    }
    if !rep.pagination_ok && !rep.pagination_repeats && verbose {
        println!("✗ Pagination          {:>8}  (empty/err)", fmt_ms(t0.elapsed().as_millis()));
    }

    // 4. Cover image (prefer listing cover, else fall back to details cover)
    let mut cover_target = pop_list.iter().find_map(|m| m.cover_url.clone());
    if cover_target.is_none() {
        for candidate in pop_list.iter().take(2) {
            if let Ok(Ok(d)) = tokio::time::timeout(STEP_TIMEOUT, src.details(&candidate.url)).await {
                if let Some(c) = d.cover_url {
                    cover_target = Some(c);
                    break;
                }
            }
        }
    }
    if let Some(cov) = cover_target {
        let t0 = Instant::now();
        let p = Page {
            index: 0,
            image_url: cov,
            referer: Some(cfg.base_url.clone()),
            headers: HashMap::new(),
        };
        match tokio::time::timeout(STEP_TIMEOUT, src.fetch_image(&p)).await {
            Ok(Ok(img)) => {
                rep.cover_ok = true;
                if verbose {
                    println!(
                        "✓ Cover image         {:>8}  ({:?}, {} KB)",
                        fmt_ms(t0.elapsed().as_millis()),
                        img.format,
                        img.bytes.len() / 1024
                    );
                }
            }
            Ok(Err(e)) => {
                set_err(format!("cover: {e}"));
                if verbose {
                    println!("✗ Cover image         {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
                }
            }
            Err(_) => {
                set_err("cover: timeout".into());
                if verbose {
                    println!("✗ Cover image         {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
                }
            }
        }
    } else {
        set_err("cover: missing cover_url".into());
        if verbose {
            println!("✗ Cover image              —  (no cover_url in listing)");
        }
    }

    // 5. Search (pick first clean alphabetic word from top title)
    let query_word = pop_list[0]
        .title
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| w.chars().count() >= 3 && w.chars().all(|c| c.is_alphabetic()))
        .unwrap_or("manga");
    let t0 = Instant::now();
    match tokio::time::timeout(STEP_TIMEOUT, src.search(query_word, 1, &SearchFilters::default())).await {
        Ok(Ok(list)) if !list.is_empty() => {
            rep.search_ok = true;
            if verbose {
                println!(
                    "✓ Search              {:>8}  (q={query_word:?} -> {} items)",
                    fmt_ms(t0.elapsed().as_millis()),
                    list.len()
                );
            }
        }
        Ok(Ok(_)) => {
            set_err(format!("search: 0 items for {query_word:?}"));
            if verbose {
                println!("✗ Search              {:>8}  (q={query_word:?} -> 0 items)", fmt_ms(t0.elapsed().as_millis()));
            }
        }
        Ok(Err(e)) => {
            set_err(format!("search: {e}"));
            if verbose {
                println!("✗ Search              {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
            }
        }
        Err(_) => {
            set_err("search: timeout".into());
            if verbose {
                println!("✗ Search              {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
            }
        }
    }

    // 6. Details + 7. Chapters (try up to 3 popular titles)
    let mut chosen_ch = None;
    for candidate in pop_list.iter().take(3) {
        if !rep.details_ok {
            let t0 = Instant::now();
            match tokio::time::timeout(STEP_TIMEOUT, src.details(&candidate.url)).await {
                Ok(Ok(d)) => {
                    rep.details_ok = true;
                    if verbose {
                        println!(
                            "✓ Manga details       {:>8}  (title={:?}, desc={} chars)",
                            fmt_ms(t0.elapsed().as_millis()),
                            d.title,
                            d.description.as_deref().map_or(0, str::len)
                        );
                    }
                }
                Ok(Err(e)) => {
                    set_err(format!("details: {e}"));
                    if verbose {
                        println!("✗ Manga details       {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
                    }
                }
                Err(_) => {
                    set_err("details: timeout".into());
                    if verbose {
                        println!("✗ Manga details       {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
                    }
                }
            }
        }
        let t0 = Instant::now();
        if let Ok(Ok(chaps)) = tokio::time::timeout(STEP_TIMEOUT, src.chapters(&candidate.url)).await {
            if !chaps.is_empty() {
                rep.chapters_ok = true;
                let bogus_count = chaps
                    .iter()
                    .filter(|c| is_bogus_chapter(c, &cfg.base_url))
                    .count();
                let uniq_ch: std::collections::HashSet<String> =
                    chaps.iter().map(|c| norm_url(&c.url)).collect();
                let self_link_many = chaps.len() >= 2
                    && norm_url(&chaps[0].url) == norm_url(&candidate.url);
                let valid = bogus_count * 10 <= chaps.len() * 3
                    && (chaps.len() < 2 || uniq_ch.len() * 10 >= chaps.len() * 7)
                    && !self_link_many;
                rep.chapters_valid_ok = valid;
                if !valid {
                    set_err(format!(
                        "false_chapters: bogus={}/{}, uniq={}/{}, #1={:?}",
                        bogus_count,
                        chaps.len(),
                        uniq_ch.len(),
                        chaps.len(),
                        chaps[0].name
                    ));
                }
                if verbose {
                    println!(
                        "{} Chapters            {:>8}  ({} chapters, bogus={}, uniq={}, #1: {:?})",
                        if valid { "✓" } else { "✗" },
                        fmt_ms(t0.elapsed().as_millis()),
                        chaps.len(),
                        bogus_count,
                        uniq_ch.len(),
                        chaps[0].name
                    );
                }
                chosen_ch = Some(chaps[0].clone());
                break;
            }
        }
    }
    if !rep.chapters_ok {
        set_err("chapters: 0 chapters".into());
        if verbose {
            println!("✗ Chapters                 —  (0 chapters across top 3 titles)");
        }
        rep.elapsed_ms = start.elapsed().as_millis();
        return rep;
    }

    // 8. Chapter pages
    let ch = chosen_ch.unwrap();
    let t0 = Instant::now();
    let pages = match tokio::time::timeout(STEP_TIMEOUT, src.pages(&ch.url)).await {
        Ok(Ok(list)) if !list.is_empty() => {
            rep.pages_ok = true;
            if verbose {
                println!("✓ Chapter pages       {:>8}  ({} pages)", fmt_ms(t0.elapsed().as_millis()), list.len());
            }
            Some(list)
        }
        Ok(Ok(_)) => {
            set_err("pages: 0 pages".into());
            if verbose {
                println!("✗ Chapter pages       {:>8}  (0 pages)", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
        Ok(Err(e)) => {
            set_err(format!("pages: {e}"));
            if verbose {
                println!("✗ Chapter pages       {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
        Err(_) => {
            set_err("pages: timeout".into());
            if verbose {
                println!("✗ Chapter pages       {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
            }
            None
        }
    };

    // 9. Page image
    if let Some(pgs) = pages {
        let t0 = Instant::now();
        match tokio::time::timeout(STEP_TIMEOUT, src.fetch_image(&pgs[0])).await {
            Ok(Ok(img)) => {
                rep.page_image_ok = true;
                if verbose {
                    println!(
                        "✓ Page image          {:>8}  ({:?}, {} KB)",
                        fmt_ms(t0.elapsed().as_millis()),
                        img.format,
                        img.bytes.len() / 1024
                    );
                }
            }
            Ok(Err(e)) => {
                set_err(format!("page_image: {e}"));
                if verbose {
                    println!("✗ Page image          {:>8}  ({e})", fmt_ms(t0.elapsed().as_millis()));
                }
            }
            Err(_) => {
                set_err("page_image: timeout".into());
                if verbose {
                    println!("✗ Page image          {:>8}  (timeout)", fmt_ms(t0.elapsed().as_millis()));
                }
            }
        }
    }

    rep.ok = rep.popular_ok
        && rep.listing_unique_ok
        && !rep.pagination_repeats
        && rep.cover_ok
        && rep.search_ok
        && rep.details_ok
        && rep.chapters_ok
        && rep.chapters_valid_ok
        && rep.pages_ok
        && rep.page_image_ok;
    rep.elapsed_ms = start.elapsed().as_millis();
    rep
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let index_path = args
        .iter()
        .find_map(|a| a.strip_prefix("--catalog="))
        .unwrap_or("/home/hussain/Projects/kuroha-source/catalog/index.json");
    let raw = std::fs::read_to_string(index_path).expect("read catalog");
    let reg = if let Ok(signed) = serde_json::from_str::<SignedIndex>(&raw) {
        Arc::new(SourceRegistry::from_signed_index(&signed, PUB_KEY, 12).expect("verify"))
    } else {
        let cfgs: Vec<kuroha_sources::model::SourceConfig> =
            serde_json::from_str(&raw).expect("parse raw SourceConfig[]");
        Arc::new(SourceRegistry::from_configs_unverified(cfgs, 12).expect("init registry"))
    };

    let mode_en = args.iter().any(|a| a == "--en");
    let mode_standalone = args.iter().any(|a| a == "--standalone");
    let mode_brands = args.iter().any(|a| a == "--brands" || a == "--all") || mode_standalone;

    if mode_en || mode_brands {
        // Deduplicate by lowercase brand name, preferring English (`en`) entry
        let mut by_brand: BTreeMap<String, String> = BTreeMap::new();
        for cfg in reg.configs() {
            if mode_en && !cfg.lang.eq_ignore_ascii_case("en") {
                continue;
            }
            if mode_standalone && cfg.requires_webview {
                continue;
            }
            let key = cfg.name.trim().to_lowercase();
            let replace = match by_brand.get(&key) {
                None => true,
                Some(_) => cfg.lang.eq_ignore_ascii_case("en"),
            };
            if replace {
                by_brand.insert(key, cfg.id.clone());
            }
        }
        let concurrency: usize = args
            .iter()
            .find_map(|a| a.strip_prefix("--concurrency="))
            .and_then(|v| v.parse().ok())
            .unwrap_or(10)
            .clamp(1, 24);
        let ids: Vec<String> = by_brand.into_values().collect();
        let total = ids.len();
        println!("Auditing {total} unique brands (concurrency={concurrency}, step_timeout=12s)...");
        let sem = Arc::new(Semaphore::new(concurrency));
        let mut set = tokio::task::JoinSet::new();
        for id in ids {
            let reg = Arc::clone(&reg);
            let sem = Arc::clone(&sem);
            set.spawn(async move {
                let _permit = sem.acquire().await.unwrap();
                check_one(&reg, &id, false).await
            });
        }

        let mut reports = Vec::with_capacity(total);
        let mut done = 0usize;
        let mut ok_count = 0usize;
        while let Some(res) = set.join_next().await {
            if let Ok(rep) = res {
                done += 1;
                if rep.ok {
                    ok_count += 1;
                }
                if done % 50 == 0 || done == total {
                    println!("Progress: {done}/{total} checked ({ok_count} full-pass)");
                }
                reports.push(rep);
            }
        }

        let mut by_engine: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for r in &reports {
            let entry = by_engine.entry(r.engine.clone()).or_insert((0, 0));
            entry.0 += 1;
            if r.ok {
                entry.1 += 1;
            }
        }
        println!("\n=== PASS RATE BY ENGINE ===");
        for (eng, (tot, pass)) in &by_engine {
            println!("  {eng:<18} {pass:>4}/{tot:<4} ({:.1}%)", (*pass as f64 / *tot as f64) * 100.0);
        }
        let out_path = args
            .iter()
            .find_map(|a| a.strip_prefix("--out="))
            .unwrap_or(if mode_en {
                "/tmp/kuroha-audit-en.json"
            } else {
                "/tmp/kuroha-audit-all.json"
            });
        std::fs::write(out_path, serde_json::to_string_pretty(&reports).unwrap()).unwrap();
        println!("\nFULL REPORT: {ok_count}/{total} brands passed full checklist -> {out_path}");
        return;
    }

    let positional: Vec<String> = args
        .into_iter()
        .filter(|a| !a.starts_with("--"))
        .collect();
    let ids: Vec<String> = if positional.is_empty() {
        vec![
            "mh_mangadex_org_en".into(),
            "mh_madaradex_en".into(),
            "mh_manhwatop_com_en".into(),
            "mh_demonicscans_org_en".into(),
            "mh_mangaplus_shueisha_co_jp_en".into(),
            "ky_vortexscans_org_en".into(),
            "ky_rackusreads_com_en".into(),
            "mh_akazascans_org_en".into(),
        ]
    } else {
        positional
    };

    let mut passed = 0usize;
    let total = ids.len();
    for id in &ids {
        if check_one(&reg, id, true).await.ok {
            passed += 1;
        }
    }
    println!("\n══════════════════════════════════════════════════════");
    println!("SUMMARY: {passed}/{total} sources passed full 9-point checklist");
}
