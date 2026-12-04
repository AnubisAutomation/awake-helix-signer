//! The command layer: one `Controller` holds the link, the unlocked key, the
//! verified plan, the website session and the verified revocations, and
//! implements every command. It is generic over `Core` so the unit tests run
//! it against a mock; the app uses `Controller<RealCore>`.
//!
//! Rules kept from the former Python desktop window:
//! * the key is kept only in memory, wiped on Forget, after a signed request,
//!   on a refused request and after 10 minutes without use;
//! * signing needs the verified plan and the exact confirmation word;
//! * a refused edit keeps the verified plan (it can still be signed);
//! * revocations are verified first, then signed one by one after REVOKE,
//!   and Cancel stops after the current transaction.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use helix_signer_core::{msg, Message};
use serde_json::Value;

use crate::backend::{Core, KeyInput, LinkInfo, TopUpEdit};
use crate::views::{CommandError, CommandResult, KeyView, LinkView, ListingView, PendingView, PingView, RevokeOutcome, SessionView, SignResult};

/// An unlocked key is wiped after this long without use.
pub const IDLE_WIPE: Duration = Duration::from_secs(600);

/// Where the controller reports progress (Tauri events in the app).
pub trait Events: Send + Sync {
    fn log(&self, scope: &'static str, line: &Message);
    fn progress(&self, done: usize, total: usize);
    fn key_wiped(&self);
}

/// Discards everything (tests that do not look at events).
pub struct NoEvents;
impl Events for NoEvents {
    fn log(&self, _: &'static str, _: &Message) {}
    fn progress(&self, _: usize, _: usize) {}
    fn key_wiped(&self) {}
}

struct State<C: Core> {
    link: Option<LinkInfo>,
    key: Option<C::Key>,
    /// The keystore text the loaded key was read from (already encrypted;
    /// what "remember this key" saves on desktop), None for other sources.
    keystore: Option<String>,
    session: Option<C::Session>,
    /// The plan just signed (its code registers this device's push token).
    signed: Option<C::Session>,
    /// The plan or revocation being signed now (Cancel reaches it).
    signing: Option<C::Session>,
    site: Option<Arc<C::Site>>,
    listing: Option<ListingView>,
    pending: Vec<C::Session>,
    busy: bool,
    used: Instant,
}

/// A link action that opens a request in New grant (fetched, verified, signed).
fn is_request(action: &str) -> bool {
    matches!(action, "sign" | "revoke" | "restore")
}

pub struct Controller<C: Core> {
    pub core: C,
    events: Arc<dyn Events>,
    state: Mutex<State<C>>,
    cancel: AtomicBool,
}

/// Clears the busy flag however a command ends.
struct Busy<'a, C: Core>(&'a Controller<C>);
impl<C: Core> Drop for Busy<'_, C> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.busy = false;
        state.used = Instant::now();
    }
}

