//! Human-readable summaries of exactly what will be signed.
//!
//! [`Summary`] is structured data (serializable for the app's UI) and
//! [`Summary::text`] renders the same lines as the Python signer's
//! ``summary.py``.

use jiff::tz::TimeZone;
use jiff::Timestamp;
use ruint::aliases::U256;
use serde::Serialize;
use serde_json::Value;

use crate::address::Address;
use crate::chain::{AccountKind, AccountState};
use crate::constants::{self as c, Constants, GrantKind};
use crate::plan::{amount, BundlePlan, GrantPlan, RestorePlan, RevokePlan, Rule};
use crate::pyfmt::{py_str, shifted_plain, truthy};

/// Whether a session installs a grant or revokes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanKind {
    /// installPolicyGrant (AUTHORIZE).
    Grant,
    /// revokePolicyGrant / revokeGrant (REVOKE).
    Revoke,
    /// Re-delegate the account to the version 2 Diamond (RESTORE).
    Restore,
    /// Several bots' grants, one transaction each (AUTHORIZE once).
    Bundle,
    /// Auto top-up of the gas wallet: turn on or change (AUTHORIZE), off (REVOKE).
    #[serde(rename = "topup")]
    TopUp,
}

impl PlanKind {
    /// ``grant`` or ``revoke``.
    pub fn as_str(&self) -> &'static str {
        match self {
            PlanKind::Grant => "grant",
            PlanKind::Revoke => "revoke",
            PlanKind::Restore => "restore",
            PlanKind::Bundle => "bundle",
            PlanKind::TopUp => "topup",
        }
    }
}

/// Render a Unix time in UTC and in this computer's local time zone.
pub fn when(seconds: u64) -> String {
    match Timestamp::from_second(seconds as i64) {
        Ok(moment) => {
            let utc = moment.to_zoned(TimeZone::UTC);
            let local = moment.to_zoned(TimeZone::system());
            format!(
                "{} UTC (local {})",
                utc.strftime("%Y-%m-%d %H:%M:%S"),
                local.strftime("%Y-%m-%d %H:%M:%S %Z")
            )
        }
        Err(_) => format!("{seconds} (Unix time)"),
    }
}

/// Format DAI wei for the gas lines.
pub fn dai(wei: &U256) -> String {
    let text = if wei.is_zero() { "0".to_string() } else { amount(wei, 18) };
    format!("{text} {}", c::GAS_SYMBOL)
}

/// Render an address with its pinned contract name.
pub fn named(address: &Address) -> String {
    let text = address.to_checksum();
    match c::contract_name(&text) {
        "" => text,
        name => format!("{name} ({text})"),
    }
}

fn token_decimals(address: &Address) -> i64 {
    if *address == Address::constant(c::LGNS) {
        9
    } else {
        18
    }
}

/// A swap rule's tokens and price floor (kinds 3 and 4), or the floor of a
/// New Turbo participate (LGNS per DAI), activate (DAI back per DAI paid) or
/// sell (DAI per LGNS) rule (kinds 10-12), or of the aiLGNS burn (Power per
/// aiLGNS, kind 27).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapSummary {
    /// Input token.
    pub token_in: Address,
    /// Its pinned name, or "".
    pub token_in_name: String,
    /// Output token.
    pub token_out: Address,
    /// Its pinned name, or "".
    pub token_out_name: String,
    /// Minimum output per 1 input token, as a decimal.
    pub price_floor: String,
}

/// One decoded rule, ready to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSummary {
    /// 1-based number (used by ``--cap``).
    pub index: usize,
    /// RuleKind.
    pub kind: u8,
    /// Method name.
    pub method: String,
    /// Called contract.
    pub target: Address,
    /// Its pinned name, or "".
    pub target_name: String,
    /// The only spender of an approval.
    pub spender: Option<Address>,
    /// Its pinned name, or "".
    pub spender_name: String,
    /// Swap details (kinds 3 and 4).
    pub swap: Option<SwapSummary>,
    /// The price floor of a New Turbo participate, activate or sell rule
    /// (kinds 10-12): its tokens and the minimum output per input.
    pub floor: Option<SwapSummary>,
    /// Unit of the caps (DAI, LGNS, aiLGNS, lock IDs, calls).
    pub unit: String,
    /// Decimals of the unit.
    pub decimals: u32,
    /// Per-call cap as a decimal.
    pub max_per_call: String,
    /// Per-UTC-day cap as a decimal.
    pub max_per_day: String,
    /// The caps count calls (one per call; the daily cap is calls per UTC day).
    pub counted: bool,
    /// Activation DAI cap (Turbine and New Turbo activate).
    pub activation_dai: Option<String>,
    /// Deadline bound in seconds.
    pub deadline_seconds: Option<u64>,
    /// The call names a recipient, and the contract accepts only the owner's
    /// own account (Origin turbine silence and redeemSilence).
    pub pays_owner: bool,
}

