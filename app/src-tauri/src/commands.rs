//! Tauri commands: thin wrappers that run the controller off the UI thread.

use std::sync::Arc;

use helix_signer_core::{msg, Message};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use crate::backend::{Core, KeyInput, Secret, TopUpEdit};
use crate::controller::Controller;
use crate::desktop;
use crate::vault::{self, Prompt, RememberedView, VaultView};
use crate::watch::WatchView;
use crate::views::{
    AppInfo, CommandError, CommandResult, KeyView, LinkView, ListingView, PendingView, PingView, RevokeOutcome, SessionView, SetupView,
    SignResult,
};
use crate::AppState;

type Shared = Arc<Controller<crate::backend::RealCore>>;

/// Run blocking controller work on a worker thread.
async fn work<T: Send + 'static>(controller: Shared, job: impl FnOnce(&Controller<crate::backend::RealCore>) -> CommandResult<T> + Send + 'static) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(move || job(&controller))
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))?
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    let core = &state.controller.core;
    AppInfo {
        version: helix_signer_core::VERSION.to_string(),
        os: desktop::os_name(),
        arch: desktop::arch_name(),
        mobile: desktop::mobile(),
        chain_id: core.chain_id(),
        rpc: core.rpc_url(),
        default_api: core.default_api(),
        development: core.development(),
        selftest: state.options.selftest,
        launched_for_ping: state.options.launched_for_ping(),
    }
}

/// The link the app was opened with (or one that arrived before the page
/// listened); from now on links arrive as `signer://link` events.
#[tauri::command]
pub fn initial_link(state: State<'_, AppState>) -> Option<String> {
    let mut inbox = state.inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let first = !inbox.ready;
    inbox.ready = true;
    let pending = inbox.pending.take();
    pending.or_else(|| if first { state.options.link.clone() } else { None })
}

#[tauri::command]
pub fn open_link(state: State<'_, AppState>, url: String) -> CommandResult<LinkView> {
    state.controller.open_link(&url)
}

#[tauri::command]
pub fn close_request(state: State<'_, AppState>) -> CommandResult<()> {
    state.controller.close_request()
}

#[tauri::command]
pub async fn load_key(state: State<'_, AppState>, source: KeyInput) -> CommandResult<KeyView> {
    work(Arc::clone(&state.controller), move |controller| controller.load_key(source)).await
}

#[tauri::command]
pub fn key_status(state: State<'_, AppState>) -> Option<KeyView> {
    state.controller.key_status()
}

#[tauri::command]
pub async fn forget_key(state: State<'_, AppState>) -> CommandResult<()> {
    work(Arc::clone(&state.controller), |controller| {
        controller.forget_key();
        Ok(())
    })
    .await
}

// ------------------------------------------------------- remembered key

/// What this device offers for "remember this key" and what it remembers.
#[tauri::command]
pub async fn vault_status(state: State<'_, AppState>) -> CommandResult<VaultView> {
    let vault = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || vault.view()).await.map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

/// Remember the loaded key on this device (desktop: its keystore as read, or
/// encrypted with `password`; phones: sealed behind biometrics).
#[tauri::command]
pub async fn remember_key(state: State<'_, AppState>, password: Option<Secret>, prompt: Prompt) -> CommandResult<RememberedView> {
    let vault = Arc::clone(&state.vault);
    work(Arc::clone(&state.controller), move |controller| {
        let address = controller.key_status().ok_or_else(CommandError::no_key)?.address;
        let password = password.as_ref().map(|secret| secret.0.as_str());
        let export = |with: &str| controller.export_keystore(with);
        vault.remember(&address, controller.keystore_text(), password, &export, &prompt)
    })
    .await
}

/// Unlock the remembered key (its password, or the device's biometrics).
#[tauri::command]
pub async fn unlock_remembered(state: State<'_, AppState>, password: Option<Secret>, prompt: Prompt) -> CommandResult<KeyView> {
    let vault = Arc::clone(&state.vault);
    work(Arc::clone(&state.controller), move |controller| {
        if let Some(view) = controller.key_status() {
            return Ok(view);
        }
        let (input, remembered) = vault.unlock(password, &prompt)?;
        let view = controller.load_key(input)?;
        if let Err(error) = vault::same_address(&view.address, &remembered) {
            controller.forget_key();
            return Err(error);
        }
        Ok(view)
    })
    .await
}

/// Delete the remembered key from this device.
#[tauri::command]
pub async fn forget_remembered(state: State<'_, AppState>) -> CommandResult<()> {
    let vault = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || vault.forget()).await.map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

#[tauri::command]
pub async fn prepare_request(state: State<'_, AppState>) -> CommandResult<SessionView> {
    work(Arc::clone(&state.controller), |controller| controller.prepare_request()).await
}

