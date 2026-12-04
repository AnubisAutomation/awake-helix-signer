//! The Kotlin (Android) and Swift (iOS) halves, called with run_mobile_plugin
//! from the app's worker threads (`request_permission` waits for the user).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};

use crate::{Config, Texts};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.sivilization.anubisauto.accountwatch";

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_accountwatch);

pub fn init<R: Runtime, C: DeserializeOwned>(_app: &AppHandle<R>, api: PluginApi<R, C>) -> Result<Accountwatch<R>, Box<dyn std::error::Error>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "AccountwatchPlugin")?;
    #[cfg(target_os = "ios")]
    let handle = api.register_ios_plugin(init_plugin_accountwatch)?;
    Ok(Accountwatch(handle))
}

/// The native watch list and its background check.
pub struct Accountwatch<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Clone for Accountwatch<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[derive(Serialize, Deserialize, Default)]
struct List {
    json: String,
}

#[derive(Deserialize, Default)]
struct Granted {
    granted: bool,
}

#[derive(Serialize)]
struct Url<'a> {
    url: &'a str,
}

impl<R: Runtime> Accountwatch<R> {
    /// The RPC, the "connected" codes and the dashboard; (re)schedules the check.
    pub fn configure(&self, config: &Config) -> Result<(), String> {
        self.0.run_mobile_plugin::<serde_json::Value>("configure", config).map(|_| ()).map_err(|error| error.to_string())
    }

    /// The watch list as stored (JSON text; "" when nothing was stored).
    pub fn load(&self) -> String {
        self.0.run_mobile_plugin::<List>("load", ()).map(|list| list.json).unwrap_or_default()
    }

    /// Store the watch list; starts or stops the background check to match it.
    pub fn save(&self, json: &str) -> Result<(), String> {
        self.0.run_mobile_plugin::<serde_json::Value>("save", List { json: json.to_string() }).map(|_| ()).map_err(|error| error.to_string())
    }

    /// The notification's texts in the page's language.
    pub fn set_texts(&self, texts: &Texts) {
        let _ = self.0.run_mobile_plugin::<serde_json::Value>("setTexts", texts);
    }

    /// Ask for permission to notify (Android 13+, iOS); true when allowed.
    pub fn request_permission(&self) -> bool {
        self.0.run_mobile_plugin::<Granted>("requestPermission", ()).map(|answer| answer.granted).unwrap_or(false)
    }

    /// This device's push token, when the platform gave one (Firebase on
    /// Android with Google Play services and the app's Firebase settings; APNs
    /// on a signed iPhone/iPad build); asks for one when there is none yet.
    pub fn push_token(&self) -> Option<crate::PushToken> {
        self.0.run_mobile_plugin::<crate::PushToken>("pushToken", ()).ok().filter(|push| push.token.as_deref().is_some_and(|token| !token.is_empty()))
    }

    /// Open a web page in the system browser.
    pub fn open_url(&self, url: &str) -> Result<(), String> {
        self.0.run_mobile_plugin::<serde_json::Value>("openUrl", Url { url }).map(|_| ()).map_err(|error| error.to_string())
    }
}