impl RuleSummary {
    /// Build from a verified rule.
    pub fn of(index: usize, rule: &Rule) -> RuleSummary {
        let (unit, decimals) = rule.unit();
        let floor = rule.floor_tokens().map(|(token_in, token_out)| {
            let shift = 18 - (token_decimals(&token_in) - token_decimals(&token_out));
            SwapSummary {
                token_in,
                token_in_name: c::contract_name(&token_in.to_checksum()).to_string(),
                token_out,
                // The aiLGNS burn (kind 27) pays out Power, which is not a token.
                token_out_name: if rule.kind == 27 { "Power".into() } else { c::contract_name(&token_out.to_checksum()).to_string() },
                price_floor: shifted_plain(&rule.min_out_per_in_wad.to_string(), shift),
            }
        });
        let (swap, floor) = if rule.is_later() { (None, floor) } else { (floor, None) };
        RuleSummary {
            index,
            kind: rule.kind,
            method: rule.method().to_string(),
            target: rule.target,
            target_name: c::contract_name(&rule.target.to_checksum()).to_string(),
            spender: (rule.kind == 0).then_some(rule.counterparty),
            spender_name: if rule.kind == 0 { c::contract_name(&rule.counterparty.to_checksum()).to_string() } else { String::new() },
            swap,
            floor,
            unit: unit.to_string(),
            decimals,
            max_per_call: amount(&rule.max_amount, decimals),
            max_per_day: amount(&rule.max_daily, decimals),
            counted: rule.is_counted(),
            activation_dai: c::SECONDARY_KINDS.contains(&rule.kind).then(|| amount(&rule.max_secondary, 18)),
            deadline_seconds: (rule.max_deadline_delay != 0).then_some(rule.max_deadline_delay),
            pays_owner: c::OWN_RECIPIENT_KINDS.contains(&rule.kind),
        }
    }

    /// The rule's lines of the text summary.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("  {}. {} on {}", self.index, self.method, named(&self.target))];
        if let Some(spender) = &self.spender {
            lines.push(format!("     spender: {} (the only address the allowance may go to)", named(spender)));
        }
        if let Some(swap) = &self.swap {
            lines.push(format!(
                "     swap: {} -> {}, recipient: your own account",
                named(&swap.token_in),
                named(&swap.token_out)
            ));
            let out_name = if swap.token_out_name.is_empty() { "output" } else { &swap.token_out_name };
            let in_name = if swap.token_in_name.is_empty() { "input" } else { &swap.token_in_name };
            lines.push(format!("     price floor: at least {} {out_name} per 1 {in_name}", swap.price_floor));
        }
        if let Some(floor) = &self.floor {
            if self.kind == 11 {
                lines.push(format!("     DAI back: at least {} DAI back per 1 DAI paid", floor.price_floor));
            } else {
                lines.push(format!("     price floor: at least {} {} per 1 {}", floor.price_floor, floor.token_out_name, floor.token_in_name));
            }
        }
        if self.counted {
            lines.push(format!("     limit: at most {} calls per UTC day", self.max_per_day));
        } else {
            lines.push(format!(
                "     limit: {} {} per call, {} {} per UTC day",
                self.max_per_call, self.unit, self.max_per_day, self.unit
            ));
        }
        if let Some(activation) = &self.activation_dai {
            lines.push(format!("     activation DAI: at most {activation} DAI per call"));
        }
        if let Some(deadline) = self.deadline_seconds {
            lines.push(format!("     deadline: at most {deadline} s ahead"));
        }
        if self.pays_owner {
            lines.push("     recipient: always your own account (the contract refuses any other)".into());
        }
        lines
    }
}

