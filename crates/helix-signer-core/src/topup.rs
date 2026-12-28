//! Auto top-up: a plan that adds the reviewed `HelixAutoTopUp` facet to the
//! owner's own account (one `diamondCut` with the facet's
//! `autoTopUpConfigure` as initializer), changes its limits, or turns it off.
//!
//! The facet sends a fixed DAI amount from the account to the owner's hosted
//! gas wallet, at most `dailyCap` DAI in any 24 hours, `weeklyCap` DAI in any
//! 168 hours, 8 top-ups in any 7 days and `totalCap` DAI in all (counting
//! everything already sent); anyone may trigger it. So before the owner signs:
//!
//! * the call data is exactly the canonical encoding of the action and limits
//!   (one cut, action Add, the pinned facet, exactly its five selectors, the
//!   facet as initializer): it is rebuilt here and compared byte for byte;
//! * the limits are ones the facet accepts (a transaction that would revert is
//!   never signed), and the total leaves room past what was already sent;
//! * the recipient is the owner's gas wallet as the platform's attestation key
//!   vouches for it (the website alone cannot name another address);
//! * on chain: the facet's code hash, the account delegated to the version 2
//!   Diamond, and the facet routes present (update, off) or absent (enable).
//!
//! The owner decides the total (owner, 2026-12-04): a website plan may name a
//! total only when it turns auto top-up on; a website plan that changes the
//! limits must leave the total out (it stays what the chain holds), and only
//! the app's own Auto top-up section changes it. A website may raise the daily
//! or weekly limit, with a warning. An auto top-up is always its own
//! signature, never part of a bundle.

use std::collections::HashSet;

use ruint::aliases::U256;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::address::{hex0x, keccak, Address};
use crate::chain::{quantity, AccountKind, AccountState};
use crate::constants::{self as c, Constants};
use crate::error::{Error, ErrorKind, Result};
use crate::net::Rpc;
use crate::plan::{iso_seconds, py_int_eq, unix_now};
use crate::pyfmt::{py_repr, py_str};

/// The reviewed facet on Anubis mainnet (version 2: DAI limits per day and week;
/// deployed 2026-12-04, tx 0x29841f32…a77b, bound to DAI).
pub const FACET: &str = "0xbeFCfE1fC63A53C473C21Af4B8F3C7AEaAe4D14e";
/// keccak of its runtime code (the DAI address is part of it).
pub const FACET_CODE_HASH: &str = "0xd85b136030290553bafc2a63b8f7c2451df7853bc464fa60916698f0bbc0554a";
/// The website's auto top-up plan schema.
pub const PLAN_SCHEMA: &str = "awake-helix-topup-plan-v2";
/// `autoTopUpConfigure(gasWallet, amount, belowBalance, dailyCap, weeklyCap, totalCap, validUntil)`.
pub const CONFIGURE: &str = "autoTopUpConfigure(address,uint128,uint128,uint128,uint128,uint128,uint48)";
/// The facet's selectors, in the order the cut adds them.
pub const SELECTORS: [&str; 5] = [CONFIGURE, "autoTopUpOff()", "autoTopUp()", "autoTopUpState()", "autoTopUpUsed()"];
/// The Diamond's owner-only cut.
pub const DIAMOND_CUT: &str = "diamondCut((address,uint8,bytes4[])[],address,bytes)";
/// The Diamond's route lookup.
pub const FACET_ADDRESS: &str = "facetAddress(bytes4)";
/// ERC-7201 slot of the facet's configuration ("awake.helix.7702.autotopup.v2").
pub const STORAGE_SLOT: &str = "0x09ceee37686bdbae6fdd07693bfd4ff3bee7d787f8fab3c3ef52998526c1da00";
/// Namespace of the Helix Diamond's own storage (``Helix7702Diamond``): its
/// first field maps each selector the account changed to its facet.
pub const DIAMOND_STORAGE: &str = "awake.helix.7702.diamond.storage.v1";
/// Top-ups the facet remembers: at most this many in any 7 days.
pub const HISTORY: u64 = 8;
/// Platform fees a gas wallet may hold before they are swept (50 DAI): the
/// facet's balance threshold is the owner's threshold plus this, so the owner
/// sees and types their own threshold (owner, 2026-12-04).
pub const FEE_HOLD_CAP: u128 = 50 * 1_000_000_000_000_000_000;
/// Largest single top-up (80 bits).
pub const MAX_AMOUNT: u128 = (1 << 80) - 1;
/// The gas wallet attestation's EIP-712 type (same domain as session keys).
pub const GAS_WALLET_TYPE: &str = "GasWalletAttestation(uint256 version,uint256 chainId,address owner,address gasWallet)";

/// What the plan does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TopUpAction {
    /// Add the facet to the account and set its limits (one `diamondCut`).
    Enable,
    /// Replace the limits of a facet already added.
    Update,
    /// Turn it off (`autoTopUpOff`; the facet stays, its use is kept).
    Off,
}

impl TopUpAction {
    fn parse(value: &Value) -> Result<TopUpAction> {
        match value.as_str() {
            Some("enable") => Ok(TopUpAction::Enable),
            Some("update") => Ok(TopUpAction::Update),
            Some("off") => Ok(TopUpAction::Off),
            _ => Err(Error::plan(format!("Unknown auto top-up action {}.", py_repr(value)))),
        }
    }
}

