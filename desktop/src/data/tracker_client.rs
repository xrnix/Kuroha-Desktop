//! Tracker clients & OAuth/credential flows for MyAnimeList, AniList, Kitsu, Shikimori, Bangumi, MangaUpdates, and MangaBaka.

use crate::store::{TrackerLink, epoch_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Range;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const SVC_MAL: i64 = 1;
pub const SVC_ANILIST: i64 = 2;
pub const SVC_KITSU: i64 = 3;
pub const SVC_SHIKIMORI: i64 = 4;
pub const SVC_BANGUMI: i64 = 5;
pub const SVC_MANGAUPDATES: i64 = 7;
pub const SVC_MANGABAKA: i64 = 11;
pub const ALL_SERVICES: [i64; 7] = [
    SVC_MAL,
    SVC_ANILIST,
    SVC_KITSU,
    SVC_SHIKIMORI,
    SVC_BANGUMI,
    SVC_MANGAUPDATES,
    SVC_MANGABAKA,
];

const SHIKIMORI_CID: &str = "qTrMBF5HtM_33Pv2Vm2fFmEaBUI_c3LvohyJ0beQ9pA";
const SHIKIMORI_CSEC: &str = "MN_XHQK_aeSqduW_rB64cARi2fFoLGl-AgZ0iMD9zq0";
const SHIKIMORI_API: &str = "https://shikimori.io/api";
const BANGUMI_CID: &str = "bgm376667faf473119bb";
const BANGUMI_CSEC: &str = "d74caf0b874ddd18e6c6e7fb86d77a06";
const BANGUMI_API: &str = "https://api.bgm.tv";
const MANGABAKA_CID: &str = "XPHAGXckIvAkFyoJqgqDbRcaKdQgUTMK";
const MANGABAKA_API: &str = "https://api.mangabaka.org";

const MAL_CID: &str = "ec51dd01e909b73bd7873a2e62e742b4";
const ANILIST_CID: &str = "57476";
const KITSU_CID: &str = "dd031b32d2f56c990b1425efe6c42ad847e7fe3ab46bf1299f05ecd856bdb7dd";
const KITSU_CLIENT_SECRET: &str = "54d7307928f63414defd96399fc31ba847961ceaecef3a5fd93144e960c0e151";
const KITSU_AUTH_URL: &str = "https://kitsu.app/api/oauth/token";
const KITSU_GQL: &str = "https://kitsu.app/api/graphql";
const MU_API: &str = "https://api.mangaupdates.com/v1";
const ANILIST_GQL: &str = "https://graphql.anilist.co";
const CALLBACK_PORT: u16 = 47621;

pub const STATE_READING: i64 = 1;
pub const STATE_COMPLETED: i64 = 2;
pub const STATE_ON_HOLD: i64 = 3;
pub const STATE_DROPPED: i64 = 4;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct AuthToken {
    pub access: String,
    pub refresh: String,
    pub expires: i64,
    pub user: String,
    pub user_id: i64,
}

#[derive(Clone, Debug)]
pub struct TrackerMatch {
    pub id: i64,
    pub title: String,
    pub kind: String,
    pub year: String,
    pub chapters: i64,
    pub url: String,
}

pub fn service_label(tracker: i64) -> &'static str {
    match tracker {
        SVC_MAL => "MyAnimeList",
        SVC_ANILIST => "AniList",
        SVC_KITSU => "Kitsu",
        SVC_SHIKIMORI => "Shikimori",
        SVC_BANGUMI => "Bangumi",
        SVC_MANGAUPDATES => "MangaUpdates",
        SVC_MANGABAKA => "MangaBaka",
        _ => "Tracker",
    }
}

pub fn is_configured(tracker: i64) -> bool {
    match tracker {
        SVC_MAL => !MAL_CID.is_empty(),
        SVC_ANILIST => !ANILIST_CID.is_empty(),
        _ => true,
    }
}

pub fn requires_password_auth(tracker: i64) -> bool {
    matches!(tracker, SVC_KITSU | SVC_MANGAUPDATES)
}

fn status_reading(tracker: i64) -> i64 {
    match tracker {
        SVC_MANGAUPDATES => 0,
        SVC_BANGUMI => 3,
        _ => STATE_READING,
    }
}

fn status_planned(tracker: i64) -> i64 {
    match tracker {
        SVC_MAL => 6,
        SVC_MANGAUPDATES | SVC_BANGUMI => 1,
        _ => 5,
    }
}

fn status_reread(tracker: i64) -> Option<i64> {
    match tracker {
        SVC_MAL => Some(7),
        SVC_ANILIST | SVC_SHIKIMORI | SVC_MANGABAKA => Some(6),
        _ => None,
    }
}

pub fn normalized_status_label(tracker: i64, status: i64) -> &'static str {
    if status == status_reading(tracker) {
        "Reading"
    } else if status == STATE_COMPLETED {
        "Completed"
    } else if status == status_planned(tracker) {
        "Plan to Read"
    } else if status_reread(tracker) == Some(status) {
        "Re-reading"
    } else if (tracker == SVC_MANGAUPDATES && status == 4)
        || (tracker == SVC_BANGUMI && status == 4)
        || (!matches!(tracker, SVC_MANGAUPDATES | SVC_BANGUMI) && status == STATE_ON_HOLD)
    {
        "On Hold"
    } else if (tracker == SVC_MANGAUPDATES && status == 3)
        || (tracker == SVC_BANGUMI && status == 5)
        || (!matches!(tracker, SVC_MANGAUPDATES | SVC_BANGUMI) && status == STATE_DROPPED)
    {
        "Dropped"
    } else {
        "Other"
    }
}

pub fn statuses(tracker: i64) -> Vec<(i64, &'static str)> {
    let (hold, drop) = match tracker {
        SVC_MANGAUPDATES => (4, 3),
        SVC_BANGUMI => (4, 5),
        _ => (STATE_ON_HOLD, STATE_DROPPED),
    };
    let mut list = vec![
        (status_reading(tracker), "Reading"),
        (status_planned(tracker), "Plan to read"),
        (STATE_COMPLETED, "Completed"),
        (hold, "On hold"),
        (drop, "Dropped"),
    ];
    if let Some(rr) = status_reread(tracker) {
        list.push((rr, "Rereading"));
    }
    list
}

