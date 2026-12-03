//! The remembered key (optional, off unless the user ticks it; at most one per
//! device). Only an encrypted V3 keystore is ever written, to the app's data
//! folder (`remembered-key.json`, mode 0600 on Unix):
//!
//! * desktop (`password`): the keystore the user unlocked (as read), or the
//!   loaded key exported with a new password of at least 8 characters; the
//!   next request asks only for that password;
//! * Android and iOS (`biometric`): the key exported with a random 256-bit
//!   password, and that password sealed behind the device's biometrics
//!   (tauri-plugin-keyvault: Android Keystore / iOS Keychain, biometrics only,
//!   invalidated when biometrics are enrolled again). The page never sees it.
//!
//! On phones the same biometrics can also stand in for a typed confirmation
//! word (ACTIVATE, REVOKE…): `confirm` shows the system prompt and lets one
//! signature through within a minute (`take_confirmation`); the page cannot
//! skip it, as the sign commands ask the vault, not the page.
//!
//! Unlocking gives a key in memory exactly like typing it: it is wiped after
//! signing, on Forget and after 10 idle minutes, as before.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use helix_signer_core::msg;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::backend::{KeyInput, Secret};
use crate::views::CommandError;

pub use tauri_plugin_keyvault::{Error as BiometricError, Prompt};

pub const FILE_NAME: &str = "remembered-key.json";
const VERSION: u32 = 1;
const MIN_PASSWORD: usize = 8;

/// How the remembered key is unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    Password,
    Biometric,
}

/// What the page shows of a remembered key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedView {
    pub address: String,
    pub method: Method,
}

/// What this device offers and what it remembers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultView {
    /// How a key would be remembered here; null when it cannot be (a phone without biometrics).
    pub method: Option<Method>,
    /// "face", "fingerprint" or "" (phones; the page names the prompt).
    pub biometry: String,
    pub remembered: Option<RememberedView>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u32,
    address: String,
    method: Method,
    /// An encrypted V3 keystore (JSON text).
    keystore: String,
}

/// The device's biometric seal (the keyvault plugin on phones; a fake in tests).
pub trait Biometrics: Send + Sync {
    fn status(&self) -> tauri_plugin_keyvault::Status;
    fn seal(&self, secret: &str, prompt: &Prompt) -> Result<(), BiometricError>;
    fn unseal(&self, prompt: &Prompt) -> Result<Zeroizing<String>, BiometricError>;
    /// A biometric check only (nothing sealed or read).
    fn confirm(&self, prompt: &Prompt) -> Result<(), BiometricError>;
    fn clear(&self);
}

pub struct Vault {
    dir: PathBuf,
    /// Some on Android and iOS: remembering is biometric there, never by password.
    biometrics: Option<Arc<dyn Biometrics>>,
    /// When the owner last confirmed a signature with biometrics (used once).
    confirmed: Mutex<Option<Instant>>,
}

/// How long a biometric confirmation stays valid for the signature it was asked for.
pub const CONFIRMATION_TTL: Duration = Duration::from_secs(60);

fn refused(error: helix_signer_core::Message) -> CommandError {
    CommandError::refused(error)
}

fn biometric_error(error: BiometricError) -> CommandError {
    match error {
        BiometricError::Cancelled => CommandError::new("cancelled", msg!("vault.cancelled", "Cancelled; nothing was unlocked or saved.")),
        BiometricError::Invalidated => refused(msg!(
            "vault.invalidated",
            "The remembered key is no longer available (the device's biometrics changed). It was forgotten: use your key again, and tick Remember to save it anew."
        )),
        BiometricError::Lockout => refused(msg!("vault.lockout", "Too many attempts: biometrics are locked for now. Try again later, or use your key.")),
        BiometricError::Unavailable => refused(msg!("vault.noBiometrics", "Set up a fingerprint or Face ID on this device to remember a key.")),
        BiometricError::Failed(detail) => CommandError::error(msg!("vault.biometricFailed", "The biometric check failed: {detail}", detail = detail)),
    }
}

/// A random 256-bit password as hex (biometric method).
fn random_password() -> Result<Zeroizing<String>, CommandError> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(bytes.as_mut()).map_err(|error| CommandError::io(format!("no randomness: {error}")))?;
    let mut text = Zeroizing::new(String::with_capacity(64));
    for byte in bytes.iter() {
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(text)
}