/// Who built the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TopUpSource {
    /// A plan code from the website.
    Website,
    /// The app's own Auto top-up section (the owner typed the values).
    App,
}

/// The limits the owner signs (`autoTopUpConfigure`'s arguments).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpConfig {
    /// The only recipient: the owner's gas wallet.
    pub gas_wallet: Address,
    /// DAI per top-up (wei).
    #[serde(serialize_with = "decimal")]
    pub amount: u128,
    /// A top-up happens only while the gas wallet holds less than this (wei).
    #[serde(serialize_with = "decimal")]
    pub below_balance: u128,
    /// Most DAI in any 24 hours (wei).
    #[serde(serialize_with = "decimal")]
    pub daily_cap: u128,
    /// Most DAI in any 168 hours (wei).
    #[serde(serialize_with = "decimal")]
    pub weekly_cap: u128,
    /// Most DAI ever sent, including what was sent before (wei).
    #[serde(serialize_with = "decimal")]
    pub total_cap: u128,
    /// No top-up after this time (Unix seconds).
    pub valid_until: u64,
}

fn decimal<S: serde::Serializer>(value: &u128, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

/// A verified auto top-up plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpPlan {
    /// Owner EOA (also the call target).
    pub owner: Address,
    /// What it does.
    pub action: TopUpAction,
    /// The website or the app.
    pub source: TopUpSource,
    /// The limits (enable, update), None to turn off.
    pub config: Option<TopUpConfig>,
    /// The exact call data (0x hex), rebuilt from the action and limits.
    pub data: String,
    /// When the website stops accepting the plan (Unix seconds; 0 for the app's own).
    pub expires_at: u64,
    /// Raw plan (the website's, or the app's values).
    pub plan: Value,
}

/// What the owner's account holds now (its routes and its configuration).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpChain {
    /// How many of the five selectors route to the pinned facet.
    pub routed: usize,
    /// Whether a configuration is on (a recipient is set).
    pub on: bool,
    /// The current recipient, when on.
    pub gas_wallet: Option<Address>,
    /// The current amount per top-up (wei; 0 when off).
    #[serde(serialize_with = "decimal")]
    pub amount: u128,
    /// The current balance threshold (wei; 0 when off).
    #[serde(serialize_with = "decimal")]
    pub below_balance: u128,
    /// The current daily limit (wei; 0 when off).
    #[serde(serialize_with = "decimal")]
    pub daily_cap: u128,
    /// The current weekly limit (wei; 0 when off).
    #[serde(serialize_with = "decimal")]
    pub weekly_cap: u128,
    /// The current total (wei; 0 when off).
    #[serde(serialize_with = "decimal")]
    pub total_cap: u128,
    /// When the current configuration ends (0 when off).
    pub valid_until: u64,
    /// DAI sent so far, every configuration included (wei).
    #[serde(serialize_with = "decimal")]
    pub sent: u128,
    /// DAI topped up in the last 24 hours (wei).
    #[serde(serialize_with = "decimal")]
    pub used_day: u128,
    /// DAI topped up in the last 168 hours (wei).
    #[serde(serialize_with = "decimal")]
    pub used_week: u128,
    /// Top-ups in the last 168 hours (at most 8).
    pub count_week: u64,
}

impl TopUpChain {
    /// The current limits as a configuration (when on).
    pub fn config(&self) -> Option<TopUpConfig> {
        self.gas_wallet.map(|gas_wallet| TopUpConfig {
            gas_wallet,
            amount: self.amount,
            below_balance: self.below_balance,
            daily_cap: self.daily_cap,
            weekly_cap: self.weekly_cap,
            total_cap: self.total_cap,
            valid_until: self.valid_until,
        })
    }
}

fn word(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[32 - bytes.len()..].copy_from_slice(bytes);
    out
}

fn address_of(bytes: &[u8]) -> Address {
    let mut out = [0u8; 20];
    out.copy_from_slice(bytes);
    Address(out)
}

fn word_u(value: u128) -> [u8; 32] {
    word(&value.to_be_bytes())
}

fn selector_bytes(signature: &str) -> [u8; 4] {
    let mut out = [0u8; 4];
    out.copy_from_slice(&keccak(signature.as_bytes())[..4]);
    out
}

/// `autoTopUpConfigure(config)` call data.
pub fn configure_calldata(config: &TopUpConfig) -> Vec<u8> {
    let mut data = selector_bytes(CONFIGURE).to_vec();
    data.extend_from_slice(&config.gas_wallet.word());
    data.extend_from_slice(&word_u(config.amount));
    data.extend_from_slice(&word_u(config.below_balance));
    data.extend_from_slice(&word_u(config.daily_cap));
    data.extend_from_slice(&word_u(config.weekly_cap));
    data.extend_from_slice(&word_u(config.total_cap));
    data.extend_from_slice(&word_u(u128::from(config.valid_until)));
    data
}

