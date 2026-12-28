//! Verify website grant and revoke plans against the pinned constants.
//!
//! Nothing in a plan is trusted: the calldata is decoded here, every field is
//! checked against the constants, the decoded values (not the website's
//! preview) are what the summary shows, and the calldata must re-encode byte
//! for byte. A grant's session key differs per bot, so the plan carries the
//! platform's EIP-712 attestation of it, recomputed here from the decoded
//! calldata and checked against the pinned attestation address.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use ruint::aliases::U256;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::abi::{decode_install, encode_install, RawRule};
use crate::address::{hex0x, keccak, same, Address};
use crate::constants::{self as c, Constants, GrantKind};
use crate::error::{Error, ErrorKind, Result};
use crate::pyfmt::{py_repr, py_str, shifted_plain};

/// One decoded Helix7702Account policy rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    /// RuleKind.
    pub kind: u8,
    /// Called contract.
    pub target: Address,
    /// Input token (swaps) or zero.
    pub token_in: Address,
    /// Spender (approve), output token (swaps) or zero.
    pub counterparty: Address,
    /// Per-call cap in base units.
    #[serde(serialize_with = "u256_string")]
    pub max_amount: U256,
    /// Secondary cap (activation DAI) in base units.
    #[serde(serialize_with = "u256_string")]
    pub max_secondary: U256,
    /// Per-UTC-day cap in base units.
    #[serde(serialize_with = "u256_string")]
    pub max_daily: U256,
    /// Swap price floor scaled by 1e18.
    #[serde(serialize_with = "u256_string")]
    pub min_out_per_in_wad: U256,
    /// Seconds.
    pub max_deadline_delay: u64,
}

fn u256_string<S: serde::Serializer>(value: &U256, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

impl Rule {
    /// The method name this rule permits (names repeat across kinds:
    /// participate 1/10, activate 5/11, claim 14/18; see [`Rule::label`]).
    pub fn method(&self) -> &'static str {
        let signature = c::RULE_METHODS[self.kind as usize];
        &signature[..signature.find('(').unwrap_or(signature.len())]
    }

    /// The method name, with the kind for a kind after version 1's
    /// (``participate``, ``participate (kind 10)``): unambiguous in messages.
    pub fn label(&self) -> String {
        if self.is_later() {
            format!("{} (kind {})", self.method(), self.kind)
        } else {
            self.method().to_string()
        }
    }

    /// Whether this is an Origin kind (10-26, version 2 and later accounts).
    pub fn is_origin(&self) -> bool {
        (c::FIRST_VERSION_2_KIND..c::FIRST_VERSION_3_KIND).contains(&self.kind)
    }

    /// Whether this kind was added after version 1 (10 and up): its rule
    /// names no token and no counterparty.
    pub fn is_later(&self) -> bool {
        self.kind >= c::FIRST_VERSION_2_KIND
    }

    /// Whether the caps count calls (maxAmount 1, maxDaily calls per UTC day).
    pub fn is_counted(&self) -> bool {
        c::COUNTED_KINDS.contains(&self.kind)
    }

    /// The primary amount's unit and decimals (``helix_runtime/rule_kinds.py``):
    /// fixed per kind, or the token's for kinds 0 (the approved token), 3 and
    /// 4 (the input token).
    pub fn unit(&self) -> (&'static str, u32) {
        if let Some((Some(unit), decimals)) = c::RULE_UNITS.get(self.kind as usize) {
            return (unit, *decimals);
        }
        let token = if self.kind == 0 {
            self.target
        } else if [3, 4].contains(&self.kind) {
            self.token_in
        } else {
            Address::ZERO
        };
        if token == Address::constant(c::LGNS) {
            return ("LGNS", 9);
        }
        if token == Address::constant(c::AILGNS) {
            return ("aiLGNS", 18);
        }
        ("DAI", 18)
    }

    /// For the floor kinds (``SWAP_KINDS``): the floor's input and output
    /// tokens. A swap names them in the rule; New Turbo participate pays DAI
    /// for at least the floor in LGNS, activate gets back at least the floor
    /// in DAI per DAI paid, and sell pays LGNS for at least the floor in DAI.
    /// The aiLGNS burn pays aiLGNS for at least the floor in Power, which is
    /// no token: its output is the PowerLedger that records it (18 decimals).
    pub fn floor_tokens(&self) -> Option<(Address, Address)> {
        let (dai, lgns) = (Address::constant(c::DAI), Address::constant(c::LGNS));
        match self.kind {
            3 | 4 => Some((self.token_in, self.counterparty)),
            10 => Some((dai, lgns)),
            11 => Some((dai, dai)),
            12 => Some((lgns, dai)),
            27 => Some((Address::constant(c::AILGNS), Address::constant(c::LEDGER))),
            _ => None,
        }
    }
}

/// A verified ``installPolicyGrant`` plan.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantPlan {
    /// Owner EOA (also the call target).
    pub owner: Address,
    /// Lowercase bytes32.
    pub grant_id: String,
    /// Session key.
    pub session_key: Address,
    /// The grant's bot UUID.
    pub bot_id: String,
    /// Unix seconds.
    pub valid_after: u64,
    /// Unix seconds.
    pub valid_until: u64,
    /// Total UserOperations allowed.
    pub remaining_calls: u64,
    /// Decoded rules.
    pub rules: Vec<Rule>,
    /// Exact lowercase calldata to send.
    pub data: String,
    /// Pinned delegate the plan names: the version 2 or version 3 Diamond.
    pub implementation: Address,
    /// Raw plan (script name, bounds, customization).
    pub plan: Value,
}

