//! Auto top-up: a website plan that adds the reviewed `HelixAutoTopUp` facet
//! to the owner's own account (one `diamondCut` with the facet's
//! `autoTopUpConfigure` as initializer), changes its limits, or turns it off.
//!
//! The facet sends a fixed DAI amount from the account to the owner's hosted
//! gas wallet, at most once per interval, at most `perWeek` times in any 7
//! days and at most `totalCap` in all (counting everything already sent), and
//! anyone may trigger it. So the signer checks, before the owner signs:
//!
//! * the call data is exactly the canonical encoding of the declared action
//!   and limits (one cut, action Add, the pinned facet, exactly its five
//!   selectors, the facet as initializer): it is rebuilt here and compared
//!   byte for byte, so nothing the summary does not show can hide in it;
//! * the limits are ones the facet accepts (a transaction that would revert
//!   is never signed), and the total leaves room past what was already sent;
//! * the recipient is the owner's gas wallet as the platform's attestation key
//!   vouches for it (the website alone cannot name another address);
//! * on chain: the facet's code hash, the account delegated to the version 2
//!   Diamond, and the facet routes present (update, off) or absent (enable).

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

/// The reviewed facet on Anubis mainnet (deployed 2026-12-04, bound to DAI).
pub const FACET: &str = "0xBD2aFA323ADb32D4622f35cb405e06631e9f2648";
/// keccak of its runtime code (the DAI address is part of it).
pub const FACET_CODE_HASH: &str = "0x86ba10d140a28c2763424154684f1a265b2d548203185b69e11d2941c1b89801";
/// The website's auto top-up plan schema.
pub const PLAN_SCHEMA: &str = "awake-helix-topup-plan-v1";
/// `autoTopUpConfigure`.
pub const CONFIGURE: &str = "autoTopUpConfigure(address,uint128,uint128,uint32,uint8,uint128,uint48)";
/// The facet's selectors, in the order the cut adds them.
pub const SELECTORS: [&str; 5] = [CONFIGURE, "autoTopUpOff()", "autoTopUp()", "autoTopUpState()", "autoTopUpNextAt()"];
/// The Diamond's owner-only cut.
pub const DIAMOND_CUT: &str = "diamondCut((address,uint8,bytes4[])[],address,bytes)";
/// The Diamond's route lookup.
pub const FACET_ADDRESS: &str = "facetAddress(bytes4)";
/// ERC-7201 slot of the facet's configuration in the owner's storage.
pub const STORAGE_SLOT: &str = "0xc431420b2a9ddb5880f7987b1dfb9b4816821e9fa97ab5d003e9494d40fb0300";
/// The facet's bounds (`HelixAutoTopUp`).
pub const MAX_PER_WEEK: u64 = 8;
/// Shortest interval the facet accepts (1 hour).
pub const MIN_INTERVAL: u64 = 3600;
/// Its rolling window and longest interval (7 days).
pub const WEEK: u64 = 7 * 86400;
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
    /// Shortest wait between two top-ups (seconds).
    pub min_interval: u64,
    /// Most top-ups in any 7 days.
    pub per_week: u64,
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
    /// The limits (enable, update), None to turn off.
    pub config: Option<TopUpConfig>,
    /// The exact call data (0x hex), rebuilt from the action and limits.
    pub data: String,
    /// When the website stops accepting the plan (Unix seconds).
    pub expires_at: u64,
    /// Raw plan.
    pub plan: Value,
}

/// What the owner's account holds now (read from its storage and routes).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopUpChain {
    /// How many of the five selectors route to the pinned facet.
    pub routed: usize,
    /// Whether a configuration is on (a recipient is set).
    pub on: bool,
    /// The current recipient, when on.
    pub gas_wallet: Option<Address>,
    /// DAI sent so far, every configuration included (wei).
    #[serde(serialize_with = "decimal")]
    pub sent: u128,
    /// The current total (wei), 0 when off.
    #[serde(serialize_with = "decimal")]
    pub total_cap: u128,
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
    data.extend_from_slice(&word_u(u128::from(config.min_interval)));
    data.extend_from_slice(&word_u(u128::from(config.per_week)));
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