/// `diamondCut([(facet, Add, SELECTORS)], facet, configure(config))` call data.
pub fn enable_calldata(facet: &Address, config: &TopUpConfig) -> Vec<u8> {
    let init = configure_calldata(config);
    let selectors = SELECTORS.len();
    // The cuts array: length, the element's offset, then the tuple
    // (facet, action, selectors offset, selectors length, selectors).
    let cuts_size = 32 * (6 + selectors);
    let mut data = selector_bytes(DIAMOND_CUT).to_vec();
    data.extend_from_slice(&word_u(0x60));
    data.extend_from_slice(&facet.word());
    data.extend_from_slice(&word_u((0x60 + cuts_size) as u128));
    data.extend_from_slice(&word_u(1));
    data.extend_from_slice(&word_u(0x20));
    data.extend_from_slice(&facet.word());
    data.extend_from_slice(&word_u(0)); // FacetCutAction.Add
    data.extend_from_slice(&word_u(0x60));
    data.extend_from_slice(&word_u(selectors as u128));
    for signature in SELECTORS {
        let mut padded = [0u8; 32];
        padded[..4].copy_from_slice(&selector_bytes(signature));
        data.extend_from_slice(&padded);
    }
    data.extend_from_slice(&word_u(init.len() as u128));
    let mut init = init;
    init.resize(init.len().div_ceil(32) * 32, 0);
    data.extend_from_slice(&init);
    data
}

/// The exact call data of an action.
pub fn calldata(action: TopUpAction, config: Option<&TopUpConfig>, facet: &Address) -> Result<Vec<u8>> {
    match (action, config) {
        (TopUpAction::Enable, Some(config)) => Ok(enable_calldata(facet, config)),
        (TopUpAction::Update, Some(config)) => Ok(configure_calldata(config)),
        (TopUpAction::Off, _) => Ok(selector_bytes(SELECTORS[1]).to_vec()),
        _ => Err(Error::plan("This auto top-up plan has no limits.")),
    }
}

/// The EIP-712 digest a gas wallet attestation signs (the session key
/// attestation's domain, type [`GAS_WALLET_TYPE`]).
pub fn gas_wallet_digest(chain_id: u64, owner: &Address, gas_wallet: &Address) -> [u8; 32] {
    let mut domain = Vec::with_capacity(128);
    domain.extend_from_slice(&keccak(b"EIP712Domain(string name,string version,uint256 chainId)"));
    domain.extend_from_slice(&keccak(c::ATTESTATION_NAME.as_bytes()));
    domain.extend_from_slice(&keccak(c::ATTESTATION_DOMAIN_VERSION.as_bytes()));
    domain.extend_from_slice(&word_u(u128::from(chain_id)));
    let domain = keccak(&domain);
    let mut message = Vec::with_capacity(160);
    message.extend_from_slice(&keccak(GAS_WALLET_TYPE.as_bytes()));
    message.extend_from_slice(&word_u(u128::from(c::ATTESTATION_VERSION)));
    message.extend_from_slice(&word_u(u128::from(chain_id)));
    message.extend_from_slice(&owner.word());
    message.extend_from_slice(&gas_wallet.word());
    let message = keccak(&message);
    let mut digest = Vec::with_capacity(66);
    digest.extend_from_slice(b"\x19\x01");
    digest.extend_from_slice(&domain);
    digest.extend_from_slice(&message);
    keccak(&digest)
}

const ATTESTATION_FIELDS: [&str; 5] = ["version", "chainId", "owner", "gasWallet", "signature"];

/// Prove that the platform's attestation key vouches for `gas_wallet` as the
/// owner's gas wallet.
pub fn verify_gas_wallet_attestation(document: Option<&Value>, owner: &Address, gas_wallet: &Address, constants: &Constants) -> Result<()> {
    let document = match document {
        Some(Value::Object(map)) => map,
        _ => return Err(Error::plan("The plan has no platform attestation for the gas wallet.")),
    };
    let keys: HashSet<&str> = document.keys().map(String::as_str).collect();
    if keys != ATTESTATION_FIELDS.iter().copied().collect() {
        return Err(Error::plan("The gas wallet attestation has the wrong fields."));
    }
    let version = &document["version"];
    if version.is_boolean() || !py_int_eq(version, c::ATTESTATION_VERSION) {
        return Err(Error::plan(format!("Unsupported gas wallet attestation version {}.", py_repr(version))));
    }
    let chain = &document["chainId"];
    if chain.is_boolean() || !py_int_eq(chain, constants.chain_id) {
        return Err(Error::plan(format!("The gas wallet attestation is for chain {}, not {}.", py_repr(chain), constants.chain_id)));
    }
    if address_field(document.get("owner"), "attestation owner")? != *owner {
        return Err(Error::plan("The gas wallet attestation is for another owner."));
    }
    if address_field(document.get("gasWallet"), "attestation gasWallet")? != *gas_wallet {
        return Err(Error::plan("The gas wallet attestation names another gas wallet."));
    }
    let signature = match &document["signature"] {
        Value::String(text) if text.len() == 132 && text.starts_with("0x") => text,
        _ => return Err(Error::plan("The gas wallet attestation signature is malformed.")),
    };
    if constants.attestation_address == Address::constant(c::ATTESTATION_PLACEHOLDER) {
        return Err(Error::plan("This signer build has no platform attestation address; update the signer from the website."));
    }
    let mut bytes = [0u8; 65];
    hex::decode_to_slice(&signature[2..], &mut bytes).map_err(|_| Error::plan("The gas wallet attestation signature is malformed."))?;
    let signer = crate::secp::recover_65(&gas_wallet_digest(constants.chain_id, owner, gas_wallet), &bytes)
        .ok_or_else(|| Error::plan("The gas wallet attestation signature is invalid."))?;
    if signer != constants.attestation_address {
        return Err(Error::plan(format!(
            "The gas wallet attestation was signed by {signer}, not by the platform key {}.",
            constants.attestation_address
        )));
    }
    Ok(())
}

