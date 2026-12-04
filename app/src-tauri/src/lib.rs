//! Anubis Automation Script Signer, the Tauri 2 app: the window's commands on top of
//! helix-signer-core. `controller` holds all state and logic (unit-tested
//! with a mock core); `commands` is the thin Tauri glue; `desktop` is the
//! link/CLI integration of the desktop systems.

pub mod backend;
pub mod controller;
pub mod desktop;
pub mod options;
pub mod vault;
pub mod views;
pub mod watch;

mod commands;

use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager};

use crate::backend::RealCore;
use crate::controller::{Controller, Events};
use crate::options::Options;
use crate::views::{LogEvent, ProgressEvent};

/// Tauri events for the page.
struct WindowEvents(tauri::AppHandle);

impl Events for WindowEvents {
    fn log(&self, scope: &'static str, line: &helix_signer_core::Message) {
        let _ = self.0.emit("signer://log", LogEvent { scope, line: line.text.clone(), msg: line.clone() });
    }
    fn progress(&self, done: usize, total: usize) {
        let _ = self.0.emit("signer://progress", ProgressEvent { done, total });
    }
    fn key_wiped(&self) {
        let _ = self.0.emit("signer://key-wiped", ());
    }
}

/// Links that arrive before the page listens, and whether it listens yet.
#[derive(Default)]
pub struct Inbox {
    pub ready: bool,
    pub pending: Option<String>,
}

pub struct AppState {
    pub controller: Arc<Controller<RealCore>>,
    /// The optional remembered key (app data folder; biometrics on phones).
    pub vault: Arc<crate::vault::Vault>,
    /// The accounts checked for another platform's delegation.
    pub watch: Arc<crate::watch::Watch>,
    pub options: Options,
    pub inbox: std::sync::Mutex<Inbox>,
}