/// What a grant installs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantSummary {
    /// True: one type-4 transaction that also delegates the account (a plain
    /// account, or one moving from an older Diamond).
    pub delegates: bool,
    /// Pinned delegate the plan names.
    pub delegate: Address,
    /// Its version (2 or 3).
    pub delegate_version: u8,
    /// The older Diamond the account moves from in the same transaction (its
    /// stored grants are kept), or None.
    pub moves_from: Option<Address>,
    /// Its version, 0 for None.
    pub moves_from_version: u8,
    /// Another platform's contract (lowercase) the account is delegated to
    /// now: this transaction replaces that delegation, after the owner
    /// confirmed it. None for a plain or Helix account.
    pub replaces: Option<String>,
    /// Whether a rule is of an Origin kind (version 2 only).
    pub origin_rules: bool,
    /// Whether the delegate's code hash was checked against the pinned one.
    pub code_hash_verified: bool,
    /// This bot's attested session key.
    pub session_key: Address,
    /// Bot script name from the website (display only), if any.
    pub bot_script: Option<String>,
    /// Bot UUID from the calldata.
    pub bot_id: String,
    /// Grant ID.
    pub grant_id: String,
    /// validAfter (Unix seconds) and its text.
    pub valid_after: u64,
    /// ``when(valid_after)``.
    pub valid_after_text: String,
    /// validUntil (Unix seconds).
    pub valid_until: u64,
    /// ``when(valid_until)``.
    pub valid_until_text: String,
    /// Total bot operations.
    pub remaining_calls: u64,
    /// Decoded rules.
    pub rules: Vec<RuleSummary>,
    /// What the owner customized (website's list, display only).
    pub customized: Vec<String>,
}

/// What a revocation removes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeSummary {
    /// ``revokePolicyGrant(bytes32)`` or ``revokeGrant(bytes32)``.
    pub method: String,
    /// Grant ID.
    pub grant_id: String,
    /// ``policy`` or ``session``.
    pub grant_kind: GrantKind,
    /// Current delegation target (stays in place), "" for a plain account.
    pub delegation: String,
    /// True when the account has no code: the same type-4 transaction
    /// re-delegates it to the pinned implementation, then revokes.
    pub redelegates: bool,
    /// The pinned Diamond the account uses for the
    /// revocation, version 2 when the revocation re-delegates it.
    pub delegate: Address,
    /// Its pinned name, or "".
    pub delegate_name: String,
}

/// An old grant a bundle revokes once its grants are installed (a running
/// bot's settings changed: its new grant takes over first).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleRevokeSummary {
    /// ``revokePolicyGrant(bytes32)`` or ``revokeGrant(bytes32)``.
    pub method: String,
    /// The old grant's ID.
    pub grant_id: String,
    /// ``policy`` or ``session``.
    pub grant_kind: GrantKind,
    /// The bot's script name from the website (display only), if any.
    pub bot_script: Option<String>,
}

/// What a restore does: delegate the account to the plan's Diamond again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreSummary {
    /// The pinned Diamond the plan names.
    pub delegate: Address,
    /// Its version (2 or 3).
    pub delegate_version: u8,
    /// Whether its code hash was checked against the pinned one.
    pub code_hash_verified: bool,
    /// The account's delegation now: ``plain``, ``v1``, ``v2``, ``v3`` or ``other``.
    pub from: AccountKind,
    /// The version of the reviewed Diamond it is on now, 0 for none.
    pub from_version: u8,
    /// Its lowercase target ("" for a plain account).
    pub previous: String,
    /// True when it is another platform's contract: the transaction replaces
    /// that delegation, after the owner confirmed it.
    pub replaces_foreign: bool,
    /// Already on the plan's Diamond: nothing to sign.
    pub already_connected: bool,
}

/// What an auto top-up plan does, with the worst case it allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpSummary {
    /// ``enable``, ``update`` or ``off``.
    pub action: crate::topup::TopUpAction,
    /// ``website`` or ``app`` (the owner's own change in the app).
    pub source: crate::topup::TopUpSource,
    /// The pinned facet.
    pub facet: Address,
    /// Whether its code hash was checked against the pinned one.
    pub code_hash_verified: bool,
    /// The limits signed (None to turn off).
    pub config: Option<crate::topup::TopUpConfig>,
    /// What the account holds now.
    pub current: crate::topup::TopUpChain,
    /// DAI still allowed in all after signing (wei; 0 when off).
    #[serde(serialize_with = "u256_decimal")]
    pub room: U256,
    /// A website plan raises the daily limit (warn).
    pub raises_daily: bool,
    /// A website plan raises the weekly limit (warn).
    pub raises_weekly: bool,
    /// The weekly limit is more than 8 top-ups can send (8 per 7 days bind first).
    pub eight_bound: bool,
    /// One type-4 transaction that also connects the account: delegates it
    /// to ``delegate`` first.
    pub connects: bool,
    /// The pinned Diamond the account uses afterwards.
    pub delegate: Address,
    /// Its version (2 or 3).
    pub delegate_version: u8,
    /// The older Diamond the account moves from (its grants are kept), or None.
    pub moves_from: Option<Address>,
    /// Its version, 0 for None.
    pub moves_from_version: u8,
    /// Another platform's contract (lowercase) whose delegation this replaces
    /// after the owner confirmed it, or None.
    pub replaces: Option<String>,
}