/// A verified bundle: several bots' grants the owner confirms once; each is
/// installed by its own transaction, in order; then (schema 2) each old grant
/// it revokes, one transaction each.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundlePlan {
    /// Owner EOA of every grant.
    pub owner: Address,
    /// Pinned delegate of every grant: the version 2 or version 3 Diamond.
    pub implementation: Address,
    /// The grants, each verified like a single grant plan.
    pub items: Vec<GrantPlan>,
    /// The old grants revoked once every grant is installed (a bot's settings
    /// changed: its new grant first, then its old one), each verified like a
    /// single revoke plan; empty for a schema 1 bundle.
    pub revokes: Vec<RevokePlan>,
    /// The expiry every grant shares (Unix seconds).
    pub valid_until: u64,
    /// Raw plan.
    pub plan: Value,
}

/// A verified ``revokePolicyGrant`` / ``revokeGrant`` self-call.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokePlan {
    /// Owner EOA (also the call target).
    pub owner: Address,
    /// Lowercase bytes32.
    pub grant_id: String,
    /// ``policy`` or ``session``.
    pub grant_kind: GrantKind,
    /// Exact calldata.
    pub data: String,
    /// Pinned delegate the account uses for the revocation: the Diamond the
    /// plan names (version 1 or 2), else the version 2 Diamond; set to the
    /// wallet's own Diamond once its delegation was read on chain.
    pub implementation: Address,
    /// The Diamond the website's plan named, if any (it must be the wallet's).
    #[serde(skip)]
    pub named_implementation: Option<Address>,
    /// Raw plan, or ``{}`` for an offline revoke.
    pub plan: Value,
}

/// A verified restore plan: re-delegate the owner's account to the pinned
/// version 2 Diamond with a type-4 self-call that has no data and no value
/// (the Diamond's ``receive`` accepts it). Only the delegation changes: the
/// grants stored in the account act again.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePlan {
    /// Owner EOA (also the call target).
    pub owner: Address,
    /// The pinned version 2 Diamond (the plan must name exactly it).
    pub implementation: Address,
    /// The call data: always ``0x``.
    pub data: String,
    /// When the website stops accepting the plan (Unix seconds).
    pub expires_at: u64,
    /// Raw plan.
    pub plan: Value,
}

/// Python ``value == number`` for a JSON value (``True == 1``, ``6714.0 == 6714``).
pub fn py_int_eq(value: &Value, number: u64) -> bool {
    match value {
        Value::Bool(flag) => (*flag as u64) == number,
        Value::Number(n) => {
            if let Some(int) = n.as_u64() {
                int == number
            } else if n.as_i64().is_some() {
                false
            } else {
                n.as_f64().map(|float| float == number as f64 && float.fract() == 0.0).unwrap_or(false)
            }
        }
        _ => false,
    }
}

fn is_hex_data(text: &str) -> bool {
    text.strip_prefix("0x").map(|rest| rest.len() % 2 == 0 && rest.bytes().all(|byte| byte.is_ascii_hexdigit())).unwrap_or(false)
}

