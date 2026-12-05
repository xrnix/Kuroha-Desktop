//! Optional local Cloudflare solver backed by Kuroha's `kuroha-wry` binary.
//!
//! The GPUI app already has an in-process WebView fallback and an optional
//! FlareSolverr/Byparr HTTP solver. This module adds the third path: the small
//! headless wry binary from Kuroha's native workspace. It is deliberately
//! best-effort — a missing binary or a failed challenge simply returns `None`
//! so the existing fallbacks still run.

use crate::solver::ChallengeCookies;
use serde_json::Value;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const PREFIX: &str = "KUROHA_WRY_JSON:";
const TIMEOUT_MS: u64 = 45_000;

/// Resolve the solver binary. Prefer an explicit override, then the sibling
/// native workspace during development, then bundled/installed locations.
pub fn binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("KUROHA_WRY_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let candidates = [
        PathBuf::from("../native/kuroha-wry/target/release/kuroha-wry"),
        PathBuf::from("resources/linux/kuroha-wry"),
        PathBuf::from("kuroha-wry"),
    ];
    if let Some(exe) = std::env::current_exe().ok() {
        let dir = exe.parent().unwrap_or(Path::new("."));
        let extra = [
            dir.join("kuroha-wry"),
            dir.join("../resources/linux/kuroha-wry"),
        ];
        for path in extra {
            if path.is_file() {
                return Some(path);
            }
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Run a headless `cf_solve` challenge and translate its cookies/UA into the
/// shape used by `solver::Solved` and `JvmBridge::set_cookies`.
pub fn solve(url: &str, user_agent: Option<&str>, proxy: Option<&str>) -> Option<ChallengeCookies> {
    let binary = binary()?;
    solve_with(&binary, url, user_agent, proxy)
}

fn solve_with(
    binary: &Path,
    url: &str,
    user_agent: Option<&str>,
    proxy: Option<&str>,
) -> Option<ChallengeCookies> {
    if !binary.is_file() {
        return None;
    }
    let mut command = Command::new(binary);
    command
        .arg("--mode")
        .arg("cf_solve")
        .arg("--url")
        .arg(url)
        .arg("--timeout-ms")
        .arg(TIMEOUT_MS.to_string())
        .arg("--headless")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(agent) = user_agent.filter(|agent| !agent.is_empty()) {
        command.arg("--user-agent").arg(agent);
    }
    if let Some(proxy) = proxy.filter(|proxy| !proxy.is_empty()) {
        command.arg("--proxy").arg(proxy);
    }
    let child = command.spawn().ok()?;

    let shared = Arc::new(Mutex::new(Some(child)));
    let (sender, receiver) = mpsc::channel();
    let waiter = shared.clone();
    let sender_clone = sender.clone();
    std::thread::spawn(move || {
        let output = {
            let mut guard = waiter.lock().ok()?;
            guard.take()?.wait_with_output()
        };
        let _ = sender_clone.send(output);
        Some(())
    });

    let output = match receiver.recv_timeout(Duration::from_millis(TIMEOUT_MS + 15_000)) {
        Ok(output) => output.ok()?,
        Err(_) => {
            if let Ok(mut guard) = shared.lock() {
                if let Some(mut child) = guard.take() {
                    let _ = child.kill();
                }
            }
            return None;
        }
    };
    if !output.status.success() {
        return None;
    }

    for line in std::io::BufReader::new(&output.stdout[..]).lines().flatten() {
        let Some(json) = line.strip_prefix(PREFIX) else {
            continue;
        };
        let value: Value = serde_json::from_str(json).ok()?;
        if value.get("ok").is_none() {
            continue;
        }
        if !value.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            return None;
        }
        let cookies = value
            .get("cookies")
            .and_then(Value::as_array)
            .map(|cookies| {
                cookies
                    .iter()
                    .filter_map(|cookie| {
                        let name = cookie.get("name")?.as_str()?;
                        let cookie_value = cookie.get("value")?.as_str()?;
                        let mut line = format!("{name}={cookie_value}");
                        if let Some(domain) = cookie.get("domain").and_then(Value::as_str) {
                            line.push_str(&format!("; Domain={domain}"));
                        }
                        if let Some(path) = cookie.get("path").and_then(Value::as_str) {
                            line.push_str(&format!("; Path={path}"));
                        }
                        if cookie.get("httpOnly").and_then(Value::as_bool).unwrap_or(false) {
                            line.push_str("; HttpOnly");
                        }
                        if cookie.get("secure").and_then(Value::as_bool).unwrap_or(false) {
                            line.push_str("; Secure");
                        }
                        Some(line)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !cookies.iter().any(|cookie| cookie.starts_with("cf_clearance=")) {
            return None;
        }
        let user_agent = value
            .get("userAgent")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        return Some(ChallengeCookies {
            cookies,
            user_agent,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::solve_with;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn parses_a_local_cf_solve_response() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-kuroha-wry");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' 'KUROHA_WRY_JSON:{\"ok\":true,\"finalUrl\":\"https://example.com\",\"userAgent\":\"UA\",\"cookies\":[{\"name\":\"cf_clearance\",\"value\":\"abc\",\"path\":\"/\",\"httpOnly\":true}],\"evalResult\":null,\"error\":null}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let solved = solve_with(&script, "https://example.com", None, None).unwrap();
        assert_eq!(solved.cookies, vec!["cf_clearance=abc; Path=/; HttpOnly"]);
        assert_eq!(solved.user_agent, "UA");
    }

    #[test]
    fn rejects_a_response_without_clearance() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-kuroha-wry");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' 'KUROHA_WRY_JSON:{\"ok\":true,\"finalUrl\":\"https://example.com\",\"cookies\":[],\"error\":null}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(solve_with(&script, "https://example.com", None, None).is_none());
    }
}