fn u256_decimal<S: serde::Serializer>(value: &U256, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

/// Everything the owner confirms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Grant or revoke.
    pub kind: PlanKind,
    /// Signer version.
    pub signer_version: String,
    /// Website the plan came from (None: offline revoke).
    pub website: Option<String>,
    /// Whether ``website`` is the official site.
    pub official_website: bool,
    /// Chain checked.
    pub chain_id: u64,
    /// RPC used.
    pub rpc_url: String,
    /// Development constants in use (local fork only).
    pub development: bool,
    /// Owner.
    pub owner: Address,
    /// The transaction, in words.
    pub transaction: String,
    /// Owner's gas balance, e.g. "1 DAI".
    pub balance: String,
    /// Grant details.
    pub grant: Option<GrantSummary>,
    /// Revocation details.
    pub revoke: Option<RevokeSummary>,
    /// Restore details.
    pub restore: Option<RestoreSummary>,
    /// A bundle's grants, in the order they are sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Vec<GrantSummary>>,
    /// The old grants a bundle revokes right after its grants, in the order
    /// they are sent (a bundle of schema 2 that has any).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_revokes: Option<Vec<BundleRevokeSummary>>,
    /// Auto top-up details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_up: Option<TopUpSummary>,
}

fn is_official(api: &str) -> bool {
    crate::links::is_official(api)
}

impl Summary {
    fn header(&self) -> Vec<String> {
        let mut lines = vec![format!("Anubis Automation Script Signer {}", self.signer_version)];
        if let Some(api) = &self.website {
            let warn = if self.official_website { "" } else { "   <-- NOT the official site; continue only if you trust it" };
            lines.push(format!("Website (plan source): {api}{warn}"));
        }
        lines.push(format!("Chain:       Anubis Chain {} (checked via {})", self.chain_id, self.rpc_url));
        if self.development {
            lines.push("!!! DEVELOPMENT CONSTANTS (local fork only) - not the production contracts !!!".into());
        }
        lines
    }