fn address_field(value: Option<&Value>, field: &str) -> Result<Address> {
    value
        .and_then(Value::as_str)
        .and_then(Address::parse)
        .ok_or_else(|| Error::plan(format!("{field} is not an address.")))
}

fn wei_field(map: &Map<String, Value>, key: &str) -> Result<u128> {
    match map.get(key) {
        Some(Value::String(text)) if !text.is_empty() && text.len() <= 39 && text.bytes().all(|b| b.is_ascii_digit()) => {
            text.parse::<u128>().map_err(|_| Error::plan(format!("Auto top-up {key} is out of range.")))
        }
        _ => Err(Error::plan(format!("Auto top-up {key} must be a whole number of wei, as a decimal string."))),
    }
}

fn int_field(map: &Map<String, Value>, key: &str) -> Result<u64> {
    match map.get(key) {
        Some(Value::Number(number)) => number.as_u64().ok_or_else(|| Error::plan(format!("Auto top-up {key} must be a whole number."))),
        _ => Err(Error::plan(format!("Auto top-up {key} must be a whole number."))),
    }
}

fn no_room(amount: u128, sent: u128) -> Error {
    Error::coded(
        ErrorKind::Flow,
        crate::msg!(
            "topup.noRoom",
            "The total leaves no room for one more top-up of {amount}: {sent} were already sent. Raise the total in the app's Auto top-up section.",
            amount = crate::summary::dai(&U256::from(amount)),
            sent = crate::summary::dai(&U256::from(sent))
        ),
    )
}

/// Check the limits the facet would accept (so a signed transaction never
/// reverts): `sent` is the DAI the account already sent.
pub fn check_config(config: &TopUpConfig, owner: &Address, now: u64, sent: u128) -> Result<()> {
    if config.gas_wallet == *owner || config.gas_wallet == Address::default() {
        return Err(Error::plan("The auto top-up recipient must be the owner's gas wallet, not the account itself."));
    }
    if config.amount == 0 || config.below_balance == 0 {
        return Err(Error::plan("The auto top-up amount and threshold must be above zero."));
    }
    if config.amount > MAX_AMOUNT {
        return Err(Error::plan("The auto top-up amount is too large."));
    }
    if config.daily_cap < config.amount {
        return Err(Error::plan("The daily auto top-up limit is less than one top-up."));
    }
    if config.weekly_cap < config.daily_cap {
        return Err(Error::plan("The weekly auto top-up limit is less than the daily limit."));
    }
    if config.total_cap < sent.saturating_add(config.amount) {
        return Err(no_room(config.amount, sent));
    }
    if config.valid_until <= now || config.valid_until >= 1 << 48 {
        return Err(Error::plan("The auto top-up must end in the future."));
    }
    Ok(())
}

/// A website plan, checked on its own (before the chain is read).
#[derive(Clone, Debug)]
pub struct WebsitePlan {
    owner: Address,
    action: TopUpAction,
    /// The limits; the total is None for an update (it stays the chain's).
    limits: Option<(TopUpConfig, Option<u128>)>,
    data: String,
    expires_at: u64,
    plan: Value,
}

impl WebsitePlan {
    /// The owner.
    pub fn owner(&self) -> Address {
        self.owner
    }
}

/// Check a website auto top-up plan against the pinned facet, the attestation
/// and the rules about the total (before reading the chain).
pub fn parse_top_up_plan(plan: &Value, constants: &Constants, now: Option<u64>) -> Result<WebsitePlan> {
    let map = plan.as_object().ok_or_else(|| Error::plan("Plan is not a JSON object."))?;
    let kind = map.get("kind").unwrap_or(&Value::Null);
    if kind.as_str() != Some("topup") {
        return Err(Error::plan(format!("This is a {} plan, not an auto top-up plan.", py_repr(kind))));
    }
    let schema = map.get("schema").unwrap_or(&Value::Null);
    if schema.as_str() != Some(PLAN_SCHEMA) {
        return Err(Error::plan(format!(
            "Unsupported plan schema {}; update the signer from the website and create a new plan on the dashboard.",
            py_repr(schema)
        )));
    }
    let chain = map.get("chainId").unwrap_or(&Value::Null);
    if chain.is_boolean() || !py_int_eq(chain, constants.chain_id) {
        return Err(Error::plan(format!("Wrong chain {}: only Anubis Chain {} is supported.", py_repr(chain), constants.chain_id)));
    }
    let owner = address_field(map.get("owner"), "owner")?;
    if address_field(map.get("to"), "to")? != owner {
        return Err(Error::plan("The call target is not the owner's own address."));
    }
    let value_ok = match map.get("value") {
        None => true,
        Some(Value::String(text)) => ["0x0", "0x", "0"].contains(&text.as_str()),
        Some(Value::Number(n)) => n.as_u64() == Some(0),
        Some(_) => false,
    };
    if !value_ok {
        return Err(Error::plan("The plan moves native value; Anubis transactions must have value 0."));
    }
    let facet = address_field(map.get("facet"), "facet")?;
    if facet != constants.auto_top_up {
        return Err(Error::plan(format!(
            "Wrong auto top-up contract {facet}: only the reviewed facet {} is accepted.",
            constants.auto_top_up
        )));
    }
    let now = now.unwrap_or_else(unix_now);
    let expires_at = match map.get("expiresAt") {
        Some(Value::String(text)) => iso_seconds(text),
        _ => None,
    }
    .ok_or_else(|| Error::plan("The auto top-up plan has no valid expiry (expiresAt)."))?;
    if expires_at <= now {
        return Err(Error::plan("This auto top-up plan has expired. Nothing was signed. Press the button on the website again to get a new one."));
    }
    let action = TopUpAction::parse(map.get("action").unwrap_or(&Value::Null))?;
    let limits = if action == TopUpAction::Off {
        None
    } else {
        let values = map.get("config").and_then(Value::as_object).ok_or_else(|| Error::plan("The auto top-up plan has no limits (config)."))?;
        // The owner sets the total: a website names it only when turning auto
        // top-up on (also on again after it was turned off: checked on chain).
        let total = match (action, values.contains_key("totalCap")) {
            (TopUpAction::Enable, _) | (_, true) => Some(wei_field(values, "totalCap")?),
            (_, false) => None,
        };
        let config = TopUpConfig {
            gas_wallet: address_field(values.get("gasWallet"), "gasWallet")?,
            amount: wei_field(values, "amount")?,
            below_balance: wei_field(values, "belowBalance")?,
            daily_cap: wei_field(values, "dailyCap")?,
            weekly_cap: wei_field(values, "weeklyCap")?,
            total_cap: total.unwrap_or(u128::MAX),
            valid_until: int_field(values, "validUntil")?,
        };
        verify_gas_wallet_attestation(map.get("gasWalletAttestation"), &owner, &config.gas_wallet, constants)?;
        Some((config, total))
    };
    let data = map.get("data").map(py_str).unwrap_or_default().to_lowercase();
    Ok(WebsitePlan { owner, action, limits, data, expires_at, plan: plan.clone() })
}

