//! The app's view of the core library. `Core` is everything the controller
//! needs from `helix-signer-core`; `RealCore` implements it with the library
//! (and is what the app ships), the unit tests implement it with a mock.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use crate::views::{
    CommandError, EditorBounds, EditorPlan, EditorRule, GrantRowView, KeyView, ListingView, PingView, Range, RuleBounds,
    SessionView, SignResult, SignedItem,
};

/// A secret string from the page, wiped when dropped.
#[derive(Default)]
pub struct Secret(pub Zeroizing<String>);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut text = String::deserialize(deserializer)?;
        let secret = Secret(Zeroizing::new(text.clone()));
        text.zeroize();
        Ok(secret)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Where the key comes from (the page's key box).
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KeyInput {
    /// A keystore file: a path on desktop, the file's text on mobile.
    #[serde(rename_all = "camelCase")]
    Keystore { path: Option<PathBuf>, json: Option<String>, password: Secret },
    #[serde(rename_all = "camelCase")]
    PrivateKey { secret: Secret },
    // No mnemonic (recovery phrase): the app signs with one account's key, it
    // is not a wallet app (owner, 2026-12-04, before the app stores). The CLI keeps it.
}

/// A parsed link, as the controller needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub action: String,
    pub token: String,
    pub api: String,
}

/// One revocation done in a sequence.
#[derive(Debug, Clone)]
pub struct RevokeDone {
    pub tx_hash: String,
    pub block: u64,
    pub stopped_bots: Vec<String>,
}

/// A core error as the page shows it.
pub fn refusal(error: &helix_signer_core::Error) -> CommandError {
    use helix_signer_core::ErrorKind;
    let kind = match error.kind() {
        ErrorKind::CustomizeRefused => "customize",
        ErrorKind::Cancelled => "cancelled",
        ErrorKind::Io => "error",
        _ => "refused",
    };
    CommandError::new(kind, error.msg().clone())
}

pub type Log<'a> = &'a (dyn Fn(&helix_signer_core::Message) + Sync);

/// Everything the controller needs from the core library.
pub trait Core: Send + Sync + 'static {
    type Key: Send + Sync + Clone + 'static;
    type Session: Send + Sync + Clone + 'static;
    type Site: Send + Sync + 'static;

    fn development(&self) -> bool;
    fn rpc_url(&self) -> String;
    fn default_api(&self) -> String;
    fn chain_id(&self) -> u64;
    fn official(&self, api: &str) -> bool;

    fn parse_link(&self, url: &str) -> Result<LinkInfo, CommandError>;
    fn load_key(&self, input: KeyInput) -> Result<Self::Key, CommandError>;
    fn key_view(&self, key: &Self::Key) -> KeyView;
    fn wipe(&self, key: &mut Self::Key);
    fn export_keystore(&self, key: &Self::Key, password: &str) -> Result<String, CommandError>;

    /// Fetch and verify a plan; with a key, also check that it is the plan's owner.
    fn prepare(&self, link: &LinkInfo, key: Option<&Self::Key>, log: Log) -> Result<Self::Session, CommandError>;
    fn customize(&self, session: &Self::Session, request: &Value, log: Log) -> Result<Self::Session, CommandError>;
    fn session_view(&self, session: &Self::Session) -> SessionView;
    /// Sign and broadcast; consumes (and wipes) the key. `replace_foreign`:
    /// the owner ticked the box to replace another platform's delegation.
    fn execute(&self, session: &Self::Session, key: Self::Key, replace_foreign: bool, log: Log) -> Result<SignResult, CommandError>;

    fn website(&self, api: &str) -> Result<Self::Site, CommandError>;
    fn signed_in(&self, site: &Self::Site) -> bool;
    fn login(&self, site: &Self::Site, key: &Self::Key, log: Log) -> Result<(), CommandError>;
    fn logout(&self, site: &Self::Site);
    fn grants(&self, site: &Self::Site) -> Result<ListingView, CommandError>;
    fn prepare_grant_revoke(&self, site: &Self::Site, grant_id: &str, key: &Self::Key, log: Log)
        -> Result<Option<Self::Session>, CommandError>;
    fn grant_of(&self, session: &Self::Session) -> String;
    fn execute_grant_revoke(&self, session: &Self::Session, key: &Self::Key, site: &Self::Site, log: Log)
        -> Result<RevokeDone, CommandError>;

    fn ping(&self, link: &LinkInfo) -> Result<PingView, CommandError>;
    /// Give the website this device's push token with a signed plan's code,
    /// so the owner's alerts reach the app too (APNs, Firebase).
    fn register_push(&self, _session: &Self::Session, _platform: &str, _token: &str, _language: &str) -> Result<(), CommandError> {
        Ok(())
    }
    /// Ask the website to forget this device's push token (alerts turned off).
    fn forget_push(&self, _api: &str, _token: &str) -> Result<(), CommandError> {
        Ok(())
    }
    /// Stop a signing of this session at its next step (Cancel): before the
    /// broadcast nothing is sent; after it the receipt is no longer awaited.
    fn cancel(&self, _session: &Self::Session) {}
    /// An account's auto top-up for the app's section (None: never added).
    fn read_top_up(&self, _owner: &str) -> Result<Option<Value>, CommandError> {
        Ok(None)
    }
    /// The owner's own change of the auto top-up limits, checked against the
    /// chain, ready to sign like a plan (no website involved).
    fn prepare_top_up_edit(&self, _owner: &str, _edit: &TopUpEdit, _key: &Self::Key, _log: Log) -> Result<Self::Session, CommandError> {
        Err(CommandError::refused(core::msg!("app.noTopUp", "Auto top-up is not available in this build.")))
    }
}

