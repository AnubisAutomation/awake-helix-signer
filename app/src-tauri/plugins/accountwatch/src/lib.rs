//! The background half of "check account connections" of the Anubis Automation
//! Script Signer on Android and iOS: no push server is involved, the phone
//! itself reads the chain.
//!
//! * The list of watched accounts (addresses and their last seen state, never
//!   a key) lives in the platform's own storage (Android shared preferences,
//!   iOS user defaults), so the background check reads it without the app.
//!   The app reads and writes it through [`Accountwatch::load`] and
//!   [`Accountwatch::save`].
//! * Android: a WorkManager periodic job (every 15 minutes, network required)
//!   calls `eth_getCode` on the app's RPC for each account. An account that was
//!   delegated to one of the reviewed Diamonds and no longer is becomes
//!   "lost" and gets one local notification (one per change); tapping it
//!   opens the website's dashboard.
//! * iOS: the same check in a `BGAppRefreshTask` (iOS decides when it runs;
//!   best effort), with a `UNUserNotificationCenter` notification.
//!
//! Nothing here is callable from the page: there are no Tauri commands and no
//! permissions, the app calls the native code from Rust.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

#[cfg(mobile)]
mod mobile;
#[cfg(mobile)]
pub use mobile::Accountwatch;

/// What the background check needs to know, set by the app at every start.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// The Anubis RPC the app uses.
    pub rpc: String,
    /// The account codes that mean "connected": `0xef0100` + each reviewed
    /// Diamond's address, lowercase.
    pub ours: Vec<String>,
    /// Opened when the notification is tapped.
    pub dashboard: String,
    /// The HTTP User-Agent of the RPC requests (the app's own).
    pub agent: String,
}

/// The notification's texts in the page's language; `{address}` in the body
/// is replaced by the account's short address (0x1234…abcd).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Texts {
    pub title: String,
    pub body: String,
    /// An auto top-up sent DAI to the gas wallet; `{amount}` and `{address}` in the body.
    #[serde(default)]
    pub top_up_title: String,
    #[serde(default)]
    pub top_up_body: String,
}

/// This device's push token (the website sends the alerts too, through APNs
/// or Firebase Cloud Messaging): `ios` or `android` and the token.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PushToken {
    pub platform: String,
    pub token: Option<String>,
}

/// The plugin. On Android and iOS it registers the native code and manages a
/// `Accountwatch`; on desktop it does nothing (the app checks while it runs).
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("accountwatch")
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                use tauri::Manager;
                let watch = mobile::init(app, api)?;
                app.manage(watch);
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
    fn config_and_texts_are_sent_flat_in_camel_case() {
        let config = Config { rpc: "https://rpc".into(), ours: vec!["0xef0100ab".into()], dashboard: "https://site/dashboard".into(), agent: "a/1".into() };
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            serde_json::json!({"rpc": "https://rpc", "ours": ["0xef0100ab"], "dashboard": "https://site/dashboard", "agent": "a/1"})
        );
        let texts = Texts { title: "T".into(), body: "B {address}".into(), top_up_title: "U".into(), top_up_body: "V {address}".into() };
        assert_eq!(serde_json::to_value(&texts).unwrap(), serde_json::json!({"title": "T", "body": "B {address}", "topUpTitle": "U", "topUpBody": "V {address}"}));
    }
}
