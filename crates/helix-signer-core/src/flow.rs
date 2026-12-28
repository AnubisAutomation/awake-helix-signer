//! Sign and revoke flows shared by the command line, the companion and the app.
//!
//! ``prepare_*`` fetches (or builds) the plan, verifies it against the pinned
//! constants and the live chain, and produces the summary; nothing is
//! signed. ``execute_*`` signs with the loaded key, broadcasts to the RPC,
//! waits for the receipt, verifies the result on chain and reports the hash
//! to the website. ``customize`` asks the website to re-plan a prepared grant
//! and verifies the answer again; ``prepare_grant_revoke`` /
//! ``execute_grant_revoke`` revoke through the owner's own website login;
//! ``prepare_restore`` / ``execute_restore`` delegate a wallet another
//! platform took over to the version 2 Diamond again.
//!
//! An account delegated to another platform's contract is shown by
//! ``prepare_sign`` and ``prepare_restore`` (the summary names it), but is
//! signed only after the owner confirmed replacing that delegation
//! ([`Session::confirm_replace_foreign`]); signing checks the chain again and
//! replaces only the delegation the owner saw.

use std::path::Path;
use std::time::Duration;

use ruint::aliases::U256;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::address::Address;
use crate::chain::{self, AccountKind, AccountState, Cancel, Polling};
use crate::constants::{self as c, Constants, GrantKind};
use crate::custom::{check_answer, CustomizeRequest};
use crate::error::{Error, ErrorKind, Result};
use crate::keys::KeyMaterial;
use crate::message::Message;
use crate::msg;
use crate::net::{account_version, http_json, http_json_with, is_loopback, validate_url, Rpc, Transport, ACCOUNT_HEADER};
use crate::plan::{
    bind_bundle_revoke_delegate, bind_revoke_delegate, check_token, offline_revoke, unix_now, verify_bundle_plan, verify_grant_plan,
    verify_restore_plan, verify_revoke_plan, BundlePlan, GrantPlan, RestorePlan, RevokePlan,
};
use crate::pyfmt::py_str;
use crate::summary::{bundle_summary, dai, grant_summary, restore_summary, revoke_summary, PlanKind, Summary};
use crate::website::Website;

/// A progress callback receiving one line at a time (its English text is
/// ``line.text``; the app translates its code).
pub type Log<'a> = &'a dyn Fn(&Message);

/// Word the owner types to sign a grant.
pub const AUTHORIZE: &str = "AUTHORIZE";
/// Word the owner types to sign a revocation.
pub const REVOKE: &str = "REVOKE";
/// Word the owner types to sign a restore.
pub const RESTORE: &str = "RESTORE";

/// Whether a word typed in the app is the confirmation word: full-width
/// letters from an input method (ＡＵＴＨＯＲＩＺＥ) count as ASCII (NFKC),
/// spaces and invisible characters are ignored, and so is case. The terminal
/// prompts keep their exact comparison.
pub fn confirm_word_matches(typed: &str, word: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let cleaned: String = typed
        .nfkc()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}'))
        .collect();
    cleaned.to_uppercase() == word.to_uppercase()
}
/// Why a grant under a foreign EIP-7702 delegation is not revoked here.
pub const FOREIGN_DELEGATION: &str = "this account is delegated (EIP-7702) to another contract, and the signer never overwrites someone else's delegation. The grant is inactive while that delegation stays; remove that delegation with the wallet that set it, then revoke the grant here.";

/// A verified plan.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum VerifiedPlan {
    /// installPolicyGrant.
    Grant(GrantPlan),
    /// revokePolicyGrant / revokeGrant.
    Revoke(RevokePlan),
    /// Re-delegate to the version 2 Diamond (no call data).
    Restore(RestorePlan),
    /// Several grants, each installed by its own transaction.
    Bundle(BundlePlan),
    /// Turn the auto top-up on, change it, or turn it off.
    TopUp(crate::topup::TopUpPlan),
}

impl VerifiedPlan {
    /// The owner.
    pub fn owner(&self) -> Address {
        match self {
            VerifiedPlan::Grant(plan) => plan.owner,
            VerifiedPlan::Revoke(plan) => plan.owner,
            VerifiedPlan::Restore(plan) => plan.owner,
            VerifiedPlan::Bundle(plan) => plan.owner,
            VerifiedPlan::TopUp(plan) => plan.owner,
        }
    }

    /// The grant ID ("" for a restore or a bundle).
    pub fn grant_id(&self) -> &str {
        match self {
            VerifiedPlan::Grant(plan) => &plan.grant_id,
            VerifiedPlan::Revoke(plan) => &plan.grant_id,
            VerifiedPlan::Restore(_) | VerifiedPlan::Bundle(_) | VerifiedPlan::TopUp(_) => "",
        }
    }

    /// The exact calldata ("" for a bundle: each grant has its own).
    pub fn data(&self) -> &str {
        match self {
            VerifiedPlan::Grant(plan) => &plan.data,
            VerifiedPlan::Revoke(plan) => &plan.data,
            VerifiedPlan::Restore(plan) => &plan.data,
            VerifiedPlan::Bundle(_) => "",
            VerifiedPlan::TopUp(plan) => &plan.data,
        }
    }
}

/// A verified plan ready to be signed.
#[derive(Clone, Debug)]
pub struct Session {
    /// Grant or revoke.
    pub kind: PlanKind,
    /// Verified plan.
    pub plan: VerifiedPlan,
    /// Chain endpoint.
    pub rpc: Rpc,
    /// Pinned values used.
    pub constants: Constants,
    /// Owner state when prepared.
    pub state: AccountState,
    /// What the owner confirms.
    pub summary: Summary,
    /// Website API base, None for an offline revoke.
    pub api: Option<String>,
    /// One-time plan token.
    pub token: Option<String>,
    /// HTTP clients.
    pub transport: Transport,
    /// Receipt polling.
    pub polling: Polling,
    /// Wait between report attempts.
    pub report_delay: Duration,
    /// The other platform's contract (lowercase) whose delegation the owner
    /// confirmed replacing; None: a foreign delegation is refused.
    pub replace_foreign: Option<String>,
    /// Stops the signing between its steps (shared by the session's clones).
    pub cancel: Cancel,
}

impl Session {
    /// Word the owner types to sign.
    pub fn confirm_word(&self) -> &'static str {
        match self.kind {
            PlanKind::Grant | PlanKind::Bundle => AUTHORIZE,
            PlanKind::Revoke => REVOKE,
            PlanKind::Restore => RESTORE,
            // Turning it off takes a permission away, like a revocation.
            PlanKind::TopUp => match &self.plan {
                VerifiedPlan::TopUp(plan) if plan.action == crate::topup::TopUpAction::Off => REVOKE,
                _ => AUTHORIZE,
            },
        }
    }

    /// Another platform's contract the account was delegated to when the
    /// plan was checked (a grant or a restore): signing replaces that
    /// delegation, so it needs the owner's explicit confirmation.
    pub fn foreign_delegation(&self) -> Option<&str> {
        match self.kind {
            PlanKind::Grant | PlanKind::Restore | PlanKind::Bundle => self.state.foreign(),
            PlanKind::TopUp if self.connects() => self.state.foreign(),
            PlanKind::Revoke | PlanKind::TopUp => None,
        }
    }

    /// Record the owner's explicit confirmation that signing may replace the
    /// other platform's delegation shown ([`Session::foreign_delegation`]).
    /// Signing reads the chain again and replaces only that same delegation.
    pub fn confirm_replace_foreign(&mut self) {
        self.replace_foreign = self.foreign_delegation().map(str::to_string);
    }

    /// Refuse (as before) a grant or restore over another platform's
    /// delegation that the owner did not confirm replacing.
    pub fn require_replace_confirmation(&self) -> Result<()> {
        match self.foreign_delegation() {
            Some(foreign) if self.replace_foreign.as_deref() != Some(foreign) => {
                Err(Error::coded(ErrorKind::Flow, chain::refuse_state(&self.state, true, false).unwrap_or_else(|| msg!("flow.confirmReplace", "Confirm replacing the other platform's connection first."))))
            }
            _ => Ok(()),
        }
    }

    /// Whether an auto top-up plan also connects the account (delegates it to
    /// the version 2 Diamond in the same transaction): turning it on or
    /// changing it on an account that is plain, on version 1 or (confirmed)
    /// on another platform. Grants and restores show this in their summaries.
    pub fn connects(&self) -> bool {
        match &self.plan {
            VerifiedPlan::TopUp(plan) => crate::topup::connects(plan, &self.state, &self.constants),
            _ => false,
        }
    }

    /// A restore of an account already on the plan's Diamond: nothing to sign.
    pub fn nothing_to_sign(&self) -> bool {
        self.restore().is_some_and(|plan| self.state.reviewed(&self.constants) == Some(plan.implementation))
    }

    /// The Diamond the plan puts the account on (``state``: the account as
    /// it is when signing); a revocation leaves it on its own.
    fn installs_on(&self, state: &AccountState) -> Address {
        match &self.plan {
            VerifiedPlan::Grant(plan) => plan.implementation,
            VerifiedPlan::Bundle(plan) => plan.implementation,
            VerifiedPlan::Restore(plan) => plan.implementation,
            VerifiedPlan::TopUp(_) => crate::topup::delegate_of(state, &self.constants),
            VerifiedPlan::Revoke(_) => state.delegate(&self.constants, None),
        }
    }

    /// Owner of the plan.
    pub fn owner(&self) -> Address {
        self.plan.owner()
    }

    /// The grant plan, for a grant session.
    pub fn grant(&self) -> Option<&GrantPlan> {
        match &self.plan {
            VerifiedPlan::Grant(plan) => Some(plan),
            _ => None,
        }
    }

    /// The bundle, for a bundle session.
    pub fn bundle(&self) -> Option<&BundlePlan> {
        match &self.plan {
            VerifiedPlan::Bundle(plan) => Some(plan),
            _ => None,
        }
    }

    /// The restore plan, for a restore session.
    pub fn restore(&self) -> Option<&RestorePlan> {
        match &self.plan {
            VerifiedPlan::Restore(plan) => Some(plan),
            _ => None,
        }
    }

    /// The summary text.
    pub fn summary_text(&self) -> String {
        self.summary.text()
    }
}