/// What the owner typed in the Auto top-up section (DAI wei, decimal strings):
/// the total as what remains, the threshold without the platform's held fees.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpEdit {
    pub remaining: String,
    pub daily_cap: String,
    pub weekly_cap: String,
    pub threshold: String,
    pub amount: String,
}

fn wei(text: &str) -> Result<u128, CommandError> {
    if text.is_empty() || text.len() > 38 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CommandError::refused(core::msg!("app.badAmount", "Enter amounts in DAI.")));
    }
    text.parse().map_err(|_| CommandError::refused(core::msg!("app.badAmount", "Enter amounts in DAI.")))
}

impl TopUpEdit {
    /// The core's edit: the facet's threshold adds the platform's held fees.
    pub fn to_core(&self) -> Result<helix_signer_core::topup::AppEdit, CommandError> {
        Ok(helix_signer_core::topup::AppEdit {
            remaining: wei(&self.remaining)?,
            daily_cap: wei(&self.daily_cap)?,
            weekly_cap: wei(&self.weekly_cap)?,
            below_balance: wei(&self.threshold)?.saturating_add(helix_signer_core::topup::FEE_HOLD_CAP),
            amount: wei(&self.amount)?,
        })
    }
}

// ------------------------------------------------------------------ real core

use helix_signer_core as core;

/// The core library with the system transport and the pinned (or, in a
/// `dev-constants` build, development) constants.
pub struct RealCore {
    pub constants: core::Constants,
    pub rpc_url: String,
    pub default_api: String,
    pub allowed_apis: Vec<String>,
    pub transport: core::Transport,
}

impl RealCore {
    /// Production: pinned constants, official website and RPC.
    pub fn production() -> Self {
        Self {
            constants: core::production(),
            rpc_url: core::DEFAULT_RPC.to_string(),
            default_api: core::DEFAULT_API.to_string(),
            allowed_apis: Vec::new(),
            transport: core::Transport::system(),
        }
    }

    /// Development constants on a loopback RPC (end-to-end tests only).
    pub fn development(dev_file: &std::path::Path, rpc_url: &str, api: Option<&str>) -> Result<Self, CommandError> {
        let constants = core::load_constants(Some(dev_file), rpc_url).map_err(|error| refusal(&error))?;
        Ok(Self {
            constants,
            rpc_url: rpc_url.to_string(),
            default_api: api.unwrap_or(core::DEFAULT_API).trim_end_matches('/').to_string(),
            allowed_apis: Vec::new(),
            transport: core::Transport::system(),
        })
    }
}

/// A Python-style label for the key source.
fn source_name(source: &str) -> &'static str {
    match source {
        "keystore" => "keystore",
        _ => "privateKey",
    }
}

/// A whole number of seconds or days from a JSON number (an integral float counts).
fn whole(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_f64().filter(|number| number.is_finite() && *number >= 0.0 && number.fract() == 0.0).map(|number| number as u64))
}

