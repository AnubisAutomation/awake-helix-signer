//! The Kotlin (Android) and Swift (iOS) halves, called with run_mobile_plugin.
//! Each call blocks until the user answered the system prompt: call it off
//! the main thread (the app's commands run on a worker thread).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};
use zeroize::Zeroizing;

use crate::{Error, Prompt, Status};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.sivilization.anubisauto.keyvault";

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_keyvault);

pub fn init<R: Runtime, C: DeserializeOwned>(_app: &AppHandle<R>, api: PluginApi<R, C>) -> Result<Keyvault<R>, Box<dyn std::error::Error>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "KeyvaultPlugin")?;
    #[cfg(target_os = "ios")]
    let handle = api.register_ios_plugin(init_plugin_keyvault)?;
    Ok(Keyvault(handle))
}

/// The device's biometric-sealed secret slot (one per app).
pub struct Keyvault<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Clone for Keyvault<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SealArgs<'a> {
    secret: &'a str,
    #[serde(flatten)]
    prompt: &'a Prompt,
}

#[derive(Deserialize)]
struct Unsealed {
    secret: String,
}

fn rejected(error: PluginInvokeError) -> Error {
    match error {
        PluginInvokeError::InvokeRejected(response) => {
            Error::from_code(response.code.as_deref(), response.message.as_deref().unwrap_or("rejected"))
        }
        other => Error::Failed(other.to_string()),
    }
}

impl<R: Runtime> Keyvault<R> {
    /// Whether strong biometrics can be used now.
    pub fn status(&self) -> Status {
        self.0.run_mobile_plugin::<Status>("status", ()).unwrap_or_default()
    }

    /// Seal `secret` (replacing what was sealed); shows the biometric prompt.
    pub fn seal(&self, secret: &str, prompt: &Prompt) -> Result<(), Error> {
        self.0.run_mobile_plugin::<serde_json::Value>("seal", SealArgs { secret, prompt }).map(|_| ()).map_err(rejected)
    }

    /// The sealed secret, after the biometric prompt.
    pub fn unseal(&self, prompt: &Prompt) -> Result<Zeroizing<String>, Error> {
        let mut answer = self.0.run_mobile_plugin::<Unsealed>("unseal", prompt).map_err(rejected)?;
        Ok(Zeroizing::new(std::mem::take(&mut answer.secret)))
    }

    /// A biometric check only (nothing sealed or read): the owner confirms a signature.
    pub fn confirm(&self, prompt: &Prompt) -> Result<(), Error> {
        self.0.run_mobile_plugin::<serde_json::Value>("confirm", prompt).map(|_| ()).map_err(rejected)
    }

    /// Delete the sealed secret and its key.
    pub fn clear(&self) {
        let _ = self.0.run_mobile_plugin::<serde_json::Value>("clear", ());
    }
}
