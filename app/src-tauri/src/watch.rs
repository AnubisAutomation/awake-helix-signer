//! "Check account connections": after this app authorized a bot or restored a
//! account's connection, it keeps the account's address (never a key) on a small
//! list and checks that the account is still delegated (EIP-7702) to one of the
//! reviewed Diamonds. When another platform took the delegation away, the
//! bots stop: the owner is told once per change.
//!
//! * Android and iOS: the list lives in the platform's storage, where the
//!   background check of `tauri-plugin-accountwatch` reads it (WorkManager
//!   every 15 minutes; iOS background refresh when iOS allows it) and posts a
//!   local notification. The app checks too whenever it comes to the
//!   foreground.
//! * Desktop: the list is `watched-accounts.json` in the app data folder; the
//!   app checks when it starts and when its window gets the focus, and shows a
//!   notice in the window (no background process).
//!
//! An account is "ours" while its code is `0xef0100` + a reviewed Diamond, and
//! "lost" when it was ours and is not any more (another platform's
//! delegation, or none); an account that cannot be read keeps its state.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use helix_signer_core::chain::{self, AccountKind};
use helix_signer_core::{msg, Address, Constants, Transport};
use serde::{Deserialize, Serialize};

use crate::views::CommandError;

pub const OURS: &str = "ours";
pub const LOST: &str = "lost";
pub const FILE_NAME: &str = "watched-accounts.json";
/// The list's name before 0.8.1 ("wallet" was taken out of the app's names):
/// moved to FILE_NAME the first time it is read. Remove once no 0.8.0 or
/// older desktop app is left.
pub const LEGACY_FILE_NAME: &str = "watched-wallets.json";

/// One watched account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEntry {
    /// Checksummed address.
    pub address: String,
    /// `ours` or `lost`.
    pub state: String,
    /// When lost: the contract the account is delegated to now (lowercase), or
    /// "" when it has no delegation.
    #[serde(default)]
    pub target: String,
    /// Unix seconds of the last reading.
    #[serde(default)]
    pub checked: u64,
    /// DAI (wei, decimal) the account's auto top-up had sent at the last
    /// reading: a larger amount later is a top-up to tell the owner about
    /// (the native background check reads and writes it too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_up_sent: Option<String>,
}

/// An auto top-up seen by the last check: DAI moved from `address` to its gas wallet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpNotice {
    pub address: String,
    /// DAI wei, decimal.
    pub amount: String,
}

/// Record an account's auto top-up total; the DAI sent since the last
/// reading, when there was one (the first reading only sets the baseline).
pub fn observe_top_up(entry: &mut WatchEntry, sent: u128) -> Option<u128> {
    let before = entry.top_up_sent.as_deref().and_then(|text| text.parse::<u128>().ok());
    entry.top_up_sent = Some(sent.to_string());
    match before {
        Some(before) if sent > before => Some(sent - before),
        _ => None,
    }
}

fn enabled_default() -> bool {
    true
}

/// The watch list (shared with the native background check on phones).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchList {
    /// "Check account connections in the background" (on by default).
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub entries: Vec<WatchEntry>,
}

impl Default for WatchList {
    fn default() -> Self {
        WatchList { enabled: true, entries: Vec::new() }
    }
}

