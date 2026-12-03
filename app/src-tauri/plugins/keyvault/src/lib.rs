//! A secret sealed behind the device's biometrics, for the optional
//! "remember this key" of the Anubis Automation Script Signer on Android and iOS.
//!
//! * Android: an AES-256-GCM key in the Android Keystore that can only be used
//!   after a strong biometric check (`setUserAuthenticationRequired`, no
//!   device-credential fallback) and is invalidated when biometrics are
//!   enrolled again; the sealed bytes live in the app's private preferences.
//! * iOS: a Keychain item with `.biometryCurrentSet` access control (this
//!   device only, Face ID / Touch ID only, invalidated by a biometry change).
//!
//! `confirm` is a plain biometric check (nothing sealed or read) with which
//! the owner confirms a signature instead of typing its word; the app asks
//! for it from Rust and lets one signature through after it.
//!
//! The secret the app seals is a random password that encrypts the remembered
//! keystore; the private key itself is never handed to the platform code.
//! Nothing here is callable from the page: there are no Tauri commands and no
//! permissions, the app calls the native code from Rust.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

#[cfg(mobile)]
mod mobile;
#[cfg(mobile)]
pub use mobile::Keyvault;

/// The texts of the system's biometric prompt, in the page's language.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub title: String,
    pub subtitle: String,
    pub cancel: String,
}

/// What the device offers.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Strong biometrics are enrolled and usable now.
    pub available: bool,
    /// "face", "fingerprint" or "" (unknown).
    #[serde(default)]
    pub kind: String,
}

/// Why sealing or unsealing did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The user cancelled the prompt.
    Cancelled,
    /// The sealed secret is gone: biometrics were enrolled again, or nothing was sealed.
    Invalidated,
    /// Too many failed attempts.
    Lockout,
    /// No strong biometrics enrolled (or no hardware).
    Unavailable,
    /// Anything else, with the platform's text.
    Failed(String),
}

impl Error {
    /// The error of a native rejection code.
    pub fn from_code(code: Option<&str>, message: &str) -> Self {
        match code {
            Some("cancelled") => Error::Cancelled,
            Some("invalidated") => Error::Invalidated,
            Some("lockout") => Error::Lockout,
            Some("unavailable") => Error::Unavailable,
            _ => Error::Failed(message.to_string()),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => f.write_str("cancelled"),
            Error::Invalidated => f.write_str("invalidated"),
            Error::Lockout => f.write_str("too many attempts"),
            Error::Unavailable => f.write_str("biometrics unavailable"),
            Error::Failed(message) => f.write_str(message),
        }
    }
}

/// The plugin. On Android and iOS it registers the native code and manages a
/// `Keyvault`; on desktop it does nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("keyvault")
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                use tauri::Manager;
                let vault = mobile::init(app, api)?;
                app.manage(vault);
            }
            #[cfg(not(mobile))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_native_codes() {
        assert_eq!(Error::from_code(Some("cancelled"), "x"), Error::Cancelled);
        assert_eq!(Error::from_code(Some("invalidated"), "x"), Error::Invalidated);
        assert_eq!(Error::from_code(Some("lockout"), "x"), Error::Lockout);
        assert_eq!(Error::from_code(Some("unavailable"), "x"), Error::Unavailable);
        assert_eq!(Error::from_code(Some("other"), "boom"), Error::Failed("boom".into()));
        assert_eq!(Error::from_code(None, "boom"), Error::Failed("boom".into()));
    }

    #[test]
    fn prompt_is_sent_flat_in_camel_case() {
        let prompt = Prompt { title: "T".into(), subtitle: "S".into(), cancel: "C".into() };
        assert_eq!(serde_json::to_value(&prompt).unwrap(), serde_json::json!({"title": "T", "subtitle": "S", "cancel": "C"}));
        let status: Status = serde_json::from_value(serde_json::json!({"available": true})).unwrap();
        assert_eq!(status, Status { available: true, kind: String::new() });
    }
}