pub fn extract_score(t: &TrackerLink) -> i64 {
    match t.tracker {
        SVC_ANILIST | SVC_MANGABAKA => (t.score / 10.0).round() as i64,
        SVC_KITSU => (t.score / 2.0).round() as i64,
        _ => t.score.round() as i64,
    }
}

pub fn update_track_score(t: &mut TrackerLink, ten_scale: i64) {
    let scale = match t.tracker {
        SVC_ANILIST | SVC_MANGABAKA => 10.0,
        SVC_KITSU => 2.0,
        _ => 1.0,
    };
    t.score = ten_scale as f32 * scale;
}

pub fn advance(t: &mut TrackerLink, chapter: f32, now: i64) -> bool {
    if chapter <= t.last_read {
        return false;
    }
    t.last_read = chapter;
    let reading = status_reading(t.tracker);
    if t.status == 0 || t.status == status_planned(t.tracker) {
        t.status = reading;
    }
    if t.status == reading && t.started == 0 {
        t.started = now;
    }
    if t.total > 0 && chapter as i64 >= t.total && t.status != STATE_COMPLETED {
        t.status = STATE_COMPLETED;
        if t.finished == 0 {
            t.finished = now;
        }
    }
    true
}

fn gen_hex(byte_len: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; byte_len];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn pct_encode(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn oauth_redirect(tracker: i64) -> String {
    let path = match tracker {
        SVC_MAL => "mal",
        SVC_SHIKIMORI => "shikimori",
        SVC_BANGUMI => "bangumi",
        SVC_MANGABAKA => "mangabaka",
        _ => "anilist",
    };
    format!("http://localhost:{CALLBACK_PORT}/{path}")
}

pub fn oauth_authorize_url(tracker: i64) -> Result<(String, String, String), String> {
    let state = gen_hex(16)?;
    let verifier = gen_hex(48)?;
    let url = match tracker {
        SVC_MAL => format!(
            "https://myanimelist.net/v1/oauth2/authorize?response_type=code&client_id={MAL_CID}&code_challenge={verifier}&code_challenge_method=plain&state={state}&redirect_uri={}",
            pct_encode(&oauth_redirect(SVC_MAL))
        ),
        SVC_SHIKIMORI => format!(
            "https://shikimori.io/oauth/authorize?client_id={SHIKIMORI_CID}&redirect_uri={}&response_type=code",
            pct_encode(&oauth_redirect(SVC_SHIKIMORI))
        ),
        SVC_BANGUMI => format!(
            "https://bgm.tv/oauth/authorize?client_id={BANGUMI_CID}&response_type=code&redirect_uri={}",
            pct_encode(&oauth_redirect(SVC_BANGUMI))
        ),
        SVC_MANGABAKA => format!(
            "https://mangabaka.org/auth/oauth2/authorize?client_id={MANGABAKA_CID}&response_type=code&redirect_uri={}&scope={}&state={state}",
            pct_encode(&oauth_redirect(SVC_MANGABAKA)),
            pct_encode("library.read library.write offline_access openid")
        ),
        _ => format!(
            "https://anilist.co/api/v2/oauth/authorize?client_id={ANILIST_CID}&response_type=token"
        ),
    };
    Ok((url, state, verifier))
}

pub fn complete_oauth(tracker: i64, state: &str, verifier: &str) -> Result<AuthToken, String> {
    let kv = wait_for_callback(tracker)?;
    let lookup = |key: &str| {
        kv.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    let err = lookup("error");
    if !err.is_empty() {
        return Err(if err == "access_denied" {
            "Sign-in flow cancelled.".into()
        } else {
            format!("{} said: {err}", service_label(tracker))
        });
    }

    if tracker == SVC_MAL {
        if lookup("state") != state {
            return Err("OAuth state mismatch; please retry sign-in.".into());
        }
        let tokens = submit_form(
            "https://myanimelist.net/v1/oauth2/token",
            &[
                ("client_id", MAL_CID),
                ("grant_type", "authorization_code"),
                ("code", &lookup("code")),
                ("code_verifier", verifier),
                ("redirect_uri", &oauth_redirect(SVC_MAL)),
            ],
        )?;
        let mut cred = unpack_tokens(&tokens)?;
        let profile = mal_request(&cred, "https://api.myanimelist.net/v2/users/@me", &[])?;
        cred.user = profile["name"].as_str().unwrap_or_default().to_string();
        cred.user_id = profile["id"].as_i64().unwrap_or(0);
        Ok(cred)
    } else {
        let mut cred = AuthToken {
            access: lookup("access_token"),
            ..AuthToken::default()
        };
        if cred.access.is_empty() {
            return Err("AniList response omitted the access token.".into());
        }
        let profile = gql_call(
            ANILIST_GQL,
            &cred,
            "query { Viewer { id name } }",
            json!({}),
        )?;
        cred.user = profile["Viewer"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        cred.user_id = profile["Viewer"]["id"].as_i64().unwrap_or(0);
        Ok(cred)
    }
}

fn wait_for_callback(tracker: i64) -> Result<Vec<(String, String)>, String> {
    let sockets: Vec<TcpListener> = ["127.0.0.1", "[::1]"]
        .iter()
        .filter_map(|ip| TcpListener::bind(format!("{ip}:{CALLBACK_PORT}")).ok())
        .collect();
    if sockets.is_empty() {
        return Err(format!(
            "Port {CALLBACK_PORT} is busy, so the sign-in can't finish. Close whatever is using it and try again."
        ));
    }
    for sock in &sockets {
        sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    }

    let timeout = Instant::now() + Duration::from_secs(300);
    while Instant::now() < timeout {
        for sock in &sockets {
            if let Ok((conn, _)) = sock.accept()
                && let Some(parsed) = process_callback_conn(conn, tracker)
            {
                return Ok(parsed);
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("Sign-in flow timed out.".into())
}

fn process_callback_conn(mut conn: TcpStream, tracker: i64) -> Option<Vec<(String, String)>> {
    conn.set_nonblocking(false).ok()?;
    conn.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = [0u8; 8192];
    let n = conn.read(&mut buf).ok()?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let target = req.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let ok_html = |html: &str| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        )
    };

    if tracker == SVC_ANILIST && path == "/anilist" {
        let redirect_page = "<!doctype html><title>Kuroha</title><script>location.replace('/anilist/token?' + location.hash.slice(1))</script>";
        let _ = conn.write_all(ok_html(redirect_page).as_bytes());
        return None;
    }

    let want_path = if tracker == SVC_MAL {
        "/mal"
    } else {
        "/anilist/token"
    };
    if path != want_path {
        let _ = conn.write_all(
            b"HTTP/1.1 404 Not TrackerMatch\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return None;
    }

    let html = if query.contains("error=") {
        "<!doctype html><title>Kuroha</title><body style=\"font:16px system-ui;padding:40px\">Sign-in incomplete. You can close this tab and try again from Kuroha.</body>"
    } else {
        "<!doctype html><title>Kuroha</title><body style=\"font:16px system-ui;padding:40px\">Signed in. You can close this tab and go back to Kuroha.</body>"
    };
    let _ = conn.write_all(ok_html(html).as_bytes());

    Some(
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

pub fn sign_in_password(tracker: i64, user: &str, password: &str) -> Result<AuthToken, String> {
    let auth_err = |e: ureq::Error| match e {
        ureq::Error::StatusCode(400 | 401) if tracker == SVC_KITSU => {
            "Kitsu rejected those credentials.".to_string()
        }
        ureq::Error::StatusCode(400 | 401) => {
            format!("{} rejected those credentials.", service_label(tracker))
        }
        other => other.to_string(),
    };

    if tracker == SVC_KITSU {
        let form = [
            ("grant_type", "password"),
            ("username", user),
            ("password", password),
            ("client_id", KITSU_CID),
            ("client_secret", KITSU_CLIENT_SECRET),
        ];
        let resp = shared_agent()
            .post(KITSU_AUTH_URL)
            .send_form(form)
            .map_err(auth_err)?;
        let mut cred = unpack_tokens(&parse_json_reply(Ok(resp))?)?;
        let me = gql_call(
            KITSU_GQL,
            &cred,
            "query { currentAccount { id profile { name } } }",
            json!({}),
        )?;
        cred.user = me["currentAccount"]["profile"]["name"]
            .as_str()
            .unwrap_or(user)
            .to_string();
        cred.user_id = me["currentAccount"]["id"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Ok(cred)
    } else {
        let payload = json!({ "username": user, "password": password }).to_string();
        let resp = shared_agent()
            .put(&format!("{MU_API}/account/login"))
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(auth_err)?;
        let body = parse_json_reply(Ok(resp))?;
        let mut cred = AuthToken {
            access: body["context"]["session_token"]
                .as_str()
                .ok_or("MangaUpdates returned no session token")?
                .to_string(),
            user_id: body["context"]["uid"].as_i64().unwrap_or(0),
            ..AuthToken::default()
        };
        let profile = rest_json(&cred, "GET", &format!("{MU_API}/account/profile"), None)?;
        cred.user = profile["username"]
            .as_str()
            .unwrap_or(user)
            .to_string();
        Ok(cred)
    }
}

fn unpack_tokens(v: &Value) -> Result<AuthToken, String> {
    let access = v["access_token"]
        .as_str()
        .ok_or("No token in the reply")?
        .to_string();
    Ok(AuthToken {
        access,
        refresh: v["refresh_token"].as_str().unwrap_or_default().to_string(),
        expires: epoch_ms() + v["expires_in"].as_i64().unwrap_or(0) * 1000,
        ..AuthToken::default()
    })
}

pub fn refresh(tracker: i64, login: &mut AuthToken) -> Result<bool, String> {
    if !matches!(tracker, SVC_MAL | SVC_KITSU)
        || login.expires == 0
        || login.expires > epoch_ms() + 60_000
    {
        return Ok(false);
    }
    let tokens = if tracker == SVC_MAL {
        submit_form(
            "https://myanimelist.net/v1/oauth2/token",
            &[
                ("client_id", MAL_CID),
                ("grant_type", "refresh_token"),
                ("refresh_token", &login.refresh),
            ],
        )
    } else {
        submit_form(
            KITSU_AUTH_URL,
            &[
                ("client_id", KITSU_CID),
                ("client_secret", KITSU_CLIENT_SECRET),
                ("grant_type", "refresh_token"),
                ("refresh_token", &login.refresh),
            ],
        )
    }
    .map_err(|_| format!("{} session expired — re-authenticate in Settings.", service_label(tracker)))?;

    let next = unpack_tokens(&tokens)?;
    login.access = next.access;
    login.refresh = next.refresh;
    login.expires = next.expires;
    Ok(true)
}

fn shared_agent() -> &'static ureq::Agent {
    static CLIENT: OnceLock<ureq::Agent> = OnceLock::new();
    CLIENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(30)))
                .build(),
        )
    })
}

fn parse_json_reply(
    res: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value, String> {
    let mut reply = res.map_err(|e| match e {
        ureq::Error::StatusCode(401) => "Session expired; re-authenticate in Settings.".to_string(),
        ureq::Error::StatusCode(429) => "Too many requests right now. Please try again in a minute.".to_string(),
        other => other.to_string(),
    })?;
    let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn submit_form(url: &str, fields: &[(&str, &str)]) -> Result<Value, String> {
    parse_json_reply(shared_agent().post(url).send_form(fields.iter().copied()))
}

fn mal_request(login: &AuthToken, url: &str, query: &[(&str, &str)]) -> Result<Value, String> {
    parse_json_reply(
        shared_agent()
            .get(url)
            .header("Authorization", format!("Bearer {}", login.access))
            .query_pairs(query.iter().copied())
            .call(),
    )
}

fn rest_json(login: &AuthToken, method: &str, url: &str, body: Option<Value>) -> Result<Value, String> {
    let bearer = format!("Bearer {}", login.access);
    let client = shared_agent();
    let res = match method {
        "GET" => client.get(url).header("Authorization", &bearer).call(),
        "DELETE" => client.delete(url).header("Authorization", &bearer).call(),
        "PUT" => client
            .put(url)
            .header("Authorization", &bearer)
            .header("Content-Type", "application/json")
            .send(body.unwrap_or_default().to_string()),
        _ => client
            .post(url)
            .header("Authorization", &bearer)
            .header("Content-Type", "application/json")
            .send(body.unwrap_or_default().to_string()),
    };
    parse_json_reply(res)
}

fn gql_call(endpoint: &str, login: &AuthToken, query: &str, vars: Value) -> Result<Value, String> {
    let payload = json!({ "query": query, "variables": vars }).to_string();
    let data = parse_json_reply(
        shared_agent()
            .post(endpoint)
            .header("Authorization", format!("Bearer {}", login.access))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(payload),
    )?;
    if let Some(first_err) = data["errors"].as_array().and_then(|a| a.first()) {
        return Err(first_err["message"]
            .as_str()
            .unwrap_or("The tracker refused that")
            .to_string());
    }
    Ok(data["data"].clone())
}

pub fn search(tracker: i64, login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
    match tracker {
        SVC_KITSU => kitsu::search(login, query),
        SVC_SHIKIMORI => shikimori::search(login, query),
        SVC_BANGUMI => bangumi::search(login, query),
        SVC_MANGAUPDATES => mangaupdates::search(login, query),
        SVC_MANGABAKA => mangabaka::search(login, query),
        SVC_MAL => mal::search(login, query),
        _ => anilist::search(login, query),
    }
}

pub fn bind(tracker: i64, login: &AuthToken, found: &TrackerMatch, read: f32) -> Result<TrackerLink, String> {
    let mut track = TrackerLink {
        tracker,
        media_id: found.id,
        url: found.url.clone(),
        title: found.title.clone(),
        total: found.chapters,
        ..TrackerLink::default()
    };

    let existing = match tracker {
        SVC_KITSU => kitsu::fetch_entry(login, &mut track)?,
        SVC_SHIKIMORI => shikimori::fetch_entry(login, &mut track)?,
        SVC_BANGUMI => bangumi::fetch_entry(login, &mut track)?,
        SVC_MANGAUPDATES => mangaupdates::fetch_entry(login, &mut track),
        SVC_MANGABAKA => mangabaka::fetch_entry(login, &mut track)?,
        SVC_MAL => mal::fetch_entry(login, &mut track)?,
        _ => anilist::fetch_entry(login, &mut track)?,
    };

    if existing.is_none() {
        track.status = status_planned(tracker);
        if tracker == SVC_MANGAUPDATES {
            rest_json(
                login,
                "POST",
                &format!("{MU_API}/lists/series"),
                Some(json!([{ "series": { "id": track.media_id }, "list_id": track.status }])),
            )?;
        }
    }

    let moved = advance(&mut track, read, epoch_ms());
    if existing.is_none() || moved {
        push(login, &mut track)?;
    }
    Ok(track)
}

pub fn push(login: &AuthToken, t: &mut TrackerLink) -> Result<(), String> {
    match t.tracker {
        SVC_KITSU => kitsu::push_entry(login, t),
        SVC_SHIKIMORI => shikimori::push_entry(login, t),
        SVC_BANGUMI => bangumi::push_entry(login, t),
        SVC_MANGAUPDATES => mangaupdates::push_entry(login, t),
        SVC_MANGABAKA => mangabaka::push_entry(login, t),
        SVC_MAL => mal::push_entry(login, t),
        _ => anilist::push_entry(login, t),
    }
}

mod mal {
    use super::*;

    const STATUS_MAP: &[(i64, &str)] = &[
        (STATE_READING, "reading"),
        (STATE_COMPLETED, "completed"),
        (STATE_ON_HOLD, "on_hold"),
        (STATE_DROPPED, "dropped"),
        (6, "plan_to_read"),
    ];

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let q: String = query.chars().take(64).collect();
        let reply = mal_request(
            login,
            "https://api.myanimelist.net/v2/manga",
            &[
                ("q", &q),
                ("limit", "30"),
                ("nsfw", "true"),
                ("fields", "id,title,num_chapters,media_type,start_date"),
            ],
        )?;
        Ok(reply["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| &row["node"])
            .filter(|n| !n["media_type"].as_str().unwrap_or("").contains("novel"))
            .map(|n| {
                let id = n["id"].as_i64().unwrap_or(0);
                TrackerMatch {
                    id,
                    title: n["title"].as_str().unwrap_or_default().to_string(),
                    kind: n["media_type"].as_str().unwrap_or_default().replace('_', " "),
                    year: n["start_date"].as_str().unwrap_or_default().chars().take(4).collect(),
                    chapters: n["num_chapters"].as_i64().unwrap_or(0),
                    url: format!("https://myanimelist.net/manga/{id}"),
                }
            })
            .collect())
    }

    pub fn fetch_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<Option<()>, String> {
        let doc = mal_request(
            login,
            &format!("https://api.myanimelist.net/v2/manga/{}", track.media_id),
            &[("fields", "num_chapters,my_list_status{start_date,finish_date}")],
        )?;
        let node = &doc["my_list_status"];
        Ok(node.is_object().then(|| {
            track.status = if node["is_rereading"].as_bool() == Some(true) {
                7
            } else {
                let raw_status = node["status"].as_str().unwrap_or("");
                STATUS_MAP
                    .iter()
                    .find(|(_, label)| *label == raw_status)
                    .map_or(6, |(code, _)| *code)
            };
            track.last_read = node["num_chapters_read"].as_f64().unwrap_or(0.0) as f32;
            track.score = node["score"].as_f64().unwrap_or(0.0) as f32;
            track.started = node["start_date"].as_str().map_or(0, parse_iso_ms);
            track.finished = node["finish_date"].as_str().map_or(0, parse_iso_ms);
        }))
    }

    pub fn push_entry(login: &AuthToken, track: &TrackerLink) -> Result<(), String> {
        let to_ymd = |ms: i64| if ms == 0 { String::new() } else { crate::manga::format_iso_date(ms) };
        let (start_str, end_str) = (to_ymd(track.started), to_ymd(track.finished));
        let reread_flag = (track.status == 7).to_string();
        let score_str = (track.score.round() as i64).to_string();
        let ch_str = (track.last_read as i64).to_string();
        let status_label = STATUS_MAP
            .iter()
            .find(|(code, _)| *code == track.status)
            .map_or("reading", |(_, label)| *label);

        let mut fields = vec![
            ("status", status_label),
            ("is_rereading", reread_flag.as_str()),
            ("score", score_str.as_str()),
            ("num_chapters_read", ch_str.as_str()),
        ];
        if !start_str.is_empty() {
            fields.push(("start_date", &start_str));
        }
        if !end_str.is_empty() {
            fields.push(("finish_date", &end_str));
        }
        let url = format!("https://api.myanimelist.net/v2/manga/{}/my_list_status", track.media_id);
        let resp = shared_agent()
            .put(&url)
            .header("Authorization", format!("Bearer {}", login.access))
            .send_form(fields);
        parse_json_reply(resp).map(|_| ())
    }
}

mod anilist {
    use super::*;

    const STATUS_MAP: &[(i64, &str)] = &[
        (STATE_READING, "CURRENT"),
        (STATE_COMPLETED, "STATE_COMPLETED"),
        (STATE_ON_HOLD, "PAUSED"),
        (STATE_DROPPED, "STATE_DROPPED"),
        (5, "PLANNING"),
        (6, "REPEATING"),
    ];

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let data = gql_call(
            ANILIST_GQL,
            login,
            "query ($q: String) { Page(perPage: 30) { media(search: $q, type: MANGA, format_not_in: [NOVEL]) { id title { userPreferred } format chapters startDate { year } siteUrl } } }",
            json!({ "q": query }),
        )?;
        Ok(data["Page"]["media"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| TrackerMatch {
                id: m["id"].as_i64().unwrap_or(0),
                title: m["title"]["userPreferred"].as_str().unwrap_or_default().to_string(),
                kind: m["format"].as_str().unwrap_or_default().to_lowercase().replace('_', " "),
                year: m["startDate"]["year"].as_i64().map(|y| y.to_string()).unwrap_or_default(),
                chapters: m["chapters"].as_i64().unwrap_or(0),
                url: m["siteUrl"].as_str().unwrap_or_default().to_string(),
            })
            .collect())
    }

    pub fn fetch_entry(login: &AuthToken, t: &mut TrackerLink) -> Result<Option<()>, String> {
        let data = gql_call(
            ANILIST_GQL,
            login,
            "query ($u: Int, $m: Int) { Page { mediaList(userId: $u, type: MANGA, mediaId: $m) { id status scoreRaw: score(format: POINT_100) progress private startedAt { year month day } completedAt { year month day } } } }",
            json!({ "u": login.user_id, "m": t.media_id }),
        )?;
        Ok(data["Page"]["mediaList"].as_array().and_then(|a| a.first()).map(|row| {
            t.remote_id = row["id"].as_i64().unwrap_or(0);
            let raw = row["status"].as_str().unwrap_or("");
            t.status = STATUS_MAP
                .iter()
                .find(|(_, label)| *label == raw)
                .map_or(5, |(code, _)| *code);
            t.last_read = row["progress"].as_f64().unwrap_or(0.0) as f32;
            t.score = row["scoreRaw"].as_f64().unwrap_or(0.0) as f32;
            t.private = row["private"].as_bool().unwrap_or(false);
            t.started = parse_fuzzy_date_ms(&row["startedAt"]);
            t.finished = parse_fuzzy_date_ms(&row["completedAt"]);
        }))
    }

    pub fn push_entry(login: &AuthToken, t: &mut TrackerLink) -> Result<(), String> {
        let to_fuzzy = |ms: i64| {
            if ms == 0 {
                return json!({ "year": null, "month": null, "day": null });
            }
            let d = crate::manga::format_iso_date(ms);
            let num = |r: Range<usize>| d[r].parse::<i64>().ok();
            json!({ "year": num(0..4), "month": num(5..7), "day": num(8..10) })
        };
        let status_str = STATUS_MAP
            .iter()
            .find(|(code, _)| *code == t.status)
            .map_or("CURRENT", |(_, label)| *label);

        let data = gql_call(
            ANILIST_GQL,
            login,
            "mutation ($m: Int, $p: Int, $s: MediaListStatus, $private: Boolean, $score: Int, $start: FuzzyDateInput, $end: FuzzyDateInput) { SaveMediaListEntry(mediaId: $m, progress: $p, status: $s, private: $private, scoreRaw: $score, startedAt: $start, completedAt: $end) { id } }",
            json!({
                "m": t.media_id,
                "p": t.last_read as i64,
                "s": status_str,
                "private": t.private,
                "score": t.score.round() as i64,
                "start": to_fuzzy(t.started),
                "end": to_fuzzy(t.finished),
            }),
        )?;
        t.remote_id = data["SaveMediaListEntry"]["id"]
            .as_i64()
            .unwrap_or(t.remote_id);
        Ok(())
    }
}

mod kitsu {
    use super::*;

    const STATUS_MAP: &[(i64, &str)] = &[
        (STATE_READING, "CURRENT"),
        (5, "PLANNED"),
        (STATE_COMPLETED, "STATE_COMPLETED"),
        (STATE_ON_HOLD, "STATE_ON_HOLD"),
        (STATE_DROPPED, "STATE_DROPPED"),
    ];

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let data = gql_call(
            KITSU_GQL,
            login,
            "query ($q: String!) { searchMangaByTitle(title: $q, first: 20) { nodes { id titles { preferred } chapterCount subtype startDate slug } } }",
            json!({ "q": query }),
        )?;
        Ok(data["searchMangaByTitle"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["subtype"] != "NOVEL")
            .map(|m| TrackerMatch {
                id: m["id"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                title: m["titles"]["preferred"].as_str().unwrap_or_default().to_string(),
                kind: m["subtype"].as_str().unwrap_or_default().to_lowercase(),
                year: m["startDate"].as_str().unwrap_or_default().chars().take(4).collect(),
                chapters: m["chapterCount"].as_i64().unwrap_or(0),
                url: format!("https://kitsu.app/manga/{}", m["slug"].as_str().unwrap_or_default()),
            })
            .collect())
    }

    pub fn fetch_entry(login: &AuthToken, t: &mut TrackerLink) -> Result<Option<()>, String> {
        let data = gql_call(
            KITSU_GQL,
            login,
            "query ($id: ID!) { findMangaById(id: $id) { myMangaEntry { id private progress rating status startedAt finishedAt } } }",
            json!({ "id": t.media_id.to_string() }),
        )?;
        let entry = &data["findMangaById"]["myMangaEntry"];
        let iso_date = |v: &Value| {
            v.as_str()
                .map_or(0, |s| parse_iso_ms(&s[..s.len().min(10)]))
        };
        Ok(entry.is_object().then(|| {
            t.remote_id = entry["id"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
            t.status = STATUS_MAP
                .iter()
                .find(|(_, label)| entry["status"] == *label)
                .map_or(5, |(code, _)| *code);
            t.last_read = entry["progress"].as_f64().unwrap_or(0.0) as f32;
            t.score = entry["rating"].as_f64().unwrap_or(0.0) as f32;
            t.private = entry["private"].as_bool().unwrap_or(false);
            t.started = iso_date(&entry["startedAt"]);
            t.finished = iso_date(&entry["finishedAt"]);
        }))
    }

    pub fn push_entry(login: &AuthToken, t: &mut TrackerLink) -> Result<(), String> {
        let status_str = STATUS_MAP
            .iter()
            .find(|(code, _)| *code == t.status)
            .map_or("CURRENT", |(_, label)| *label);
        let rating = (t.score >= 2.0).then(|| t.score.round() as i64);
        let extract_err = |v: &Value, op: &str| {
            v["mangaEntry"][op]["errors"][0]["message"]
                .as_str()
                .map(|msg| Err(msg.to_string()))
        };

        if t.remote_id == 0 {
            let v = gql_call(
                KITSU_GQL,
                login,
                "mutation ($m: ID!, $s: MangaEntryStatusEnum!, $p: Int!, $private: Boolean!, $r: Int) { mangaEntry { create(input: { mediaId: $m, mediaType: MANGA, status: $s, progress: $p, private: $private, rating: $r }) { errors { message } mangaEntry { id } } } }",
                json!({
                    "m": t.media_id.to_string(),
                    "s": status_str,
                    "p": t.last_read as i64,
                    "private": t.private,
                    "r": rating,
                }),
            )?;
            extract_err(&v, "create").unwrap_or(Ok(()))?;
            t.remote_id = v["mangaEntry"]["create"]["mangaEntry"]["id"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or("Kitsu didn't add it")?;
        }

        let to_iso = |ms: i64| {
            if ms == 0 {
                Value::Null
            } else {
                json!(format!("{}T00:00:00Z", crate::manga::format_iso_date(ms)))
            }
        };
        let v = gql_call(
            KITSU_GQL,
            login,
            "mutation ($id: ID!, $s: MangaEntryStatusEnum!, $p: Int!, $private: Boolean!, $r: Int, $start: ISO8601DateTime, $end: ISO8601DateTime) { mangaEntry { update(input: { id: $id, status: $s, progress: $p, private: $private, rating: $r, startedAt: $start, finishedAt: $end }) { errors { message } } } }",
            json!({
                "id": t.remote_id.to_string(),
                "s": status_str,
                "p": t.last_read as i64,
                "private": t.private,
                "r": rating,
                "start": to_iso(t.started),
                "end": to_iso(t.finished),
            }),
        )?;
        extract_err(&v, "update").unwrap_or(Ok(()))
    }
}

mod mangaupdates {
    use super::*;

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let data = rest_json(
            login,
            "POST",
            &format!("{MU_API}/series/search"),
            Some(json!({ "search": query, "filter_types": ["drama cd", "novel"] })),
        )?;
        Ok(data["results"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| &r["record"])
            .map(|r| TrackerMatch {
                id: r["series_id"].as_i64().unwrap_or(0),
                title: unescape_html(r["title"].as_str().unwrap_or_default()),
                kind: r["type"].as_str().unwrap_or_default().to_lowercase(),
                year: r["year"].as_str().unwrap_or_default().to_string(),
                chapters: 0,
                url: r["url"].as_str().unwrap_or_default().to_string(),
            })
            .collect())
    }

    pub fn fetch_entry(login: &AuthToken, track: &mut TrackerLink) -> Option<()> {
        let doc = rest_json(login, "GET", &format!("{MU_API}/lists/series/{}", track.media_id), None).ok()?;
        track.status = doc["list_id"].as_i64().unwrap_or(0);
        track.last_read = doc["status"]["chapter"].as_f64().unwrap_or(0.0) as f32;
        let rating_doc = rest_json(login, "GET", &format!("{MU_API}/series/{}/rating", track.media_id), None).ok();
        track.score = rating_doc.and_then(|r| r["rating"].as_f64()).unwrap_or(0.0) as f32;
        Some(())
    }

    pub fn push_entry(login: &AuthToken, track: &TrackerLink) -> Result<(), String> {
        let payload = json!([{
            "series": { "id": track.media_id },
            "list_id": track.status,
            "status": { "chapter": track.last_read as i64 }
        }]);
        rest_json(login, "POST", &format!("{MU_API}/lists/series/update"), Some(payload))?;
        let url = format!("{MU_API}/series/{}/rating", track.media_id);
        if track.score > 0.0 {
            rest_json(login, "PUT", &url, Some(json!({ "rating": track.score })))?;
        } else {
            let _ = rest_json(login, "DELETE", &url, None);
        }
        Ok(())
    }
}

fn unescape_html(raw: &str) -> String {
    const ENTITIES: [(&str, &str); 6] = [
        ("&quot;", "\""),
        ("&#039;", "'"),
        ("&#39;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ];
    ENTITIES.iter().fold(raw.to_string(), |acc, (from, to)| acc.replace(from, to))
}

fn epoch_days(year: i64, month: i64, day: i64) -> i64 {
    let adj_y = if month <= 2 { year - 1 } else { year };
    let cycle = adj_y.div_euclid(400);
    let y_in_cycle = adj_y - cycle * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_in_cycle = y_in_cycle * 365 + y_in_cycle / 4 - y_in_cycle / 100 + day_of_year;
    cycle * 146_097 + day_in_cycle - 719_468
}

fn parse_iso_ms(s: &str) -> i64 {
    let mut segs = s.split('-').map(|part| part.parse::<i64>().ok());
    match (segs.next().flatten(), segs.next().flatten().unwrap_or(1), segs.next().flatten().unwrap_or(1)) {
        (Some(yr), mo, dy) => epoch_days(yr, mo, dy) * 86_400_000,
        _ => 0,
    }
}

fn parse_fuzzy_date_ms(v: &Value) -> i64 {
    match v["year"].as_i64() {
        Some(yr) => epoch_days(yr, v["month"].as_i64().unwrap_or(1), v["day"].as_i64().unwrap_or(1)) * 86_400_000,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_iso_and_fuzzy_dates() {
        assert_eq!(parse_iso_ms("2000-02-29"), 951_782_400_000);
        assert_eq!(crate::manga::format_iso_date(parse_iso_ms("2025-11-17")), "2025-11-17");
        assert_eq!(parse_fuzzy_date_ms(&json!({ "year": 2025, "month": 11, "day": 17 })), parse_iso_ms("2025-11-17"));
        assert_eq!(parse_fuzzy_date_ms(&json!({ "year": null })), 0);
    }

    #[test]
    fn test_progress_advances_tracker() {
        let mut mal_entry = TrackerLink {
            tracker: SVC_MAL,
            status: 6,
            total: 10,
            ..TrackerLink::default()
        };
        assert!(advance(&mut mal_entry, 3.0, 100));
        assert_eq!((mal_entry.status, mal_entry.last_read, mal_entry.started), (STATE_READING, 3.0, 100));
        assert!(!advance(&mut mal_entry, 2.0, 200));
        assert!(advance(&mut mal_entry, 10.0, 300));
        assert_eq!((mal_entry.status, mal_entry.finished), (STATE_COMPLETED, 300));

        let mut al_entry = TrackerLink {
            tracker: SVC_ANILIST,
            ..TrackerLink::default()
        };
        update_track_score(&mut al_entry, 8);
        assert_eq!((al_entry.score, extract_score(&al_entry)), (80.0, 8));

        let mut kt_entry = TrackerLink {
            tracker: SVC_KITSU,
            ..TrackerLink::default()
        };
        update_track_score(&mut kt_entry, 7);
        assert_eq!((kt_entry.score, extract_score(&kt_entry)), (14.0, 7));
    }

    #[test]
    fn test_mangaupdates_zero_based_lists() {
        let mut mu_entry = TrackerLink {
            tracker: SVC_MANGAUPDATES,
            status: 1,
            ..TrackerLink::default()
        };
        assert!(advance(&mut mu_entry, 2.0, 100));
        assert_eq!((mu_entry.status, mu_entry.started), (0, 100));
        assert_eq!(statuses(SVC_MANGAUPDATES).len(), 5);
        assert_eq!(
            unescape_html("Sample Series: Vol. 1 &amp; &quot;Extra&quot;"),
            "Sample Series: Vol. 1 & \"Extra\""
        );
    }

    #[test]
    fn test_extended_trackers_statuses_and_scores() {
        assert_eq!(ALL_SERVICES.len(), 7);
        assert_eq!(service_label(SVC_SHIKIMORI), "Shikimori");
        assert_eq!(service_label(SVC_BANGUMI), "Bangumi");
        assert_eq!(service_label(SVC_MANGABAKA), "MangaBaka");

        let mut mb_entry = TrackerLink {
            tracker: SVC_MANGABAKA,
            ..TrackerLink::default()
        };
        update_track_score(&mut mb_entry, 9);
        assert_eq!((mb_entry.score, extract_score(&mb_entry)), (90.0, 9));

        assert_eq!(normalized_status_label(SVC_BANGUMI, 1), "Plan to Read");
        assert_eq!(normalized_status_label(SVC_BANGUMI, 3), "Reading");
    }
}

mod shikimori {
    use super::*;

    fn to_api_status(status: i64) -> &'static str {
        match status {
            2 => "completed",
            3 => "on_hold",
            4 => "dropped",
            5 => "planned",
            6 => "rewatching",
            _ => "watching",
        }
    }

    fn from_api_status(s: &str) -> i64 {
        match s {
            "completed" => 2,
            "on_hold" => 3,
            "dropped" => 4,
            "planned" => 5,
            "rewatching" => 6,
            _ => 1,
        }
    }

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let url = format!("{SHIKIMORI_API}/mangas?order=popularity&limit=20&search={}", pct_encode(query));
        let data = rest_json(login, "GET", &url, None)?;
        let Some(arr) = data.as_array() else { return Ok(Vec::new()); };
        Ok(arr.iter().filter_map(|m| {
            let id = m["id"].as_i64()?;
            let title = m["name"].as_str().unwrap_or_default().to_string();
            let path = m["url"].as_str().unwrap_or_default();
            Some(TrackerMatch {
                id,
                title,
                kind: m["kind"].as_str().unwrap_or("manga").to_string(),
                year: m["aired_on"].as_str().and_then(|s| s.get(..4)).unwrap_or_default().to_string(),
                chapters: m["chapters"].as_i64().unwrap_or(0),
                url: format!("https://shikimori.io{path}"),
            })
        }).collect())
    }

    pub fn fetch_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<Option<()>, String> {
        let url = format!(
            "{SHIKIMORI_API}/v2/user_rates?user_id={}&target_id={}&target_type=Manga",
            login.user_id, track.media_id
        );
        let data = rest_json(login, "GET", &url, None)?;
        let Some(first) = data.as_array().and_then(|a| a.first()) else {
            return Ok(None);
        };
        let rate_id = first["id"].as_i64();
        track.remote_id = rate_id.unwrap_or(0);
        track.status = from_api_status(first["status"].as_str().unwrap_or("watching"));
        track.last_read = first["chapters"].as_f64().unwrap_or(0.0) as f32;
        track.score = first["score"].as_f64().unwrap_or(0.0) as f32;
        Ok(Some(()))
    }

    pub fn push_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<(), String> {
        let body = json!({
            "user_rate": {
                "user_id": login.user_id.to_string(),
                "target_id": track.media_id,
                "target_type": "Manga",
                "chapters": track.last_read.round() as i64,
                "score": track.score.round() as i64,
                "status": to_api_status(track.status),
            }
        });
        let res = rest_json(login, "POST", &format!("{SHIKIMORI_API}/v2/user_rates"), Some(body))?;
        if let Some(id) = res["id"].as_i64() {
            track.remote_id = id;
        }
        Ok(())
    }
}

mod bangumi {
    use super::*;

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let body = json!({ "keyword": query, "sort": "match", "filter": { "type": [1] } });
        let data = rest_json(login, "POST", &format!("{BANGUMI_API}/v0/search/subjects?limit=20"), Some(body))?;
        let Some(arr) = data["data"].as_array() else { return Ok(Vec::new()); };
        Ok(arr.iter().filter_map(|m| {
            let id = m["id"].as_i64()?;
            let title = m["name_cn"].as_str().filter(|s| !s.is_empty())
                .or_else(|| m["name"].as_str())
                .unwrap_or_default().to_string();
            Some(TrackerMatch {
                id,
                title,
                kind: "manga".to_string(),
                year: m["date"].as_str().and_then(|s| s.get(..4)).unwrap_or_default().to_string(),
                chapters: m["eps"].as_i64().unwrap_or(0),
                url: format!("https://bgm.tv/subject/{id}"),
            })
        }).collect())
    }

    pub fn fetch_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<Option<()>, String> {
        let url = format!("{BANGUMI_API}/v0/users/{}/collections/{}", login.user_id, track.media_id);
        let Ok(data) = rest_json(login, "GET", &url, None) else {
            return Ok(None);
        };
        track.status = data["type"].as_i64().unwrap_or(3);
        track.last_read = data["ep_status"].as_f64().unwrap_or(0.0) as f32;
        track.score = data["rate"].as_f64().unwrap_or(0.0) as f32;
        Ok(Some(()))
    }

    pub fn push_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<(), String> {
        let url = format!("{BANGUMI_API}/v0/users/-/collections/{}", track.media_id);
        let body = json!({
            "type": if track.status > 0 { track.status } else { 3 },
            "rate": (track.score.round() as i64).clamp(0, 10),
            "ep_status": track.last_read.round() as i64,
            "private": false,
        });
        let _ = rest_json(login, "POST", &url, Some(body))?;
        Ok(())
    }
}

mod mangabaka {
    use super::*;

    fn to_api_status(status: i64) -> &'static str {
        match status {
            2 => "completed",
            3 => "paused",
            4 => "dropped",
            5 => "plan_to_read",
            6 => "rereading",
            _ => "reading",
        }
    }

    fn from_api_status(s: &str) -> i64 {
        match s {
            "completed" => 2,
            "paused" => 3,
            "dropped" => 4,
            "plan_to_read" => 5,
            "rereading" => 6,
            _ => 1,
        }
    }

    pub fn search(login: &AuthToken, query: &str) -> Result<Vec<TrackerMatch>, String> {
        let url = format!("{MANGABAKA_API}/v1/series/search?q={}&type_not=novel", pct_encode(query));
        let data = rest_json(login, "GET", &url, None)?;
        let Some(arr) = data["data"].as_array() else { return Ok(Vec::new()); };
        Ok(arr.iter().filter_map(|m| {
            let id = m["id"].as_i64()?;
            let title = m["title"].as_str().unwrap_or_default().to_string();
            Some(TrackerMatch {
                id,
                title,
                kind: m["type"].as_str().unwrap_or("manga").to_string(),
                year: m["year"].as_i64().map(|y| y.to_string()).unwrap_or_default(),
                chapters: m["total_chapters"].as_i64().unwrap_or(0),
                url: format!("https://mangabaka.org/{id}"),
            })
        }).collect())
    }

    pub fn fetch_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<Option<()>, String> {
        let url = format!("{MANGABAKA_API}/v1/my/library/{}", track.media_id);
        let Ok(resp) = rest_json(login, "GET", &url, None) else {
            return Ok(None);
        };
        let d = &resp["data"];
        if d.is_null() {
            return Ok(None);
        }
        track.status = from_api_status(d["state"].as_str().unwrap_or("reading"));
        track.last_read = d["progress_chapter"].as_f64().unwrap_or(0.0) as f32;
        track.score = d["rating"].as_f64().unwrap_or(0.0) as f32;
        Ok(Some(()))
    }

    pub fn push_entry(login: &AuthToken, track: &mut TrackerLink) -> Result<(), String> {
        let url = format!("{MANGABAKA_API}/v1/my/library/{}", track.media_id);
        let mut body = serde_json::Map::new();
        body.insert("state".into(), json!(to_api_status(track.status)));
        if track.last_read > 0.0 {
            body.insert("progress_chapter".into(), json!(track.last_read));
        }
        if track.score > 0.0 {
            body.insert("rating".into(), json!((track.score.round() as i64).clamp(0, 100)));
        }
        let _ = rest_json(login, "PATCH", &url, Some(Value::Object(body)))?;
        Ok(())
    }
}