#[tauri::command]
pub async fn customize(state: State<'_, AppState>, request: Value) -> CommandResult<SessionView> {
    work(Arc::clone(&state.controller), move |controller| controller.customize(&request)).await
}

/// Sign the verified plan; `replace_foreign`: the owner ticked the box to
/// replace another platform's delegation. A grant or restore that succeeded
/// puts the account on the watch list.
/// `biometric`: the owner confirmed with the device's biometrics
/// (`confirm_biometric`, phones) instead of typing the word.
#[tauri::command]
pub async fn sign(state: State<'_, AppState>, word: String, replace_foreign: Option<bool>, biometric: Option<bool>, language: Option<String>) -> CommandResult<SignResult> {
    let watch = Arc::clone(&state.watch);
    let vault = Arc::clone(&state.vault);
    let pusher = Arc::clone(&state.controller);
    work(Arc::clone(&state.controller), move |controller| {
        let replace = replace_foreign.unwrap_or(false);
        let result = if biometric.unwrap_or(false) {
            if !vault.take_confirmation() {
                return Err(no_confirmation());
            }
            controller.sign_after_biometrics(replace)?
        } else {
            controller.sign_replacing(&word, replace)?
        };
        if matches!(result.kind.as_str(), "grant" | "bundle" | "restore") {
            // Not watching it is no reason to fail what was signed.
            let _ = watch.add(&result.owner);
            // The website's alerts reach this device too (APNs, Firebase): its
            // token goes with the plan just signed, off the window's path.
            let language = language.unwrap_or_default();
            std::thread::spawn(move || {
                if let Some((platform, token)) = watch.push_token() {
                    let _ = pusher.register_push(&platform, &token, &language);
                }
            });
        }
        Ok(result)
    })
    .await
}

/// An account's auto top-up (the loaded key's when none is named).
#[tauri::command]
pub async fn top_up_status(state: State<'_, AppState>, owner: Option<String>) -> CommandResult<Option<Value>> {
    work(Arc::clone(&state.controller), move |controller| controller.top_up_status(owner)).await
}

/// The owner's own change of the auto top-up limits, ready to sign.
#[tauri::command]
pub async fn top_up_edit(state: State<'_, AppState>, edit: TopUpEdit) -> CommandResult<SessionView> {
    work(Arc::clone(&state.controller), move |controller| controller.top_up_edit(&edit)).await
}

/// Cancel the signing in progress: it stops at its next step (before the
/// broadcast nothing is sent; after it the receipt is no longer awaited).
#[tauri::command]
pub fn cancel_sign(state: State<'_, AppState>) -> bool {
    state.controller.cancel_signing()
}

// ------------------------------------------------- watched accounts

#[tauri::command]
pub async fn watch_status(state: State<'_, AppState>) -> CommandResult<WatchView> {
    let watch = Arc::clone(&state.watch);
    tauri::async_runtime::spawn_blocking(move || watch.view()).await.map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

/// Read the watched accounts' delegation now (start, focus, foreground).
#[tauri::command]
pub async fn watch_check(state: State<'_, AppState>) -> CommandResult<WatchView> {
    let watch = Arc::clone(&state.watch);
    tauri::async_runtime::spawn_blocking(move || watch.check()).await.map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

#[tauri::command]
pub async fn watch_set_enabled(state: State<'_, AppState>, enabled: bool) -> CommandResult<WatchView> {
    let watch = Arc::clone(&state.watch);
    let controller = Arc::clone(&state.controller);
    tauri::async_runtime::spawn_blocking(move || {
        if !enabled {
            // Off: the website stops pushing to this device as well.
            if let Some((_, token)) = watch.device_push_token() {
                let _ = controller.forget_push(&token);
            }
        }
        watch.set_enabled(enabled)
    })
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))?
}

#[tauri::command]
pub async fn watch_remove(state: State<'_, AppState>, address: String) -> CommandResult<WatchView> {
    let watch = Arc::clone(&state.watch);
    tauri::async_runtime::spawn_blocking(move || watch.remove(&address))
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))?
}

/// The notification's texts in the page's language (phones; `{address}` is filled in).
#[tauri::command]
pub async fn watch_texts(
    state: State<'_, AppState>,
    title: String,
    body: String,
    top_up_title: Option<String>,
    top_up_body: Option<String>,
) -> CommandResult<()> {
    let watch = Arc::clone(&state.watch);
    let (top_up_title, top_up_body) = (top_up_title.unwrap_or_default(), top_up_body.unwrap_or_default());
    tauri::async_runtime::spawn_blocking(move || watch.set_texts(&title, &body, &top_up_title, &top_up_body))
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

/// Ask for permission to notify (Android 13+, iOS; true on desktop).
#[tauri::command]
pub async fn watch_permission(state: State<'_, AppState>) -> CommandResult<bool> {
    let watch = Arc::clone(&state.watch);
    tauri::async_runtime::spawn_blocking(move || watch.request_permission())
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))
}

