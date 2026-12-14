//! macOS Keychain adapter. Run these blocking calls on the storage worker.
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

const SERVICE: &str = "Aether API Client";

fn account(id: &str) -> Result<&str, String> {
    if id.trim().is_empty() || id.contains('\0') {
        return Err("Missing or invalid keyring reference.".into());
    }
    Ok(id)
}

pub fn get_secret(id: &str) -> Result<String, String> {
    let bytes = get_generic_password(SERVICE, account(id)?)
        .map_err(|_| "Secret missing or Keychain unavailable.")?;
    String::from_utf8(bytes).map_err(|_| "Keychain value is not valid UTF-8.".into())
}

pub fn set_secret(id: &str, value: &str) -> Result<(), String> {
    if value.contains('\0') {
        return Err("Keyring values cannot contain a NUL character.".into());
    }
    set_generic_password(SERVICE, account(id)?, value.as_bytes())
        .map_err(|_| "Could not save the secret to Keychain.".into())
}

pub fn delete_secret(id: &str) -> Result<(), String> {
    delete_generic_password(SERVICE, account(id)?)
        .map_err(|_| "Could not remove the secret from Keychain.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_invalid_accounts_before_keychain_access() {
        for id in ["", "   ", "invalid\0id"] {
            assert!(account(id).is_err());
        }
        assert_eq!(account("workspace:id").unwrap(), "workspace:id");
    }
}