/// Outcome of a broadcast.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// Mined transaction hash.
    pub tx_hash: String,
    /// 2 or 4.
    pub tx_type: u8,
    /// Block number.
    pub block: u64,
    /// Whether the website accepted the report.
    pub reported: bool,
    /// Website answer or error.
    pub report_message: String,
    /// Gas used.
    pub gas_used: u64,
    /// Bots the website stopped after a grants-view revocation.
    pub stopped_bots: Vec<Value>,
    /// A bundle: each grant's outcome, in order, then each revocation's (the
    /// fields above are the last one's).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Outcome>,
    /// A bundle's revocation: the old grant it revoked (None for a grant).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked: Option<String>,
}

/// Asks the owner to confirm a prepared session: the CLI reads the typed
/// word in the terminal, the app shows a dialog.
pub trait Confirmer: Send + Sync {
    /// Return Ok(true) to sign; ``word`` is AUTHORIZE or REVOKE.
    /// ``Err(Cancelled)`` when the input is closed.
    fn confirm(&self, session: &Session, word: &str) -> Result<bool>;
}

fn os_error_text(error: &std::io::Error, path: &Path) -> String {
    let text = error.to_string();
    let text = match text.rfind(" (os error ") {
        Some(index) => text[..index].to_string(),
        None => text,
    };
    match error.raw_os_error() {
        Some(code) => format!("[Errno {code}] {text}: '{}'", path.display()),
        None => text,
    }
}

/// The pinned constants, or development overrides on a loopback RPC only.
pub fn load_constants(dev_file: Option<&Path>, rpc_url: &str) -> Result<Constants> {
    let Some(dev_file) = dev_file else { return Ok(c::production()) };
    if !is_loopback(rpc_url) {
        return Err(Error::flow(
            "--dev-constants is refused: it only works with a loopback RPC (a local test fork), never with a real network.",
        ));
    }
    let text = std::fs::read_to_string(dev_file)
        .map_err(|error| Error::flow(format!("Cannot read {}: {}", dev_file.display(), os_error_text(&error, dev_file))))?;
    let values: Value =
        serde_json::from_str(&text).map_err(|error| Error::flow(format!("Cannot read {}: {error}", dev_file.display())))?;
    if !values.is_object() {
        return Err(Error::flow("--dev-constants must be a JSON object."));
    }
    c::production().with_overrides(&values).map_err(|error| error.into_kind(ErrorKind::Flow))
}

/// URL of one plan.
pub fn plan_url(api: &str, token: &str) -> String {
    format!("{api}/api/signer/plans/{token}")
}

const WEBSITE_TIMEOUT: Duration = Duration::from_secs(20);

/// Fetch a one-time plan from the website, naming the latest account version
/// `constants` sign for.
pub fn fetch_plan(api: &str, token: &str, constants: &Constants, transport: &Transport) -> Result<Value> {
    let account = [(ACCOUNT_HEADER, account_version(constants))];
    match http_json_with(transport.website.as_ref(), &plan_url(api, token), "GET", None, WEBSITE_TIMEOUT, &account) {
        Ok(plan) => Ok(Value::Object(plan)),
        Err(error) if error.kind() == ErrorKind::HttpStatus => Err(Error::coded(ErrorKind::Flow, match error.status() {
            Some(404) => msg!("flow.planUnknown", "The website does not know this plan token. Copy the command again."),
            Some(410) => msg!(
                "flow.planGone",
                "This plan expired (15 minutes) or was already fetched once. Click the button on the dashboard again to get a new command."
            ),
            Some(429) => msg!("flow.tooManyRequests", "Too many requests; wait a minute and try again."),
            _ => msg!("flow.planRefused", "The website refused the plan: {error}", error = &error),
        })),
        Err(error) => Err(error.into_kind(ErrorKind::Flow)),
    }
}

fn check_report_url(plan: &Value, api: &str, token: &str, log: Log) {
    let expected = format!("{}/report", plan_url(api, token));
    match plan.get("reportUrl") {
        None | Some(Value::Null) => {}
        Some(Value::String(url)) if *url == expected => {}
        Some(other) => log(&msg!(
            "log.reportUrl",
            "Note: the plan names report URL {named}; the signer reports to {expected}.",
            named = py_str(other),
            expected = &expected
        )),
    }
}

fn require_owner(material: Option<&KeyMaterial>, owner: &Address) -> Result<()> {
    match material {
        Some(material) if material.address() != *owner => Err(Error::coded(
            ErrorKind::Flow,
            msg!(
                "flow.wrongKey",
                "Wrong key: it controls {key}, but this plan is for {owner}. Use the key of the account you are signed in with on the website (for a mnemonic, check --account-index).",
                key = material.address(),
                owner = owner
            ),
        )),
        _ => Ok(()),
    }
}

fn checked_state(rpc: &Rpc, owner: &Address, constants: &Constants, install: bool) -> Result<AccountState> {
    let state = chain::account_state(rpc, owner, constants)?;
    match chain::refuse_state(&state, install, false) {
        Some(reason) => Err(Error::coded(ErrorKind::Flow, reason)),
        None => Ok(state),
    }
}

/// Before a grant or a restore is signed: the account state, where another
/// platform's delegation is shown (the summary names it) rather than
/// refused; signing it needs the owner's confirmation ([`send`] checks it).
/// ``delegate``: the Diamond the plan names, whose code is checked here; None
/// for an auto top-up, which stays on the account's own.
fn previewed_state(rpc: &Rpc, owner: &Address, constants: &Constants, delegate: Option<Address>) -> Result<AccountState> {
    let state = chain::account_state(rpc, owner, constants)?;
    let delegate = delegate.unwrap_or_else(|| crate::topup::delegate_of(&state, constants));
    if let Some(reason) = chain::refuse_state(&state, true, true).or_else(|| chain::refuse_move(&state, constants, &delegate)) {
        return Err(Error::coded(ErrorKind::Flow, reason));
    }
    chain::check_account_delegate(rpc, constants, &state, Some(delegate))?;
    Ok(state)
}

/// Before a revocation: the Diamond the wallet keeps using (its own, or
/// version 2 for a plain account that the revocation re-delegates) has its
/// reviewed code, and the plan names that Diamond if it names one.
fn check_revoke_delegate(rpc: &Rpc, constants: &Constants, state: &AccountState, plan: &mut RevokePlan) -> Result<()> {
    chain::check_account_delegate(rpc, constants, state, None)?;
    bind_revoke_delegate(plan, state.delegate(constants, None))
}