/// Check the limits the facet would accept (so a signed transaction never reverts).
fn check_config(config: &TopUpConfig, owner: &Address, now: u64) -> Result<()> {
    if config.gas_wallet == *owner || config.gas_wallet == Address::default() {
        return Err(Error::plan("The auto top-up recipient must be the owner's gas wallet, not the account itself."));
    }
    if config.amount == 0 || config.below_balance == 0 {
        return Err(Error::plan("The auto top-up amount and threshold must be above zero."));
    }
    if !(MIN_INTERVAL..=WEEK).contains(&config.min_interval) {
        return Err(Error::plan("The auto top-up interval must be between 1 hour and 7 days."));
    }
    if !(1..=MAX_PER_WEEK).contains(&config.per_week) {
        return Err(Error::plan("The auto top-ups per week must be between 1 and 8."));
    }
    if config.total_cap < config.amount {
        return Err(Error::plan("The auto top-up total is less than one top-up."));
    }
    if config.valid_until <= now || config.valid_until >= 1 << 48 {
        return Err(Error::plan("The auto top-up must end in the future."));
    }
    Ok(())
}

/// Verify an auto top-up plan from the website against the pinned facet.
///
/// The call data must be exactly the one rebuilt from the declared action and
/// limits; the gas wallet must carry the platform's attestation.
pub fn verify_top_up_plan(plan: &Value, constants: &Constants, now: Option<u64>) -> Result<TopUpPlan> {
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
    let config = if action == TopUpAction::Off {
        None
    } else {
        let limits = map.get("config").and_then(Value::as_object).ok_or_else(|| Error::plan("The auto top-up plan has no limits (config)."))?;
        let config = TopUpConfig {
            gas_wallet: address_field(limits.get("gasWallet"), "gasWallet")?,
            amount: wei_field(limits, "amount")?,
            below_balance: wei_field(limits, "belowBalance")?,
            min_interval: int_field(limits, "minInterval")?,
            per_week: int_field(limits, "perWeek")?,
            total_cap: wei_field(limits, "totalCap")?,
            valid_until: int_field(limits, "validUntil")?,
        };
        check_config(&config, &owner, now)?;
        verify_gas_wallet_attestation(map.get("gasWalletAttestation"), &owner, &config.gas_wallet, constants)?;
        Some(config)
    };
    let expected = hex0x(&calldata(action, config.as_ref(), &facet)?);
    let data = map.get("data").map(py_str).unwrap_or_default();
    if data.to_lowercase() != expected {
        return Err(Error::plan(
            "The plan's call data is not exactly the auto top-up it describes; refusing to sign. Get a new plan from the website.",
        ));
    }
    Ok(TopUpPlan { owner, action, config, data: expected, expires_at, plan: plan.clone() })
}

fn storage_word(rpc: &Rpc, owner: &Address, offset: u64) -> Result<U256> {
    let slot = U256::from_str_radix(&STORAGE_SLOT[2..], 16).map_err(|_| Error::flow("Bad storage slot."))? + U256::from(offset);
    quantity(&rpc.call("eth_getStorageAt", json!([owner.to_checksum(), format!("{slot:#x}"), "latest"]))?)
}

fn routed_to(rpc: &Rpc, owner: &Address, signature: &str) -> Result<Address> {
    let mut call = selector_bytes(FACET_ADDRESS).to_vec();
    let mut padded = [0u8; 32];
    padded[..4].copy_from_slice(&selector_bytes(signature));
    call.extend_from_slice(&padded);
    let answer = py_str(&rpc.call("eth_call", json!([{"to": owner.to_checksum(), "data": hex0x(&call)}, "latest"]))?);
    let bytes = hex::decode(answer.trim_start_matches("0x")).map_err(|_| Error::network("Malformed eth_call answer."))?;
    if bytes.is_empty() {
        // No code runs there (an account not delegated): no route.
        return Ok(Address::default());
    }
    if bytes.len() < 32 {
        return Err(Error::network("Malformed facetAddress answer."));
    }
    Ok(address_of(&bytes[12..32]))
}