    fn grant_lines(&self, grant: &GrantSummary) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(format!(
            "Delegate:    {} (Helix7702 implementation, pinned{}",
            grant.delegate,
            if grant.code_hash_verified { ", code hash verified)" } else { ")" }
        ));
        if let Some(from) = &grant.moves_from {
            lines.push(format!(
                "Moves from:  {from} (the version {} Diamond; the grants stored in the account are kept)",
                grant.moves_from_version
            ));
        }
        if let Some(foreign) = &grant.replaces {
            lines.push(format!(
                "Replaces:    {foreign} (another platform's contract; its features on Anubis Chain stop for this wallet)"
            ));
        }
        lines.push(format!("Session key: {} (this bot's own key, attested by the platform)", grant.session_key));
        match &grant.bot_script {
            Some(script) => lines.push(format!("Bot:         {script} (bot ID {})", grant.bot_id)),
            None => lines.push(format!("Bot ID:      {}", grant.bot_id)),
        }
        lines.push(format!("Grant ID:    {}", grant.grant_id));
        lines.push(format!("Valid from:  {}", grant.valid_after_text));
        lines.push(format!("Expires:     {}", grant.valid_until_text));
        lines.push(format!("Calls:       at most {} bot operations in total", grant.remaining_calls));
        lines.push(if grant.origin_rules {
            "Rules (decoded from the calldata; every target is on the pinned HELIX and Origin allow-list):".into()
        } else {
            "Rules (decoded from the calldata; every target is on the pinned HELIX allow-list):".into()
        });
        for rule in &grant.rules {
            lines.extend(rule.lines());
        }
        if !grant.customized.is_empty() {
            lines.push(format!(
                "You customized: {} (the values above are decoded from the calldata)",
                grant.customized.join(", ")
            ));
        }
        lines.push("Value:       0 (no native value is sent)".into());
        lines.push(format!("Gas:         paid in {} by the owner; balance {}", c::GAS_SYMBOL, self.balance));
        lines.push("The bot can only make these calls, within these limits, until the expiry.".into());
        lines.push("You can revoke the grant at any time (anubisauto-signer revoke).".into());
        lines
    }

    /// The text summary, line for line as the Python signer printed it.
    pub fn text(&self) -> String {
        self.lines().join("\n")
    }

    /// The text summary as lines.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.header();
        lines.push(format!("Owner:       {}", self.owner));
        lines.push(format!("Transaction: {}", self.transaction));
        if let Some(grant) = &self.grant {
            lines.extend(self.grant_lines(grant));
        }
        if let Some(items) = &self.bundle {
            let total = items.len();
            lines.push(format!("Bots:        {total} grants, confirmed once, each sent as its own transaction in this order"));
            for (index, grant) in items.iter().enumerate() {
                lines.push(format!("--- Grant {} of {total} ---", index + 1));
                lines.extend(self.grant_lines(grant));
            }
        }
        if let Some(revokes) = &self.bundle_revokes {
            let total = revokes.len();
            let count = if total == 1 { "1 old grant".to_string() } else { format!("{total} old grants") };
            lines.push(format!(
                "Revokes:     {count} right after the grants above, in the same confirmation: the new settings take over first, then the old grant is revoked"
            ));
            for (index, revoke) in revokes.iter().enumerate() {
                lines.push(format!("--- Revoke {} of {total} ---", index + 1));
                if let Some(script) = &revoke.bot_script {
                    lines.push(format!("Bot:         {script} (its old grant)"));
                }
                lines.push(format!("Grant ID:    {} ({} grant)", revoke.grant_id, revoke.grant_kind.as_str()));
                lines.push(format!("Call:        ordinary self-call {}", revoke.method));
            }
            lines.push("After this the session key can no longer act for the old grants; the new grants above keep the bots running.".into());
        }
        if let Some(revoke) = &self.revoke {
            lines.push(format!("Grant ID:    {} ({} grant)", revoke.grant_id, revoke.grant_kind.as_str()));
            if revoke.redelegates {
                lines.push(format!(
                    "Delegation:  none now. The grant is inactive but still stored, and would act again after any re-delegation; this transaction re-delegates the account to {} and revokes it (the delegation stays afterwards)",
                    named(&revoke.delegate)
                ));
            } else {
                lines.push(format!("Delegation:  {} (stays in place; only the grant is revoked)", revoke.delegation));
            }
            lines.push("Value:       0 (no native value is sent)".into());
            lines.push(format!("Gas:         paid in {} by the owner; balance {}", c::GAS_SYMBOL, self.balance));
            lines.push("After this the session key can no longer act for this grant.".into());
        }
        if let Some(restore) = &self.restore {
            lines.push(format!(
                "Delegate:    {} (Helix7702 implementation, pinned{}",
                restore.delegate,
                if restore.code_hash_verified { ", code hash verified)" } else { ")" }
            ));
            lines.push(match restore.from {
                AccountKind::Plain => "Delegation:  none now".to_string(),
                AccountKind::V1 | AccountKind::V2 | AccountKind::V3 if !restore.already_connected => {
                    format!("Delegation:  {} now (the version {} Diamond; the grants stored in the account are kept)", restore.previous, restore.from_version)
                }
                AccountKind::V1 | AccountKind::V2 | AccountKind::V3 => {
                    format!("Delegation:  {} now (already the version {} Diamond: nothing to sign)", restore.previous, restore.from_version)
                }
                _ => format!(
                    "Replaces:    {} (another platform's contract; its features on Anubis Chain stop for this wallet)",
                    restore.previous
                ),
            });
            lines.push("Call:        none (no data): only the delegation changes".into());
            lines.push("Value:       0 (no native value is sent)".into());
            lines.push(format!("Gas:         paid in {} by the owner; balance {}", c::GAS_SYMBOL, self.balance));
            lines.push("No funds move. The grants stored in the account act again.".into());
        }
        if let Some(top_up) = &self.top_up {
            lines.extend(top_up_lines(top_up, &self.balance));
        }
        lines
    }
}