/// Plan, chain and network failures become FlowError with the same text;
/// a FlowError passes unchanged.
fn as_flow(error: Error) -> Error {
    match error.kind() {
        ErrorKind::Plan | ErrorKind::Chain | ErrorKind::Network | ErrorKind::HttpStatus => error.into_kind(ErrorKind::Flow),
        _ => error,
    }
}

/// Plan, chain and network failures become a FlowError whose message wraps
/// the cause (``wrap(cause)``); other errors pass unchanged.
fn wrapped(error: Error, wrap: impl FnOnce(&Error) -> Message) -> Error {
    match error.kind() {
        ErrorKind::Plan | ErrorKind::Chain | ErrorKind::Network | ErrorKind::HttpStatus => Error::coded(ErrorKind::Flow, wrap(&error)),
        _ => error,
    }
}

fn with_transaction(tx: &str) -> impl FnOnce(&Error) -> Message + '_ {
    move |cause| msg!("flow.withTransaction", "{cause} (transaction {tx})", cause = cause, tx = tx)
}

#[allow(clippy::too_many_arguments)]
fn session(kind: PlanKind, plan: VerifiedPlan, rpc: Rpc, constants: &Constants, state: AccountState, summary: Summary, api: Option<String>, token: Option<String>, transport: &Transport) -> Session {
    Session {
        kind,
        plan,
        rpc,
        constants: constants.clone(),
        state,
        summary,
        api,
        token,
        transport: transport.clone(),
        polling: Polling::default(),
        report_delay: Duration::from_secs(2),
        replace_foreign: None,
        cancel: Cancel::default(),
    }
}

/// Refused once the owner cancelled, before anything was broadcast.
fn not_cancelled(current: &Session) -> Result<()> {
    if current.cancel.is_cancelled() {
        return Err(Error::coded(
            ErrorKind::Cancelled,
            msg!("flow.cancelled", "Cancelled: no transaction was sent. A plan code works once: get a new one on the website to sign again."),
        ));
    }
    Ok(())
}

/// Fetch and verify a grant plan; nothing is signed. An account delegated to
/// another platform is shown, not refused: the caller refuses it
/// ([`Session::require_replace_confirmation`]) or asks the owner
/// ([`Session::confirm_replace_foreign`]); signing refuses it otherwise.
pub fn prepare_sign(
    token: &str,
    api: &str,
    rpc_url: &str,
    constants: &Constants,
    material: Option<&KeyMaterial>,
    transport: &Transport,
    log: Log,
) -> Result<Session> {
    check_token(token).map_err(as_flow)?;
    let api = validate_url(api, "Website API").map_err(as_flow)?;
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    log(&msg!("log.fetchingPlan", "Fetching plan from {api} ...", api = &api));
    let raw = fetch_plan(&api, token, constants, transport)?;
    if raw.get("kind").and_then(Value::as_str) == Some("topup") {
        let (plan, state, current) = (|| -> Result<(crate::topup::TopUpPlan, AccountState, crate::topup::TopUpChain)> {
            crate::topup::parse_top_up_plan(&raw, constants, None)?;
            log(&msg!("log.planVerified", "Plan verified against the pinned constants. Checking the chain ..."));
            let chain_time = chain::check_chain(&rpc, constants)?;
            let now = chain_time.max(unix_now());
            let parsed = crate::topup::parse_top_up_plan(&raw, constants, Some(now))?;
            require_owner(material, &parsed.owner())?;
            crate::topup::check_facet(&rpc, constants)?;
            let state = previewed_state(&rpc, &parsed.owner(), constants, None)?;
            let current = crate::topup::read_chain(&rpc, &parsed.owner(), constants)?;
            let plan = crate::topup::bind_top_up_plan(parsed, &current, constants, now)?;
            crate::topup::check_against_chain(&plan, &state, &current)?;
            Ok((plan, state, current))
        })()
        .map_err(as_flow)?;
        check_report_url(&raw, &api, token, log);
        let summary = crate::summary::top_up_summary(&plan, &current, &state, Some(&api), &rpc.url, constants);
        return Ok(session(PlanKind::TopUp, VerifiedPlan::TopUp(plan), rpc, constants, state, summary, Some(api), Some(token.to_string()), transport));
    }
    if raw.get("kind").and_then(Value::as_str) == Some("bundle") {
        let (plan, state) = verified_bundle(&raw, &rpc, constants, material, log).map_err(as_flow)?;
        check_report_url(&raw, &api, token, log);
        let summary = bundle_summary(&plan, &state, Some(&api), &rpc.url, constants);
        return Ok(session(PlanKind::Bundle, VerifiedPlan::Bundle(plan), rpc, constants, state, summary, Some(api), Some(token.to_string()), transport));
    }
    let (plan, state) = (|| -> Result<(GrantPlan, AccountState)> {
        verify_grant_plan(&raw, constants, None)?;
        log(&msg!("log.planVerified", "Plan verified against the pinned constants. Checking the chain ..."));
        let chain_time = chain::check_chain(&rpc, constants)?;
        let plan = verify_grant_plan(&raw, constants, Some(chain_time.max(unix_now())))?;
        require_owner(material, &plan.owner)?;
        let state = previewed_state(&rpc, &plan.owner, constants, Some(plan.implementation))?;
        Ok((plan, state))
    })()
    .map_err(as_flow)?;
    check_report_url(&raw, &api, token, log);
    let summary = grant_summary(&plan, &state, Some(&api), &rpc.url, constants);
    Ok(session(PlanKind::Grant, VerifiedPlan::Grant(plan), rpc, constants, state, summary, Some(api), Some(token.to_string()), transport))
}

/// Verify a bundle against the pinned constants and the chain.
fn verified_bundle(raw: &Value, rpc: &Rpc, constants: &Constants, material: Option<&KeyMaterial>, log: Log) -> Result<(BundlePlan, AccountState)> {
    verify_bundle_plan(raw, constants, None)?;
    log(&msg!("log.planVerified", "Plan verified against the pinned constants. Checking the chain ..."));
    let chain_time = chain::check_chain(rpc, constants)?;
    let mut plan = verify_bundle_plan(raw, constants, Some(chain_time.max(unix_now())))?;
    require_owner(material, &plan.owner)?;
    let state = previewed_state(rpc, &plan.owner, constants, Some(plan.implementation))?;
    check_bundle_revokes(rpc, constants, &state, plan.implementation, &mut plan.revokes)?;
    Ok((plan, state))
}

/// Before a bundle is signed, each of its revocations: it names the account's
/// own Diamond if it names one (now, or ``delegate``, the one the grants put
/// it on), and a grant it revokes that is still stored is of the kind it
/// names. Each is bound again when it is sent ([`revoke_old_grant`]).
fn check_bundle_revokes(rpc: &Rpc, constants: &Constants, state: &AccountState, delegate: Address, revokes: &mut [RevokePlan]) -> Result<()> {
    for revoke in revokes {
        bind_bundle_revoke_delegate(revoke, state.delegate(constants, None), delegate)?;
        if let Some(live) = chain::detect_stored_grant_kind(rpc, state, &revoke.owner, &revoke.grant_id)? {
            if live != revoke.grant_kind {
                return Err(kind_mismatch(live, revoke.grant_kind));
            }
        }
    }
    Ok(())
}

fn kind_mismatch(live: GrantKind, planned: GrantKind) -> Error {
    Error::coded(
        ErrorKind::Flow,
        msg!(
            "flow.kindMismatch",
            "On chain this is a {live} grant, but the plan revokes a {planned} grant.",
            live = live.as_str(),
            planned = planned.as_str()
        ),
    )
}

/// Ask the website to re-plan a prepared grant, then verify the new plan.
///
/// ``Err`` of kind ``CustomizeRefused``: a value is out of bounds or too many
/// edits; the given session can still be signed. Kind ``Flow``: the plan is
/// gone, or the answer fails verification.
pub fn customize(current: &Session, request: &CustomizeRequest, log: Log) -> Result<Session> {
    if let Some(bundle) = current.bundle() {
        return customize_bundle(current, bundle, request, log);
    }
    let (Some(plan), Some(api), Some(token)) = (current.grant(), current.api.as_deref(), current.token.as_deref()) else {
        return Err(Error::flow("Only a website grant plan can be edited."));
    };
    log(&msg!("log.askingReplan", "Asking the website to re-plan the grant with these values ..."));
    let raw = post_customize(current, api, token, &json!({"grant": request}))?;
    let (verified, state) = (|| -> Result<(GrantPlan, AccountState)> {
        let chain_time = chain::check_chain(&current.rpc, &current.constants)?;
        let verified = verify_grant_plan(&raw, &current.constants, Some(chain_time.max(unix_now())))?;
        check_answer(plan, &verified, request)?;
        let state = previewed_state(&current.rpc, &verified.owner, &current.constants, Some(verified.implementation))?;
        Ok((verified, state))
    })()
    .map_err(|error| wrapped(error, |cause| msg!("flow.newPlanRefused", "The website's new plan was refused: {cause}", cause = cause)))?;
    log(&msg!("log.newPlanVerified", "New plan verified against the pinned constants."));
    let summary = grant_summary(&verified, &state, Some(api), &current.rpc.url, &current.constants);
    let mut next = current.clone();
    next.plan = VerifiedPlan::Grant(verified);
    next.state = state;
    next.summary = summary;
    Ok(next)
}