/// Deliver a link to the page (or keep it until the page asks for it).
fn deliver(app: &tauri::AppHandle, url: String) {
    let Some(state) = app.try_state::<AppState>() else {
        return; // the window is not set up yet (a link this early is dropped)
    };
    let mut inbox = state.inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if inbox.ready {
        let _ = app.emit("signer://link", url);
    } else {
        inbox.pending = Some(url);
    }
    drop(inbox);
    #[cfg(desktop)]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The device's biometric seal: the keyvault plugin on Android and iOS; none
/// on desktop, where a remembered key is unlocked by its password.
#[cfg(mobile)]
fn biometrics(app: &tauri::AppHandle) -> Option<Arc<dyn crate::vault::Biometrics>> {
    struct Plugin(tauri_plugin_keyvault::Keyvault<tauri::Wry>);
    impl crate::vault::Biometrics for Plugin {
        fn status(&self) -> tauri_plugin_keyvault::Status {
            self.0.status()
        }
        fn seal(&self, secret: &str, prompt: &crate::vault::Prompt) -> Result<(), crate::vault::BiometricError> {
            self.0.seal(secret, prompt)
        }
        fn unseal(&self, prompt: &crate::vault::Prompt) -> Result<zeroize::Zeroizing<String>, crate::vault::BiometricError> {
            self.0.unseal(prompt)
        }
        fn confirm(&self, prompt: &crate::vault::Prompt) -> Result<(), crate::vault::BiometricError> {
            self.0.confirm(prompt)
        }
        fn clear(&self) {
            self.0.clear()
        }
    }
    let vault = app.try_state::<tauri_plugin_keyvault::Keyvault<tauri::Wry>>()?;
    Some(Arc::new(Plugin(vault.inner().clone())))
}

#[cfg(not(mobile))]
fn biometrics(_app: &tauri::AppHandle) -> Option<Arc<dyn crate::vault::Biometrics>> {
    None
}

/// Where the watched accounts live: the accountwatch plugin's storage on
/// Android and iOS (its background check reads it), a file on desktop.
#[cfg(mobile)]
fn watch_store(app: &tauri::AppHandle, _data: &std::path::Path, config: &tauri_plugin_accountwatch::Config) -> Arc<dyn crate::watch::WatchStore> {
    use crate::watch::{WatchList, WatchStore};
    struct Plugin(tauri_plugin_accountwatch::Accountwatch<tauri::Wry>);
    impl WatchStore for Plugin {
        fn load(&self) -> WatchList {
            WatchList::parse(&self.0.load())
        }
        fn save(&self, list: &WatchList) -> Result<(), String> {
            self.0.save(&list.to_json())
        }
        fn background(&self) -> bool {
            true
        }
        fn set_texts(&self, title: &str, body: &str, top_up_title: &str, top_up_body: &str) {
            self.0.set_texts(&tauri_plugin_accountwatch::Texts {
                title: title.into(),
                body: body.into(),
                top_up_title: top_up_title.into(),
                top_up_body: top_up_body.into(),
            })
        }
        fn request_permission(&self) -> bool {
            self.0.request_permission()
        }
        fn open(&self, url: &str) -> Result<(), String> {
            self.0.open_url(url)
        }
        fn push_token(&self) -> Option<(String, String)> {
            let push = self.0.push_token()?;
            Some((push.platform, push.token?))
        }
    }
    struct Missing;
    impl WatchStore for Missing {
        fn load(&self) -> WatchList {
            WatchList::default()
        }
        fn save(&self, _: &WatchList) -> Result<(), String> {
            Err("unavailable".into())
        }
        fn open(&self, _: &str) -> Result<(), String> {
            Err("unavailable".into())
        }
    }
    match app.try_state::<tauri_plugin_accountwatch::Accountwatch<tauri::Wry>>() {
        Some(plugin) => {
            let plugin = plugin.inner().clone();
            // The background check runs without the app: it needs the RPC, the
            // codes that mean "connected" and the page to open (refreshed at
            // every start, so an update applies them).
            //
            // Never on this thread: setup runs on Android's main thread, and a
            // plugin call queues its work on that same thread and waits for
            // it, so calling it here froze the app at start until Android
            // closed it (0.7.2 and 0.7.3). The commands call the plugin from
            // worker threads (spawn_blocking).
            let configure = plugin.clone();
            let config = config.clone();
            std::thread::spawn(move || {
                let _ = configure.configure(&config);
            });
            Arc::new(Plugin(plugin))
        }
        None => Arc::new(Missing),
    }
}

#[cfg(not(mobile))]
fn watch_store(_app: &tauri::AppHandle, data: &std::path::Path, _config: &tauri_plugin_accountwatch::Config) -> Arc<dyn crate::watch::WatchStore> {
    Arc::new(crate::watch::FileStore { path: data.join(crate::watch::FILE_NAME) })
}

/// The desktop entry point: `--version`, `--selftest` and the link argument.
pub fn main_desktop() {
    let options = Options::from_args(std::env::args().skip(1));
    if options.version {
        println!("anubisauto-signer-app {}", helix_signer_core::VERSION);
        return;
    }
    run_with(options);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_with(Options::default());
}

fn run_with(options: Options) {
    let core = match options.core() {
        Ok(core) => core,
        Err(error) => {
            eprintln!("Refused: {error}");
            std::process::exit(2);
        }
    };
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
        // A link clicked while the app runs starts a second instance with
        // the link as its argument; it hands the link over and exits.
        match crate::options::link_in(argv.iter().skip(1).map(String::as_str)) {
            Some(url) => deliver(app, url),
            None => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
        }
    }));
    // Phones: scan a plan code's QR code with the camera (the page's scan button).
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    let selftest = options.selftest;
    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_keyvault::init())
        .plugin(tauri_plugin_accountwatch::init())
        .setup(move |app| {
            use tauri_plugin_deep_link::DeepLinkExt;
            let handle = app.handle().clone();
            let watch_config = tauri_plugin_accountwatch::Config {
                rpc: core.rpc_url.clone(),
                ours: crate::watch::Watch::connected_codes(&core.constants),
                dashboard: format!("{}/dashboard", core.default_api.trim_end_matches('/')),
                agent: helix_signer_core::net::user_agent(),
            };
            let watch_parts = (core.rpc_url.clone(), core.constants.clone(), core.transport.clone(), core.default_api.clone());
            let controller = Arc::new(Controller::new(core, Arc::new(WindowEvents(handle.clone()))));
            let mut options = options.clone();
            if options.link.is_none() {
                // macOS, Android and iOS: the link that launched the app.
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    options.link = crate::options::link_in(urls.iter().map(|url| url.as_str()));
                }
            }
            let data = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("anubisauto-signer"));
            let store = watch_store(&handle, &data, &watch_config);
            let watch = Arc::new(crate::watch::Watch::new(store, &watch_parts.0, &watch_parts.1, &watch_parts.2, &watch_parts.3));
            let vault = Arc::new(crate::vault::Vault::new(data, biometrics(&handle)));
            app.manage(AppState { controller: Arc::clone(&controller), vault, watch, options, inbox: Default::default() });
            let links = handle.clone();
            app.deep_link().on_open_url(move |event| {
                if let Some(url) = crate::options::link_in(event.urls().iter().map(|url| url.as_str())) {
                    deliver(&links, url);
                }
            });
            #[cfg(desktop)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title(&format!("{} {}", crate::desktop::PRODUCT, helix_signer_core::VERSION));
            }
            // Wipe an unlocked key after 10 minutes without use.
            let idle = Arc::clone(&controller);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(5));
                idle.idle_check(Instant::now());
            });
            if selftest {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(90));
                    eprintln!("app selftest: timed out (the page never reported)");
                    std::process::exit(3);
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::initial_link,
            commands::open_link,
            commands::close_request,
            commands::load_key,
            commands::key_status,
            commands::forget_key,
            commands::vault_status,
            commands::remember_key,
            commands::unlock_remembered,
            commands::forget_remembered,
            commands::prepare_request,
            commands::customize,
            commands::sign,
            commands::cancel_sign,
            commands::top_up_status,
            commands::top_up_edit,
            commands::confirm_biometric,
            commands::watch_status,
            commands::watch_check,
            commands::watch_set_enabled,
            commands::watch_remove,
            commands::watch_texts,
            commands::watch_permission,
            commands::open_dashboard,
            commands::grants_load,
            commands::grants_prepare,
            commands::grants_confirm,
            commands::grants_cancel,
            commands::setup_status,
            commands::register_links,
            commands::install_cli,
            commands::mark_first_run,
            commands::ping,
            commands::touch,
            commands::selftest_done,
            commands::set_title,
            commands::quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Anubis Automation Script Signer app")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // Wipe the key and end the website session on the way out.
                app.state::<AppState>().controller.forget_key();
            }
        });
}