fn top_up_lines(top_up: &TopUpSummary, balance: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if top_up.connects {
        lines.push(format!("Delegate:    {} (Helix7702 Diamond version {}, pinned; connects the account to Anubis Automation)", top_up.delegate, top_up.delegate_version));
        if let Some(from) = &top_up.moves_from {
            lines.push(format!("Moves from:  {from} (the version {} Diamond; the grants stored in the account are kept)", top_up.moves_from_version));
        }
        if let Some(foreign) = &top_up.replaces {
            lines.push(format!("Replaces:    {foreign} (another platform's contract; its features on Anubis Chain stop for this wallet)"));
        }
    }
    lines.push(format!(
        "Contract:    {} (auto top-up facet, pinned{}",
        top_up.facet,
        if top_up.code_hash_verified { ", code hash verified)" } else { ")" }
    ));
    let sent = dai(&U256::from(top_up.current.sent));
    match &top_up.config {
        Some(config) => {
            lines.push(format!("Recipient:   {} (your gas wallet, attested by the platform key)", config.gas_wallet));
            lines.push(format!(
                "Top-up:      {} DAI from this account when the gas wallet holds less than {}",
                amount(&U256::from(config.amount), 18),
                dai(&U256::from(config.below_balance))
            ));
            lines.push(format!("Daily limit: {} in any 24 hours", dai(&U256::from(config.daily_cap))));
            lines.push(format!("Weekly limit: {} in any 168 hours", dai(&U256::from(config.weekly_cap))));
            if top_up.raises_daily || top_up.raises_weekly {
                lines.push("WARNING:     the website raises the daily or weekly limit; check the numbers before signing".into());
            }
            if top_up.eight_bound {
                lines.push("Note:        at most 8 top-ups in any 7 days, so a week sends at most 8 x the amount".into());
            }
            lines.push(format!("Total left:  {} more at most ({} already sent)", dai(&top_up.room), sent));
            lines.push(format!("Ends:        {}", when(config.valid_until)));
        }
        None => {
            lines.push(format!("Turns off:   no more top-ups; the {sent} already sent stay counted"));
        }
    }
    lines.push("Value:       0 (no native value is sent)".into());
    lines.push(format!("Gas:         paid in {} by the owner; balance {}", c::GAS_SYMBOL, balance));
    lines
}

/// Summarize a verified auto top-up plan.
pub fn top_up_summary(
    plan: &crate::topup::TopUpPlan,
    current: &crate::topup::TopUpChain,
    state: &AccountState,
    api: Option<&str>,
    rpc_url: &str,
    constants: &Constants,
) -> Summary {
    use crate::topup::{TopUpAction, TopUpSource};
    let mut summary = base(PlanKind::TopUp, plan.owner, state, api, rpc_url, constants);
    let connects = crate::topup::connects(plan, state, constants);
    let delegate = crate::topup::delegate_of(state, constants);
    let version = version_of(constants, &delegate);
    let moves_from = moved_from(state, constants, delegate).filter(|_| connects);
    summary.transaction = match plan.action {
        TopUpAction::Enable if connects => format!("ONE EIP-7702 type-4 transaction from the owner to itself: connect the account to Anubis Automation (delegate it to the version {version} Helix Diamond), then add the reviewed auto top-up facet and set its limits (one diamondCut)"),
        TopUpAction::Update if connects => format!("ONE EIP-7702 type-4 transaction from the owner to itself: connect the account to Anubis Automation again (delegate it to the version {version} Helix Diamond), then set the auto top-up limits"),
        TopUpAction::Enable => "ordinary self-call adding the reviewed auto top-up facet to this account and setting its limits (one diamondCut)".into(),
        TopUpAction::Update => "ordinary self-call changing the auto top-up limits".into(),
        TopUpAction::Off => "ordinary self-call turning the auto top-up off".into(),
    };
    let room = plan.config.as_ref().map(|config| U256::from(config.total_cap.saturating_sub(current.sent))).unwrap_or(U256::ZERO);
    let website_raise = |new: u128, old: u128| plan.source == TopUpSource::Website && current.on && new > old;
    summary.top_up = Some(TopUpSummary {
        action: plan.action,
        source: plan.source,
        facet: constants.auto_top_up,
        code_hash_verified: constants.auto_top_up_code_hash.as_deref().map(|hash| !hash.is_empty()).unwrap_or(false),
        config: plan.config.clone(),
        current: current.clone(),
        room,
        raises_daily: plan.config.as_ref().map(|config| website_raise(config.daily_cap, current.daily_cap)).unwrap_or(false),
        raises_weekly: plan.config.as_ref().map(|config| website_raise(config.weekly_cap, current.weekly_cap)).unwrap_or(false),
        eight_bound: plan
            .config
            .as_ref()
            .map(|config| U256::from(config.weekly_cap) > U256::from(config.amount) * U256::from(crate::topup::HISTORY))
            .unwrap_or(false),
        connects,
        delegate,
        delegate_version: version,
        moves_from,
        moves_from_version: moves_from.map(|from| version_of(constants, &from)).unwrap_or_default(),
        replaces: if connects { state.foreign().map(str::to_string) } else { None },
    });
    summary
}

