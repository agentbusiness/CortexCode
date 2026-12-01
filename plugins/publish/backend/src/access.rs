//! Who may see a site, as the gate enforces it (`gate/`, run next to the app on a server):
//!
//! - **anyone**: open.
//! - **password**: the gate checks the password against its Argon2 hash, then sets a signed
//!   cookie. Only the hash leaves this computer; it is kept in the Keychain.
//! - **invited**: a link per person, `https://<site>/_cx/invite/<id>.<until_ms>.<signature>`, the
//!   signature HMAC-SHA256 over `invite|<id>|<until_ms>` with the site's key; the gate exchanges a
//!   valid link that is not taken back for a cookie that ends with it. Taking a link back writes
//!   the gate's list of taken-back ids again.
//! - **mesh**: later (members pass with their key); the gate has the hook and refuses for now.
//!
//! The site's key (32 random bytes, hex) is made once and kept in the Keychain; the gate holds a
//! copy on the server (a file only root and the SSH user can read).

use crate::secrets;
use argon2::password_hash::{PasswordHasher, SaltString, rand_core::OsRng};
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// An invitation lasts this long when the person names no end.
pub const INVITE_DAYS: u64 = 30;

/// The site's signing key, made and kept on first use.
pub async fn site_key(site: &str) -> Result<String, String> {
    let account = secrets::account::site_key(site);
    if let Some(key) = secrets::get_async(account.clone()).await?.filter(|key| key.len() == 64) {
        return Ok(key);
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("no randomness for the site's key: {error}"))?;
    let key = hex::encode(bytes);
    secrets::set_async(account, key.clone()).await?;
    Ok(key)
}

/// The Argon2id hash of a password, in the PHC string form the gate verifies.
pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    argon2::Argon2::default().hash_password(password.as_bytes(), &salt).map(|hash| hash.to_string()).map_err(|error| format!("the password could not be hashed: {error}"))
}

/// HMAC-SHA256 of `message` with the hex `key`, as hex.
pub fn sign(key_hex: &str, message: &str) -> String {
    let key = hex::decode(key_hex).unwrap_or_default();
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&key) else { return String::new() };
    mac.update(message.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// An invitation's token: `<id>.<until_ms>.<signature>`.
pub fn invite_token(key_hex: &str, invite_id: &str, until_ms: u64) -> String {
    let signature = sign(key_hex, &format!("invite|{invite_id}|{until_ms}"));
    format!("{invite_id}.{until_ms}.{signature}")
}

/// The link a person opens.
pub fn invite_link(base_url: &str, token: &str) -> String {
    format!("{}/_cx/invite/{token}", base_url.trim_end_matches('/'))
}

/// A new password's hash, kept in the Keychain; or the one kept before.
pub async fn password_hash(site: &str, password: Option<&str>) -> Result<Option<String>, String> {
    let account = secrets::account::site_password(site);
    match password.map(str::trim).filter(|password| !password.is_empty()) {
        Some(password) => {
            if password.chars().count() < 6 {
                return Err("Choose a password of at least 6 characters.".to_owned());
            }
            let password = password.to_owned();
            let hash = tokio::task::spawn_blocking(move || hash_password(&password)).await.map_err(|error| error.to_string())??;
            secrets::set_async(account, hash.clone()).await?;
            Ok(Some(hash))
        }
        None => secrets::get_async(account).await,
    }
}