/// Read the owner's auto top-up: the routes to the pinned facet and the
/// configuration in its storage (readable even before the facet is added).
pub fn read_chain(rpc: &Rpc, owner: &Address, constants: &Constants) -> Result<TopUpChain> {
    let mut routed = 0;
    for signature in SELECTORS {
        if routed_to(rpc, owner, signature)? == constants.auto_top_up {
            routed += 1;
        }
    }
    let first = storage_word(rpc, owner, 0)?.to_be_bytes::<32>();
    let wallet = address_of(&first[12..32]);
    let totals = storage_word(rpc, owner, 2)?.to_be_bytes::<32>();
    let total_cap = u128::from_be_bytes(totals[16..32].try_into().unwrap_or_default());
    let sent = u128::from_be_bytes(totals[..16].try_into().unwrap_or_default());
    let on = wallet != Address::default();
    Ok(TopUpChain { routed, on, gas_wallet: on.then_some(wallet), sent, total_cap })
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

/// Refuse what the account's current state would make revert or mislead.
pub fn check_against_chain(plan: &TopUpPlan, state: &AccountState, chain: &TopUpChain) -> Result<()> {
    if state.kind != AccountKind::V2 {
        return Err(Error::coded(
            ErrorKind::Flow,
            crate::msg!(
                "topup.notConnected",
                "Auto top-up works on an account connected to Anubis Automation (version 2). Authorize a bot first, then turn auto top-up on."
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
            return Err(Error::coded(
                ErrorKind::Flow,
                crate::msg!("topup.notAdded", "Auto top-up is not added to this account yet; get a plan that turns it on."),
            ));
        }
        _ => {}
    }
    if let Some(config) = &plan.config {
        if u128::MAX - chain.sent < config.amount || config.total_cap < chain.sent + config.amount {
            return Err(Error::coded(
                ErrorKind::Flow,
                crate::msg!(
                    "topup.noRoom",
                    "The new total {total} leaves no room for one more top-up: {sent} were already sent. Get a new plan from the website.",
                    total = crate::summary::dai(&U256::from(config.total_cap)),
                    sent = crate::summary::dai(&U256::from(chain.sent))
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::production;

    /// The canary's diamondCut on mainnet (tx 0x21d596e8…, 2026-12-04),
    /// encoded by web3.py: the signer must rebuild it byte for byte.
    const CANARY_CUT: [&str; 16] = [
        "0x1f931c1c00000000000000000000000000000000000000000000000000000000000000600000000000000000000000",
        "00bd2afa323adb32d4622f35cb405e06631e9f2648000000000000000000000000000000000000000000000000000000",
        "00000001c000000000000000000000000000000000000000000000000000000000000000010000000000000000000000",
        "000000000000000000000000000000000000000020000000000000000000000000bd2afa323adb32d4622f35cb405e06",
        "631e9f264800000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "000000000000000000000000000000000000000060000000000000000000000000000000000000000000000000000000",
        "00000000050e368cc9000000000000000000000000000000000000000000000000000000005c8b366100000000000000",
        "000000000000000000000000000000000000000000cf2de3770000000000000000000000000000000000000000000000",
        "0000000000f62bc110000000000000000000000000000000000000000000000000000000009dc3d75900000000000000",
        "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "00000000e40e368cc9000000000000000000000000dbef1ff794dbc26699b3fbc6de29ec37a915635e00000000000000",
        "000000000000000000000000000000000000b1a2bc2ec500000000000000000000000000000000000000000000000000",
        "000de0b6b3a76400000000000000000000000000000000000000000000000000000000000000000e1000000000000000",
        "000000000000000000000000000000000000000000000000020000000000000000000000000000000000000000000000",
        "00016345785d8a0000000000000000000000000000000000000000000000000000000000006b1560c700000000000000",
        "000000000000000000000000000000000000000000",
    ];

    fn canary() -> TopUpConfig {
        TopUpConfig {
            gas_wallet: Address::constant("0xDbef1FF794dbc26699B3fbc6DE29EC37a915635E"),
            amount: 5 * 10u128.pow(16),
            below_balance: 10u128.pow(18),
            min_interval: 3600,
            per_week: 2,
            total_cap: 10u128.pow(17),
            valid_until: 1_796_563_143,
        }
    }

    #[test]
    fn the_cut_matches_the_canary_transaction_byte_for_byte() {
        let expected = CANARY_CUT.concat();
        assert_eq!(hex0x(&enable_calldata(&Address::constant(FACET), &canary())), expected);
        assert_eq!(c::selector(DIAMOND_CUT), "0x1f931c1c");
    }

    #[test]
    fn update_and_off_are_the_plain_calls() {
        let update = configure_calldata(&canary());
        assert_eq!(update.len(), 4 + 7 * 32);
        assert_eq!(hex0x(&update[..4]), c::selector(CONFIGURE));
        let off = calldata(TopUpAction::Off, None, &Address::constant(FACET)).unwrap();
        assert_eq!(hex0x(&off), c::selector("autoTopUpOff()"));
        assert!(calldata(TopUpAction::Update, None, &Address::constant(FACET)).is_err());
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