fn base(kind: PlanKind, owner: Address, state: &AccountState, api: Option<&str>, rpc_url: &str, constants: &Constants) -> Summary {
    let api = api.filter(|api| !api.is_empty());
    Summary {
        kind,
        signer_version: crate::VERSION.to_string(),
        website: api.map(str::to_string),
        official_website: api.map(is_official).unwrap_or(false),
        chain_id: constants.chain_id,
        rpc_url: rpc_url.to_string(),
        development: constants.development,
        owner,
        transaction: String::new(),
        balance: dai(&state.balance),
        grant: None,
        revoke: None,
        restore: None,
        bundle: None,
        bundle_revokes: None,
        top_up: None,
    }
}

/// Summarize a verified grant install.
pub fn grant_summary(plan: &GrantPlan, state: &AccountState, api: Option<&str>, rpc_url: &str, constants: &Constants) -> Summary {
    let mut summary = base(PlanKind::Grant, plan.owner, state, api, rpc_url, constants);
    let grant = grant_details(plan, state, constants, true);
    let version = grant.delegate_version;
    summary.transaction = if grant.replaces.is_some() {
        format!("ONE EIP-7702 type-4 transaction from the owner to itself: replace another platform's delegation with the version {version} Helix Diamond and install the grant")
    } else if grant.moves_from.is_some() {
        format!("ONE EIP-7702 type-4 transaction from the owner to itself: move the account from the version {} to the version {version} Helix Diamond and install the grant", grant.moves_from_version)
    } else if grant.delegates {
        "ONE EIP-7702 type-4 transaction from the owner to itself: delegate the account and install the grant".into()
    } else {
        "ordinary self-call installing the grant (already delegated to Helix)".into()
    };
    summary.grant = Some(grant);
    summary
}

/// Summarize a verified bundle: the first transaction also delegates (or
/// moves, or replaces) the account when it needs it; the others are ordinary
/// self-calls. The old grants it revokes follow the
/// grants, one ordinary self-call each.
pub fn bundle_summary(plan: &BundlePlan, state: &AccountState, api: Option<&str>, rpc_url: &str, constants: &Constants) -> Summary {
    let mut summary = base(PlanKind::Bundle, plan.owner, state, api, rpc_url, constants);
    let total = plan.items.len();
    let (count, each) = match plan.revokes.len() {
        0 => (total, "one per grant"),
        revokes => (total + revokes, "one per grant, then one per old grant revoked"),
    };
    let version = version_of(constants, &plan.implementation);
    summary.transaction = if state.foreign().is_some() {
        format!("{count} transactions from the owner to itself, {each}; the first is an EIP-7702 type-4 transaction that replaces another platform's delegation with the version {version} Helix Diamond")
    } else if let Some(from) = moved_from(state, constants, plan.implementation) {
        format!("{count} transactions from the owner to itself, {each}; the first is an EIP-7702 type-4 transaction that moves the account from the version {} to the version {version} Helix Diamond", version_of(constants, &from))
    } else if state.needs_authorization(constants, Some(plan.implementation)) {
        format!("{count} transactions from the owner to itself, {each}; the first is an EIP-7702 type-4 transaction that also delegates the account")
    } else {
        format!("{count} ordinary self-calls, {each} (already delegated to Helix)")
    };
    summary.bundle =
        Some(plan.items.iter().enumerate().map(|(index, item)| grant_details(item, state, constants, index == 0)).collect());
    if !plan.revokes.is_empty() {
        summary.bundle_revokes = Some(
            plan.revokes
                .iter()
                .map(|revoke| BundleRevokeSummary {
                    method: revoke.grant_kind.revoke_signature().to_string(),
                    grant_id: revoke.grant_id.clone(),
                    grant_kind: revoke.grant_kind,
                    bot_script: website_script(&revoke.plan),
                })
                .collect(),
        );
    }
    summary
}

/// The bot's script name the website gives in a plan (display only).
fn website_script(plan: &Value) -> Option<String> {
    plan.get("bot").and_then(Value::as_object).and_then(|bot| bot.get("script")).filter(|script| truthy(script)).map(py_str)
}