/// Complete a website plan with what the chain holds (an update keeps the
/// chain's total and recipient) and require its call data to be exactly that.
pub fn bind_top_up_plan(parsed: WebsitePlan, chain: &TopUpChain, constants: &Constants, now: u64) -> Result<TopUpPlan> {
    if parsed.action != TopUpAction::Enable && chain.routed != SELECTORS.len() {
        return Err(Error::coded(ErrorKind::Flow, crate::msg!("topup.notAdded", "Auto top-up is not added to this account yet; get a plan that turns it on.")));
    }
    let config = match parsed.limits {
        None => None,
        Some((mut config, total)) => {
            if parsed.action == TopUpAction::Update && chain.on {
                // A change while it is on: the total and the recipient stay the chain's.
                if total.is_some() {
                    return Err(Error::coded(
                        ErrorKind::Flow,
                        crate::msg!(
                            "topup.websiteTotal",
                            "A website plan that changes auto top-up may not set its total; refusing to sign. Change the total in the app's Auto top-up section."
                        ),
                    ));
                }
                config.total_cap = chain.total_cap;
                if chain.gas_wallet != Some(config.gas_wallet) {
                    return Err(Error::plan("A website plan that changes auto top-up may not change its recipient."));
                }
            } else if total.is_none() {
                // Turning it on (again) names the total the owner starts with.
                return Err(Error::plan("A plan that turns auto top-up on must name its total."));
            }
            check_config(&config, &parsed.owner, now, chain.sent)?;
            Some(config)
        }
    };
    let expected = hex0x(&calldata(parsed.action, config.as_ref(), &constants.auto_top_up)?);
    if parsed.data != expected {
        return Err(Error::plan(
            "The plan's call data is not exactly the auto top-up it describes; refusing to sign. Get a new plan from the website.",
        ));
    }
    Ok(TopUpPlan {
        owner: parsed.owner,
        action: parsed.action,
        source: TopUpSource::Website,
        config,
        data: expected,
        expires_at: parsed.expires_at,
        plan: parsed.plan,
    })
}

/// What the owner types in the app's Auto top-up section (DAI wei).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEdit {
    /// What may still be sent in all (the total is `sent + remaining`).
    pub remaining: u128,
    /// Most DAI in any 24 hours.
    pub daily_cap: u128,
    /// Most DAI in any 168 hours.
    pub weekly_cap: u128,
    /// Top up while the gas wallet holds less than this.
    pub below_balance: u128,
    /// DAI per top-up.
    pub amount: u128,
}

/// The app's own change of the limits: the recipient and the end stay the
/// chain's; the total is what was sent plus the remaining the owner typed.
pub fn app_top_up_plan(owner: &Address, chain: &TopUpChain, edit: &AppEdit, now: u64) -> Result<TopUpPlan> {
    let Some(current) = chain.config() else {
        return Err(Error::coded(
            ErrorKind::Flow,
            crate::msg!("topup.appOff", "Auto top-up is off for this account; turn it on from the website first."),
        ));
    };
    if chain.routed != SELECTORS.len() {
        return Err(Error::coded(ErrorKind::Flow, crate::msg!("topup.notAdded", "Auto top-up is not added to this account yet; get a plan that turns it on.")));
    }
    let config = TopUpConfig {
        gas_wallet: current.gas_wallet,
        amount: edit.amount,
        below_balance: edit.below_balance,
        daily_cap: edit.daily_cap,
        weekly_cap: edit.weekly_cap,
        total_cap: chain.sent.checked_add(edit.remaining).ok_or_else(|| Error::plan("The auto top-up total is too large."))?,
        valid_until: current.valid_until,
    };
    check_config(&config, owner, now, chain.sent)?;
    let data = hex0x(&configure_calldata(&config));
    let plan = json!({"kind": "topup", "source": "app", "owner": owner.to_checksum(), "data": &data});
    Ok(TopUpPlan { owner: *owner, action: TopUpAction::Update, source: TopUpSource::App, config: Some(config), data, expires_at: 0, plan })
}

