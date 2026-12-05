//! Thin wrapper around the OS credential store.
//!
//! Google Drive refresh tokens and Discord credentials live in the platform keyring (Secret
//! Service / Keychain / Credential Manager) instead of a JSON file. The Kotlin wrapper calls these
//! functions from `Dispatchers.IO`, because Secret Service can block on a D-Bus round trip.

use crate::error::{Error, Result};

fn validate(service: &str, account: &str) -> Result<()> {
    if service.trim().is_empty() {
        return Err(Error::Keyring("empty service name".to_owned()));
    }
    if account.trim().is_empty() {
        return Err(Error::Keyring("empty account name".to_owned()));
    }
    Ok(())
}

pub fn set(service: &str, account: &str, secret: &str) -> Result<()> {
    validate(service, account)?;
    let entry = keyring::Entry::new(service, account).map_err(describe)?;
    entry.set_password(secret).map_err(describe)
}

/// Returns `Ok(None)` when the credential was never stored, so callers can fall back to a legacy
/// file without treating "not found" as an error.
pub fn get(service: &str, account: &str) -> Result<Option<String>> {
    validate(service, account)?;
    let entry = keyring::Entry::new(service, account).map_err(describe)?;
    match entry.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(describe(error)),
    }
}

pub fn delete(service: &str, account: &str) -> Result<()> {
    validate(service, account)?;
    let entry = keyring::Entry::new(service, account).map_err(describe)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(describe(error)),
    }
}

fn describe(error: keyring::Error) -> Error {
    Error::Keyring(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_identifiers_are_rejected_before_touching_the_os() {
        assert!(set("", "account", "secret").is_err());
        assert!(set("service", "  ", "secret").is_err());
        assert!(get("", "account").is_err());
        assert!(delete("service", "").is_err());
    }
}