impl Vault {
    pub fn new(dir: impl Into<PathBuf>, biometrics: Option<Arc<dyn Biometrics>>) -> Self {
        Self { dir: dir.into(), biometrics, confirmed: Mutex::new(None) }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn read(&self) -> Option<Stored> {
        let text = std::fs::read_to_string(self.path()).ok()?;
        let stored: Stored = serde_json::from_str(&text).ok()?;
        (stored.version == VERSION).then_some(stored)
    }

    fn write(&self, stored: &Stored) -> Result<(), CommandError> {
        let failed = |error: std::io::Error| CommandError::error(msg!("vault.saveFailed", "Could not save the remembered key: {detail}", detail = error.to_string()));
        std::fs::create_dir_all(&self.dir).map_err(failed)?;
        let text = serde_json::to_string_pretty(stored).map_err(|error| CommandError::io(error.to_string()))?;
        let temporary = self.dir.join(format!("{FILE_NAME}.tmp"));
        write_private(&temporary, text.as_bytes()).map_err(failed)?;
        std::fs::rename(&temporary, self.path()).map_err(failed)
    }

    /// How a key is remembered on this device (None: a phone without usable biometrics).
    pub fn method(&self) -> Option<Method> {
        match &self.biometrics {
            None => Some(Method::Password),
            Some(biometrics) => biometrics.status().available.then_some(Method::Biometric),
        }
    }

    pub fn view(&self) -> VaultView {
        let biometry = self.biometrics.as_ref().map(|biometrics| biometrics.status()).unwrap_or_default();
        let method = match &self.biometrics {
            None => Some(Method::Password),
            Some(_) => biometry.available.then_some(Method::Biometric),
        };
        VaultView {
            method,
            biometry: biometry.kind,
            remembered: self.read().map(|stored| RememberedView { address: stored.address, method: stored.method }),
        }
    }

    /// Remember the loaded key (`address`). `keystore`: the keystore text the
    /// key was read from, if any; `password`: a new password (desktop; required
    /// unless `keystore` is given); `export`: the loaded key as a keystore
    /// encrypted with the given password.
    pub fn remember(
        &self,
        address: &str,
        keystore: Option<String>,
        password: Option<&str>,
        export: &dyn Fn(&str) -> Result<String, CommandError>,
        prompt: &Prompt,
    ) -> Result<RememberedView, CommandError> {
        let method = self
            .method()
            .ok_or_else(|| refused(msg!("vault.noBiometrics", "Set up a fingerprint or Face ID on this device to remember a key.")))?;
        let keystore = match method {
            Method::Biometric => {
                let biometrics = self.biometrics.as_ref().expect("biometric method without biometrics");
                let secret = random_password()?;
                let keystore = export(&secret)?;
                biometrics.seal(&secret, prompt).map_err(biometric_error)?;
                keystore
            }
            Method::Password => match (password.filter(|value| !value.is_empty()), keystore) {
                (Some(password), _) => {
                    if password.chars().count() < MIN_PASSWORD {
                        return Err(refused(msg!("app.passwordShort", "Use a password of at least 8 characters.")));
                    }
                    export(password)?
                }
                (None, Some(keystore)) => keystore,
                (None, None) => {
                    return Err(refused(msg!("vault.needPassword", "Choose a password (at least 8 characters) to remember this key.")));
                }
            },
        };
        self.write(&Stored { version: VERSION, address: address.to_string(), method, keystore })?;
        Ok(RememberedView { address: address.to_string(), method })
    }

    /// The key input of the remembered key: its keystore and the password
    /// (typed on desktop, unsealed by biometrics on phones), and its address.
    /// Phones: the owner confirms a signature with biometrics instead of
    /// typing its word. The next sign command within `CONFIRMATION_TTL` may
    /// go ahead without the word (once).
    pub fn confirm(&self, prompt: &Prompt) -> Result<(), CommandError> {
        let Some(biometrics) = self.biometrics.as_ref().filter(|biometrics| biometrics.status().available) else {
            return Err(refused(msg!("vault.noBiometricConfirm", "This device has no fingerprint or Face ID set up: type the word to sign.")));
        };
        *self.confirmed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        biometrics.confirm(prompt).map_err(|error| match error {
            BiometricError::Cancelled => CommandError::new("cancelled", msg!("vault.confirmCancelled", "Cancelled; nothing was signed.")),
            BiometricError::Lockout => refused(msg!("vault.confirmLockout", "Too many attempts: biometrics are locked for now. Type the word to sign.")),
            other => biometric_error(other),
        })?;
        *self.confirmed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
        Ok(())
    }

    /// Whether a biometric confirmation is waiting (and recent); it is used up either way.
    pub fn take_confirmation(&self) -> bool {
        self.confirmed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .is_some_and(|at| at.elapsed() <= CONFIRMATION_TTL)
    }

    pub fn unlock(&self, password: Option<Secret>, prompt: &Prompt) -> Result<(KeyInput, String), CommandError> {
        let stored = self.read().ok_or_else(|| refused(msg!("vault.none", "No key is remembered on this device.")))?;
        let password = match stored.method {
            Method::Password => {
                let password = password.filter(|value| !value.0.is_empty());
                password.ok_or_else(|| refused(msg!("vault.typePassword", "Type the password of the remembered key.")))?
            }
            Method::Biometric => {
                let Some(biometrics) = self.biometrics.as_ref() else {
                    return Err(refused(msg!("vault.noBiometrics", "Set up a fingerprint or Face ID on this device to remember a key.")));
                };
                match biometrics.unseal(prompt) {
                    Ok(secret) => Secret(secret),
                    Err(BiometricError::Invalidated) => {
                        self.forget();
                        return Err(biometric_error(BiometricError::Invalidated));
                    }
                    Err(error) => return Err(biometric_error(error)),
                }
            }
        };
        Ok((KeyInput::Keystore { path: None, json: Some(stored.keystore), password }, stored.address))
    }

    /// Delete the remembered key (and its biometric seal).
    pub fn forget(&self) {
        let _ = std::fs::remove_file(self.path());
        if let Some(biometrics) = &self.biometrics {
            biometrics.clear();
        }
    }
}

/// The unlocked key must be the remembered one.
pub fn same_address(loaded: &str, remembered: &str) -> Result<(), CommandError> {
    if loaded.eq_ignore_ascii_case(remembered) {
        Ok(())
    } else {
        Err(refused(msg!(
            "vault.mismatch",
            "The remembered keystore unlocked {loaded}, not {remembered}; it was not used.",
            loaded = loaded.to_string(),
            remembered = remembered.to_string()
        )))
    }
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Windows: the per-user application data folder is private to the user.
    std::fs::write(path, bytes)
}