fn storage_word(rpc: &Rpc, owner: &Address, offset: u64) -> Result<[u8; 32]> {
    let slot = U256::from_str_radix(&STORAGE_SLOT[2..], 16).map_err(|_| Error::flow("Bad storage slot."))? + U256::from(offset);
    Ok(quantity(&rpc.call("eth_getStorageAt", json!([owner.to_checksum(), format!("{slot:#x}"), "latest"]))?)?.to_be_bytes::<32>())
}

fn low(word: &[u8; 32]) -> u128 {
    u128::from_be_bytes(word[16..].try_into().unwrap_or_default())
}

fn high(word: &[u8; 32]) -> u128 {
    u128::from_be_bytes(word[..16].try_into().unwrap_or_default())
}

fn call_owner(rpc: &Rpc, owner: &Address, data: &[u8]) -> Result<Vec<u8>> {
    let answer = py_str(&rpc.call("eth_call", json!([{"to": owner.to_checksum(), "data": hex0x(data)}, "latest"]))?);
    hex::decode(answer.trim_start_matches("0x")).map_err(|_| Error::network("Malformed eth_call answer."))
}

/// Storage slot of the Diamond's ``overrideFacet[selector]`` in an account.
pub fn route_slot(signature: &str) -> [u8; 32] {
    let mut preimage = [0u8; 64];
    preimage[..4].copy_from_slice(&selector_bytes(signature));
    preimage[32..].copy_from_slice(&keccak(DIAMOND_STORAGE.as_bytes()));
    keccak(&preimage)
}

/// The facet an account's storage routes a selector to, read straight from
/// storage: for an account not delegated to the version 2 Diamond now (no
/// code runs there), whose routes outlive the delegation and act again once
/// it is connected again.
fn stored_route(rpc: &Rpc, owner: &Address, signature: &str) -> Result<Address> {
    let raw = py_str(&rpc.call("eth_getStorageAt", json!([owner.to_checksum(), hex0x(&route_slot(signature)), "latest"]))?);
    let word = quantity(&json!(if raw == "0x" { "0x0".to_string() } else { raw }))?.to_be_bytes::<32>();
    Ok(address_of(&word[12..32]))
}

fn routed_to(rpc: &Rpc, owner: &Address, signature: &str) -> Result<Address> {
    let mut call = selector_bytes(FACET_ADDRESS).to_vec();
    let mut padded = [0u8; 32];
    padded[..4].copy_from_slice(&selector_bytes(signature));
    call.extend_from_slice(&padded);
    let bytes = call_owner(rpc, owner, &call)?;
    if bytes.is_empty() {
        // No code runs there (an account not delegated): no route.
        return Ok(Address::default());
    }
    if bytes.len() < 32 {
        return Err(Error::network("Malformed facetAddress answer."));
    }
    Ok(address_of(&bytes[12..32]))
}

/// Read the owner's auto top-up: the routes to the pinned facet, the
/// configuration in its storage (readable even before the facet is added) and,
/// with the facet added, what each window has used.
pub fn read_chain(rpc: &Rpc, owner: &Address, constants: &Constants) -> Result<TopUpChain> {
    let (kind, _) = crate::chain::delegation_of(rpc, owner, constants)?;
    let mut routed = 0;
    for signature in SELECTORS {
        let facet = if kind.is_current() { routed_to(rpc, owner, signature)? } else { stored_route(rpc, owner, signature)? };
        if facet == constants.auto_top_up {
            routed += 1;
        }
    }
    let first = storage_word(rpc, owner, 0)?;
    let wallet = address_of(&first[12..32]);
    let mut until = [0u8; 8];
    until[2..].copy_from_slice(&first[6..12]);
    let limits = storage_word(rpc, owner, 1)?;
    let caps = storage_word(rpc, owner, 2)?;
    let totals = storage_word(rpc, owner, 3)?;
    let on = wallet != Address::default();
    let mut chain = TopUpChain {
        routed,
        on,
        gas_wallet: on.then_some(wallet),
        amount: low(&limits),
        below_balance: high(&limits),
        daily_cap: low(&caps),
        weekly_cap: high(&caps),
        total_cap: low(&totals),
        valid_until: u64::from_be_bytes(until),
        sent: high(&totals),
        ..TopUpChain::default()
    };
    if routed == SELECTORS.len() && kind.is_current() {
        let used = call_owner(rpc, owner, &selector_bytes("autoTopUpUsed()"))?;
        if used.len() >= 96 {
            chain.used_day = u128::from_be_bytes(used[16..32].try_into().unwrap_or_default());
            chain.used_week = u128::from_be_bytes(used[48..64].try_into().unwrap_or_default());
            chain.count_week = u64::from_be_bytes(used[88..96].try_into().unwrap_or_default());
        }
    }
    Ok(chain)
}

/// DAI an account's auto top-up has sent in all (0 when it never ran): what
/// the app's account check compares to tell the owner about each top-up.
pub fn read_sent(rpc: &Rpc, owner: &Address) -> Result<u128> {
    Ok(high(&storage_word(rpc, owner, 3)?))
}

