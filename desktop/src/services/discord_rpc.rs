use crate::error::{Error, Result};
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Discord is optional: when the client is not running every call returns `Err` and the Kotlin
/// wrapper turns that into a no-op. The application id is remembered so a dropped pipe can be
/// re-established lazily on the next `set_activity` call.
struct State {
    app_id: Option<String>,
    client: Option<DiscordIpcClient>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            app_id: None,
            client: None,
        })
    })
}

fn lock() -> MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn open_client(app_id: &str) -> Result<DiscordIpcClient> {
    let mut client = DiscordIpcClient::new(app_id).map_err(|e| Error::Discord(e.to_string()))?;
    client.connect().map_err(|e| Error::Discord(e.to_string()))?;
    Ok(client)
}

pub fn connect(app_id: &str) -> Result<()> {
    let app_id = app_id.trim();
    if app_id.is_empty() {
        return Err(Error::Discord("empty application id".to_owned()));
    }
    let mut guard = lock();
    if let Some(mut previous) = guard.client.take() {
        let _ = previous.close();
    }
    guard.client = Some(open_client(app_id)?);
    guard.app_id = Some(app_id.to_owned());
    Ok(())
}

pub fn set_activity(details: &str, state_text: &str, large_image: &str) -> Result<()> {
    let mut guard = lock();
    if guard.client.is_none() {
        let app_id = guard
            .app_id
            .clone()
            .ok_or_else(|| Error::Discord("not connected".to_owned()))?;
        guard.client = Some(open_client(&app_id)?);
    }

    let mut payload = activity::Activity::new();
    if !details.is_empty() {
        payload = payload.details(details);
    }
    if !state_text.is_empty() {
        payload = payload.state(state_text);
    }
    if !large_image.is_empty() {
        payload = payload.assets(activity::Assets::new().large_image(large_image));
    }

    let result = {
        let client = guard.client.as_mut().expect("client is connected above");
        client.set_activity(payload)
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            // Drop the broken pipe; the next call reconnects with the remembered app id.
            guard.client = None;
            Err(Error::Discord(error.to_string()))
        }
    }
}

pub fn clear() -> Result<()> {
    let mut guard = lock();
    let Some(client) = guard.client.as_mut() else {
        return Ok(());
    };
    let result = client.clear_activity();
    if result.is_err() {
        guard.client = None;
    }
    result.map_err(|error| Error::Discord(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_application_id_is_rejected() {
        assert!(connect("   ").is_err());
    }

    #[test]
    fn set_activity_without_connect_is_a_soft_failure() {
        // Nothing was connected, so this must fail without panicking and without blocking.
        let error = set_activity("Reading", "Chapter 1", "cover").unwrap_err();
        assert!(error.to_string().contains("not connected"));
    }
}
