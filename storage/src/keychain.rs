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

// Security.framework's errSecItemNotFound.
const ITEM_NOT_FOUND: i32 = -25300;

pub fn get_secret(id: &str) -> Result<String, String> {
    find_secret(id)?.ok_or_else(|| "Secret missing or Keychain unavailable.".into())
}

/// `Ok(None)` only when no item exists. A refused or cancelled prompt is an error.
pub fn find_secret(id: &str) -> Result<Option<String>, String> {
    let bytes = match get_generic_password(SERVICE, account(id)?) {
        Ok(bytes) => bytes,
        Err(error) if error.code() == ITEM_NOT_FOUND => return Ok(None),
        Err(_) => return Err("Secret missing or Keychain unavailable.".into()),
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "Keychain value is not valid UTF-8.".into())
}

pub fn set_secret(id: &str, value: &str) -> Result<(), String> {
    if value.contains('\0') {
        return Err("Keyring values cannot contain a NUL character.".into());
    }
    set_generic_password(SERVICE, account(id)?, value.as_bytes())
        .map_err(|_| "Could not save the secret to Keychain.".into())
}

pub fn delete_secret(id: &str) -> Result<(), String> {
    deletion_result(delete_generic_password(SERVICE, account(id)?))
}

fn deletion_result(result: security_framework::base::Result<()>) -> Result<(), String> {
    // A blank placeholder need never have had a Keychain record, even when
    // its ID is retired.
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
        Err(_) => Err("Could not remove the secret from Keychain.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletion_accepts_only_success_or_an_absent_item() {
        use security_framework::base::Error;
        assert!(deletion_result(Ok(())).is_ok());
        assert!(deletion_result(Err(Error::from_code(-25300))).is_ok());
        assert!(deletion_result(Err(Error::from_code(-25293))).is_err());
    }

    #[test]
    fn reject_invalid_accounts_before_keychain_access() {
        for id in ["", "   ", "invalid\0id"] {
            assert!(account(id).is_err());
        }
        assert_eq!(account("workspace:id").unwrap(), "workspace:id");
    }
}