/// Require the pinned facet's code (and its reviewed hash when pinned).
pub fn check_facet(rpc: &Rpc, constants: &Constants) -> Result<()> {
    let address = constants.auto_top_up.to_checksum();
    let code = py_str(&rpc.call("eth_getCode", json!([address, "latest"]))?);
    if ["0x", "0x0", ""].contains(&code.as_str()) {
        return Err(Error::coded(
            ErrorKind::Chain,
            crate::msg!("topup.noFacet", "The auto top-up contract {address} has no code on this chain.", address = &address),
        ));
    }
    if let Some(expected) = constants.auto_top_up_code_hash.as_deref() {
        let bytes = hex::decode(code.trim_start_matches("0x")).map_err(|_| Error::network("Malformed eth_getCode answer."))?;
        let digest = hex0x(&keccak(&bytes));
        if digest != expected.to_lowercase() {
            return Err(Error::coded(
                ErrorKind::Chain,
                crate::msg!(
                    "topup.facetHash",
                    "The auto top-up contract's code hash {digest} differs from the reviewed {expected}; refusing to sign.",
                    digest = &digest,
                    expected = expected
                ),
            ));
        }
    }
    Ok(())
}

/// The Diamond an auto top-up runs on: version 3 for an account already on
/// it, otherwise version 2.
pub fn delegate_of(state: &AccountState, constants: &Constants) -> Address {
    match state.kind {
        AccountKind::V3 => state.delegate(constants, None),
        _ => constants.implementation,
    }
}

/// Whether signing the plan also connects the account: delegates it to
/// [`delegate_of`] in the same type-4 transaction (on or change only).
pub fn connects(plan: &TopUpPlan, state: &AccountState, constants: &Constants) -> bool {
    plan.action != TopUpAction::Off && state.needs_authorization(constants, Some(delegate_of(state, constants)))
}