impl<C: Core> Controller<C> {
    pub fn new(core: C, events: Arc<dyn Events>) -> Self {
        Self {
            core,
            events,
            state: Mutex::new(State {
                link: None,
                key: None,
                keystore: None,
                session: None,
                signed: None,
                signing: None,
                site: None,
                listing: None,
                pending: Vec::new(),
                busy: false,
                used: Instant::now(),
            }),
            cancel: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<C>> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Mark a long command as running (refused when another one runs).
    fn begin(&self) -> CommandResult<Busy<'_, C>> {
        let mut state = self.lock();
        if state.busy {
            return Err(CommandError::busy());
        }
        state.busy = true;
        state.used = Instant::now();
        Ok(Busy(self))
    }

    fn log_to(&self, scope: &'static str) -> impl Fn(&Message) + Sync + '_ {
        move |line: &Message| self.events.log(scope, line)
    }

    pub fn is_busy(&self) -> bool {
        self.lock().busy
    }

    // ------------------------------------------------------------- links

    /// Validate a link and make it the current request (or website).
    pub fn open_link(&self, url: &str) -> CommandResult<LinkView> {
        let link = self.core.parse_link(url)?;
        let mut state = self.lock();
        if state.busy && link.action != "ping" {
            return Err(CommandError::busy());
        }
        let view = LinkView { action: link.action.clone(), api: link.api.clone(), official: self.core.official(&link.api) };
        if link.action == "ping" {
            return Ok(view);
        }
        // Grant management on the same website: the open plan stays.
        if link.action == "grants" && state.link.as_ref().is_some_and(|current| current.api == link.api) {
            return Ok(view);
        }
        // Another website: its session (if any) does not apply.
        if state.link.as_ref().map(|old| old.api != link.api).unwrap_or(link.api != self.core.default_api()) {
            if let Some(site) = state.site.take() {
                let core = &self.core;
                core.logout(&site);
            }
            state.listing = None;
            state.pending.clear();
        }
        state.session = None;
        state.link = Some(link);
        state.used = Instant::now();
        Ok(view)
    }

    pub fn close_request(&self) -> CommandResult<()> {
        let mut state = self.lock();
        if state.busy {
            return Err(CommandError::busy());
        }
        state.session = None;
        if state.link.as_ref().map(|link| is_request(&link.action)).unwrap_or(false) {
            let api = state.link.as_ref().map(|link| link.api.clone()).unwrap_or_default();
            state.link = Some(LinkInfo { action: "grants".into(), token: String::new(), api });
        }
        Ok(())
    }

    /// The website this window talks to (the link's, else the default).
    pub fn api(&self) -> String {
        self.lock().link.as_ref().map(|link| link.api.clone()).unwrap_or_else(|| self.core.default_api())
    }

    // --------------------------------------------------------------- key

    pub fn load_key(&self, input: KeyInput) -> CommandResult<KeyView> {
        let _busy = self.begin()?;
        if let Some(key) = self.lock().key.as_ref() {
            return Ok(self.core.key_view(key));
        }
        let keystore = match &input {
            KeyInput::Keystore { json: Some(json), .. } => Some(Ok(json.clone())),
            KeyInput::Keystore { path: Some(path), .. } => Some(Err(path.clone())),
            _ => None,
        };
        let key = self.core.load_key(input)?;
        let view = self.core.key_view(&key);
        let keystore = keystore.and_then(|source| source.or_else(std::fs::read_to_string).ok());
        let mut state = self.lock();
        state.key = Some(key);
        state.keystore = keystore;
        Ok(view)
    }

    /// The keystore text of the loaded key (None unless it came from a keystore).
    pub fn keystore_text(&self) -> Option<String> {
        let state = self.lock();
        state.key.as_ref().and(state.keystore.clone())
    }

    pub fn key_status(&self) -> Option<KeyView> {
        self.lock().key.as_ref().map(|key| self.core.key_view(key))
    }

    /// Wipe the key, end the website session and drop verified revocations.
    pub fn forget_key(&self) {
        let site = {
            let mut state = self.lock();
            if let Some(mut key) = state.key.take() {
                self.core.wipe(&mut key);
            }
            state.keystore = None;
            state.pending.clear();
            state.listing = None;
            // A verified plan stays: it was verified without the key, and
            // signing it needs a key loaded again.
            state.site.take()
        };
        if let Some(site) = site {
            self.core.logout(&site);
        }
    }

    pub fn export_keystore(&self, password: &str) -> CommandResult<String> {
        if password.chars().count() < 8 {
            return Err(CommandError::refused(msg!("app.passwordShort", "Use a password of at least 8 characters.")));
        }
        let key = self.lock().key.clone().ok_or_else(CommandError::no_key)?;
        let mut copy = key;
        let result = self.core.export_keystore(&copy, password);
        self.core.wipe(&mut copy);
        result
    }

    /// Wipe an idle key; true when it was wiped now.
    pub fn idle_check(&self, now: Instant) -> bool {
        let idle = {
            let state = self.lock();
            state.key.is_some() && !state.busy && now.saturating_duration_since(state.used) > IDLE_WIPE
        };
        if idle {
            self.forget_key();
            self.events.key_wiped();
        }
        idle
    }

    pub fn touch(&self) {
        self.lock().used = Instant::now();
    }

    /// A signed or refused signature ends the request and wipes the key (as the Python app does).
    fn end_request(&self) {
        self.forget_key();
        self.lock().session = None;
    }

    /// A refused plan code (or re-plan) ends the request; the key, not used
    /// to fetch or verify it, stays.
    fn drop_request(&self) {
        self.lock().session = None;
    }

    // ----------------------------------------------------------- request

    /// Fetch and verify the plan of the open plan code. No key is needed: the
    /// core checks the key against the plan's owner when it signs.
    pub fn prepare_request(&self) -> CommandResult<SessionView> {
        let _busy = self.begin()?;
        let link = self.lock().link.clone().filter(|link| is_request(&link.action));
        let link = link.ok_or_else(|| CommandError::refused(msg!("app.noRequest", "Open a request from the website first.")))?;
        let log = self.log_to("request");
        match self.core.prepare(&link, None, &log) {
            Ok(session) => {
                let view = self.core.session_view(&session);
                self.lock().session = Some(session);
                Ok(view)
            }
            Err(error) => {
                self.drop_request();
                Err(error)
            }
        }
    }

    /// Ask the website to re-plan the grant; `{}` restores the defaults.
    pub fn customize(&self, request: &Value) -> CommandResult<SessionView> {
        let busy = self.begin()?;
        let session = self.lock().session.clone().ok_or_else(|| CommandError::refused(msg!("app.noPlanToEdit", "There is no verified plan to edit.")))?;
        if self.core.session_view(&session).editor.is_none() {
            return Err(CommandError::refused(msg!("app.grantOnly", "Only a grant can be edited.")));
        }
        let log = self.log_to("request");
        match self.core.customize(&session, request, &log) {
            Ok(updated) => {
                let view = self.core.session_view(&updated);
                self.lock().session = Some(updated);
                Ok(view)
            }
            // Out of bounds: the verified plan stays and can still be signed.
            Err(error) if error.kind == "customize" => Err(error),
            Err(error) => {
                drop(busy);
                self.drop_request();
                Err(error)
            }
        }
    }

    /// Sign and broadcast the verified plan after the typed word.
    pub fn sign(&self, word: &str) -> CommandResult<SignResult> {
        self.sign_replacing(word, false)
    }

    /// Sign and broadcast the verified plan after the typed word;
    /// `replace_foreign`: the owner ticked the box to replace another
    /// platform's delegation of the account (needed when the plan shows one).
    pub fn sign_replacing(&self, word: &str, replace_foreign: bool) -> CommandResult<SignResult> {
        self.sign_checked(Some(word), replace_foreign)
    }

    /// Sign after the owner confirmed with the device's biometrics instead of
    /// the typed word (phones; the caller took the vault's confirmation).
    pub fn sign_after_biometrics(&self, replace_foreign: bool) -> CommandResult<SignResult> {
        self.sign_checked(None, replace_foreign)
    }

    /// `word`: the typed confirmation word, or None after a biometric confirmation.
    fn sign_checked(&self, word: Option<&str>, replace_foreign: bool) -> CommandResult<SignResult> {
        let busy = self.begin()?;
        let (session, key) = {
            let mut state = self.lock();
            let session = state.session.clone().ok_or_else(|| CommandError::refused(msg!("app.noPlanToSign", "There is no verified plan to sign.")))?;
            let view = self.core.session_view(&session);
            if view.nothing_to_sign {
                return Err(CommandError::refused(msg!("app.nothingToSign", "This account is already connected to Anubis Automation; there is nothing to sign.")));
            }
            let expected = view.confirm_word;
            if let Some(word) = word {
                if !helix_signer_core::flow::confirm_word_matches(word, &expected) {
                    return Err(CommandError::refused(msg!("app.mustType", "Type {word} exactly to sign.", word = expected.as_str())));
                }
            }
            if view.foreign_delegation.is_some() && !replace_foreign {
                return Err(CommandError::refused(msg!(
                    "app.confirmReplace",
                    "This account is connected to another platform: tick the box to replace that connection first."
                )));
            }
            let key = state.key.take().ok_or_else(CommandError::no_key)?;
            state.session = None;
            (session, key)
        };
        let log = self.log_to("request");
        self.lock().signing = Some(session.clone());
        let result = self.core.execute(&session, key, replace_foreign, &log);
        {
            let mut state = self.lock();
            state.signing = None;
            if result.is_ok() {
                state.signed = Some(session);
            }
        }
        drop(busy);
        // Done or refused, the request ends and the key is gone.
        self.end_request();
        result
    }

    /// Register this device's push token with the plan just signed (a grant,
    /// a bundle or a restore): the website's alerts then reach the app.
    pub fn register_push(&self, platform: &str, token: &str, language: &str) -> CommandResult<()> {
        let signed = self.lock().signed.clone();
        match signed {
            Some(session) => self.core.register_push(&session, platform, token, language),
            None => Ok(()),
        }
    }

    /// Ask the website to forget this device's push token.
    pub fn forget_push(&self, token: &str) -> CommandResult<()> {
        self.core.forget_push(&self.api(), token)
    }

    // ------------------------------------------------------------ grants

    fn site(&self, key: &C::Key, log: &(dyn Fn(&Message) + Sync)) -> CommandResult<Arc<C::Site>> {
        if let Some(site) = self.lock().site.clone() {
            if self.core.signed_in(&site) {
                return Ok(site);
            }
        }
        let site = Arc::new(self.core.website(&self.api())?);
        self.core.login(&site, key, log)?;
        self.lock().site = Some(Arc::clone(&site));
        Ok(site)
    }

    /// Sign in (a signature only) when needed and read every grant.
    pub fn grants_load(&self) -> CommandResult<ListingView> {
        let _busy = self.begin()?;
        let mut key = self.lock().key.clone().ok_or_else(CommandError::no_key)?;
        let log = self.log_to("grants");
        let result = self.site(&key, &log).and_then(|site| self.core.grants(&site));
        self.core.wipe(&mut key);
        let listing = result?;
        let mut state = self.lock();
        state.listing = Some(listing.clone());
        state.pending.clear();
        Ok(listing)
    }

    /// Get and verify each revocation (`None` = every active grant); nothing is signed.
    pub fn grants_prepare(&self, grant_ids: Option<Vec<String>>) -> CommandResult<PendingView> {
        let _busy = self.begin()?;
        let (key, site, listing) = {
            let state = self.lock();
            (state.key.clone(), state.site.clone(), state.listing.clone())
        };
        let mut key = key.ok_or_else(CommandError::no_key)?;
        let site = site.filter(|site| self.core.signed_in(site)).ok_or_else(CommandError::no_key)?;
        let listing = listing.ok_or_else(|| CommandError::refused(msg!("app.loadGrantsFirst", "Load the grants first.")))?;
        let ids: Vec<String> = match grant_ids {
            Some(ids) => {
                for id in &ids {
                    let known = listing.rows.iter().any(|row| row.grant_id.eq_ignore_ascii_case(id) && row.revocable);
                    if !known {
                        return Err(CommandError::refused(msg!(
                            "app.notRevocable",
                            "{grant} is not a revocable grant of this account.",
                            grant = id.as_str()
                        )));
                    }
                }
                ids
            }
            None => listing.rows.iter().filter(|row| row.active).map(|row| row.grant_id.clone()).collect(),
        };
        self.cancel.store(false, Ordering::SeqCst);
        let log = self.log_to("grants");
        let mut sessions = Vec::new();
        let mut summaries = Vec::new();
        let mut summary_data = Vec::new();
        let mut failure = None;
        for id in &ids {
            match self.core.prepare_grant_revoke(&site, id, &key, &log) {
                Ok(Some(session)) => {
                    let view = self.core.session_view(&session);
                    summaries.push(view.summary);
                    summary_data.push(view.summary_data);
                    sessions.push(session);
                }
                Ok(None) => {}
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        self.core.wipe(&mut key);
        if let Some(error) = failure {
            return Err(error);
        }
        let count = sessions.len();
        self.lock().pending = sessions;
        Ok(PendingView { count, summaries, summary_data })
    }

    /// Sign, broadcast and confirm the verified revocations one by one.
    pub fn grants_confirm(&self, word: &str) -> CommandResult<RevokeOutcome> {
        self.grants_confirm_checked(Some(word))
    }

    /// Revoke after the owner confirmed with the device's biometrics instead of typing REVOKE.
    pub fn grants_confirm_after_biometrics(&self) -> CommandResult<RevokeOutcome> {
        self.grants_confirm_checked(None)
    }

    fn grants_confirm_checked(&self, word: Option<&str>) -> CommandResult<RevokeOutcome> {
        let _busy = self.begin()?;
        if let Some(word) = word {
            if !helix_signer_core::flow::confirm_word_matches(word, "REVOKE") {
                return Err(CommandError::refused(msg!("app.mustType", "Type {word} exactly to sign.", word = "REVOKE")));
            }
        }
        let (sessions, key, site) = {
            let mut state = self.lock();
            let sessions = std::mem::take(&mut state.pending);
            (sessions, state.key.clone(), state.site.clone())
        };
        if sessions.is_empty() {
            return Err(CommandError::refused(msg!("app.nothingPending", "Nothing is waiting to be revoked.")));
        }
        let mut key = key.ok_or_else(CommandError::no_key)?;
        let site = site.ok_or_else(CommandError::no_key)?;
        self.cancel.store(false, Ordering::SeqCst);
        let log = self.log_to("grants");
        let total = sessions.len();
        let mut done = 0;
        let mut lines = Vec::new();
        let mut failure = None;
        self.events.progress(0, total);
        for session in &sessions {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }
            self.lock().signing = Some(session.clone());
            let result = self.core.execute_grant_revoke(session, &key, &site, &log);
            self.lock().signing = None;
            match result {
                Ok(result) => {
                    done += 1;
                    let grant = self.core.grant_of(session);
                    let line = if result.stopped_bots.is_empty() {
                        msg!(
                            "app.revoked",
                            "Revoked {grant} in transaction {tx} (block {block}).",
                            grant = grant,
                            tx = result.tx_hash.as_str(),
                            block = result.block
                        )
                    } else {
                        msg!(
                            "app.revokedStopped",
                            "Revoked {grant} in transaction {tx} (block {block}); bot(s) stopped: {bots}.",
                            grant = grant,
                            tx = result.tx_hash.as_str(),
                            block = result.block,
                            bots = result.stopped_bots.join(", ")
                        )
                    };
                    self.events.log("grants", &line);
                    lines.push(line);
                    self.events.progress(done, total);
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
            self.touch();
        }
        self.core.wipe(&mut key);
        let cancelled = done < total && failure.is_none();
        if let Some(error) = failure {
            let wrapped = msg!("app.revokedBefore", "{cause} (revoked {done} of {total} before this)", cause = error.msg, done = done, total = total);
            return Err(CommandError::new(error.kind, wrapped));
        }
        let listing = self.core.grants(&site)?;
        self.lock().listing = Some(listing.clone());
        Ok(RevokeOutcome { done, total, cancelled, listing, lines })
    }

    /// Discard verified revocations, or stop: the transaction being signed
    /// stops at its next step (not sent, or no longer awaited) and no other
    /// one starts.
    pub fn grants_cancel(&self) {
        let mut state = self.lock();
        if !state.pending.is_empty() {
            state.pending.clear();
        } else if state.busy {
            self.cancel.store(true, Ordering::SeqCst);
            if let Some(session) = &state.signing {
                self.core.cancel(session);
            }
        }
    }

    /// The auto top-up of an account (the loaded key's when none is named):
    /// None when the facet was never added, or no account is known.
    pub fn top_up_status(&self, owner: Option<String>) -> CommandResult<Option<Value>> {
        let owner = match owner {
            Some(owner) => owner,
            None => match self.lock().key.as_ref() {
                Some(key) => self.core.key_view(key).address,
                None => return Ok(None),
            },
        };
        self.core.read_top_up(&owner)
    }

    /// The owner's own change of the auto top-up limits (the app's section):
    /// checked against the chain and kept as the request to sign, like a plan.
    pub fn top_up_edit(&self, edit: &TopUpEdit) -> CommandResult<SessionView> {
        let _busy = self.begin()?;
        let key = self.lock().key.clone().ok_or_else(CommandError::no_key)?;
        let owner = self.core.key_view(&key).address;
        let log = self.log_to("request");
        let session = self.core.prepare_top_up_edit(&owner, edit, &key, &log)?;
        let view = self.core.session_view(&session);
        let mut state = self.lock();
        state.link = None;
        state.session = Some(session);
        Ok(view)
    }

    /// Cancel the plan being signed (New grant's Cancel): it stops at its next
    /// step. False when nothing is being signed.
    pub fn cancel_signing(&self) -> bool {
        let state = self.lock();
        match &state.signing {
            Some(session) => {
                self.core.cancel(session);
                true
            }
            None => false,
        }
    }

    // -------------------------------------------------------------- ping

    pub fn ping(&self, url: &str) -> CommandResult<PingView> {
        let link = self.core.parse_link(url)?;
        if link.action != "ping" {
            return Err(CommandError::refused(msg!("app.notPing", "This is not an install-check link.")));
        }
        self.core.ping(&link)
    }
}