fn same(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

impl WatchList {
    /// The stored list; anything unreadable is an empty list.
    pub fn parse(text: &str) -> WatchList {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Watch an account the app just connected (a grant or a restore verified on
    /// chain): it is ours now.
    pub fn watch(&mut self, address: &str, now: u64) {
        let address = Address::parse(address).map(|parsed| parsed.to_checksum()).unwrap_or_else(|| address.to_string());
        match self.entries.iter_mut().find(|entry| same(&entry.address, &address)) {
            Some(entry) => {
                entry.state = OURS.into();
                entry.target.clear();
                entry.checked = now;
            }
            None => self.entries.push(WatchEntry { address, state: OURS.into(), target: String::new(), checked: now, top_up_sent: None }),
        }
    }

    /// Stop watching an account; true when it was watched.
    pub fn remove(&mut self, address: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| !same(&entry.address, address));
        self.entries.len() != before
    }
}

/// Apply one reading of a watched account's delegation; true when it was ours
/// and is not any more (the one moment to tell the owner).
pub fn observe(entry: &mut WatchEntry, kind: AccountKind, target: &str, now: u64) -> bool {
    entry.checked = now;
    if kind.is_helix() {
        entry.state = OURS.into();
        entry.target.clear();
        return false;
    }
    let was_ours = entry.state == OURS;
    entry.state = LOST.into();
    entry.target = target.to_lowercase();
    was_ours
}

/// Where the list lives and what this platform can do with it.
pub trait WatchStore: Send + Sync {
    fn load(&self) -> WatchList;
    fn save(&self, list: &WatchList) -> Result<(), String>;
    /// Whether a background check runs while the app is closed (phones).
    fn background(&self) -> bool {
        false
    }
    /// The notifications' texts in the page's language (phones): an account
    /// another platform took, and an auto top-up that sent DAI.
    fn set_texts(&self, _title: &str, _body: &str, _top_up_title: &str, _top_up_body: &str) {}
    /// Ask for permission to notify (phones); true when allowed.
    fn request_permission(&self) -> bool {
        true
    }
    /// Open a web page in the system browser.
    fn open(&self, url: &str) -> Result<(), String>;
    /// This device's push token, `(platform, token)` (phones only).
    fn push_token(&self) -> Option<(String, String)> {
        None
    }
}

/// Desktop: a JSON file in the app data folder.
pub struct FileStore {
    pub path: PathBuf,
}

impl FileStore {
    /// Move the list kept under its pre-0.8.1 name (LEGACY_FILE_NAME, next
    /// to it) to its own name, once; nothing happens when there is none or
    /// the new file already exists.
    fn migrate(&self) {
        let Some(folder) = self.path.parent() else { return };
        let legacy = folder.join(LEGACY_FILE_NAME);
        if legacy != self.path && legacy.exists() && !self.path.exists() {
            let _ = std::fs::rename(&legacy, &self.path);
        }
    }
}

impl WatchStore for FileStore {
    fn load(&self) -> WatchList {
        self.migrate();
        std::fs::read_to_string(&self.path).map(|text| WatchList::parse(&text)).unwrap_or_default()
    }

    fn save(&self, list: &WatchList) -> Result<(), String> {
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        let partial = self.path.with_extension("json.partial");
        std::fs::write(&partial, list.to_json()).map_err(|error| error.to_string())?;
        std::fs::rename(&partial, &self.path).map_err(|error| error.to_string())
    }

    fn open(&self, url: &str) -> Result<(), String> {
        open_in_browser(url)
    }
}

/// Open a web page with the desktop's default browser.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("not a web page".into());
    }
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        command.spawn().map(|_| ()).map_err(|error| error.to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err("no browser here".into())
    }
}

/// What the page shows: the list and whether checks run in the background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchView {
    pub enabled: bool,
    /// Checked in the background while the app is closed (phones).
    pub background: bool,
    pub entries: Vec<WatchEntry>,
    /// Auto top-ups this check saw (empty but for the check that saw them).
    #[serde(default)]
    pub top_ups: Vec<TopUpNotice>,
}

/// The watch list and its checks.
pub struct Watch {
    store: Arc<dyn WatchStore>,
    /// One change of the list at a time (the background check merges its own).
    lock: Mutex<()>,
    rpc_url: String,
    constants: Constants,
    transport: Transport,
    dashboard: String,
}

fn now() -> u64 {
    helix_signer_core::plan::unix_now()
}

impl Watch {
    pub fn new(store: Arc<dyn WatchStore>, rpc_url: &str, constants: &Constants, transport: &Transport, api: &str) -> Watch {
        Watch {
            store,
            lock: Mutex::new(()),
            rpc_url: rpc_url.to_string(),
            constants: constants.clone(),
            transport: transport.clone(),
            dashboard: format!("{}/dashboard", api.trim_end_matches('/')),
        }
    }

    /// The account codes that mean "connected" (every reviewed Diamond).
    pub fn connected_codes(constants: &Constants) -> Vec<String> {
        let mut codes = vec![chain::delegation_code(&constants.implementation), chain::delegation_code(&constants.implementation_v1)];
        codes.extend(constants.implementation_v3.as_ref().map(chain::delegation_code));
        codes
    }

    /// The website page the notice and the notification open.
    pub fn dashboard(&self) -> &str {
        &self.dashboard
    }

    fn view_of(&self, list: WatchList) -> WatchView {
        WatchView { enabled: list.enabled, background: self.store.background(), entries: list.entries, top_ups: Vec::new() }
    }