/// Refuse what the account's current state would make revert or mislead.
/// Turning auto top-up on (or changing it) on an account not connected yet
/// connects it in the same transaction: a plain account, one on the version
/// 1 Diamond, or one on another platform's contract once the owner confirmed
/// replacing it (signing checks that). Turning it off needs the connection.
pub fn check_against_chain(plan: &TopUpPlan, state: &AccountState, chain: &TopUpChain) -> Result<()> {
    if state.kind == AccountKind::Contract || (plan.action == TopUpAction::Off && !state.kind.is_current()) {
        return Err(Error::coded(
            ErrorKind::Flow,
            crate::msg!(
                "topup.notConnected",
                "This account is not connected to Anubis Automation now, so its auto top-up does not run; it would act again once the account is connected again. Connect it first (authorize a bot or restore the connection on the website), then turn auto top-up off."
            ),
        ));
    }
    let all = SELECTORS.len();
    match plan.action {
        TopUpAction::Enable if chain.routed != 0 => {
            return Err(Error::coded(
                ErrorKind::Flow,
                crate::msg!("topup.alreadyAdded", "Auto top-up is already added to this account; get a plan that changes its limits instead."),
            ));
        }
        TopUpAction::Update | TopUpAction::Off if chain.routed != all => {
            return Err(Error::coded(ErrorKind::Flow, crate::msg!("topup.notAdded", "Auto top-up is not added to this account yet; get a plan that turns it on.")));
        }
        _ => {}
    }
    if let Some(config) = &plan.config {
        if config.total_cap < chain.sent.saturating_add(config.amount) {
            return Err(no_room(config.amount, chain.sent));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::production;

    fn limits() -> TopUpConfig {
        TopUpConfig {
            gas_wallet: Address::constant("0xDbef1FF794dbc26699B3fbc6DE29EC37a915635E"),
            amount: 5 * 10u128.pow(16),
            below_balance: 10u128.pow(18),
            daily_cap: 10u128.pow(17),
            weekly_cap: 10u128.pow(17),
            total_cap: 10u128.pow(17),
            valid_until: 1_796_563_143,
        }
    }

    /// The canary's v2 diamondCut on mainnet (tx 0x858cdc91…927d, 2026-12-04),
    /// encoded by web3.py: the signer must rebuild it byte for byte.
    const CANARY_CUT: [&str; 16] = [
        "0x1f931c1c00000000000000000000000000000000000000000000000000000000000000600000000000000000000000",
        "00befcfe1fc63a53c473c21af4b8f3c7aeaae4d14e000000000000000000000000000000000000000000000000000000",
        "00000001c000000000000000000000000000000000000000000000000000000000000000010000000000000000000000",
        "000000000000000000000000000000000000000020000000000000000000000000befcfe1fc63a53c473c21af4b8f3c7",
        "aeaae4d14e00000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "000000000000000000000000000000000000000060000000000000000000000000000000000000000000000000000000",
        "0000000005816d5a09000000000000000000000000000000000000000000000000000000005c8b366100000000000000",
        "000000000000000000000000000000000000000000cf2de3770000000000000000000000000000000000000000000000",
        "0000000000f62bc11000000000000000000000000000000000000000000000000000000000775d0e2200000000000000",
        "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "00000000e4816d5a09000000000000000000000000dbef1ff794dbc26699b3fbc6de29ec37a915635e00000000000000",
        "000000000000000000000000000000000000b1a2bc2ec500000000000000000000000000000000000000000000000000",
        "000de0b6b3a764000000000000000000000000000000000000000000000000000000b1a2bc2ec5000000000000000000",
        "0000000000000000000000000000000000016345785d8a00000000000000000000000000000000000000000000000000",
        "000214e8348c4f0000000000000000000000000000000000000000000000000000000000006b157fa900000000000000",
        "000000000000000000000000000000000000000000",
    ];

    #[test]
    fn the_cut_matches_the_canary_transaction_byte_for_byte() {
        let config = TopUpConfig {
            gas_wallet: Address::constant("0xDbef1FF794dbc26699B3fbc6DE29EC37a915635E"),
            amount: 5 * 10u128.pow(16),
            below_balance: 10u128.pow(18),
            daily_cap: 5 * 10u128.pow(16),
            weekly_cap: 10u128.pow(17),
            total_cap: 15 * 10u128.pow(16),
            valid_until: 1796571049,
        };
        assert_eq!(hex0x(&enable_calldata(&Address::constant(FACET), &config)), CANARY_CUT.concat());
    }

    #[test]
    fn the_cut_has_the_canonical_layout() {
        let data = enable_calldata(&Address::constant("0x00000000000000000000000000000000000000aa"), &limits());
        assert_eq!(hex0x(&data[..4]), c::selector(DIAMOND_CUT));
        assert_eq!(c::selector(DIAMOND_CUT), "0x1f931c1c");
        // selector, 3 head words, the cuts (length, offset, tuple of 3, 5 selectors), the init length and 228 bytes padded to 256.
        assert_eq!(data.len(), 4 + 96 + 32 * 11 + 32 + 256);
        let init = &data[4 + 96 + 32 * 11 + 32..][..228];
        assert_eq!(init, configure_calldata(&limits()).as_slice());
    }

    #[test]
    fn update_and_off_are_the_plain_calls() {
        let update = configure_calldata(&limits());
        assert_eq!(update.len(), 4 + 7 * 32);
        assert_eq!(hex0x(&update[..4]), c::selector(CONFIGURE));
        let facet = Address::constant("0x00000000000000000000000000000000000000aa");
        let off = calldata(TopUpAction::Off, None, &facet).unwrap();
        assert_eq!(hex0x(&off), c::selector("autoTopUpOff()"));
        assert!(calldata(TopUpAction::Update, None, &facet).is_err());
    }

    #[test]
    fn the_app_keeps_the_recipient_and_end_and_counts_the_remaining_from_what_was_sent() {
        let owner = Address::constant("0x1111111111111111111111111111111111111111");
        let config = limits();
        let chain = TopUpChain {
            routed: 5,
            on: true,
            gas_wallet: Some(config.gas_wallet),
            amount: config.amount,
            below_balance: config.below_balance,
            daily_cap: config.daily_cap,
            weekly_cap: config.weekly_cap,
            total_cap: 10u128.pow(18),
            valid_until: 1_900_000_000,
            sent: 3 * 10u128.pow(17),
            ..TopUpChain::default()
        };
        let edit = AppEdit {
            remaining: 2 * 10u128.pow(17),
            daily_cap: 10u128.pow(17),
            weekly_cap: 2 * 10u128.pow(17),
            below_balance: 10u128.pow(18),
            amount: 5 * 10u128.pow(16),
        };
        let plan = app_top_up_plan(&owner, &chain, &edit, 1_800_000_000).unwrap();
        let signed = plan.config.unwrap();
        assert_eq!((signed.gas_wallet, signed.valid_until, signed.total_cap), (config.gas_wallet, 1_900_000_000, 5 * 10u128.pow(17)));
        assert_eq!(plan.source, TopUpSource::App);
        let off = TopUpChain { gas_wallet: None, on: false, ..chain };
        assert!(app_top_up_plan(&owner, &off, &edit, 1_800_000_000).is_err());
    }

    /// Shared with the Account Service (tests/test_session_keys.py): seed
    /// 0x00..1f attests 0x2222… as 0x1111…'s gas wallet.
    #[test]
    fn the_gas_wallet_attestation_vector_verifies() {
        let mut constants = production();
        constants.attestation_address = Address::constant("0xA9BeE92e6C1d43B162D799883E4401485C9a3334");
        let owner = Address::constant("0x1111111111111111111111111111111111111111");
        let wallet = Address::constant("0x2222222222222222222222222222222222222222");
        let document = json!({
            "version": 1, "chainId": 6714,
            "owner": owner.to_checksum(), "gasWallet": wallet.to_checksum(),
            "signature": "0x09baf12cc139ea86035ff953b130139b3d37a130458e5f726e8d20800a44742c0442b34c86b2c8ab65482146bf327def6e46c143eeb16c433cc2c19e443e20561b",
        });
        verify_gas_wallet_attestation(Some(&document), &owner, &wallet, &constants).unwrap();
        let other = Address::constant("0x3333333333333333333333333333333333333333");
        assert!(verify_gas_wallet_attestation(Some(&document), &owner, &other, &constants).is_err());
        assert!(verify_gas_wallet_attestation(Some(&document), &other, &wallet, &constants).is_err());
        let mut forged = document.clone();
        forged["gasWallet"] = json!(other.to_checksum());
        assert!(verify_gas_wallet_attestation(Some(&forged), &owner, &other, &constants).is_err());
        constants.attestation_address = other;
        assert!(verify_gas_wallet_attestation(Some(&document), &owner, &wallet, &constants).is_err());
    }
}