/// The version of a pinned Diamond (0 for another address).
fn version_of(constants: &Constants, delegate: &Address) -> u8 {
    constants.version_of(delegate).unwrap_or_default()
}

/// The older reviewed Diamond an account leaves when it is put on ``delegate``.
fn moved_from(state: &AccountState, constants: &Constants, delegate: Address) -> Option<Address> {
    state.reviewed(constants).filter(|own| *own != delegate)
}

/// What one grant installs; ``first``: its transaction is the one that
/// changes the account's delegation, when that is needed.
fn grant_details(plan: &GrantPlan, state: &AccountState, constants: &Constants, first: bool) -> GrantSummary {
    let delegates = first && state.needs_authorization(constants, Some(plan.implementation));
    let moves_from = moved_from(state, constants, plan.implementation).filter(|_| first);
    let replaces = if first { state.foreign().map(str::to_string) } else { None };
    let bot_script = website_script(&plan.plan);
    let customized = plan
        .plan
        .get("customization")
        .and_then(Value::as_object)
        .and_then(|custom| custom.get("customized"))
        .and_then(Value::as_array)
        .map(|items| items.iter().take(20).map(py_str).collect())
        .unwrap_or_default();
    GrantSummary {
        delegates,
        delegate: plan.implementation,
        delegate_version: version_of(constants, &plan.implementation),
        moves_from,
        moves_from_version: moves_from.map(|from| version_of(constants, &from)).unwrap_or_default(),
        replaces,
        origin_rules: plan.rules.iter().any(Rule::is_origin),
        code_hash_verified: constants.code_hash_of(&plan.implementation).is_some(),
        session_key: plan.session_key,
        bot_script,
        bot_id: plan.bot_id.clone(),
        grant_id: plan.grant_id.clone(),
        valid_after: plan.valid_after,
        valid_after_text: when(plan.valid_after),
        valid_until: plan.valid_until,
        valid_until_text: when(plan.valid_until),
        remaining_calls: plan.remaining_calls,
        rules: plan.rules.iter().enumerate().map(|(index, rule)| RuleSummary::of(index + 1, rule)).collect(),
        customized,
    }
}

/// Summarize a verified revocation.
pub fn revoke_summary(plan: &RevokePlan, state: &AccountState, api: Option<&str>, rpc_url: &str, constants: &Constants) -> Summary {
    let mut summary = base(PlanKind::Revoke, plan.owner, state, api, rpc_url, constants);
    let method = plan.grant_kind.revoke_signature();
    let redelegates = state.needs_authorization(constants, None);
    summary.transaction = if redelegates {
        format!("ONE EIP-7702 type-4 transaction from the owner to itself: re-delegate the account to Helix and {method}")
    } else {
        format!("ordinary self-call {method}")
    };
    summary.revoke = Some(RevokeSummary {
        method: method.to_string(),
        grant_id: plan.grant_id.clone(),
        grant_kind: plan.grant_kind,
        delegation: state.target.clone(),
        redelegates,
        delegate: state.delegate(constants, None),
        delegate_name: c::contract_name(&state.delegate(constants, None).to_checksum()).to_string(),
    });
    summary
}

/// Summarize a verified restore.
pub fn restore_summary(plan: &RestorePlan, state: &AccountState, api: Option<&str>, rpc_url: &str, constants: &Constants) -> Summary {
    let mut summary = base(PlanKind::Restore, plan.owner, state, api, rpc_url, constants);
    let replaces_foreign = state.kind == AccountKind::Other;
    let own = state.reviewed(constants);
    let already_connected = own == Some(plan.implementation);
    let version = version_of(constants, &plan.implementation);
    summary.transaction = if already_connected {
        format!("none: the account is already delegated to the version {version} Helix Diamond")
    } else if replaces_foreign {
        format!("ONE EIP-7702 type-4 transaction from the owner to itself, with no call data: replace another platform's delegation with the version {version} Helix Diamond")
    } else {
        format!("ONE EIP-7702 type-4 transaction from the owner to itself, with no call data: delegate the account to the version {version} Helix Diamond again")
    };
    summary.restore = Some(RestoreSummary {
        delegate: plan.implementation,
        delegate_version: version,
        code_hash_verified: constants.code_hash_of(&plan.implementation).is_some(),
        from: state.kind,
        from_version: own.map(|own| version_of(constants, &own)).unwrap_or_default(),
        previous: state.target.clone(),
        replaces_foreign,
        already_connected,
    });
    summary
}