/// A bundle's only edit: every grant's expiry (``request.valid_until``); the
/// website sets each grant's recommended call count for it. Everything else
/// in every grant must stay as it was, and so must the grants it revokes
/// (the same ones, in the same order).
fn customize_bundle(current: &Session, bundle: &BundlePlan, request: &CustomizeRequest, log: Log) -> Result<Session> {
    let (Some(api), Some(token)) = (current.api.as_deref(), current.token.as_deref()) else {
        return Err(Error::flow("Only a website plan can be edited."));
    };
    let Some(until) = request.valid_until else {
        return Err(Error::coded(
            ErrorKind::CustomizeRefused,
            msg!("customize.bundleExpiryOnly", "For several bots at once only the expiry can be changed."),
        ));
    };
    log(&msg!("log.askingReplanBundle", "Asking the website to re-plan every grant to end then ..."));
    let raw = post_customize(current, api, token, &json!({"bundle": {"validUntil": until}}))?;
    let only_expiry = CustomizeRequest { valid_until: Some(until), remaining_calls: None, rules: Vec::new() };
    let (verified, state) = (|| -> Result<(BundlePlan, AccountState)> {
        let chain_time = chain::check_chain(&current.rpc, &current.constants)?;
        let mut verified = verify_bundle_plan(&raw, &current.constants, Some(chain_time.max(unix_now())))?;
        if verified.owner != bundle.owner || verified.items.len() != bundle.items.len() {
            return Err(Error::plan("The website's new plan changes the bundle's grants."));
        }
        for (before, after) in bundle.items.iter().zip(&verified.items) {
            check_answer(before, after, &only_expiry)?;
        }
        let same_revokes = verified.revokes.len() == bundle.revokes.len()
            && verified.revokes.iter().zip(&bundle.revokes).all(|(after, before)| after.grant_id == before.grant_id && after.grant_kind == before.grant_kind);
        if !same_revokes {
            return Err(Error::plan("The website's new plan changes the grants the bundle revokes."));
        }
        let state = previewed_state(&current.rpc, &verified.owner, &current.constants, Some(verified.implementation))?;
        check_bundle_revokes(&current.rpc, &current.constants, &state, verified.implementation, &mut verified.revokes)?;
        Ok((verified, state))
    })()
    .map_err(|error| wrapped(error, |cause| msg!("flow.newPlanRefused", "The website's new plan was refused: {cause}", cause = cause)))?;
    log(&msg!("log.newPlanVerified", "New plan verified against the pinned constants."));
    let summary = bundle_summary(&verified, &state, Some(api), &current.rpc.url, &current.constants);
    let mut next = current.clone();
    next.plan = VerifiedPlan::Bundle(verified);
    next.state = state;
    next.summary = summary;
    Ok(next)
}

/// ``POST .../customize``; the website's refusals become ``CustomizeRefused``
/// (the verified plan can still be signed) or ``Flow`` (the plan is gone).
fn post_customize(current: &Session, api: &str, token: &str, body: &Value) -> Result<Value> {
    let url = format!("{}/customize", plan_url(api, token));
    let account = [(ACCOUNT_HEADER, account_version(&current.constants))];
    match http_json_with(current.transport.website.as_ref(), &url, "POST", Some(body), WEBSITE_TIMEOUT, &account) {
        Ok(raw) => Ok(Value::Object(raw)),
        Err(error) if error.kind() == ErrorKind::HttpStatus => {
            Err(match error.status().unwrap_or(0) {
                400 => {
                    // The website's own message (its code, Chinese and English
                    // texts); the command line prints the English one.
                    let english = error.body().get("errorEn").filter(|value| crate::pyfmt::truthy(value)).map(py_str);
                    let mut refused = error.msg().clone();
                    if let Some(english) = english {
                        refused.text = english;
                    }
                    Error::coded(ErrorKind::CustomizeRefused, refused)
                }
                429 => Error::coded(
                    ErrorKind::CustomizeRefused,
                    msg!("customize.tooMany", "Too many changes in a short time; wait a minute and try again."),
                ),
                404 | 409 | 410 => Error::coded(
                    ErrorKind::Flow,
                    msg!(
                        "flow.editGone",
                        "This plan can no longer be edited ({error}). Nothing was signed. Press the button on the website's bot card again to get a new one.",
                        error = &error
                    ),
                ),
                _ => Error::coded(ErrorKind::Flow, msg!("flow.editRefused", "The website refused the change: {error}", error = &error)),
            })
        }
        Err(error) => Err(error.into_kind(ErrorKind::CustomizeRefused)),
    }
}

/// Where a revocation comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevokeSource {
    /// A website revoke plan token.
    Plan {
        /// One-time token.
        token: String,
        /// Website API base.
        api: String,
    },
    /// Offline: owner and grant ID typed by the owner.
    Offline {
        /// Owner address.
        owner: String,
        /// Grant ID.
        grant_id: String,
        /// Grant kind; detected on chain when None.
        kind: Option<GrantKind>,
    },
}

/// Fetch (or build offline) and verify a revocation; nothing is signed.
pub fn prepare_revoke(rpc_url: &str, constants: &Constants, source: RevokeSource, material: Option<&KeyMaterial>, transport: &Transport, log: Log) -> Result<Session> {
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    let (token, api) = match &source {
        RevokeSource::Plan { token, api } => {
            check_token(token).map_err(as_flow)?;
            let api = if api.is_empty() { c::DEFAULT_API.to_string() } else { api.clone() };
            (Some(token.clone()), Some(validate_url(&api, "Website API").map_err(as_flow)?))
        }
        RevokeSource::Offline { .. } => (None, None),
    };
    let (plan, state) = (|| -> Result<(RevokePlan, AccountState)> {
        let mut plan = match (&source, &token, &api) {
            (RevokeSource::Plan { .. }, Some(token), Some(api)) => {
                log(&msg!("log.fetchingRevokePlan", "Fetching revoke plan from {api} ...", api = api));
                let raw = fetch_plan(api, token, constants, transport)?;
                let plan = verify_revoke_plan(&raw, constants)?;
                check_report_url(&raw, api, token, log);
                plan
            }
            (RevokeSource::Offline { owner, grant_id, kind }, _, _) => {
                if owner.is_empty() || grant_id.is_empty() {
                    return Err(Error::flow("Pass --plan TOKEN, or --grant ID and --owner ADDRESS."));
                }
                offline_revoke(owner, grant_id, kind.map(|kind| kind.as_str()).unwrap_or("policy"), constants)?
            }
            _ => unreachable!("token and api come with a plan source"),
        };
        chain::check_chain(&rpc, constants)?;
        require_owner(material, &plan.owner)?;
        let state = checked_state(&rpc, &plan.owner, constants, false)?;
        check_revoke_delegate(&rpc, constants, &state, &mut plan)?;
        let live = chain::detect_stored_grant_kind(&rpc, &state, &plan.owner, &plan.grant_id)?;
        let Some(live) = live else {
            return Err(Error::coded(
                ErrorKind::Flow,
                msg!(
                    "flow.grantNotActive",
                    "Grant {grant} is not active on chain (already revoked or never installed); nothing to sign. The dashboard detects a revocation on chain by itself.",
                    grant = plan.grant_id.as_str()
                ),
            ));
        };
        let detect = matches!(source, RevokeSource::Offline { kind: None, .. });
        if detect && live != plan.grant_kind {
            plan = offline_revoke(&plan.owner.to_checksum(), &plan.grant_id, live.as_str(), constants)?;
            plan.implementation = state.delegate(constants, None);
        } else if live != plan.grant_kind {
            return Err(kind_mismatch(live, plan.grant_kind));
        }
        Ok((plan, state))
    })()
    .map_err(as_flow)?;
    let summary = revoke_summary(&plan, &state, api.as_deref(), &rpc.url, constants);
    Ok(session(PlanKind::Revoke, VerifiedPlan::Revoke(plan), rpc, constants, state, summary, api, token, transport))
}

