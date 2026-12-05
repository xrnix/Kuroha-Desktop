//! Client for external FlareSolverr / Byparr clearance endpoints.

use serde_json::{Value, json};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

static ENDPOINT: Mutex<String> = Mutex::new(String::new());

pub fn set_url(url: &str) {
    if let Ok(mut guard) = ENDPOINT.lock() {
        *guard = url.trim().trim_end_matches('/').to_string();
    }
}

pub fn url() -> Option<String> {
    ENDPOINT.lock().ok().map(|g| g.clone()).filter(|s| !s.is_empty())
}

pub fn running(base: &str) -> bool {
    let host_port = base
        .split("://")
        .nth(1)
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or_default();
    let addr_str = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    addr_str
        .to_socket_addrs()
        .ok()
        .and_then(|mut iter| iter.next())
        .is_some_and(|sock| TcpStream::connect_timeout(&sock, Duration::from_millis(300)).is_ok())
}

#[derive(Debug)]
pub struct ChallengeCookies {
    pub cookies: Vec<String>,
    pub user_agent: String,
}

pub fn solve(base: &str, target_url: &str) -> Result<ChallengeCookies, String> {
    let req_body = json!({
        "cmd": "request.get",
        "url": target_url,
        "maxTimeout": 60000,
        "returnOnlyCookies": true
    });
    let agent_cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .build();
    let mut resp = ureq::Agent::new_with_config(agent_cfg)
        .post(&format!("{base}/v1"))
        .header("Content-Type", "application/json")
        .send(req_body.to_string())
        .map_err(|err| format!("Solver: {err}"))?;

    let code = resp.status().as_u16();
    let raw = resp.body_mut().read_to_string().map_err(|err| format!("Solver: {err}"))?;
    let parsed: Value = serde_json::from_str(&raw).map_err(|err| format!("Solver: {err}"))?;
    decode_solution(code, &parsed)
}

fn decode_solution(code: u16, doc: &Value) -> Result<ChallengeCookies, String> {
    if code != 200 || doc["status"] != "ok" {
        let detail = doc["message"]
            .as_str()
            .or_else(|| doc["detail"].as_str())
            .unwrap_or("failed");
        return Err(format!("Solver: {detail}"));
    }
    let sol = &doc["solution"];
    let user_agent = sol["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Solver: no user agent")?
        .to_string();

    let now_s = crate::store::epoch_ms() / 1000;
    let cookies: Vec<String> = sol["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| build_cookie_header(item, now_s))
        .collect();

    if !cookies.iter().any(|hdr| hdr.starts_with("cf_clearance=")) {
        return Err("Solver finished without a verification cookie".into());
    }
    Ok(ChallengeCookies { cookies, user_agent })
}

fn build_cookie_header(item: &Value, now_s: i64) -> Option<String> {
    let mut line = format!("{}={}", item["name"].as_str()?, item["value"].as_str()?);
    if let Some(dom) = item["domain"].as_str() {
        line.push_str(&format!("; Domain={}", dom.trim_start_matches('.')));
    }
    line.push_str(&format!("; Path={}", item["path"].as_str().unwrap_or("/")));
    if let Some(exp) = item["expires"].as_f64().filter(|val| *val > 0.0) {
        line.push_str(&format!("; Max-Age={}", (exp as i64 - now_s).max(0)));
    }
    if item["secure"].as_bool() == Some(true) {
        line.push_str("; Secure");
    }
    if item["httpOnly"].as_bool() == Some(true) {
        line.push_str("; HttpOnly");
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_solver_response_parse() {
        let payload = json!({ "status": "ok", "message": "Done", "solution": {
            "userAgent": "Mozilla/5.0 (X11; Linux x86_64; rv:136.0) Gecko/20100101 Firefox/136.0",
            "cookies": [
                { "name": "cf_clearance", "value": "tok_xyz", "domain": ".kuroha.test", "path": "/read", "expires": 2_000_500.0, "secure": true, "httpOnly": true },
                { "name": "session_id", "value": "42", "domain": "kuroha.test", "path": "/", "expires": -1 }
            ]
        }});
        let parsed = decode_solution(200, &payload).unwrap();
        assert_eq!(parsed.user_agent, "Mozilla/5.0 (X11; Linux x86_64; rv:136.0) Gecko/20100101 Firefox/136.0");
        assert_eq!(
            parsed.cookies[0],
            format!(
                "cf_clearance=tok_xyz; Domain=kuroha.test; Path=/read; Max-Age={}; Secure; HttpOnly",
                (2_000_500 - crate::store::epoch_ms() / 1000).max(0)
            )
        );
        assert_eq!(parsed.cookies[1], "session_id=42; Domain=kuroha.test; Path=/");
        assert!(decode_solution(504, &json!({ "detail": "Gateway timeout" })).unwrap_err().contains("Gateway timeout"));
        assert!(decode_solution(200, &json!({ "status": "ok", "solution": { "userAgent": "ua", "cookies": [] } })).is_err());
    }
}