/// Open the website's dashboard (My bots) in the browser.
#[tauri::command]
pub async fn open_dashboard(state: State<'_, AppState>) -> CommandResult<()> {
    let watch = Arc::clone(&state.watch);
    tauri::async_runtime::spawn_blocking(move || watch.open_dashboard())
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))?
}

#[tauri::command]
pub async fn grants_load(state: State<'_, AppState>) -> CommandResult<ListingView> {
    work(Arc::clone(&state.controller), |controller| controller.grants_load()).await
}

#[tauri::command]
pub async fn grants_prepare(state: State<'_, AppState>, grant_ids: Option<Vec<String>>) -> CommandResult<PendingView> {
    work(Arc::clone(&state.controller), move |controller| controller.grants_prepare(grant_ids)).await
}

#[tauri::command]
pub async fn grants_confirm(state: State<'_, AppState>, word: String, biometric: Option<bool>) -> CommandResult<RevokeOutcome> {
    let vault = Arc::clone(&state.vault);
    work(Arc::clone(&state.controller), move |controller| {
        if biometric.unwrap_or(false) {
            if !vault.take_confirmation() {
                return Err(no_confirmation());
            }
            return controller.grants_confirm_after_biometrics();
        }
        controller.grants_confirm(&word)
    })
    .await
}

/// Phones: the owner confirms the next signature with the device's
/// biometrics instead of typing its word; the next `sign` or
/// `grants_confirm` with `biometric` within a minute uses it (once).
#[tauri::command]
pub async fn confirm_biometric(state: State<'_, AppState>, prompt: Prompt) -> CommandResult<()> {
    let vault = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || vault.confirm(&prompt))
        .await
        .map_err(|error| CommandError::io(format!("worker failed: {error}")))?
}

fn no_confirmation() -> CommandError {
    CommandError::refused(msg!("app.noBiometricConfirm", "Confirm with your fingerprint or Face ID again, or type the word to sign."))
}

#[tauri::command]
pub fn grants_cancel(state: State<'_, AppState>) {
    state.controller.grants_cancel();
}

#[tauri::command]
pub fn setup_status(app: AppHandle) -> SetupView {
    #[cfg(desktop)]
    let registered = {
        use tauri_plugin_deep_link::DeepLinkExt;
        // Registered only when both the new and the legacy scheme open this app.
        desktop::SCHEMES
            .iter()
            .map(|scheme| app.deep_link().is_registered(scheme).ok())
            .collect::<Option<Vec<bool>>>()
            .map(|registered| registered.iter().all(|yes| *yes))
    };
    #[cfg(mobile)]
    let registered = {
        let _ = &app;
        Some(true)
    };
    desktop::setup(registered)
}

#[tauri::command]
pub fn register_links(app: AppHandle) -> CommandResult<Message> {
    if desktop::mobile() || cfg!(target_os = "macos") {
        return Err(CommandError::refused(msg!("app.linksAtInstall", "The system registers anubisauto:// links for this app at install.")));
    }
    #[cfg(desktop)]
    {
        use tauri_plugin_deep_link::DeepLinkExt;
        for scheme in desktop::SCHEMES {
            app.deep_link()
                .register(scheme)
                .map_err(|error| CommandError::error(msg!("app.registerFailed", "Registration failed: {detail}", detail = error.to_string())))?;
        }
    }
    let _ = &app;
    Ok(msg!("app.linksRegistered", "anubisauto:// links now open this app."))
}

#[tauri::command]
pub fn install_cli() -> CommandResult<Message> {
    desktop::install_cli()
}

#[tauri::command]
pub fn mark_first_run() -> CommandResult<()> {
    desktop::mark_first_run()
}

#[tauri::command]
pub async fn ping(state: State<'_, AppState>, url: String) -> CommandResult<PingView> {
    work(Arc::clone(&state.controller), move |controller| controller.ping(&url)).await
}

#[tauri::command]
pub fn touch(state: State<'_, AppState>) {
    state.controller.touch();
}

/// The page finished `--selftest`: print the result and exit.
#[tauri::command]
pub fn selftest_done(app: AppHandle, ok: bool, detail: String) {
    if !app.state::<AppState>().options.selftest {
        return;
    }
    if ok {
        println!("app selftest ok: {detail}");
    } else {
        eprintln!("app selftest FAILED: {detail}");
    }
    app.exit(if ok { 0 } else { 1 });
}

/// The window title in the page's language (the page calls it when the language changes).
#[tauri::command]
pub fn set_title(app: AppHandle, title: String) {
    #[cfg(desktop)]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(&title);
    }
    let _ = (&app, &title);
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.state::<AppState>().controller.forget_key();
    app.exit(0);
}