/// Fetch and verify a restore plan; nothing is signed. The account may be
/// plain, on the version 1 Diamond, or delegated to another platform (shown,
/// not refused: see [`prepare_sign`]); an account already on the version 2
/// Diamond gives a session with nothing to sign ([`Session::nothing_to_sign`]).
pub fn prepare_restore(
    token: &str,
    api: &str,
    rpc_url: &str,
    constants: &Constants,
    material: Option<&KeyMaterial>,
    transport: &Transport,
    log: Log,
) -> Result<Session> {
    check_token(token).map_err(as_flow)?;
    let api = validate_url(api, "Website API").map_err(as_flow)?;
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    log(&msg!("log.fetchingRestorePlan", "Fetching restore plan from {api} ...", api = &api));
    let raw = fetch_plan(&api, token, constants, transport)?;
    let (plan, state) = (|| -> Result<(RestorePlan, AccountState)> {
        verify_restore_plan(&raw, constants, None)?;
        log(&msg!("log.planVerified", "Plan verified against the pinned constants. Checking the chain ..."));
        let chain_time = chain::check_chain(&rpc, constants)?;
        let plan = verify_restore_plan(&raw, constants, Some(chain_time.max(unix_now())))?;
        require_owner(material, &plan.owner)?;
        let state = previewed_state(&rpc, &plan.owner, constants, Some(plan.implementation))?;
        Ok((plan, state))
    })()
    .map_err(as_flow)?;
    check_report_url(&raw, &api, token, log);
    if state.reviewed(constants) == Some(plan.implementation) {
        log(&already_connected(constants, &plan.implementation));
    }
    let summary = restore_summary(&plan, &state, Some(&api), &rpc.url, constants);
    Ok(session(PlanKind::Restore, VerifiedPlan::Restore(plan), rpc, constants, state, summary, Some(api), Some(token.to_string()), transport))
}

fn already_connected(constants: &Constants, delegate: &Address) -> Message {
    msg!(
        "flow.alreadyConnected",
        "This account is already connected to Anubis Automation (delegated to the version {version} Diamond); there is nothing to sign.",
        version = constants.version_of(delegate).unwrap_or_default()
    )
}

struct Sent {
    tx_hash: String,
    tx_type: u8,
    receipt: Map<String, Value>,
    /// The Diamond the account is on afterwards.
    delegate: Address,
    /// It was on another reviewed Diamond when signed.
    moved: bool,
    /// The other platform's contract whose delegation the transaction replaced.
    replaced: Option<String>,
}

/// Estimate, check gas, sign, broadcast and wait; the key is wiped (dropped).
fn send(current: &Session, material: KeyMaterial, log: Log, install: bool) -> Result<Sent> {
    let mut material = material;
    let rpc = &current.rpc;
    let constants = &current.constants;
    let owner = current.owner();
    let signed = (|| -> Result<(chain::SignedTransaction, AccountState)> {
        not_cancelled(current)?;
        require_owner(Some(&material), &owner)?;
        wait_for_earlier(current, &owner, log)?;
        let state = chain::account_state(rpc, &owner, constants)?;
        // Another platform's delegation is replaced only when the owner
        // confirmed replacing this very one (the chain is read again here).
        let replace = state.foreign().is_some() && state.foreign() == current.replace_foreign.as_deref();
        if let Some(reason) = chain::refuse_state(&state, install, replace) {
            return Err(Error::coded(ErrorKind::Flow, reason));
        }
        let target = install.then(|| current.installs_on(&state));
        if let Some(delegate) = target {
            if let Some(reason) = chain::refuse_move(&state, constants, &delegate) {
                return Err(Error::coded(ErrorKind::Flow, reason));
            }
            if current.restore().is_some() && state.reviewed(constants) == target {
                return Err(Error::coded(ErrorKind::Flow, already_connected(constants, &delegate)));
            }
        }
        chain::check_account_delegate(rpc, constants, &state, target)?;
        let (max_fee, tip) = chain::fees(rpc)?;
        // A plain account is delegated by this transaction: to the plan's
        // Diamond for an install or a restore, to version 2 for revoking a
        // dormant grant left in its storage (re-delegation). An account on an
        // older Diamond moves to the plan's with an install or a restore (its
        // grants are kept) and revokes in place; a confirmed foreign delegation
        // is replaced like a plain account.
        let authorization = if state.needs_authorization(constants, target) {
            Some(chain::sign_authorization(&material, constants, state.delegate(constants, target), state.nonce)?)
        } else {
            None
        };
        let fallback = match &current.plan {
            VerifiedPlan::Grant(plan) if install => {
                chain::FALLBACK_GAS_BASE + chain::FALLBACK_GAS_PER_RULE * plan.rules.len() as u64
            }
            VerifiedPlan::Restore(_) => chain::RESTORE_FALLBACK_GAS + chain::AUTHORIZATION_GAS,
            // The cut writes five routes and the configuration (about 420k on
            // mainnet); turning it on may connect the account in the same transaction.
            VerifiedPlan::TopUp(_) if authorization.is_some() => 700_000 + chain::AUTHORIZATION_GAS,
            VerifiedPlan::TopUp(_) => 700_000,
            _ if authorization.is_some() => chain::REVOKE_FALLBACK_GAS + chain::AUTHORIZATION_GAS,
            _ => chain::REVOKE_FALLBACK_GAS,
        };
        let (gas, how) = chain::estimate_gas(rpc, &owner, current.plan.data(), authorization.as_ref(), fallback)?;
        let cost = gas.saturating_mul(max_fee);
        log(&msg!("log.gas", "Gas limit {gas} ({how}); maximum fee {fee}.", gas = gas, how = how, fee = dai(&cost)));
        if state.balance < cost {
            return Err(Error::coded(
                ErrorKind::Flow,
                msg!(
                    "flow.notEnoughGas",
                    "Not enough {symbol} for gas: the owner has {balance}, the transaction may cost up to {cost}. Send some DAI to {owner} and run the command again (get a new command if the plan expired).",
                    symbol = c::GAS_SYMBOL,
                    balance = dai(&state.balance),
                    cost = dai(&cost),
                    owner = owner
                ),
            ));
        }
        let signed = chain::sign_transaction(&material, constants, &owner, current.plan.data(), state.nonce, gas, max_fee, tip, authorization)?;
        // The last moment a cancel keeps the transaction off the chain.
        not_cancelled(current)?;
        Ok((signed, state))
    })();
    material.wipe();
    drop(material);
    let (signed, state) = signed.map_err(as_flow)?;
    let delegate = if install { current.installs_on(&state) } else { state.delegate(constants, None) };
    let moved = state.reviewed(constants).is_some_and(|own| own != delegate);
    let replaced = state.foreign().map(str::to_string);
    let tx_hash = signed.hash.clone();
    let tx_type = signed.tx_type;
    let receipt = (|| -> Result<Map<String, Value>> {
        log(&msg!("log.broadcasting", "Broadcasting type-{kind} transaction {tx} to {rpc} ...", kind = tx_type, tx = &tx_hash, rpc = rpc.url.as_str()));
        chain::broadcast(rpc, &signed.raw, &tx_hash)?;
        log(&msg!("log.waitingReceipt", "Waiting for the receipt ..."));
        chain::wait_receipt_until(rpc, &tx_hash, current.polling, &current.cancel)
    })()
    .map_err(|error| wrapped(error, with_transaction(&tx_hash)))?;
    Ok(Sent { tx_hash, tx_type, receipt, delegate, moved, replaced })
}

/// Polls while an earlier transaction of the account waits to be mined.
const EARLIER_POLLS: u32 = 15;

/// Wait (about 30 s) for an earlier transaction of the account still in the
/// node's pool to be mined, then refuse: the node would refuse a second
/// waiting transaction from a delegated account, and signing another plan
/// over it helps nothing (the website picks the earlier one up).
fn wait_for_earlier(current: &Session, owner: &Address, log: Log) -> Result<()> {
    let mut told = false;
    for attempt in 0..=EARLIER_POLLS {
        let (latest, pending) = chain::nonces(&current.rpc, owner)?;
        if pending <= latest {
            return Ok(());
        }
        if attempt == EARLIER_POLLS {
            return Err(Error::coded(ErrorKind::Flow, chain::earlier_waiting(latest)));
        }
        if !told {
            log(&msg!("log.waitingEarlier", "An earlier transaction of this account is still waiting to be mined; waiting for it first ..."));
            told = true;
        }
        not_cancelled(current)?;
        std::thread::sleep(current.polling.interval);
    }
    Ok(())
}