fn range(value: Option<&Value>) -> Option<Range> {
    let value = value?.as_object()?;
    Some(Range {
        min: value.get("min")?.clone(),
        max: value.get("max")?.clone(),
        default: value.get("default").filter(|item| !item.is_null()).cloned(),
        default_days: whole(value.get("defaultDays")),
        full_calls_until: whole(value.get("fullCallsUntil")),
    })
}

/// The fields the website's ``customization.customized`` names (display only).
pub fn customized_fields(plan: &Value) -> Vec<String> {
    plan.get("customization")
        .and_then(|custom| custom.get("customized"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).take(64).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The editor's bounds from a plan's ``bounds`` (hints only: the core checks
/// every re-planned grant against exactly what was asked).
pub fn editor_bounds(bounds: Option<&Value>) -> EditorBounds {
    EditorBounds {
        valid_until: range(bounds.and_then(|value| value.get("validUntil"))),
        remaining_calls: range(bounds.and_then(|value| value.get("remainingCalls"))),
        now: whole(bounds.and_then(|value| value.get("now"))),
        runs_per_day: bounds.and_then(|value| value.get("runsPerDay")).and_then(Value::as_f64).filter(|number| number.is_finite() && *number >= 0.0),
        one_run: bounds.and_then(|value| value.get("oneRun")).and_then(Value::as_bool),
    }
}

/// The editor's values of a verified grant plan.
pub fn editor_of(plan: &core::GrantPlan) -> EditorPlan {
    let request = core::custom::request_of(plan);
    let bounds = plan.plan.get("bounds");
    let rule_bounds = bounds.and_then(|value| value.get("rules")).and_then(Value::as_array);
    let rules = plan
        .rules
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            let (unit, decimals) = rule.unit();
            let change = request.rules.iter().find(|item| item.index == index);
            let bound = rule_bounds.and_then(|list| {
                list.iter().find(|item| item.get("index").and_then(Value::as_u64) == Some(index as u64)).or_else(|| list.get(index))
            });
            EditorRule {
                index,
                kind: rule.kind,
                method: rule.method().to_string(),
                target_name: core::constants::contract_name(&rule.target.to_checksum()).to_string(),
                counted: rule.is_counted(),
                unit: unit.to_string(),
                decimals,
                max_per_call: change
                    .and_then(|item| item.max_per_call.clone())
                    .unwrap_or_else(|| core::amount(&rule.max_amount, decimals)),
                max_per_day: change
                    .and_then(|item| item.max_per_day.clone())
                    .unwrap_or_else(|| core::amount(&rule.max_daily, decimals)),
                bounds: bound.map(|item| RuleBounds { max_per_call: range(item.get("maxPerCall")), max_per_day: range(item.get("maxPerDay")) }),
            }
        })
        .collect();
    EditorPlan {
        valid_until: plan.valid_until,
        remaining_calls: plan.remaining_calls,
        bounds: editor_bounds(bounds),
        rules,
        customized: customized_fields(&plan.plan),
    }
}

/// The slider of a bundle: one expiry for every grant, within what each
/// allows (the latest minimum, the earliest maximum). No calls or caps are
/// edited (each grant's call count follows the expiry on the website), and
/// no run estimate is shown (each bot runs on its own schedule).
pub fn bundle_editor(bundle: &core::BundlePlan) -> Option<EditorPlan> {
    let first = bundle.items.first()?;
    let mut editor = editor_of(first);
    editor.rules = Vec::new();
    editor.customized = Vec::new();
    editor.bounds.remaining_calls = None;
    editor.bounds.runs_per_day = None;
    editor.bounds.one_run = None;
    editor.valid_until = bundle.valid_until;
    let ranges: Vec<Range> =
        bundle.items.iter().filter_map(|item| range(item.plan.get("bounds").and_then(|bounds| bounds.get("validUntil")))).collect();
    if ranges.len() != bundle.items.len() {
        // A grant without bounds: no slider (nothing to choose within).
        editor.bounds.valid_until = None;
        return Some(editor);
    }
    let number = |value: &Value| whole(Some(value));
    let low = ranges.iter().filter_map(|range| number(&range.min)).max();
    let high = ranges.iter().filter_map(|range| number(&range.max)).min();
    let (Some(low), Some(high)) = (low, high) else {
        editor.bounds.valid_until = None;
        return Some(editor);
    };
    editor.bounds.valid_until = Some(Range {
        min: Value::from(low),
        max: Value::from(high.max(low)),
        default: None,
        default_days: None,
        full_calls_until: ranges.iter().filter_map(|range| range.full_calls_until).min(),
    });
    Some(editor)
}

fn listing_view(listing: &core::Listing) -> ListingView {
    ListingView {
        owner: listing.owner.clone(),
        rows: listing
            .rows
            .iter()
            .map(|row| GrantRowView {
                grant_id: row.grant_id.clone(),
                kind: row.kind.clone(),
                status: row.status.clone(),
                key: row.key.clone(),
                key_origin: row.key_origin.clone(),
                bot: row.bot.clone(),
                bot_state: row.bot_state.clone(),
                bot_script: row.bot_script.clone(),
                bot_id: row.bot_id.clone(),
                valid_until: row.valid_until,
                remaining_calls: row.remaining_calls,
                revocable: row.revocable,
                active: row.active(),
                delegation: row.delegation.clone(),
                not_revocable_reason: row.not_revocable_reason.clone(),
            })
            .collect(),
        scan_complete: listing.scan_complete,
        scan_percent: listing.scan_percent,
        truncated: listing.truncated,
        refreshing: listing.refreshing,
    }
}

fn origin(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    let scheme = url.split("://").next().unwrap_or("https");
    format!("{}://{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
}

impl Core for RealCore {
    type Key = core::KeyMaterial;
    type Session = core::Session;
    type Site = core::Website;

    fn development(&self) -> bool {
        self.constants.development
    }
    fn rpc_url(&self) -> String {
        self.rpc_url.clone()
    }
    fn default_api(&self) -> String {
        self.default_api.clone()
    }
    fn chain_id(&self) -> u64 {
        self.constants.chain_id
    }
    fn official(&self, api: &str) -> bool {
        origin(api) == origin(core::DEFAULT_API)
    }

    fn parse_link(&self, url: &str) -> Result<LinkInfo, CommandError> {
        let link = core::parse_link(url, &self.allowed_apis, self.constants.development).map_err(|error| refusal(&error))?;
        Ok(LinkInfo { action: link.action.as_str().to_string(), token: link.token, api: link.api })
    }

    fn load_key(&self, input: KeyInput) -> Result<Self::Key, CommandError> {
        let result = match input {
            KeyInput::Keystore { path: Some(path), password, .. } => core::KeyMaterial::from_keystore(&path, &password.0),
            KeyInput::Keystore { json: Some(json), password, .. } => core::KeyMaterial::from_keystore_json(&json, "keystore", &password.0),
            KeyInput::Keystore { .. } => return Err(CommandError::refused(core::msg!("app.chooseKeystore", "Choose the keystore file."))),
            KeyInput::PrivateKey { secret } => core::KeyMaterial::from_private_key(&secret.0),
        };
        result.map_err(|error| refusal(&error))
    }

    fn key_view(&self, key: &Self::Key) -> KeyView {
        let path = key.path();
        KeyView {
            address: key.address().to_checksum(),
            source: source_name(key.source()).to_string(),
            derivation_path: (!path.is_empty()).then(|| path.to_string()),
        }
    }

    fn wipe(&self, key: &mut Self::Key) {
        key.wipe();
    }

    fn export_keystore(&self, key: &Self::Key, password: &str) -> Result<String, CommandError> {
        // The document goes straight to the save dialog; nothing is written here.
        core::keystore_json(key, password).map_err(|error| refusal(&error))
    }

    fn prepare(&self, link: &LinkInfo, key: Option<&Self::Key>, log: Log) -> Result<Self::Session, CommandError> {
        let result = if link.action == "sign" {
            core::prepare_sign(&link.token, &link.api, &self.rpc_url, &self.constants, key, &self.transport, log)
        } else if link.action == "restore" {
            core::prepare_restore(&link.token, &link.api, &self.rpc_url, &self.constants, key, &self.transport, log)
        } else {
            let source = core::RevokeSource::Plan { token: link.token.clone(), api: link.api.clone() };
            core::prepare_revoke(&self.rpc_url, &self.constants, source, key, &self.transport, log)
        };
        result.map_err(|error| refusal(&error))
    }

    fn customize(&self, session: &Self::Session, request: &Value, log: Log) -> Result<Self::Session, CommandError> {
        let request: core::CustomizeRequest =
            serde_json::from_value(request.clone())
                .map_err(|error| CommandError::refused(core::msg!("app.malformedEdit", "Malformed edit: {detail}", detail = error.to_string())))?;
        core::customize(session, &request, log).map_err(|error| refusal(&error))
    }

    fn session_view(&self, session: &Self::Session) -> SessionView {
        SessionView {
            kind: session.kind.as_str().to_string(),
            confirm_word: session.confirm_word().to_string(),
            summary: session.summary.text(),
            summary_data: session.summary.clone(),
            editor: session.grant().map(editor_of).or_else(|| session.bundle().and_then(bundle_editor)),
            foreign_delegation: session.foreign_delegation().map(str::to_string),
            nothing_to_sign: session.nothing_to_sign(),
        }
    }

    fn execute(&self, session: &Self::Session, key: Self::Key, replace_foreign: bool, log: Log) -> Result<SignResult, CommandError> {
        let mut session = session.clone();
        if replace_foreign {
            // The owner ticked the box for the delegation shown; the core reads
            // the chain again and replaces only that one.
            session.confirm_replace_foreign();
        }
        let outcome = match session.kind {
            core::PlanKind::Grant | core::PlanKind::Bundle | core::PlanKind::TopUp => core::execute_sign(&session, key, log),
            core::PlanKind::Restore => core::execute_restore(&session, key, log),
            core::PlanKind::Revoke => core::execute_revoke(&session, key, log),
        }
        .map_err(|error| refusal(&error))?;
        let items = outcome
            .items
            .iter()
            .map(|item| SignedItem { tx_hash: item.tx_hash.clone(), block: item.block, reported: item.reported })
            .collect();
        Ok(SignResult {
            tx_hash: outcome.tx_hash,
            block: outcome.block,
            reported: outcome.reported,
            report_message: outcome.report_message,
            kind: session.kind.as_str().to_string(),
            owner: session.owner().to_checksum(),
            items,
        })
    }

    fn website(&self, api: &str) -> Result<Self::Site, CommandError> {
        core::Website::new(api, Arc::clone(&self.transport.website)).map_err(|error| refusal(&error))
    }
    fn signed_in(&self, site: &Self::Site) -> bool {
        site.owner().is_some()
    }
    fn login(&self, site: &Self::Site, key: &Self::Key, log: Log) -> Result<(), CommandError> {
        site.login(key, log).map(|_| ()).map_err(|error| refusal(&error))
    }
    fn logout(&self, site: &Self::Site) {
        site.logout();
    }
    fn grants(&self, site: &Self::Site) -> Result<ListingView, CommandError> {
        site.grants().map(|listing| listing_view(&listing)).map_err(|error| refusal(&error))
    }
    fn prepare_grant_revoke(&self, site: &Self::Site, grant_id: &str, key: &Self::Key, log: Log)
        -> Result<Option<Self::Session>, CommandError> {
        core::prepare_grant_revoke(site, grant_id, &self.rpc_url, &self.constants, key, &self.transport, log)
            .map_err(|error| refusal(&error))
    }
    fn grant_of(&self, session: &Self::Session) -> String {
        match &session.plan {
            core::VerifiedPlan::Grant(plan) => plan.grant_id.clone(),
            core::VerifiedPlan::Revoke(plan) => plan.grant_id.clone(),
            core::VerifiedPlan::Restore(_) | core::VerifiedPlan::Bundle(_) | core::VerifiedPlan::TopUp(_) => String::new(),
        }
    }
    fn execute_grant_revoke(&self, session: &Self::Session, key: &Self::Key, site: &Self::Site, log: Log)
        -> Result<RevokeDone, CommandError> {
        let outcome = core::execute_grant_revoke(session, key, site, log).map_err(|error| refusal(&error))?;
        Ok(RevokeDone {
            tx_hash: outcome.tx_hash,
            block: outcome.block,
            stopped_bots: outcome.stopped_bots.iter().map(|bot| bot.as_str().map(str::to_string).unwrap_or_else(|| bot.to_string())).collect(),
        })
    }

    fn ping(&self, link: &LinkInfo) -> Result<PingView, CommandError> {
        let result = core::send_ping(&link.api, &link.token, self.transport.website.as_ref()).map_err(|error| refusal(&error))?;
        Ok(PingView { version: result.version, os: result.os, arch: result.arch, api: result.api })
    }

    fn register_push(&self, session: &Self::Session, platform: &str, token: &str, language: &str) -> Result<(), CommandError> {
        core::register_push(session, platform, token, language).map_err(|error| refusal(&error))
    }

    fn forget_push(&self, api: &str, token: &str) -> Result<(), CommandError> {
        core::forget_push(api, token, &self.transport).map_err(|error| refusal(&error))
    }

    fn cancel(&self, session: &Self::Session) {
        session.cancel.cancel();
    }

    fn read_top_up(&self, owner: &str) -> Result<Option<Value>, CommandError> {
        let owner = core::Address::parse(owner).ok_or_else(|| CommandError::refused(core::msg!("app.badAddress", "Not an account address.")))?;
        let chain = core::flow::read_top_up(&self.rpc_url, &self.constants, &owner, &self.transport).map_err(|error| refusal(&error))?;
        Ok(chain.map(|chain| {
            let mut view = serde_json::to_value(&chain).unwrap_or(Value::Null);
            view["feeHoldCap"] = Value::String(core::topup::FEE_HOLD_CAP.to_string());
            view["owner"] = Value::String(owner.to_checksum());
            view
        }))
    }

    fn prepare_top_up_edit(&self, owner: &str, edit: &TopUpEdit, key: &Self::Key, log: Log) -> Result<Self::Session, CommandError> {
        let owner = core::Address::parse(owner).ok_or_else(|| CommandError::refused(core::msg!("app.badAddress", "Not an account address.")))?;
        core::flow::prepare_app_top_up(&self.rpc_url, &self.constants, &owner, &edit.to_core()?, Some(key), &self.transport, log)
            .map_err(|error| refusal(&error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_editor_gets_the_websites_clock_and_recommendations() {
        let bounds = json!({
            "now": 1796200000,
            "validUntil": {"min": 1796203600, "max": 1803976000, "default": 1798792000, "defaultDays": 30, "fullCallsUntil": 1800000000.0},
            "remainingCalls": {"min": 2, "max": 4096, "default": 120},
            "runsPerDay": 0.14285714285714285,
            "oneRun": false,
            "rules": [],
        });
        let view = editor_bounds(Some(&bounds));
        assert_eq!(view.now, Some(1796200000));
        let until = view.valid_until.clone().unwrap();
        assert_eq!((until.default_days, until.full_calls_until, until.default), (Some(30), Some(1800000000), Some(json!(1798792000))));
        assert_eq!(view.remaining_calls.clone().unwrap().default, Some(json!(120)));
        assert_eq!((view.runs_per_day, view.one_run), (Some(1.0 / 7.0), Some(false)));
        let sent = serde_json::to_value(&view).unwrap();
        assert_eq!(sent["validUntil"]["defaultDays"], 30);
        assert_eq!(sent["validUntil"]["fullCallsUntil"], 1800000000u64);
        assert_eq!(sent["now"], 1796200000u64);
        // An older website: the ranges only, nothing else is sent to the page.
        let old = editor_bounds(Some(&json!({"validUntil": {"min": 1, "max": 2, "default": 2}, "remainingCalls": {"min": 1, "max": 9}})));
        let sent = serde_json::to_value(&old).unwrap();
        assert_eq!(sent, json!({"validUntil": {"min": 1, "max": 2, "default": 2}, "remainingCalls": {"min": 1, "max": 9}}));
        assert_eq!(editor_bounds(None), EditorBounds::default());
        assert_eq!(
            customized_fields(&json!({"customization": {"customized": ["validUntil", "rules[1].maxPerDay", 7]}})),
            vec!["validUntil".to_string(), "rules[1].maxPerDay".to_string()]
        );
        assert!(customized_fields(&json!({})).is_empty());
        // Nonsense is dropped, not passed on.
        let odd = editor_bounds(Some(&json!({"now": -5, "runsPerDay": "x", "oneRun": 1, "validUntil": {"min": 1, "max": 2, "defaultDays": 1.5}})));
        assert_eq!((odd.now, odd.runs_per_day, odd.one_run, odd.valid_until.unwrap().default_days), (None, None, None, None));
    }
}