    fn change(&self, edit: impl FnOnce(&mut WatchList)) -> Result<WatchView, CommandError> {
        let _guard = self.lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut list = self.store.load();
        edit(&mut list);
        self.store
            .save(&list)
            .map_err(|detail| CommandError::error(msg!("app.watchSaveFailed", "Could not save the list of checked accounts: {detail}", detail = detail)))?;
        Ok(self.view_of(list))
    }

    pub fn view(&self) -> WatchView {
        self.view_of(self.store.load())
    }

    /// Watch an account this app just connected (a grant or a restore).
    pub fn add(&self, address: &str) -> Result<WatchView, CommandError> {
        self.change(|list| list.watch(address, now()))
    }

    pub fn remove(&self, address: &str) -> Result<WatchView, CommandError> {
        self.change(|list| {
            list.remove(address);
        })
    }

    /// This device's push token while the check is on (phones only).
    pub fn push_token(&self) -> Option<(String, String)> {
        if !self.store.load().enabled {
            return None;
        }
        self.store.push_token()
    }

    /// This device's push token whether the check is on or not (to forget it).
    pub fn device_push_token(&self) -> Option<(String, String)> {
        self.store.push_token()
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<WatchView, CommandError> {
        self.change(|list| list.enabled = enabled)
    }

    /// Read every watched account's delegation now (the app's own check, in the
    /// foreground); the page shows a notice for each lost account.
    pub fn check(&self) -> WatchView {
        let list = self.store.load();
        if !list.enabled || list.entries.is_empty() {
            return self.view_of(list);
        }
        let Ok(rpc) = helix_signer_core::net::Rpc::new(&self.rpc_url, self.transport.rpc.clone()) else { return self.view_of(list) };
        let readings: Vec<(String, AccountKind, String, Option<u128>)> = list
            .entries
            .iter()
            .filter_map(|entry| {
                let address = Address::parse(&entry.address)?;
                let (kind, target) = chain::delegation_of(&rpc, &address, &self.constants).ok()?;
                // The auto top-up's total sent (read from the account itself, not the website).
                let sent = helix_signer_core::topup::read_sent(&rpc, &address).ok();
                Some((entry.address.clone(), kind, target, sent))
            })
            .collect();
        let at = now();
        let mut top_ups = Vec::new();
        let mut view = self
            .change(|list| {
                for (address, kind, target, sent) in &readings {
                    if let Some(entry) = list.entries.iter_mut().find(|entry| same(&entry.address, address)) {
                        observe(entry, *kind, target, at);
                        if let Some(amount) = sent.and_then(|sent| observe_top_up(entry, sent)) {
                            top_ups.push(TopUpNotice { address: entry.address.clone(), amount: amount.to_string() });
                        }
                    }
                }
            })
            .unwrap_or_else(|_| self.view());
        view.top_ups = top_ups;
        view
    }

    pub fn set_texts(&self, title: &str, body: &str, top_up_title: &str, top_up_body: &str) {
        self.store.set_texts(title, body, top_up_title, top_up_body);
    }

    pub fn request_permission(&self) -> bool {
        self.store.request_permission()
    }

    pub fn open_dashboard(&self) -> Result<(), CommandError> {
        self.store
            .open(&self.dashboard)
            .map_err(|detail| CommandError::error(msg!("app.openFailed", "Could not open the website: {detail}", detail = detail)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "0x814CEceE4ab7a2c37ED2F2C67bef5B325Ac53bDF";
    const FOREIGN: &str = "0xd3135d98a7036605c1dd0117524f22d689b6852a";

    fn entry(state: &str) -> WatchEntry {
        WatchEntry { address: OWNER.into(), state: state.into(), target: String::new(), checked: 0, top_up_sent: None }
    }

    #[test]
    fn each_auto_top_up_is_told_once_and_the_first_reading_only_sets_the_baseline() {
        let mut watched = entry(OURS);
        assert_eq!(observe_top_up(&mut watched, 40), None);
        assert_eq!(watched.top_up_sent.as_deref(), Some("40"));
        assert_eq!(observe_top_up(&mut watched, 40), None);
        assert_eq!(observe_top_up(&mut watched, 60), Some(20));
        assert_eq!(observe_top_up(&mut watched, 60), None);
        // The native check wrote it in the shared list: kept through Rust's load and save.
        let text = serde_json::to_string(&watched).unwrap();
        assert!(text.contains("\"topUpSent\":\"60\""), "{text}");
        let legacy: WatchEntry = serde_json::from_str(r#"{"address":"0x814CEceE4ab7a2c37ED2F2C67bef5B325Ac53bDF","state":"ours"}"#).unwrap();
        assert_eq!(legacy.top_up_sent, None);
    }

    #[test]
    fn a_wallet_taken_by_another_platform_is_reported_once_per_change() {
        let mut watched = entry(OURS);
        assert!(!observe(&mut watched, AccountKind::V2, "", 1));
        // Another platform delegated it: told once.
        assert!(observe(&mut watched, AccountKind::Other, FOREIGN, 2));
        assert_eq!((watched.state.as_str(), watched.target.as_str(), watched.checked), (LOST, FOREIGN, 2));
        assert!(!observe(&mut watched, AccountKind::Other, FOREIGN, 3));
        assert!(!observe(&mut watched, AccountKind::Plain, "", 4));
        assert_eq!(watched.target, "");
        // Restored, then taken again: told again.
        assert!(!observe(&mut watched, AccountKind::V1, "", 5));
        assert_eq!(watched.state, OURS);
        assert!(observe(&mut watched, AccountKind::Plain, "", 6));
        assert!(observe(&mut entry(OURS), AccountKind::Contract, "", 7));
    }

    #[test]
    fn the_list_adds_once_removes_and_reads_anything_stored() {
        let mut list = WatchList::default();
        assert!(list.enabled);
        list.watch(&OWNER.to_lowercase(), 10);
        list.watch(OWNER, 11);
        assert_eq!(list.entries, vec![WatchEntry { address: OWNER.into(), state: OURS.into(), target: String::new(), checked: 11, top_up_sent: None }]);
        list.entries[0].state = LOST.into();
        list.entries[0].target = FOREIGN.into();
        // A restore from this app makes it ours again.
        list.watch(OWNER, 12);
        assert_eq!((list.entries[0].state.as_str(), list.entries[0].target.as_str()), (OURS, ""));
        let text = list.to_json();
        assert_eq!(WatchList::parse(&text), list);
        assert!(text.contains("\"enabled\":true") && text.contains("\"entries\""), "{text}");
        assert!(list.remove(&OWNER.to_lowercase()));
        assert!(!list.remove(OWNER));
        assert_eq!(WatchList::parse(""), WatchList::default());
        assert_eq!(WatchList::parse("{\"entries\": [{\"address\": \"0x1\", \"state\": \"lost\"}]}").entries[0].target, "");
        assert!(WatchList::parse("{\"enabled\": false}").entries.is_empty());
    }

    #[test]
    fn the_desktop_list_is_a_file_in_the_app_folder() {
        let folder = std::env::temp_dir().join(format!("accountwatch-{}", std::process::id()));
        let store = FileStore { path: folder.join(FILE_NAME) };
        assert_eq!(store.load(), WatchList::default());
        let mut list = WatchList::default();
        list.watch(OWNER, 1);
        store.save(&list).unwrap();
        assert_eq!(store.load(), list);
        assert!(!store.background());
        assert!(open_in_browser("file:///etc/passwd").is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_list_kept_under_the_old_name_is_moved_once() {
        let folder = std::env::temp_dir().join(format!("accountwatch-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut list = WatchList::default();
        list.watch(OWNER, 1);
        std::fs::write(folder.join(LEGACY_FILE_NAME), list.to_json()).unwrap();
        let store = FileStore { path: folder.join(FILE_NAME) };
        assert_eq!(store.load(), list);
        assert!(!folder.join(LEGACY_FILE_NAME).exists());
        // A newer list is never replaced by an old one.
        std::fs::write(folder.join(LEGACY_FILE_NAME), WatchList::default().to_json()).unwrap();
        assert_eq!(store.load(), list);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn connected_means_either_reviewed_diamond() {
        let constants = helix_signer_core::production();
        let codes = Watch::connected_codes(&constants);
        assert_eq!(codes[0], format!("0xef0100{}", &constants.implementation.to_lower()[2..]));
        assert_eq!(codes[1], format!("0xef0100{}", &constants.implementation_v1.to_lower()[2..]));
    }
}