fn is_bytes32(text: &str) -> bool {
    text.len() == 66 && text.starts_with("0x") && text[2..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// ``^[A-Za-z0-9_-]{22,128}$``.
pub fn is_token(text: &str) -> bool {
    (22..=128).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn is_signature(text: &str) -> bool {
    text.len() == 132 && text.starts_with("0x") && text[2..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn field_address(value: Option<&Value>, field: &str) -> Result<Address> {
    match value {
        Some(Value::String(text)) => Address::parse(text),
        _ => None,
    }
    .ok_or_else(|| Error::plan(format!("Plan field {field} is not an address.")))
}

fn get<'a>(plan: &'a Map<String, Value>, key: &str) -> &'a Value {
    plan.get(key).unwrap_or(&Value::Null)
}

/// Canonical UUID text of 16 bytes.
pub fn uuid_text(bytes: &[u8; 16]) -> String {
    let hex = hex::encode(bytes);
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

fn common<'a>(plan: &'a Value, kind: &str, constants: &Constants) -> Result<(&'a Map<String, Value>, Address)> {
    let map = plan.as_object().ok_or_else(|| Error::plan("Plan is not a JSON object."))?;
    let shown = get(map, "kind");
    if shown.as_str() != Some(kind) {
        return Err(Error::plan(format!("This is a {} plan, not a '{kind}' plan.", py_repr(shown))));
    }
    let schema = get(map, "schema");
    let accepted: &[&str] = if kind == "grant" { &[c::PLAN_SCHEMA] } else { &c::REVOKE_PLAN_SCHEMAS };
    if !schema.as_str().map(|text| accepted.contains(&text)).unwrap_or(false) {
        return Err(Error::plan(format!(
            "Unsupported plan schema {}; update the signer from the website and create a new plan on the dashboard.",
            py_repr(schema)
        )));
    }
    let chain = get(map, "chainId");
    if !py_int_eq(chain, constants.chain_id) || chain.is_boolean() {
        return Err(Error::plan(format!(
            "Wrong chain {}: only Anubis Chain {} is supported.",
            py_repr(chain),
            constants.chain_id
        )));
    }
    let owner = field_address(map.get("owner"), "owner")?;
    if field_address(map.get("to"), "to")? != owner {
        return Err(Error::plan("The call target is not the owner's own address."));
    }
    let value_ok = match map.get("value") {
        None => true,
        Some(Value::String(text)) => ["0x0", "0x", "0"].contains(&text.as_str()),
        Some(Value::Bool(flag)) => !flag,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(_) => false,
    };
    if !value_ok {
        return Err(Error::plan("The plan moves native value; Anubis transactions must have value 0."));
    }
    let implementation = get(map, "implementation");
    if !implementation.is_null() {
        // A grant installs only with the version 2 or version 3 Diamond (a wallet
        // on an older one is re-delegated by the grant's transaction); a revocation
        // may name any reviewed Diamond, and must name the one the wallet uses
        // (checked on chain).
        let named = field_address(Some(implementation), "implementation")?;
        let v1 = constants.implementation_v1;
        if kind == "grant" && constants.version_of(&named) == Some(1) {
            return Err(Error::plan(format!(
                "Wrong delegate {}: that is the version 1 Helix7702 Diamond; a grant installs only with the version 2 Diamond {} (a wallet on version 1 moves to it in the same transaction).",
                py_str(implementation),
                constants.implementation
            )));
        }
        let accepted = if kind == "grant" { constants.installs(&named) } else { constants.version_of(&named).is_some() };
        if !accepted {
            let accepted = if kind == "grant" || v1 == constants.implementation {
                constants.install_names()
            } else {
                format!("{} or {v1}", constants.install_names())
            };
            return Err(Error::plan(format!(
                "Wrong delegate {}: only Helix7702 implementation {accepted} is accepted.",
                py_str(implementation)
            )));
        }
    }
    match map.get("data") {
        Some(Value::String(data)) if is_hex_data(data) && data.len() >= 10 => {}
        _ => return Err(Error::plan("Plan calldata is not hex.")),
    }
    Ok((map, owner))
}

/// Check one decoded rule against the allow-list and the bounds the account
/// contract applies to its kind (Helix7702AccountV2 and V3
/// ``_checkPolicyCall``, ``_checkOriginCall``, ``_checkSwap``), so the owner never grants a rule
/// whose calls the contract would refuse or that is looser than it shows.
fn check_rule(raw: &RawRule) -> Result<Rule> {
    let kind = raw.kind;
    let allowed = c::allowed_for(kind).ok_or_else(|| Error::plan(format!("Unknown rule kind {kind}.")))?;
    let rule = Rule {
        kind,
        target: raw.target,
        token_in: raw.token_in,
        counterparty: raw.counterparty,
        max_amount: raw.max_amount,
        max_secondary: raw.max_secondary,
        max_daily: raw.max_daily,
        min_out_per_in_wad: raw.min_out_per_in_wad,
        max_deadline_delay: raw.max_deadline_delay,
    };
    let listed = allowed.iter().any(|(target, token_in, counterparty)| {
        Address::constant(target) == rule.target
            && Address::constant(token_in) == rule.token_in
            && Address::constant(counterparty) == rule.counterparty
    });
    let method = rule.label();
    if !listed {
        let target = rule.target.to_checksum();
        let name = match c::contract_name(&target) {
            "" => target,
            name => name.to_string(),
        };
        let list = if rule.is_origin() { "Origin" } else { "HELIX" };
        return Err(Error::plan(format!(
            "Rule {method} on {name} (tokenIn {}, counterparty {}) is not on the {list} allow-list.",
            rule.token_in, rule.counterparty
        )));
    }
    if rule.is_later() && (!rule.token_in.is_zero() || !rule.counterparty.is_zero()) {
        // Implied by the allow-list; kept so a later table change cannot loosen it.
        return Err(Error::plan(format!("Rule {method} names a token or counterparty; Origin rules name neither.")));
    }
    if raw.usage_day != 0 || !raw.used_today.is_zero() {
        return Err(Error::plan("A rule arrives with non-zero usage counters."));
    }
    if rule.max_amount.is_zero() || rule.max_daily < rule.max_amount {
        return Err(Error::plan(format!("Rule {method} has an invalid per-call or daily cap.")));
    }
    if rule.is_counted() && rule.max_amount != U256::from(1) {
        return Err(Error::plan(format!(
            "Rule {method} counts calls: its per-call cap must be 1 and its daily cap the number of calls per UTC day."
        )));
    }
    let swap = c::SWAP_KINDS.contains(&kind);
    if swap && rule.min_out_per_in_wad.is_zero() {
        return Err(Error::plan(if rule.is_later() {
            format!("Rule {method} has no price floor.")
        } else {
            format!("Swap rule {method} has no price floor.")
        }));
    }
    if !swap && !rule.min_out_per_in_wad.is_zero() {
        return Err(Error::plan(format!("Rule {method} carries an unexpected price field.")));
    }
    if c::DEADLINE_KINDS.contains(&kind) {
        if !(0 < rule.max_deadline_delay && rule.max_deadline_delay <= c::MAX_DEADLINE_DELAY_SECONDS) {
            return Err(Error::plan(format!("Rule {method} has an unbounded deadline.")));
        }
    } else if rule.max_deadline_delay != 0 {
        return Err(Error::plan(format!("Rule {method} carries an unexpected deadline field.")));
    }
    let secondary = c::SECONDARY_KINDS.contains(&kind);
    if !secondary && !rule.max_secondary.is_zero() {
        return Err(Error::plan(format!("Rule {method} carries an unexpected secondary cap.")));
    }
    if secondary && rule.max_secondary.is_zero() {
        return Err(Error::plan(if rule.is_origin() {
            format!("Activation rule {method} has no DAI cap.")
        } else {
            "Activation rule has no DAI cap.".to_string()
        }));
    }
    Ok(rule)
}

fn word_u64(value: u64) -> [u8; 32] {
    U256::from(value).to_be_bytes::<32>()
}

/// The EIP-712 digest a session key attestation signs:
/// domain ``{name: "Anubis Automation Session Key Attestation", version: "1", chainId}``,
/// ``SessionKeyAttestation(uint256 version,uint256 chainId,address owner,bytes16 botId,address sessionKey)``.
pub fn attestation_digest(chain_id: u64, owner: &Address, bot: &[u8; 16], session_key: &Address) -> [u8; 32] {
    let domain_type = keccak(b"EIP712Domain(string name,string version,uint256 chainId)");
    let mut domain = Vec::with_capacity(128);
    domain.extend_from_slice(&domain_type);
    domain.extend_from_slice(&keccak(c::ATTESTATION_NAME.as_bytes()));
    domain.extend_from_slice(&keccak(c::ATTESTATION_DOMAIN_VERSION.as_bytes()));
    domain.extend_from_slice(&word_u64(chain_id));
    let domain = keccak(&domain);
    let struct_type =
        keccak(b"SessionKeyAttestation(uint256 version,uint256 chainId,address owner,bytes16 botId,address sessionKey)");
    let mut message = Vec::with_capacity(192);
    message.extend_from_slice(&struct_type);
    message.extend_from_slice(&word_u64(c::ATTESTATION_VERSION));
    message.extend_from_slice(&word_u64(chain_id));
    message.extend_from_slice(&owner.word());
    let mut bot_word = [0u8; 32];
    bot_word[..16].copy_from_slice(bot);
    message.extend_from_slice(&bot_word);
    message.extend_from_slice(&session_key.word());
    let message = keccak(&message);
    let mut digest = Vec::with_capacity(66);
    digest.extend_from_slice(b"\x19\x01");
    digest.extend_from_slice(&domain);
    digest.extend_from_slice(&message);
    keccak(&digest)
}

const ATTESTATION_FIELDS: [&str; 6] = ["version", "chainId", "owner", "botId", "sessionKey", "signature"];

/// Prove that the platform attested this exact session key.
///
/// The signature is checked over the values decoded from the calldata, so a
/// document naming anything else cannot verify; the explicit field checks only
/// make the refusal readable.
pub fn verify_attestation(
    attestation: Option<&Value>,
    owner: &Address,
    bot: &[u8; 16],
    session_key: &Address,
    constants: &Constants,
) -> Result<()> {
    let document = match attestation {
        Some(Value::Object(map)) => map,
        _ => return Err(Error::plan("Plan has no platform attestation for its session key.")),
    };
    let keys: HashSet<&str> = document.keys().map(String::as_str).collect();
    if keys != ATTESTATION_FIELDS.iter().copied().collect() {
        return Err(Error::plan("The session key attestation has the wrong fields."));
    }
    let version = &document["version"];
    if version.is_boolean() || !py_int_eq(version, c::ATTESTATION_VERSION) {
        return Err(Error::plan(format!("Unsupported session key attestation version {}.", py_repr(version))));
    }
    let chain = &document["chainId"];
    if chain.is_boolean() || !py_int_eq(chain, constants.chain_id) {
        return Err(Error::plan(format!(
            "The session key attestation is for chain {}, not {}.",
            py_repr(chain),
            constants.chain_id
        )));
    }
    if field_address(document.get("owner"), "attestation owner")? != *owner {
        return Err(Error::plan("The session key attestation is for another owner."));
    }
    if document["botId"].as_str() != Some(uuid_text(bot).as_str()) {
        return Err(Error::plan("The session key attestation is for another bot."));
    }
    if field_address(document.get("sessionKey"), "attestation sessionKey")? != *session_key {
        return Err(Error::plan("The session key attestation names another session key."));
    }
    let signature = match &document["signature"] {
        Value::String(text) if is_signature(text) => text,
        _ => return Err(Error::plan("The session key attestation signature is malformed.")),
    };
    if constants.attestation_address == Address::constant(c::ATTESTATION_PLACEHOLDER) {
        return Err(Error::plan(
            "This signer build has no platform attestation address and cannot sign grants; update the signer from the website.",
        ));
    }
    let mut bytes = [0u8; 65];
    hex::decode_to_slice(&signature[2..], &mut bytes).map_err(|_| Error::plan("The session key attestation signature is malformed."))?;
    let digest = attestation_digest(constants.chain_id, owner, bot, session_key);
    let signer = crate::secp::recover_65(&digest, &bytes)
        .ok_or_else(|| Error::plan("The session key attestation signature is invalid."))?;
    if signer != constants.attestation_address {
        return Err(Error::plan(format!(
            "The session key attestation was signed by {signer}, not by the platform key {}.",
            constants.attestation_address
        )));
    }
    Ok(())
}

/// Seconds since the Unix epoch on this computer.
pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

/// Verify an ``installPolicyGrant`` plan completely.
///
/// ``now``: Unix time for the expiry bounds (chain time when known,
/// otherwise this computer's clock).
pub fn verify_grant_plan(plan: &Value, constants: &Constants, now: Option<u64>) -> Result<GrantPlan> {
    let (map, owner) = common(plan, "grant", constants)?;
    if get(map, "implementation").is_null() {
        return Err(Error::plan("Plan names no delegate implementation."));
    }
    let implementation = field_address(map.get("implementation"), "implementation")?;
    let data = map["data"].as_str().unwrap_or_default().to_lowercase();
    let selector = c::install_selector();
    if !data.starts_with(&selector) {
        return Err(Error::plan(format!(
            "Wrong method selector {}: only installPolicyGrant ({selector}) is signed.",
            &data[..10.min(data.len())]
        )));
    }
    let body = hex::decode(&data[10..]).map_err(|_| Error::plan("Plan calldata is not hex."))?;
    let call = decode_install(&body).map_err(|_| Error::plan("installPolicyGrant calldata does not decode."))?;
    if encode_install(&call) != body {
        return Err(Error::plan("installPolicyGrant calldata is not canonically encoded."));
    }
    let grant_hex = hex0x(&call.grant_id);
    if call.grant_id == [0u8; 32] {
        return Err(Error::plan("Grant ID is zero."));
    }
    let shown_grant = map.get("grantId").map(py_str).unwrap_or_default();
    if shown_grant.to_lowercase() != grant_hex {
        return Err(Error::plan("Plan grantId does not match the calldata."));
    }
    let session_key = call.key;
    let shown_key = map.get("sessionKey").map(py_str).unwrap_or_default();
    if !same(&shown_key, &session_key.to_checksum()) {
        return Err(Error::plan("Plan sessionKey does not match the calldata."));
    }
    if session_key.is_zero() {
        return Err(Error::plan("Grant has no session key."));
    }
    if session_key == constants.legacy_session_key {
        return Err(Error::plan(format!(
            "Wrong session key {session_key}: the former shared hosted key is no longer accepted for new grants; every bot has its own key."
        )));
    }
    if call.bot == [0u8; 16] {
        return Err(Error::plan("Grant has no bot ID."));
    }
    verify_attestation(map.get("sessionKeyAttestation"), &owner, &call.bot, &session_key, constants)?;
    let current = now.unwrap_or_else(unix_now) as i128;
    let (valid_after, valid_until, calls) = (call.valid_after, call.valid_until, call.remaining_calls);
    if valid_until <= valid_after {
        return Err(Error::plan("Grant ends before it starts."));
    }
    let left = valid_until as i128 - current;
    if left > c::MAX_VALIDITY_SECONDS as i128 {
        return Err(Error::plan(format!(
            "Grant lasts too long: it ends {left} s from now; the maximum is {} s ({} days).",
            c::MAX_VALIDITY_SECONDS,
            c::MAX_GRANT_DAYS
        )));
    }
    if left < c::MIN_REMAINING_SECONDS as i128 {
        return Err(Error::plan("Grant is expired or about to expire."));
    }
    if valid_after as i128 - current > c::MAX_START_DELAY_SECONDS as i128 {
        return Err(Error::plan("Grant starts in the future."));
    }
    if !py_int_eq(get(map, "validUntil"), valid_until) {
        return Err(Error::plan("Plan validUntil does not match the calldata."));
    }
    if !(0 < calls && calls <= c::MAX_CALLS) {
        return Err(Error::plan(format!("Grant allows {calls} calls; the maximum is {}.", c::MAX_CALLS)));
    }
    if let Some(shown) = map.get("remainingCalls") {
        if !py_int_eq(shown, calls) {
            return Err(Error::plan("Plan remainingCalls does not match the calldata."));
        }
    }
    if call.rules.is_empty() || call.rules.len() > c::MAX_RULES {
        return Err(Error::plan(format!("Grant has {} rules; 1 to {} are allowed.", call.rules.len(), c::MAX_RULES)));
    }
    let rules = call.rules.iter().map(check_rule).collect::<Result<Vec<Rule>>>()?;
    if let Some(rule) = rules.iter().find(|rule| rule.kind >= c::FIRST_VERSION_3_KIND) {
        if constants.implementation_v3 != Some(implementation) {
            return Err(Error::plan(format!("Rule {} needs the version 3 Diamond, and the plan names {implementation}.", rule.label())));
        }
    }
    let mut keys = HashSet::new();
    for rule in &rules {
        let spender = if rule.kind == 0 { rule.counterparty.to_lower() } else { String::new() };
        if !keys.insert((rule.target, rule.kind, spender)) {
            return Err(Error::plan("Grant repeats a rule."));
        }
    }
    let preview_error = || Error::plan("The website's rule preview does not match the calldata.");
    let preview = match map.get("rules") {
        Some(Value::Array(items)) if items.len() == rules.len() => items,
        _ => return Err(preview_error()),
    };
    for (shown, rule) in preview.iter().zip(&rules) {
        let shown = shown.as_object().ok_or_else(preview_error)?;
        let target = shown.get("target").map(py_str).unwrap_or_default();
        let counterparty = shown.get("counterparty").map(py_str).unwrap_or_default();
        // Method names repeat across kinds (participate 1/10, activate 5/11,
        // claim 14/18): a preview is matched by its kind and target as well. An
        // later kind's preview must name its kind; for kinds 0-9 it is checked
        // when present.
        let kind_matches = match shown.get("kind") {
            Some(value) => !value.is_boolean() && py_int_eq(value, rule.kind as u64),
            None => !rule.is_later(),
        };
        if shown.get("method").and_then(Value::as_str) != Some(rule.method())
            || !kind_matches
            || !same(&target, &rule.target.to_checksum())
            || !same(&counterparty, &rule.counterparty.to_checksum())
        {
            return Err(preview_error());
        }
    }
    Ok(GrantPlan {
        owner,
        grant_id: grant_hex,
        session_key,
        bot_id: uuid_text(&call.bot),
        valid_after,
        valid_until,
        remaining_calls: calls,
        rules,
        data,
        implementation,
        plan: plan.clone(),
    })
}

/// Verify a bundle completely: its schema and kind, chain, owner and
/// delegate; then every item exactly as a single grant plan
/// ([`verify_grant_plan`]), all for that owner, with distinct grant IDs and
/// bots, and one shared expiry (the owner chooses one length for all).
///
/// Schema 2 ([`c::BUNDLE_PLAN_SCHEMA_2`]) also lists the old grants to revoke
/// after the grants (``revokes``, 0 to [`c::MAX_BUNDLE_ITEMS`]): each exactly
/// as a single revoke plan ([`verify_revoke_plan`]), for the same owner, none
/// of them a grant the bundle installs, none twice. A schema 1 bundle revokes
/// nothing.
pub fn verify_bundle_plan(plan: &Value, constants: &Constants, now: Option<u64>) -> Result<BundlePlan> {
    let map = plan.as_object().ok_or_else(|| Error::plan("Plan is not a JSON object."))?;
    let shown = get(map, "kind");
    if shown.as_str() != Some("bundle") {
        return Err(Error::plan(format!("This is a {} plan, not a 'bundle' plan.", py_repr(shown))));
    }
    let schema = get(map, "schema");
    let revokes_grants = match schema.as_str() {
        Some(c::BUNDLE_PLAN_SCHEMA) => false,
        Some(c::BUNDLE_PLAN_SCHEMA_2) => true,
        _ => {
            return Err(Error::plan(format!(
                "Unsupported plan schema {}; update the signer from the website and create a new plan on the dashboard.",
                py_repr(schema)
            )))
        }
    };
    let chain = get(map, "chainId");
    if !py_int_eq(chain, constants.chain_id) || chain.is_boolean() {
        return Err(Error::plan(format!("Wrong chain {}: only Anubis Chain {} is supported.", py_repr(chain), constants.chain_id)));
    }
    let owner = field_address(map.get("owner"), "owner")?;
    let implementation = field_address(map.get("implementation"), "implementation")?;
    if !constants.installs(&implementation) {
        return Err(Error::plan(format!(
            "Wrong delegate {implementation}: a grant installs only with the version 2 Diamond {}.",
            constants.install_names()
        )));
    }
    let raw_items = match map.get("items") {
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= c::MAX_BUNDLE_ITEMS => items,
        _ => {
            return Err(Error::plan(format!("A bundle holds 1 to {} grants.", c::MAX_BUNDLE_ITEMS)));
        }
    };
    let total = raw_items.len();
    let mut items = Vec::with_capacity(total);
    for (index, raw) in raw_items.iter().enumerate() {
        let item = verify_grant_plan(raw, constants, now)
            .map_err(|error| Error::plan(format!("Grant {} of {total}: {}", index + 1, error.message())))?;
        if item.owner != owner {
            return Err(Error::plan(format!("Grant {} of {total} is for another owner.", index + 1)));
        }
        if item.implementation != implementation {
            return Err(Error::plan(format!("Grant {} of {total} names another delegate than the bundle.", index + 1)));
        }
        items.push(item);
    }
    let mut grants = HashSet::new();
    let mut bots = HashSet::new();
    for item in &items {
        if !grants.insert(item.grant_id.clone()) || !bots.insert(item.bot_id.clone()) {
            return Err(Error::plan("The bundle repeats a grant or a bot."));
        }
    }
    let valid_until = items[0].valid_until;
    if items.iter().any(|item| item.valid_until != valid_until) {
        return Err(Error::plan("The bundle's grants do not all end at the same time."));
    }
    let revokes = if revokes_grants {
        verify_bundle_revokes(map.get("revokes"), &owner, &grants, constants)?
    } else if map.contains_key("revokes") {
        return Err(Error::plan(format!(
            "A {} bundle cannot revoke grants (revokes); only a {} bundle can.",
            c::BUNDLE_PLAN_SCHEMA,
            c::BUNDLE_PLAN_SCHEMA_2
        )));
    } else {
        Vec::new()
    };
    Ok(BundlePlan { owner, implementation, items, revokes, valid_until, plan: plan.clone() })
}

/// A schema 2 bundle's revocations: each verified like a single revoke plan,
/// for the bundle's owner, never a grant the bundle installs (``grants``),
/// never one grant twice.
fn verify_bundle_revokes(raw: Option<&Value>, owner: &Address, grants: &HashSet<String>, constants: &Constants) -> Result<Vec<RevokePlan>> {
    let raw_revokes = match raw {
        Some(Value::Array(items)) if items.len() <= c::MAX_BUNDLE_ITEMS => items,
        _ => return Err(Error::plan(format!("A bundle revokes 0 to {} grants (revokes).", c::MAX_BUNDLE_ITEMS))),
    };
    let total = raw_revokes.len();
    let mut revoked = HashSet::new();
    let mut revokes = Vec::with_capacity(total);
    for (index, raw) in raw_revokes.iter().enumerate() {
        let revoke = verify_revoke_plan(raw, constants)
            .map_err(|error| Error::plan(format!("Revocation {} of {total}: {}", index + 1, error.message())))?;
        if revoke.owner != *owner {
            return Err(Error::plan(format!("Revocation {} of {total} is for another owner.", index + 1)));
        }
        if grants.contains(&revoke.grant_id) {
            return Err(Error::plan(format!("Revocation {} of {total} revokes a grant this bundle installs.", index + 1)));
        }
        if !revoked.insert(revoke.grant_id.clone()) {
            return Err(Error::plan("The bundle revokes a grant twice."));
        }
        revokes.push(revoke);
    }
    Ok(revokes)
}

/// Unix seconds of an ISO 8601 / RFC 3339 time (``2026-12-02T08:15:00.123456+00:00``,
/// ``...Z``); a time without an offset is read as UTC.
pub fn iso_seconds(text: &str) -> Option<u64> {
    let text = text.trim();
    let moment = match text.parse::<jiff::Timestamp>() {
        Ok(moment) => moment,
        Err(_) => text.parse::<jiff::civil::DateTime>().ok()?.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp(),
    };
    u64::try_from(moment.as_second()).ok()
}

/// Verify a website restore plan completely: schema and kind, chain, the
/// owner calls itself (``to`` is the owner) with no data and no value, the
/// delegate is exactly the pinned version 2 Diamond, and the plan has not
/// expired (``now``: chain time when known, otherwise this computer's clock).
pub fn verify_restore_plan(plan: &Value, constants: &Constants, now: Option<u64>) -> Result<RestorePlan> {
    let map = plan.as_object().ok_or_else(|| Error::plan("Plan is not a JSON object."))?;
    let shown = get(map, "kind");
    if shown.as_str() != Some("restore") {
        return Err(Error::plan(format!("This is a {} plan, not a 'restore' plan.", py_repr(shown))));
    }
    let schema = get(map, "schema");
    if schema.as_str() != Some(c::RESTORE_PLAN_SCHEMA) {
        return Err(Error::plan(format!(
            "Unsupported plan schema {}; update the signer from the website and create a new plan on the dashboard.",
            py_repr(schema)
        )));
    }
    let chain = get(map, "chainId");
    if !py_int_eq(chain, constants.chain_id) || chain.is_boolean() {
        return Err(Error::plan(format!("Wrong chain {}: only Anubis Chain {} is supported.", py_repr(chain), constants.chain_id)));
    }
    let owner = field_address(map.get("owner"), "owner")?;
    if field_address(map.get("to"), "to")? != owner {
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
    if map.get("data").and_then(Value::as_str) != Some("0x") {
        return Err(Error::plan("A restore sends no call data: the plan's data must be exactly 0x."));
    }
    let implementation = get(map, "implementation");
    if implementation.is_null() {
        return Err(Error::plan("Plan names no delegate implementation."));
    }
    let named = field_address(Some(implementation), "implementation")?;
    if !constants.installs(&named) {
        let why = if named == constants.implementation_v1 { " (that is the version 1 Diamond)" } else { "" };
        return Err(Error::plan(format!(
            "Wrong delegate {}{why}: a restore delegates only to the version 2 Helix7702 Diamond {}.",
            py_str(implementation),
            constants.install_names()
        )));
    }
    let expires_at = match map.get("expiresAt") {
        Some(Value::String(text)) => iso_seconds(text),
        _ => None,
    }
    .ok_or_else(|| Error::plan("The restore plan has no valid expiry (expiresAt)."))?;
    if expires_at <= now.unwrap_or_else(unix_now) {
        return Err(Error::plan(
            "This restore plan has expired. Nothing was signed. Press the button on the website again to get a new one.",
        ));
    }
    Ok(RestorePlan { owner, implementation: named, data: "0x".to_string(), expires_at, plan: plan.clone() })
}

/// Encode the owner's revocation call.
pub fn revoke_calldata(grant_id: &str, grant_kind: &str) -> Result<String> {
    let kind = GrantKind::parse(grant_kind)
        .ok_or_else(|| Error::plan(format!("Unknown grant kind {}.", crate::pyfmt::str_repr(grant_kind))))?;
    if !is_bytes32(grant_id) {
        return Err(Error::plan("Grant ID must be a 0x-prefixed 32-byte hex value."));
    }
    Ok(format!("{}{}", c::revoke_selector(kind), grant_id[2..].to_lowercase()))
}

/// Verify a website revocation plan.
pub fn verify_revoke_plan(plan: &Value, constants: &Constants) -> Result<RevokePlan> {
    let (map, owner) = common(plan, "revoke", constants)?;
    let kind_value = get(map, "grantKind");
    let kind_text = py_str(kind_value);
    let grant_text = map.get("grantId").map(py_str).unwrap_or_default();
    let expected = revoke_calldata(&grant_text, &kind_text)?;
    let kind = GrantKind::parse(&kind_text).expect("checked by revoke_calldata");
    let data = map["data"].as_str().unwrap_or_default().to_lowercase();
    if data.get(..10) != expected.get(..10) {
        return Err(Error::plan(format!(
            "Wrong method selector {}: a {kind_text} revoke must call {}.",
            &data[..10.min(data.len())],
            kind.revoke_signature()
        )));
    }
    if data != expected {
        return Err(Error::plan("Revoke calldata does not name the plan's grant ID exactly."));
    }
    let named = match get(map, "implementation") {
        Value::Null => None,
        value => Some(field_address(Some(value), "implementation")?),
    };
    Ok(RevokePlan {
        owner,
        grant_id: grant_text.to_lowercase(),
        grant_kind: kind,
        data,
        implementation: named.unwrap_or(constants.implementation),
        named_implementation: named,
        plan: plan.clone(),
    })
}

/// Bind a verified revocation to the Diamond the wallet uses for it (its
/// own; version 2 for a plain account the revocation re-delegates): a plan
/// that names a Diamond must name that one.
pub fn bind_revoke_delegate(plan: &mut RevokePlan, delegate: Address) -> Result<()> {
    if let Some(named) = plan.named_implementation {
        if named != delegate {
            return Err(Error::plan(format!(
                "Wrong delegate {named}: this account's grants run on the Helix7702 implementation {delegate}; get a new revocation from the website."
            )));
        }
    }
    plan.implementation = delegate;
    Ok(())
}

/// Bind a bundle's revocation to ``delegate``, the Diamond the account uses
/// for it once the bundle's grants are installed (they may move it to a
/// later version). A plan that names a Diamond must name the
/// account's own: the one it used when the bundle was checked (``before``)
/// or ``delegate``.
pub fn bind_bundle_revoke_delegate(plan: &mut RevokePlan, before: Address, delegate: Address) -> Result<()> {
    let mut checked = plan.clone();
    if checked.named_implementation == Some(before) {
        checked.named_implementation = None;
    }
    bind_revoke_delegate(&mut checked, delegate)?;
    plan.implementation = delegate;
    Ok(())
}

/// Build a revocation without the website.
pub fn offline_revoke(owner: &str, grant_id: &str, grant_kind: &str, constants: &Constants) -> Result<RevokePlan> {
    let checked = field_address(Some(&Value::String(owner.to_string())), "owner")?;
    let data = revoke_calldata(grant_id, grant_kind)?;
    Ok(RevokePlan {
        owner: checked,
        grant_id: grant_id.to_lowercase(),
        grant_kind: GrantKind::parse(grant_kind).expect("checked by revoke_calldata"),
        data,
        implementation: constants.implementation,
        named_implementation: None,
        plan: Value::Object(Map::new()),
    })
}

/// Format base units as a plain decimal string (Python ``Decimal`` rules).
pub fn amount(value: &U256, decimals: u32) -> String {
    amount_digits(&value.to_string(), decimals)
}

/// ``amount`` of a non-negative integer given as decimal digits (may exceed 256 bits).
pub fn amount_digits(digits: &str, decimals: u32) -> String {
    if decimals == 0 {
        let trimmed = digits.trim_start_matches('0');
        return if trimmed.is_empty() { "0".into() } else { trimmed.into() };
    }
    shifted_plain(digits, decimals as i64)
}

/// Validate a one-time plan token's shape.
pub fn check_token(token: &str) -> Result<()> {
    if is_token(token) {
        Ok(())
    } else {
        Err(Error::coded(ErrorKind::Plan, crate::msg!("plan.badToken", "The plan token is malformed; copy the whole command again.")))
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    use serde_json::json;

    const OWNER: &str = "0x814CEceE4ab7a2c37ED2F2C67bef5B325Ac53bDF";
    const NOW: u64 = 1_796_200_000; // 2026-12-02T08:26:40Z

    fn plan() -> Value {
        json!({
            "schema": "anubisauto-signer-plan/restore-1", "kind": "restore", "chainId": 6714, "owner": OWNER,
            "implementation": c::IMPLEMENTATION, "to": OWNER, "data": "0x", "value": "0x0",
            "expiresAt": "2026-12-02T08:41:40.123456+00:00", "apiBase": "https://anubis.sivilization.com",
            "reportUrl": "https://anubis.sivilization.com/api/signer/plans/tok/report",
        })
    }

    fn changed(key: &str, value: Value) -> Value {
        let mut plan = plan();
        if value.is_null() {
            plan.as_object_mut().unwrap().remove(key);
        } else {
            plan[key] = value;
        }
        plan
    }

    #[test]
    fn a_restore_plan_names_the_owner_the_version_2_diamond_and_nothing_else() {
        let constants = c::production();
        let verified = verify_restore_plan(&plan(), &constants, Some(NOW)).unwrap();
        assert_eq!(verified.owner, Address::constant(OWNER));
        assert_eq!(verified.implementation, constants.implementation);
        assert_eq!(verified.data, "0x");
        assert_eq!(verified.expires_at, NOW + 900);
        // A missing value is 0, like the other plans; Z and a naive UTC time are read too.
        assert!(verify_restore_plan(&changed("value", Value::Null), &constants, Some(NOW)).is_ok());
        assert!(verify_restore_plan(&changed("expiresAt", json!("2026-12-02T08:41:40Z")), &constants, Some(NOW)).is_ok());
        assert!(verify_restore_plan(&changed("expiresAt", json!("2026-12-02T08:41:40")), &constants, Some(NOW)).is_ok());
        assert!(verify_restore_plan(&changed("owner", json!(OWNER.to_lowercase())), &constants, Some(NOW)).is_ok());
    }

    #[test]
    fn everything_else_is_refused() {
        let constants = c::production();
        let other = "0xd3135d98a7036605c1dd0117524f22d689b6852a";
        let cases: Vec<(Value, &str)> = vec![
            (changed("kind", json!("grant")), "not a 'restore' plan"),
            (changed("kind", Value::Null), "not a 'restore' plan"),
            (changed("schema", json!("anubisauto-signer-plan/2")), "Unsupported plan schema"),
            (changed("schema", json!("anubisauto-signer-plan/restore-2")), "Unsupported plan schema"),
            (changed("chainId", json!(1)), "Wrong chain"),
            (changed("chainId", json!(true)), "Wrong chain"),
            (changed("owner", json!("0x1234")), "owner is not an address"),
            (changed("to", json!(other)), "not the owner's own address"),
            (changed("to", Value::Null), "to is not an address"),
            (changed("data", json!("0x00")), "exactly 0x"),
            (changed("data", json!("0x12345678")), "exactly 0x"),
            (changed("data", json!("")), "exactly 0x"),
            (changed("data", Value::Null), "exactly 0x"),
            (changed("value", json!("0x1")), "moves native value"),
            (changed("value", json!(1)), "moves native value"),
            (changed("value", json!(true)), "moves native value"),
            (changed("implementation", Value::Null), "names no delegate"),
            (changed("implementation", json!(c::IMPLEMENTATION_V1)), "version 1 Diamond"),
            (changed("implementation", json!(other)), "Wrong delegate"),
            (changed("expiresAt", Value::Null), "no valid expiry"),
            (changed("expiresAt", json!("tomorrow")), "no valid expiry"),
            (changed("expiresAt", json!(NOW + 900)), "no valid expiry"),
            (changed("expiresAt", json!("2026-12-02T08:26:40Z")), "has expired"),
            (changed("expiresAt", json!("2026-12-01T08:00:00+00:00")), "has expired"),
            (json!([plan()]), "not a JSON object"),
        ];
        for (plan, fragment) in cases {
            let error = verify_restore_plan(&plan, &constants, Some(NOW)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Plan);
            assert!(error.message().contains(fragment), "{fragment}: {}", error.message());
        }
        // A grant or revoke verifier refuses a restore plan.
        assert!(verify_grant_plan(&plan(), &constants, Some(NOW)).unwrap_err().message().contains("not a 'grant' plan"));
        assert!(verify_revoke_plan(&plan(), &constants).unwrap_err().message().contains("not a 'revoke' plan"));
    }
}

#[cfg(test)]
mod bundle_revoke_tests {
    use super::*;
    use serde_json::json;

    const OWNER: &str = "0x814CEceE4ab7a2c37ED2F2C67bef5B325Ac53bDF";
    const GRANT: &str = "0x0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d";

    fn revoke(implementation: Value) -> RevokePlan {
        let plan = json!({
            "schema": c::REVOKE_PLAN_SCHEMA, "kind": "revoke", "chainId": 6714, "owner": OWNER, "implementation": implementation,
            "to": OWNER, "value": "0x0", "grantId": GRANT, "grantKind": "policy",
            "data": format!("{}{}", c::revoke_selector(GrantKind::Policy), &GRANT[2..]), "bot": {"id": 7, "script": "dai-power"},
        });
        verify_revoke_plan(&plan, &c::production()).unwrap()
    }

    #[test]
    fn a_bundle_revocation_names_the_account_s_diamond_before_or_after_the_grants() {
        let constants = c::production();
        let (v1, v2) = (constants.implementation_v1, constants.implementation);
        // A version 1 account the grants move to version 2: the plan may name either, or none.
        for named in [json!(c::IMPLEMENTATION_V1), json!(c::IMPLEMENTATION), Value::Null] {
            let mut plan = revoke(named.clone());
            bind_bundle_revoke_delegate(&mut plan, v1, v2).unwrap();
            assert_eq!(plan.implementation, v2, "{named}");
            // The plan keeps what it named: bound again when it is sent.
            assert_eq!(plan.named_implementation, named.as_str().map(Address::constant));
        }
        // An account on version 2 throughout: version 1 is not its Diamond.
        let mut plan = revoke(json!(c::IMPLEMENTATION_V1));
        let error = bind_bundle_revoke_delegate(&mut plan, v2, v2).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Plan);
        assert!(error.message().starts_with(&format!("Wrong delegate {v1}: this account's grants run on")), "{error}");
        assert_eq!(plan.implementation, v1, "a refused plan is left as it was");
        // A single revocation still binds strictly to the account's own Diamond.
        let mut single = revoke(json!(c::IMPLEMENTATION_V1));
        assert!(bind_revoke_delegate(&mut single, v2).is_err());
    }
}