/// Tell the website the transaction hash (it verifies it on chain itself).
pub fn report(current: &Session, tx_hash: &str, log: Log) -> (bool, String) {
    report_body(current, &json!({"txHash": tx_hash}), log)
}

/// The push alerts of the plan's owner on this device (the signer app):
/// give the website the token APNs or FCM gave the app, after a grant or a
/// restore was signed. The plan code is the proof; it works while the plan
/// may still be reported. `platform`: `ios` or `android`.
pub fn register_push(current: &Session, platform: &str, device_token: &str, language: &str) -> Result<()> {
    let (Some(api), Some(token)) = (current.api.as_deref(), current.token.as_deref()) else {
        return Err(Error::coded(ErrorKind::Flow, msg!("push.noPlan", "No plan code to register this device with.")));
    };
    let url = format!("{}/push-device", plan_url(api, token));
    let body = json!({"platform": platform, "token": device_token, "language": language});
    http_json(current.transport.website.as_ref(), &url, "POST", Some(&body), WEBSITE_TIMEOUT).map(|_| ())
}

/// Ask the website to forget this device's push token (the app turned its alerts off).
pub fn forget_push(api: &str, device_token: &str, transport: &Transport) -> Result<()> {
    let url = format!("{}/api/signer/push-devices/forget", api.trim_end_matches('/'));
    http_json(transport.website.as_ref(), &url, "POST", Some(&json!({"token": device_token})), WEBSITE_TIMEOUT).map(|_| ())
}

fn report_body(current: &Session, body: &Value, log: Log) -> (bool, String) {
    let (Some(api), Some(token)) = (current.api.as_deref(), current.token.as_deref()) else {
        return (false, "offline revoke: nothing to report".into());
    };
    let url = format!("{}/report", plan_url(api, token));
    let attempts = 3;
    let mut failure: Option<Error> = None;
    for attempt in 0..attempts {
        if current.cancel.is_cancelled() {
            // Confirmed on chain already: only the report stops.
            log(&msg!(
                "log.reportCancelled",
                "Cancelled before the website was told; the transaction is confirmed on chain and the dashboard detects it there."
            ));
            return (false, "cancelled".into());
        }
        match http_json(current.transport.website.as_ref(), &url, "POST", Some(body), WEBSITE_TIMEOUT) {
            Ok(answer) => return (true, answer.get("status").map(py_str).unwrap_or_else(|| "ok".into())),
            Err(error) => {
                let stop = error.status().map(|status| status < 500 && status != 429).unwrap_or(false);
                failure = Some(error);
                if stop {
                    break;
                }
            }
        }
        if attempt + 1 < attempts {
            std::thread::sleep(current.report_delay);
        }
    }
    let failure = failure.unwrap_or_else(|| Error::network(""));
    log(&msg!(
        "log.reportFailed",
        "The website did not accept the report ({error}); the dashboard also detects the transaction on chain.",
        error = &failure
    ));
    (false, failure.message().to_string())
}

fn receipt_number(receipt: &Map<String, Value>, key: &str) -> u64 {
    receipt
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| u64::from_str_radix(text.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0)
}

/// Sign, broadcast and verify a grant install (every grant of a bundle, in
/// order), then report it. The key is consumed and wiped.
pub fn execute_sign(current: &Session, material: KeyMaterial, log: Log) -> Result<Outcome> {
    if let VerifiedPlan::TopUp(plan) = &current.plan {
        return execute_top_up(current, plan, material, log);
    }
    if let Some(bundle) = current.bundle() {
        return execute_bundle(current, bundle, material, log);
    }
    let Some(plan) = current.grant() else { return Err(Error::flow("This session is not a grant.")) };
    install(current, plan, material, log, false)
}

/// The bot's script name in a plan (``bot.script``), as the website names it.
fn website_bot(plan: &Value) -> Option<String> {
    plan.get("bot").and_then(|bot| bot.get("script")).and_then(Value::as_str).map(str::to_string)
}

/// The bot a grant is for, as the website names it.
fn bot_name(plan: &GrantPlan) -> String {
    website_bot(&plan.plan).unwrap_or_else(|| plan.bot_id.clone())
}

/// The bot whose old grant a bundle revokes, as the website names it.
fn revoked_bot_name(plan: &RevokePlan) -> String {
    website_bot(&plan.plan).unwrap_or_else(|| plan.grant_id.clone())
}

/// Install a bundle's grants one transaction at a time, each reported with
/// the grant it installs. The first failure stops the rest: the grants
/// installed before it stay (their bots start), and the message says how
/// many; the website lets the owner sign the others again.
///
/// Once every grant is installed, the old grants the bundle revokes follow,
/// one transaction each, reported with the grant each revokes: the new
/// settings act first, so the bots keep running. A failure there stops the
/// rest and says the new grants are installed (``flow.bundleRevokePartial``).
fn execute_bundle(current: &Session, bundle: &BundlePlan, material: KeyMaterial, log: Log) -> Result<Outcome> {
    let total = bundle.items.len();
    let mut material = material;
    let mut outcomes: Vec<Outcome> = Vec::with_capacity(total + bundle.revokes.len());
    let mut failure = None;
    for (index, item) in bundle.items.iter().enumerate() {
        let bot = bot_name(item);
        log(&msg!("log.bundleItem", "Grant {index} of {total} ({bot}) ...", index = index + 1, total = total, bot = bot.as_str()));
        let mut single = current.clone();
        single.kind = PlanKind::Grant;
        single.plan = VerifiedPlan::Grant(item.clone());
        match install(&single, item, material.clone(), log, true) {
            Ok(outcome) => outcomes.push(outcome),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let mut revoke_failure = None;
    if failure.is_none() {
        let count = bundle.revokes.len();
        for (index, revoke) in bundle.revokes.iter().enumerate() {
            let bot = revoked_bot_name(revoke);
            log(&msg!(
                "log.bundleRevoke",
                "Revoking old grant {index} of {total} ({bot}) ...",
                index = index + 1,
                total = count,
                bot = bot.as_str()
            ));
            match revoke_old_grant(current, revoke, material.clone(), log) {
                Ok(Some(outcome)) => outcomes.push(outcome),
                Ok(None) => {}
                Err(error) => {
                    revoke_failure = Some(error);
                    break;
                }
            }
        }
    }
    material.wipe();
    drop(material);
    if let Some(error) = revoke_failure {
        return Err(Error::coded(
            ErrorKind::Flow,
            msg!(
                "flow.bundleRevokePartial",
                "{cause} (the new grants are installed and the bot keeps running; the old grant was not revoked: the website shows it, and it can be revoked there)",
                cause = &error
            ),
        ));
    }
    if let Some(error) = failure {
        if outcomes.is_empty() {
            return Err(error);
        }
        return Err(Error::coded(
            ErrorKind::Flow,
            msg!(
                "flow.bundlePartial",
                "{cause} (authorized {done} of {total} before this; the website shows which, and the others can be signed again there)",
                cause = error.message(),
                done = outcomes.len(),
                total = total
            ),
        ));
    }
    let mut last = outcomes.last().cloned().ok_or_else(|| Error::flow("The bundle holds no grants."))?;
    last.items = outcomes;
    Ok(last)
}

/// One grant's transaction: send, verify on chain, report (a bundle's with
/// its grant ID).
fn install(current: &Session, plan: &GrantPlan, material: KeyMaterial, log: Log, bundle_item: bool) -> Result<Outcome> {
    let sent = send(current, material, log, true)?;
    chain::verify_install(&current.rpc, &plan.owner, &plan.grant_id, &plan.session_key, &plan.implementation, &sent.receipt, &current.constants)
        .map_err(|error| wrapped(error, with_transaction(&sent.tx_hash)))?;
    let block = receipt_number(&sent.receipt, "blockNumber");
    if let Some(foreign) = &sent.replaced {
        log(&msg!(
            "log.confirmedReplacedGrant",
            "Confirmed in block {block}: the other platform's delegation ({foreign}) was replaced; delegation and grant verified on chain.",
            block = block,
            foreign = foreign.as_str()
        ));
    } else if sent.moved {
        log(&msg!(
            "log.confirmedMovedGrant",
            "Confirmed in block {block}: the account moved to the version {version} Diamond (its grants are kept); delegation and grant verified on chain.",
            block = block,
            version = current.constants.version_of(&sent.delegate).unwrap_or_default()
        ));
    } else {
        log(&msg!("log.confirmedGrant", "Confirmed in block {block}: delegation and grant verified on chain.", block = block));
    }
    let (reported, report_message) = if bundle_item {
        report_body(current, &json!({"txHash": &sent.tx_hash, "grantId": &plan.grant_id}), log)
    } else {
        report(current, &sent.tx_hash, log)
    };
    Ok(Outcome {
        tx_hash: sent.tx_hash,
        tx_type: sent.tx_type,
        block,
        reported,
        report_message,
        gas_used: receipt_number(&sent.receipt, "gasUsed"),
        stopped_bots: Vec::new(),
        items: Vec::new(),
        revoked: None,
    })
}

/// Sign, broadcast and verify a revocation, then report it. The key is consumed and wiped.
pub fn execute_revoke(current: &Session, material: KeyMaterial, log: Log) -> Result<Outcome> {
    let VerifiedPlan::Revoke(plan) = &current.plan else { return Err(Error::flow("This session is not a revocation.")) };
    revoke(current, plan, material, log, false)
}

/// One old grant a bundle revokes, after its grants: bound to the account's
/// delegation as it is now ([`bind_bundle_revoke_delegate`]), checked on
/// chain, then sent like a single revocation and reported with the grant ID.
/// None (nothing sent) when the grant is no longer stored. The key is
/// consumed and wiped.
fn revoke_old_grant(current: &Session, plan: &RevokePlan, material: KeyMaterial, log: Log) -> Result<Option<Outcome>> {
    let (rpc, constants) = (&current.rpc, &current.constants);
    let bound = (|| -> Result<Option<RevokePlan>> {
        let state = checked_state(rpc, &plan.owner, constants, false)?;
        chain::check_account_delegate(rpc, constants, &state, None)?;
        let mut bound = plan.clone();
        bind_bundle_revoke_delegate(&mut bound, current.state.delegate(constants, None), state.delegate(constants, None))?;
        match chain::detect_stored_grant_kind(rpc, &state, &bound.owner, &bound.grant_id)? {
            None => Ok(None),
            Some(live) if live != bound.grant_kind => Err(kind_mismatch(live, bound.grant_kind)),
            Some(_) => Ok(Some(bound)),
        }
    })();
    let mut material = material;
    let bound = match bound {
        Ok(Some(bound)) => bound,
        Ok(None) => {
            material.wipe();
            log(&msg!("log.alreadyRevoked", "Grant {grant} is already revoked or not on chain.", grant = plan.grant_id.as_str()));
            return Ok(None);
        }
        Err(error) => {
            material.wipe();
            return Err(as_flow(error));
        }
    };
    let mut single = current.clone();
    single.kind = PlanKind::Revoke;
    single.plan = VerifiedPlan::Revoke(bound.clone());
    revoke(&single, &bound, material, log, true).map(Some)
}

/// One revocation's transaction: send, verify on chain, report (a bundle's
/// with the grant ID it revokes).
fn revoke(current: &Session, plan: &RevokePlan, material: KeyMaterial, log: Log, bundle_item: bool) -> Result<Outcome> {
    let sent = send(current, material, log, false)?;
    chain::verify_revoke(&current.rpc, &plan.owner, &plan.grant_id, plan.grant_kind, &current.constants)
        .map_err(|error| wrapped(error, with_transaction(&sent.tx_hash)))?;
    let block = receipt_number(&sent.receipt, "blockNumber");
    if sent.tx_type == 4 {
        log(&msg!(
            "log.confirmedRedelegated",
            "Confirmed in block {block}: the account is delegated to Helix again and the grant is revoked on chain.",
            block = block
        ));
    } else {
        log(&msg!("log.confirmedRevoke", "Confirmed in block {block}: the grant is revoked on chain.", block = block));
    }
    let (reported, report_message) = if bundle_item {
        report_body(current, &json!({"txHash": &sent.tx_hash, "grantId": &plan.grant_id}), log)
    } else {
        report(current, &sent.tx_hash, log)
    };
    Ok(Outcome {
        tx_hash: sent.tx_hash,
        tx_type: sent.tx_type,
        block,
        reported,
        report_message,
        gas_used: receipt_number(&sent.receipt, "gasUsed"),
        stopped_bots: Vec::new(),
        items: Vec::new(),
        revoked: bundle_item.then(|| plan.grant_id.clone()),
    })
}

/// Sign, broadcast and verify a restore (the account is delegated to the
/// plan's Diamond again), then report it. The key is consumed and wiped.
pub fn execute_restore(current: &Session, material: KeyMaterial, log: Log) -> Result<Outcome> {
    let Some(plan) = current.restore() else { return Err(Error::flow("This session is not a restore.")) };
    let sent = send(current, material, log, true)?;
    chain::verify_restore(&current.rpc, &plan.owner, &plan.implementation, &current.constants).map_err(|error| wrapped(error, with_transaction(&sent.tx_hash)))?;
    let block = receipt_number(&sent.receipt, "blockNumber");
    log(&msg!(
        "log.confirmedRestore",
        "Confirmed in block {block}: the account is connected to Anubis Automation again (delegated to the version {version} Diamond); its stored grants act again.",
        block = block,
        version = current.constants.version_of(&sent.delegate).unwrap_or_default()
    ));
    let (reported, report_message) = report(current, &sent.tx_hash, log);
    Ok(Outcome {
        tx_hash: sent.tx_hash,
        tx_type: sent.tx_type,
        block,
        reported,
        report_message,
        gas_used: receipt_number(&sent.receipt, "gasUsed"),
        stopped_bots: Vec::new(),
        items: Vec::new(),
        revoked: None,
    })
}

/// Read an account's auto top-up (the app's Auto top-up section): its limits,
/// what each window used and the DAI sent; None when it was never added.
pub fn read_top_up(rpc_url: &str, constants: &Constants, owner: &Address, transport: &Transport) -> Result<Option<crate::topup::TopUpChain>> {
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    let current = crate::topup::read_chain(&rpc, owner, constants).map_err(as_flow)?;
    Ok((current.routed > 0).then_some(current))
}

/// The app's own change of the auto top-up limits (no website): the owner
/// typed the values in the Auto top-up section, the total as what remains.
pub fn prepare_app_top_up(
    rpc_url: &str,
    constants: &Constants,
    owner: &Address,
    edit: &crate::topup::AppEdit,
    material: Option<&KeyMaterial>,
    transport: &Transport,
    log: Log,
) -> Result<Session> {
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    let (plan, state, current) = (|| -> Result<(crate::topup::TopUpPlan, AccountState, crate::topup::TopUpChain)> {
        let chain_time = chain::check_chain(&rpc, constants)?;
        require_owner(material, owner)?;
        crate::topup::check_facet(&rpc, constants)?;
        let state = previewed_state(&rpc, owner, constants, None)?;
        let current = crate::topup::read_chain(&rpc, owner, constants)?;
        let plan = crate::topup::app_top_up_plan(owner, &current, edit, chain_time.max(unix_now()))?;
        crate::topup::check_against_chain(&plan, &state, &current)?;
        Ok((plan, state, current))
    })()
    .map_err(as_flow)?;
    log(&msg!("log.topUpEdit", "Auto top-up limits checked against the chain."));
    let summary = crate::summary::top_up_summary(&plan, &current, &state, None, &rpc.url, constants);
    Ok(session(PlanKind::TopUp, VerifiedPlan::TopUp(plan), rpc, constants, state, summary, None, None, transport))
}

/// Turn the auto top-up on, change it or turn it off, then check the
/// account's routes and configuration on chain. The key is consumed and wiped.
fn execute_top_up(current: &Session, plan: &crate::topup::TopUpPlan, material: KeyMaterial, log: Log) -> Result<Outcome> {
    // The chain again right before signing: facet, delegation, routes, room.
    let checked = (|| -> Result<()> {
        crate::topup::check_facet(&current.rpc, &current.constants)?;
        let state = chain::account_state(&current.rpc, &plan.owner, &current.constants)?;
        let now = crate::topup::read_chain(&current.rpc, &plan.owner, &current.constants)?;
        crate::topup::check_against_chain(plan, &state, &now)
    })();
    if let Err(error) = checked {
        let mut material = material;
        material.wipe();
        return Err(as_flow(error));
    }
    // Turning it on or changing it connects an account not connected yet
    // (the same type-4 delegation as a grant); turning it off never does.
    let sent = send(current, material, log, plan.action != crate::topup::TopUpAction::Off)?;
    let (after, kind) = (|| -> Result<(crate::topup::TopUpChain, AccountKind)> {
        let after = crate::topup::read_chain(&current.rpc, &plan.owner, &current.constants)?;
        let (kind, _) = chain::delegation_of(&current.rpc, &plan.owner, &current.constants)?;
        Ok((after, kind))
    })()
    .map_err(|error| wrapped(error, with_transaction(&sent.tx_hash)))?;
    let applied = match &plan.config {
        Some(config) => {
            kind.is_current()
                && after.routed == crate::topup::SELECTORS.len()
                && after.gas_wallet == Some(config.gas_wallet)
                && after.total_cap == config.total_cap
        }
        None => !after.on,
    };
    if !applied {
        return Err(Error::coded(
            ErrorKind::Flow,
            msg!(
                "topup.notApplied",
                "Transaction {tx} was mined, but the account's auto top-up does not show it; check it on https://browser.anubispace.org.",
                tx = &sent.tx_hash
            ),
        ));
    }
    let block = receipt_number(&sent.receipt, "blockNumber");
    log(&match plan.action {
        crate::topup::TopUpAction::Off => msg!("log.confirmedTopUpOff", "Confirmed in block {block}: auto top-up is off.", block = block),
        _ if sent.tx_type == 4 => msg!(
            "log.confirmedTopUpConnected",
            "Confirmed in block {block}: the account is connected to Anubis Automation and auto top-up is on with the limits shown, verified on chain.",
            block = block
        ),
        _ => msg!("log.confirmedTopUp", "Confirmed in block {block}: auto top-up is on with the limits shown, verified on chain.", block = block),
    });
    let (reported, report_message) = report(current, &sent.tx_hash, log);
    Ok(Outcome {
        tx_hash: sent.tx_hash,
        tx_type: sent.tx_type,
        block,
        reported,
        report_message,
        gas_used: receipt_number(&sent.receipt, "gasUsed"),
        stopped_bots: Vec::new(),
        items: Vec::new(),
        revoked: None,
    })
}

/// Check a website-built revocation call exactly like a revoke plan
/// (``to`` is the owner, the selector and grant ID are exact, value and chain
/// are checked).
pub fn revoke_call_plan(call: &Value, owner: &Address, grant_id: &str, constants: &Constants) -> Result<RevokePlan> {
    let field = |key: &str| call.get(key).cloned().unwrap_or(Value::Null);
    let plan = json!({
        "schema": c::REVOKE_PLAN_SCHEMA,
        "kind": "revoke",
        "chainId": field("chainId"),
        "owner": owner.to_checksum(),
        "to": field("to"),
        "value": field("value"),
        "data": field("data"),
        "grantId": field("grantId"),
        "grantKind": field("kind"),
    });
    let verified = verify_revoke_plan(&plan, constants)?;
    if verified.grant_id != grant_id.to_lowercase() {
        return Err(Error::plan(format!("The website's revocation is for grant {}, not {grant_id}.", verified.grant_id)));
    }
    Ok(verified)
}

/// Get and verify one grant's revocation through the owner's website login;
/// None when the grant is already revoked or no longer on chain.
pub fn prepare_grant_revoke(site: &Website, grant_id: &str, rpc_url: &str, constants: &Constants, material: &KeyMaterial, transport: &Transport, log: Log) -> Result<Option<Session>> {
    let rpc = Rpc::new(rpc_url, transport.rpc.clone()).map_err(as_flow)?;
    let call = match site.revoke_call(grant_id) {
        Ok(call) => call,
        Err(error) if error.status() == Some(409) && error.body().get("reason").and_then(Value::as_str) == Some("otherDelegation") => {
            return Err(Error::coded(
                ErrorKind::Flow,
                msg!(
                    "flow.foreignDelegation",
                    "Grant {grant} cannot be revoked here: {reason}",
                    grant = grant_id,
                    reason = FOREIGN_DELEGATION
                ),
            ))
        }
        Err(error) if error.status() == Some(409) => {
            log(&msg!("log.alreadyRevoked", "Grant {grant} is already revoked or not on chain.", grant = grant_id));
            return Ok(None);
        }
        Err(error) if error.kind() == ErrorKind::HttpStatus => {
            return Err(Error::coded(
                ErrorKind::Flow,
                msg!(
                    "flow.revokeRefused",
                    "The website refused to prepare the revocation of {grant}: {error}",
                    grant = grant_id,
                    error = &error
                ),
            ))
        }
        Err(error) => return Err(as_flow(error)),
    };
    let prepared = (|| -> Result<Option<(RevokePlan, AccountState)>> {
        let mut plan = revoke_call_plan(&Value::Object(call), &material.address(), grant_id, constants)?;
        chain::check_chain(&rpc, constants)?;
        let state = checked_state(&rpc, &plan.owner, constants, false)?;
        check_revoke_delegate(&rpc, constants, &state, &mut plan)?;
        let Some(live) = chain::detect_stored_grant_kind(&rpc, &state, &plan.owner, &plan.grant_id)? else {
            log(&msg!("log.notActive", "Grant {grant} is not active on chain; nothing to sign.", grant = grant_id));
            return Ok(None);
        };
        if live != plan.grant_kind {
            return Err(Error::coded(
                ErrorKind::Flow,
                msg!(
                    "flow.kindMismatchWebsite",
                    "On chain this is a {live} grant, but the website revokes a {planned} grant.",
                    live = live.as_str(),
                    planned = plan.grant_kind.as_str()
                ),
            ));
        }
        Ok(Some((plan, state)))
    })()
    .map_err(|error| wrapped(error, |cause| msg!("flow.grantFailed", "Grant {grant}: {cause}", grant = grant_id, cause = cause)))?;
    let Some((plan, state)) = prepared else { return Ok(None) };
    let summary = revoke_summary(&plan, &state, Some(site.api()), &rpc.url, constants);
    Ok(Some(session(PlanKind::Revoke, VerifiedPlan::Revoke(plan), rpc, constants, state, summary, None, None, transport)))
}

/// Sign and broadcast a verified revocation, then tell the website. The key
/// is kept: a copy signs and is wiped.
pub fn execute_grant_revoke(current: &Session, material: &KeyMaterial, site: &Website, log: Log) -> Result<Outcome> {
    let mut outcome = execute_revoke(current, material.clone(), log)?;
    match site.revoke_confirm(current.plan.grant_id(), &outcome.tx_hash) {
        Ok(answer) => {
            outcome.reported = true;
            outcome.report_message = answer.get("status").map(py_str).unwrap_or_else(|| "ok".into());
            outcome.stopped_bots = match answer.get("stoppedBots") {
                Some(Value::Array(items)) => items.clone(),
                _ => Vec::new(),
            };
        }
        Err(error) if error.is_network() => {
            log(&msg!(
                "log.confirmFailed",
                "The website did not accept the confirmation ({error}); it also detects the revocation on chain.",
                error = &error
            ));
            outcome.report_message = error.message().to_string();
        }
        Err(error) => return Err(error),
    }
    Ok(outcome)
}

/// Gas cost helper for callers that show an estimate.
pub fn max_cost(gas: U256, max_fee: U256) -> U256 {
    gas.saturating_mul(max_fee)
}

#[cfg(test)]
mod confirm_word_tests {
    use super::{confirm_word_matches, AUTHORIZE, REVOKE};

    #[test]
    fn the_typed_word_matches_whatever_the_input_method() {
        for typed in ["AUTHORIZE", " AUTHORIZE ", "authorize", "Authorize", "ＡＵＴＨＯＲＩＺＥ", "ａｕｔｈｏｒｉｚｅ", "AUTHORIZE\n", "\u{3000}AUTHORIZE\u{200B}", "AUTHO RIZE"] {
            assert!(confirm_word_matches(typed, AUTHORIZE), "{typed:?}");
        }
        assert!(confirm_word_matches("ＲＥＶＯＫＥ", REVOKE));
    }

    #[test]
    fn other_words_are_refused() {
        for typed in ["", "AUTHORIZ", "AUTHORISE", "REVOKE", "AUTHORIZED", "ΑUTHORIZE"] {
            assert!(!confirm_word_matches(typed, AUTHORIZE), "{typed:?}");
        }
        assert!(!confirm_word_matches("AUTHORIZE", REVOKE));
    }
}
