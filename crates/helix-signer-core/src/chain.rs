//! Read the owner's account state, build, sign and broadcast the transaction.
//!
//! The owner sends the transaction itself, to its own address, with value 0:
//!
//! * plain EOA: one EIP-7702 type-4 transaction whose authorizationList holds
//!   the owner's authorization for the pinned version 2 Diamond. The sender
//!   is the authority and the transaction's own nonce is consumed before the
//!   authorization list is processed, so the authorization nonce is the
//!   account nonce **plus one**. This holds for installs and for revoking a
//!   dormant grant of an account whose delegation was cleared: its storage
//!   persists, so the grant would act again after any later re-delegation;
//!   the same transaction re-delegates and revokes;
//! * delegated to the version 1 Diamond: a new grant is installed by the same
//!   kind of type-4 transaction, which moves the delegation to version 2 (the
//!   storage layout is the same, so its grants are kept); a revocation is an
//!   ordinary EIP-1559 self-call and leaves the delegation as it is;
//! * delegated to the version 2 Diamond: an ordinary EIP-1559 self-call;
//! * delegated to another platform's contract: refused, except for a grant or
//!   a restore that the owner explicitly confirmed replacing that delegation
//!   for (the app's checkbox, ``--replace-other-delegation``). Then it is
//!   handled like a plain account: one type-4 transaction carrying the
//!   owner's authorization for the version 2 Diamond, authorization nonce
//!   **plus one** (the sender is the authority whatever its code is). A
//!   revocation never replaces it;
//! * a contract: refused.
//!
//! A restore is a type-4 self-call with no data (the Diamond's ``receive``
//! accepts it) whose only effect is the authorization: the account is
//! delegated to the version 2 Diamond again, so the grants stored in it act
//! again.
//!
//! Gas is paid in DAI (Anubis's native gas token).

use std::time::{Duration, Instant};

use ruint::aliases::U256;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::address::{hex0x, keccak, Address};
use crate::constants::{self as c, Constants, GrantKind};
use crate::error::{Error, ErrorKind, Result};
use crate::message::Message;
use crate::keys::KeyMaterial;
use crate::net::Rpc;
use crate::pyfmt::{py_repr, py_str, truthy};
use crate::tx::{Authorization, Transaction};

/// Code prefix of an EIP-7702 delegation.
pub const DELEGATION_PREFIX: &str = "0xef0100";
/// Used only when the RPC cannot estimate a type-4 transaction.
pub const FALLBACK_GAS_BASE: u64 = 400_000;
/// Per rule on top of the base.
pub const FALLBACK_GAS_PER_RULE: u64 = 220_000;
/// Revocation fallback.
pub const REVOKE_FALLBACK_GAS: u64 = 120_000;
/// Restore fallback (an empty self-call), on top of [`AUTHORIZATION_GAS`].
pub const RESTORE_FALLBACK_GAS: u64 = 60_000;
/// EIP-7702 PER_EMPTY_ACCOUNT_COST.
pub const AUTHORIZATION_GAS: u64 = 25_000;

/// How the owner account looks on chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    /// No code: needs the type-4 delegation.
    Plain,
    /// Delegated to the pinned version 1 Diamond: revokes with a self-call; a
    /// grant re-delegates it to the plan's Diamond in the same type-4
    /// transaction.
    V1,
    /// Delegated to the pinned version 2 Diamond; a grant that needs version
    /// 3 moves it there the same way.
    V2,
    /// Delegated to the pinned version 3 Diamond; it never moves back.
    V3,
    /// Delegated to another platform's contract: refused, unless the owner
    /// confirmed replacing it for a grant or a restore.
    Other,
    /// A contract (refused).
    Contract,
}

impl AccountKind {
    /// Delegated to one of the reviewed Helix Diamonds.
    pub fn is_helix(&self) -> bool {
        matches!(self, AccountKind::V1 | AccountKind::V2 | AccountKind::V3)
    }

    /// Delegated to a Diamond that takes the auto top-up facet (version 2 or 3).
    pub fn is_current(&self) -> bool {
        matches!(self, AccountKind::V2 | AccountKind::V3)
    }
}

/// The owner's delegation and nonce.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    /// Delegation state.
    pub kind: AccountKind,
    /// Lowercase delegation target for ``v1``/``v2``/``v3``/``other``, else "".
    pub target: String,
    /// Next (pending) nonce.
    pub nonce: u64,
    /// DAI wei available for gas.
    #[serde(serialize_with = "u256_string")]
    pub balance: U256,
}

fn u256_string<S: serde::Serializer>(value: &U256, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

impl AccountState {
    /// Whether a transaction for this account needs the owner's EIP-7702
    /// authorization. ``install``: the Diamond a grant, a restore or an auto
    /// top-up puts the account on, None for a revocation. A plain account
    /// always needs it (the transaction delegates it); an account on another
    /// reviewed Diamond needs it to move, one on another platform's contract
    /// to replace that (once the owner confirmed it: [`refuse_state`]); a
    /// revocation never changes a delegation.
    pub fn needs_authorization(&self, constants: &Constants, install: Option<Address>) -> bool {
        match self.kind {
            AccountKind::Plain => true,
            AccountKind::Contract => false,
            AccountKind::Other => install.is_some(),
            AccountKind::V1 | AccountKind::V2 | AccountKind::V3 => install.is_some() && install != self.reviewed(constants),
        }
    }

    /// The reviewed Diamond the account is delegated to now, if any.
    pub fn reviewed(&self, constants: &Constants) -> Option<Address> {
        match self.kind {
            AccountKind::V1 => Some(constants.implementation_v1),
            AccountKind::V2 => Some(constants.implementation),
            AccountKind::V3 => constants.implementation_v3,
            _ => None,
        }
    }

    /// The other platform's contract this account is delegated to, if any.
    pub fn foreign(&self) -> Option<&str> {
        (self.kind == AccountKind::Other).then_some(self.target.as_str())
    }

    /// The reviewed Diamond the account uses for this transaction and after
    /// it: the one it is put on (``install``), or for a revocation its own,
    /// version 2 for an account the revocation delegates again.
    pub fn delegate(&self, constants: &Constants, install: Option<Address>) -> Address {
        install.or(self.reviewed(constants)).unwrap_or(constants.implementation)
    }
}

/// Parse a JSON-RPC quantity.
pub fn quantity(value: &Value) -> Result<U256> {
    let malformed = || Error::network(format!("Malformed RPC quantity {}.", py_repr(value)));
    let text = value.as_str().ok_or_else(malformed)?;
    let digits = text.strip_prefix("0x").ok_or_else(malformed)?;
    let digits: String = digits.chars().filter(|ch| *ch != '_').collect();
    if digits.is_empty() || digits.len() > 64 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed());
    }
    U256::from_str_radix(&digits, 16).map_err(|_| malformed())
}

fn quantity_u64(value: &Value) -> Result<u64> {
    let number = quantity(value)?;
    u64::try_from(number).map_err(|_| Error::network(format!("Malformed RPC quantity {}.", py_repr(value))))
}

/// ``hex(int)`` of Python.
pub fn py_hex(value: U256) -> String {
    format!("{value:#x}")
}

fn code_bytes(code: &str) -> Result<Vec<u8>> {
    hex::decode(code.get(2..).unwrap_or_default()).map_err(|_| Error::network("Malformed eth_getCode answer."))
}

/// Require the RPC's chain ID and the version 2 Diamond's code; returns the
/// latest block timestamp. A wallet that uses another reviewed Diamond has
/// that one checked too ([`check_account_delegate`]).
pub fn check_chain(rpc: &Rpc, constants: &Constants) -> Result<u64> {
    let chain = quantity(&rpc.call("eth_chainId", json!([]))?)?;
    if chain != U256::from(constants.chain_id) {
        return Err(Error::coded(
            ErrorKind::Chain,
            crate::msg!("chain.wrongChain", "The RPC is chain {chain}, not Anubis Chain {expected}.", chain = chain, expected = constants.chain_id),
        ));
    }
    check_delegate_code(rpc, &constants.implementation, constants.implementation_code_hash.as_deref())?;
    let block = rpc.call("eth_getBlockByNumber", json!(["latest", false]))?;
    let timestamp = block
        .as_object()
        .and_then(|block| block.get("timestamp"))
        .ok_or_else(|| Error::network("Cannot read the latest block."))?;
    quantity_u64(timestamp)
}

/// Check the code of the Diamond this transaction uses against its reviewed
/// hash as well, when it is not the version 2 one ([`check_chain`] did that).
pub fn check_account_delegate(rpc: &Rpc, constants: &Constants, state: &AccountState, install: Option<Address>) -> Result<()> {
    let delegate = state.delegate(constants, install);
    if delegate != constants.implementation {
        check_delegate_code(rpc, &delegate, constants.code_hash_of(&delegate))?;
    }
    Ok(())
}

/// Why this account may not be put on ``delegate``, or None: an account on
/// version 3 stays there, because its grants may hold rules version 2 cannot
/// read.
pub fn refuse_move(state: &AccountState, constants: &Constants, delegate: &Address) -> Option<Message> {
    let version = constants.version_of(delegate).unwrap_or_default();
    (state.kind == AccountKind::V3 && version < 3).then(|| {
        crate::msg!(
            "chain.olderDiamond",
            "This account is on the version 3 Diamond and the plan names version {version}, which cannot run every grant the account holds. Nothing was signed; get a new plan from the website.",
            version = version
        )
    })
}

/// Require a Diamond's runtime code, and its reviewed hash when one is pinned.
fn check_delegate_code(rpc: &Rpc, delegate: &Address, expected: Option<&str>) -> Result<()> {
    let implementation = delegate.to_checksum();
    let code = py_str(&rpc.call("eth_getCode", json!([implementation, "latest"]))?);
    if ["0x", "0x0", ""].contains(&code.as_str()) {
        return Err(Error::coded(
            ErrorKind::Chain,
            crate::msg!("chain.noDelegateCode", "The delegate {implementation} has no code on this chain.", implementation = &implementation),
        ));
    }
    if let Some(expected) = expected {
        let digest = hex0x(&keccak(&code_bytes(&code)?));
        if digest != expected.to_lowercase() {
            return Err(Error::coded(
                ErrorKind::Chain,
                crate::msg!(
                    "chain.codeHash",
                    "The delegate's code hash {digest} differs from the reviewed {expected}; refusing to sign.",
                    digest = &digest,
                    expected = expected
                ),
            ));
        }
    }
    Ok(())
}

/// Classify an account's code: its kind and the lowercase delegation target
/// (for ``v1``/``v2``/``v3``/``other``, else "").
pub fn classify_code(code: &str, constants: &Constants) -> (AccountKind, String) {
    let code = code.to_lowercase();
    if ["0x", "0x0", ""].contains(&code.as_str()) {
        (AccountKind::Plain, String::new())
    } else if code.starts_with(DELEGATION_PREFIX) && code.chars().count() == 48 {
        let target = format!("0x{}", &code[8..]);
        let kind = match Address::parse(&target).and_then(|address| constants.version_of(&address)) {
            Some(1) => AccountKind::V1,
            Some(2) => AccountKind::V2,
            Some(_) => AccountKind::V3,
            None => AccountKind::Other,
        };
        (kind, target)
    } else {
        (AccountKind::Contract, String::new())
    }
}

/// Read an account's code and classify it ([`classify_code`]).
pub fn delegation_of(rpc: &Rpc, owner: &Address, constants: &Constants) -> Result<(AccountKind, String)> {
    let code = py_str(&rpc.call("eth_getCode", json!([owner.to_checksum(), "latest"]))?);
    Ok(classify_code(&code, constants))
}

/// Classify the owner's code and read its nonce and gas balance.
pub fn account_state(rpc: &Rpc, owner: &Address, constants: &Constants) -> Result<AccountState> {
    let owner_text = owner.to_checksum();
    let (kind, target) = delegation_of(rpc, owner, constants)?;
    let nonce = quantity_u64(&rpc.call("eth_getTransactionCount", json!([owner_text, "pending"]))?)?;
    let balance = quantity(&rpc.call("eth_getBalance", json!([owner_text, "latest"]))?)?;
    Ok(AccountState { kind, target, nonce, balance })
}

/// Why the account state forbids signing, or None. A plain account is
/// delegated by the transaction itself; a contract is refused. An account
/// delegated to another platform's contract is refused, except for a grant
/// or a restore (``install``) whose replacement of that delegation the owner
/// explicitly confirmed (``replace_foreign``): it is then handled like a
/// plain account. A revocation never replaces it.
pub fn refuse_state(state: &AccountState, install: bool, replace_foreign: bool) -> Option<Message> {
    match state.kind {
        AccountKind::Other if install && replace_foreign => None,
        AccountKind::Other if install => Some(crate::msg!(
            "chain.otherDelegationReplace",
            "This account is delegated (EIP-7702) to another platform's contract, {target}. Signing here replaces that delegation with Anubis Automation's reviewed contract, and the other platform's features on Anubis Chain then stop working for this wallet. The signer does this only after you confirm it: tick the box in the app, or add --replace-other-delegation on the command line.",
            target = state.target.as_str()
        )),
        AccountKind::Other => Some(crate::msg!(
            "chain.otherDelegation",
            "This account is already delegated (EIP-7702) to another contract, {target}. The signer never overwrites someone else's delegation: that contract may hold your wallet's settings or funds logic. Remove that delegation with the wallet that set it, or use a different (dedicated) account.",
            target = state.target.as_str()
        )),
        AccountKind::Contract => Some(crate::msg!("chain.contractAccount", "This address is a contract, not an externally owned account.")),
        // A plain account may still store a dormant grant (its storage outlives the
        // delegation): a revocation re-delegates it in the same type-4 transaction.
        // An account on an older Diamond installs by moving to the plan's and revokes in place.
        AccountKind::Plain | AccountKind::V1 | AccountKind::V2 | AccountKind::V3 => None,
    }
}

/// EIP-1559 fees: (maxFeePerGas, maxPriorityFeePerGas).
pub fn fees(rpc: &Rpc) -> Result<(U256, U256)> {
    let gas_price = quantity(&rpc.call("eth_gasPrice", json!([]))?)?;
    let block = rpc.call("eth_getBlockByNumber", json!(["latest", false]))?;
    let base = match block.as_object() {
        Some(block) => quantity(block.get("baseFeePerGas").unwrap_or(&json!("0x0")))?,
        None => U256::ZERO,
    };
    let tip = if gas_price > base { (gas_price - base).max(U256::from(1)) } else { U256::from(1) };
    Ok((base.saturating_mul(U256::from(2)).saturating_add(tip), tip))
}

/// Sign the owner's EIP-7702 authorization for a pinned Diamond with
/// ``nonce + 1`` (``nonce`` is the transaction nonce); any other delegate is
/// refused.
pub fn sign_authorization(material: &KeyMaterial, constants: &Constants, delegate: Address, nonce: u64) -> Result<Authorization> {
    if !constants.installs(&delegate) {
        return Err(Error::chain(format!("Refusing to delegate the account to {delegate}: it is not a pinned Diamond.")));
    }
    let raw = material.raw()?;
    Authorization::sign(raw, constants.chain_id, delegate, nonce + 1)
        .ok_or_else(|| Error::coded(ErrorKind::Key, crate::msg!("key.wiped", "The key was already wiped.")))
}

fn rpc_authorization(authorization: &Authorization) -> Value {
    json!({
        "chainId": py_hex(U256::from(authorization.chain_id)),
        "address": authorization.address.to_lower(),
        "nonce": py_hex(U256::from(authorization.nonce)),
        "yParity": py_hex(U256::from(authorization.signature.y_parity)),
        "r": py_hex(U256::from_be_bytes(authorization.signature.r)),
        "s": py_hex(U256::from_be_bytes(authorization.signature.s)),
    })
}

fn margin(estimate: U256, extra: u64) -> U256 {
    estimate.saturating_mul(U256::from(6)) / U256::from(5) + U256::from(extra)
}

/// Estimate the transaction's gas with a safety margin; returns the limit
/// and how it was obtained.
pub fn estimate_gas(rpc: &Rpc, owner: &Address, data: &str, authorization: Option<&Authorization>, fallback: u64) -> Result<(U256, Message)> {
    let owner_text = owner.to_checksum();
    let call = json!({"from": owner_text, "to": owner_text, "data": data, "value": "0x0"});
    if let Some(authorization) = authorization {
        let mut with_list = call.clone();
        with_list["authorizationList"] = json!([rpc_authorization(authorization)]);
        match rpc.call("eth_estimateGas", json!([with_list])).and_then(|value| quantity(&value)) {
            Ok(estimate) => {
                return Ok((margin(estimate, AUTHORIZATION_GAS), crate::msg!("gas.authorizationList", "eth_estimateGas with authorizationList")))
            }
            Err(error) if error.is_network() => {}
            Err(error) => return Err(error),
        }
        let mut override_map = Map::new();
        override_map.insert(owner_text.clone(), json!({"code": format!("{DELEGATION_PREFIX}{}", &authorization.address.to_lower()[2..])}));
        return match rpc.call("eth_estimateGas", json!([call, "latest", Value::Object(override_map)])).and_then(|value| quantity(&value)) {
            Ok(estimate) => Ok((margin(estimate, 2 * AUTHORIZATION_GAS), crate::msg!("gas.override", "eth_estimateGas with a delegation override"))),
            Err(error) if error.is_network() => Ok((
                U256::from(fallback),
                crate::msg!("gas.fallback", "fixed fallback limit (the RPC could not estimate a type-4 transaction)"),
            )),
            Err(error) => Err(error),
        };
    }
    let estimate = match rpc.call("eth_estimateGas", json!([call])).and_then(|value| quantity(&value)) {
        Ok(estimate) => estimate,
        Err(error) if error.is_network() => {
            return Err(Error::coded(ErrorKind::Chain, crate::msg!("chain.wouldFail", "The transaction would fail on chain: {error}", error = &error)))
        }
        Err(error) => return Err(error),
    };
    Ok((margin(estimate, 10_000), crate::msg!("gas.estimate", "eth_estimateGas")))
}

/// The signed raw transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedTransaction {
    /// ``0x`` raw transaction.
    pub raw: String,
    /// ``0x`` hash.
    pub hash: String,
    /// 2 or 4.
    pub tx_type: u8,
}

/// Sign the value-0 self-call (type 4 with an authorization, else type 2).
#[allow(clippy::too_many_arguments)]
pub fn sign_transaction(
    material: &KeyMaterial,
    constants: &Constants,
    owner: &Address,
    data: &str,
    nonce: u64,
    gas: U256,
    max_fee: U256,
    tip: U256,
    authorization: Option<Authorization>,
) -> Result<SignedTransaction> {
    let raw_key = material.raw()?;
    let calldata = hex::decode(data.strip_prefix("0x").unwrap_or(data)).map_err(|_| Error::plan("Plan calldata is not hex."))?;
    let transaction = Transaction {
        chain_id: constants.chain_id,
        nonce,
        max_priority_fee_per_gas: tip,
        max_fee_per_gas: max_fee,
        gas,
        to: *owner,
        data: calldata,
        authorization_list: authorization.map(|item| vec![item]),
    };
    let (raw, hash) = transaction.sign(raw_key).ok_or_else(|| Error::coded(ErrorKind::Key, crate::msg!("key.wiped", "The key was already wiped.")))?;
    Ok(SignedTransaction { raw: hex0x(&raw), hash: hex0x(&hash), tx_type: transaction.tx_type() })
}

/// The account's mined and pending nonces (``latest``, ``pending``). A
/// pending nonce above the mined one: a transaction from the account still
/// waits in the node's pool.
pub fn nonces(rpc: &Rpc, owner: &Address) -> Result<(u64, u64)> {
    let owner_text = owner.to_checksum();
    let latest = quantity_u64(&rpc.call("eth_getTransactionCount", json!([owner_text, "latest"]))?)?;
    let pending = quantity_u64(&rpc.call("eth_getTransactionCount", json!([owner_text, "pending"]))?)?;
    Ok((latest, pending))
}

/// Nothing is signed while an earlier transaction of the account waits to be
/// mined: nodes accept one waiting transaction from an EIP-7702 account (and
/// from one whose authorization waits), so a second one would be refused.
pub fn earlier_waiting(nonce: u64) -> Message {
    crate::msg!(
        "chain.earlierWaiting",
        "Nothing was signed: this account still has an earlier transaction waiting to be mined (nonce {nonce}), and the network takes only one waiting transaction at a time from an account connected to Anubis Automation. Wait until it is mined, usually a few minutes; if it was an earlier signing, the website picks it up by itself. Do not get a new plan code meanwhile; check the account on https://browser.anubispace.org.",
        nonce = nonce
    )
}

/// The node's refusal of a second waiting transaction from an EIP-7702
/// account (go-ethereum ``ErrInflightTxLimitReached``).
fn in_flight_refusal(error: &Error) -> bool {
    error.kind() == ErrorKind::Network && error.message().to_lowercase().contains("in-flight transaction limit")
}

/// Send the signed transaction; the node must return the same hash. A node
/// that already holds this very transaction is waited on; its refusal of a
/// second waiting transaction from a delegated account says so (it is not a
/// network failure, and nothing was sent).
pub fn broadcast(rpc: &Rpc, raw: &str, expected_hash: &str) -> Result<String> {
    let sent = match rpc.call("eth_sendRawTransaction", json!([raw])) {
        Ok(sent) => py_str(&sent).to_lowercase(),
        Err(error) if error.kind() == ErrorKind::Network && error.message().to_lowercase().contains("already known") => {
            return Ok(expected_hash.to_lowercase())
        }
        Err(error) if in_flight_refusal(&error) => {
            return Err(Error::coded(
                ErrorKind::Flow,
                crate::msg!(
                    "chain.inFlight",
                    "The network refused the transaction, so nothing was sent: this account already has a transaction waiting to be mined, and an account connected to Anubis Automation may have only one at a time. Wait until the earlier one is mined, usually a few minutes; if it was an earlier signing, the website picks it up by itself. Do not get a new plan code meanwhile."
                ),
            ))
        }
        Err(error) => return Err(error),
    };
    if sent != expected_hash.to_lowercase() {
        return Err(Error::chain(format!("The RPC returned hash {sent}, expected {expected_hash}.")));
    }
    Ok(sent)
}

/// Receipt polling (``wait_receipt``): timeout and interval.
#[derive(Clone, Copy, Debug)]
pub struct Polling {
    /// Give up after this long.
    pub timeout: Duration,
    /// Poll interval.
    pub interval: Duration,
}

impl Default for Polling {
    fn default() -> Self {
        Polling { timeout: Duration::from_secs(300), interval: Duration::from_secs(2) }
    }
}

/// Stops a signing between its steps (the app's Cancel button). Clones share
/// the flag: a session's copies all see it. A step already running (an RPC
/// call, at most its timeout) finishes first; a transaction already
/// broadcast cannot be taken back, only no longer waited for.
#[derive(Clone, Debug, Default)]
pub struct Cancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Cancel {
    /// Ask the signing to stop at its next step.
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the signing was asked to stop.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Wait until the transaction is mined; refuses a reverted one.
pub fn wait_receipt(rpc: &Rpc, tx_hash: &str, polling: Polling) -> Result<Map<String, Value>> {
    wait_receipt_until(rpc, tx_hash, polling, &Cancel::default())
}

/// [`wait_receipt`] that stops waiting once `cancel` is set (the
/// transaction was broadcast: it may still be mined).
pub fn wait_receipt_until(rpc: &Rpc, tx_hash: &str, polling: Polling, cancel: &Cancel) -> Result<Map<String, Value>> {
    let deadline = Instant::now() + polling.timeout;
    loop {
        if cancel.is_cancelled() {
            return Err(Error::coded(
                ErrorKind::Cancelled,
                crate::msg!(
                    "chain.waitCancelled",
                    "Stopped waiting for transaction {tx}: it was already broadcast and may still be confirmed. Check it on https://browser.anubispace.org; the website shows it once it is mined.",
                    tx = tx_hash
                ),
            ));
        }
        let receipt = rpc.call("eth_getTransactionReceipt", json!([tx_hash])).ok();
        if let Some(Value::Object(receipt)) = receipt {
            if receipt.get("blockNumber").map(truthy).unwrap_or(false) {
                if receipt.get("status").and_then(Value::as_str) != Some("0x1") {
                    return Err(Error::coded(ErrorKind::Chain, crate::msg!("chain.reverted", "Transaction {tx} reverted on chain.", tx = tx_hash)));
                }
                return Ok(receipt);
            }
        }
        if Instant::now() >= deadline {
            return Err(Error::coded(
                ErrorKind::Chain,
                crate::msg!(
                    "chain.notMined",
                    "Transaction {tx} was sent but is not mined after {seconds} s. It may still be mined later, and the website then picks it up by itself: do not sign again with a new plan code meanwhile. Check it on https://browser.anubispace.org.",
                    tx = tx_hash,
                    seconds = polling.timeout.as_secs()
                ),
            ));
        }
        std::thread::sleep(polling.interval);
    }
}

/// Read the session key stored for a grant (zero address when absent).
pub fn read_grant_key(rpc: &Rpc, owner: &Address, grant_id: &str, kind: GrantKind) -> Result<Address> {
    let (getter, _) = kind.getter();
    let data = format!("{}{}", c::selector(getter), grant_id.get(2..).unwrap_or_default().to_lowercase());
    let raw = py_str(&rpc.call("eth_call", json!([{"to": owner.to_checksum(), "data": data}, "latest"]))?);
    let bytes = hex::decode(raw.get(2..).unwrap_or_default()).map_err(|_| Error::network(format!("Cannot decode {getter}.")))?;
    crate::abi::decode_getter_key(&bytes, kind == GrantKind::Session).map_err(|_| Error::network(format!("Cannot decode {getter}.")))
}

/// Helix7702Account storage layout (``forge inspect Helix7702Account
/// storageLayout``): base slot of ``grants`` and ``policyGrants``. The
/// session key is the low 20 bytes of the first word of each struct.
pub fn grant_mapping_slot(kind: GrantKind) -> u64 {
    match kind {
        GrantKind::Session => 0,
        GrantKind::Policy => 2,
    }
}

/// Storage slot of ``mapping(bytes32 => ...)[grant_id]`` at a base slot.
pub fn mapping_slot(grant_id: &str, base: u64) -> Result<[u8; 32]> {
    let mut preimage = hex::decode(grant_id.get(2..).unwrap_or_default())
        .ok()
        .filter(|bytes| bytes.len() == 32)
        .ok_or_else(|| Error::plan(format!("Grant ID {grant_id} is not 32 bytes of hex.")))?;
    preimage.extend_from_slice(&U256::from(base).to_be_bytes::<32>());
    Ok(keccak(&preimage))
}

/// Read a grant's session key straight from the account's storage, for an
/// account that is not delegated to a pinned Diamond (an ``eth_call`` would
/// not run the Helix getters there).
pub fn read_stored_grant_key(rpc: &Rpc, owner: &Address, grant_id: &str, kind: GrantKind) -> Result<Address> {
    let slot = mapping_slot(grant_id, grant_mapping_slot(kind))?;
    let raw = py_str(&rpc.call("eth_getStorageAt", json!([owner.to_checksum(), hex0x(&slot), "latest"]))?);
    let word = quantity(&json!(if raw == "0x" { "0x0".to_string() } else { raw }))?.to_be_bytes::<32>();
    Ok(Address(word[12..].try_into().expect("20 bytes")))
}

/// The stored session key of a grant, however the account is delegated now.
pub fn grant_key(rpc: &Rpc, state: &AccountState, owner: &Address, grant_id: &str, kind: GrantKind) -> Result<Address> {
    // Every Diamond has the same getters and storage layout.
    match state.kind {
        AccountKind::V1 | AccountKind::V2 | AccountKind::V3 => read_grant_key(rpc, owner, grant_id, kind),
        _ => read_stored_grant_key(rpc, owner, grant_id, kind),
    }
}

/// Whether a grant ID is stored as a policy or session grant, read the way
/// ``grant_key`` reads (storage for an account not delegated to Helix).
pub fn detect_stored_grant_kind(rpc: &Rpc, state: &AccountState, owner: &Address, grant_id: &str) -> Result<Option<GrantKind>> {
    for kind in [GrantKind::Policy, GrantKind::Session] {
        if !grant_key(rpc, state, owner, grant_id, kind)?.is_zero() {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// The code of an account delegated (EIP-7702) to ``delegate``, lowercase.
pub fn delegation_code(delegate: &Address) -> String {
    format!("{DELEGATION_PREFIX}{}", &delegate.to_lower()[2..])
}

/// After a revocation: the account is delegated to a pinned Diamond (a
/// revocation of a dormant grant re-delegated it to version 2), and the key
/// is cleared.
pub fn verify_revoke(rpc: &Rpc, owner: &Address, grant_id: &str, kind: GrantKind, constants: &Constants) -> Result<()> {
    let code = py_str(&rpc.call("eth_getCode", json!([owner.to_checksum(), "latest"]))?).to_lowercase();
    if !classify_code(&code, constants).0.is_helix() {
        let shown: String = code.chars().take(60).collect();
        return Err(Error::chain(format!("After the transaction the account code is {shown}, not the Helix delegation.")));
    }
    if !read_grant_key(rpc, owner, grant_id, kind)?.is_zero() {
        return Err(Error::chain("The grant still has a session key after the transaction."));
    }
    Ok(())
}

/// After a restore: the account is delegated to the plan's Diamond.
pub fn verify_restore(rpc: &Rpc, owner: &Address, delegate: &Address, constants: &Constants) -> Result<()> {
    let code = py_str(&rpc.call("eth_getCode", json!([owner.to_checksum(), "latest"]))?).to_lowercase();
    if code != delegation_code(delegate) {
        let shown: String = code.chars().take(60).collect();
        return Err(Error::chain(format!(
            "After the transaction the account code is {shown}, not the Helix delegation (version {} Diamond {delegate}).",
            constants.version_of(delegate).unwrap_or_default()
        )));
    }
    Ok(())
}

/// Check the delegation (the plan's Diamond: a wallet on another one was
/// moved by the transaction), the install event and the stored grant.
pub fn verify_install(rpc: &Rpc, owner: &Address, grant_id: &str, session_key: &Address, delegate: &Address, receipt: &Map<String, Value>, constants: &Constants) -> Result<()> {
    verify_restore(rpc, owner, delegate, constants)?;
    let topic_key = format!("0x{:0>64}", &session_key.to_lower()[2..]);
    let wanted = [c::policy_installed_topic(), grant_id.to_lowercase(), topic_key];
    let logs = receipt.get("logs").and_then(Value::as_array).cloned().unwrap_or_default();
    let found = logs.iter().filter_map(Value::as_object).any(|log| {
        let address = log.get("address").map(py_str).unwrap_or_default().to_lowercase();
        let topics: Vec<String> = log
            .get("topics")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(|topic| py_str(topic).to_lowercase()).collect())
            .unwrap_or_default();
        address == owner.to_lower() && topics.iter().take(3).cloned().collect::<Vec<_>>() == wanted
    });
    if !found {
        return Err(Error::chain("The receipt has no PolicyGrantInstalled event for this grant."));
    }
    if read_grant_key(rpc, owner, grant_id, GrantKind::Policy)? != *session_key {
        return Err(Error::chain("policyGrants does not hold the hosted session key for this grant."));
    }
    Ok(())
}

/// Whether a grant ID is a live policy or session grant.
pub fn detect_grant_kind(rpc: &Rpc, owner: &Address, grant_id: &str) -> Result<Option<GrantKind>> {
    for kind in [GrantKind::Policy, GrantKind::Session] {
        if !read_grant_key(rpc, owner, grant_id, kind)?.is_zero() {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{IMPLEMENTATION, IMPLEMENTATION_V1};

    const FOREIGN: &str = "0xd3135d98a7036605c1dd0117524f22d689b6852a";

    fn state(kind: AccountKind, target: &str) -> AccountState {
        AccountState { kind, target: target.to_string(), nonce: 7, balance: U256::from(1u64) }
    }

    #[test]
    fn classifies_codes() {
        let constants = c::production();
        let delegated = |target: &str| format!("0xef0100{}", &target.to_lowercase()[2..]);
        assert_eq!(classify_code("0x", &constants), (AccountKind::Plain, String::new()));
        assert_eq!(classify_code("", &constants).0, AccountKind::Plain);
        assert_eq!(classify_code(&delegated(IMPLEMENTATION), &constants).0, AccountKind::V2);
        assert_eq!(classify_code(&delegated(IMPLEMENTATION_V1).to_uppercase().replace("0XEF", "0xef"), &constants).0, AccountKind::V1);
        assert_eq!(classify_code(&delegated(FOREIGN), &constants), (AccountKind::Other, FOREIGN.to_string()));
        assert_eq!(classify_code("0x6080604052", &constants).0, AccountKind::Contract);
        assert_eq!(delegation_code(&Address::constant(IMPLEMENTATION)), delegated(IMPLEMENTATION));
    }

    #[test]
    fn a_foreign_delegation_is_replaced_only_for_a_confirmed_grant_or_restore() {
        let other = state(AccountKind::Other, FOREIGN);
        // Without the owner's confirmation: refused, with the replace explanation for a grant.
        let refused = refuse_state(&other, true, false).unwrap();
        assert_eq!(refused.code, "chain.otherDelegationReplace");
        assert!(refused.text.contains(FOREIGN) && refused.text.contains("--replace-other-delegation"), "{}", refused.text);
        // Confirmed: like a plain account.
        assert_eq!(refuse_state(&other, true, true), None);
        // A revocation never replaces it, confirmed or not.
        assert_eq!(refuse_state(&other, false, false).unwrap().code, "chain.otherDelegation");
        assert_eq!(refuse_state(&other, false, true).unwrap().code, "chain.otherDelegation");
        // A contract stays refused; the reviewed states are signed.
        for (install, replace) in [(true, true), (true, false), (false, true), (false, false)] {
            assert_eq!(refuse_state(&state(AccountKind::Contract, ""), install, replace).unwrap().code, "chain.contractAccount");
            for kind in [AccountKind::Plain, AccountKind::V1, AccountKind::V2, AccountKind::V3] {
                assert_eq!(refuse_state(&state(kind, ""), install, replace), None, "{kind:?}");
            }
        }
    }

    #[test]
    fn a_replaced_foreign_delegation_is_authorized_and_delegated_like_a_plain_account() {
        let v3 = Address::constant("0x3333333333333333333333333333333333333333");
        let constants = Constants { implementation_v3: Some(v3), ..c::production() };
        let v2 = constants.implementation;
        let other = state(AccountKind::Other, FOREIGN);
        assert!(other.needs_authorization(&constants, Some(v2)));
        assert!(!other.needs_authorization(&constants, None));
        assert_eq!(other.delegate(&constants, Some(v2)), v2);
        assert_eq!(other.foreign(), Some(FOREIGN));
        assert_eq!(state(AccountKind::Plain, "").foreign(), None);
        for (kind, install, needs) in [
            (AccountKind::Plain, Some(v2), true),
            (AccountKind::Plain, None, true),
            (AccountKind::V1, Some(v2), true),
            (AccountKind::V1, None, false),
            (AccountKind::V2, Some(v2), false),
            (AccountKind::V2, Some(v3), true),
            (AccountKind::V2, None, false),
            (AccountKind::V3, Some(v3), false),
            (AccountKind::V3, None, false),
            (AccountKind::Contract, Some(v2), false),
        ] {
            assert_eq!(state(kind, "").needs_authorization(&constants, install), needs, "{kind:?} {install:?}");
        }
        // An account on version 3 is never put back on version 2.
        assert_eq!(refuse_move(&state(AccountKind::V3, ""), &constants, &v2).unwrap().code, "chain.olderDiamond");
        for (kind, delegate) in [(AccountKind::V3, v3), (AccountKind::V2, v3), (AccountKind::V2, v2), (AccountKind::Plain, v2)] {
            assert_eq!(refuse_move(&state(kind, ""), &constants, &delegate), None, "{kind:?}");
        }
        // The owner sends the transaction itself: its nonce is used by the
        // transaction first, so the authorization carries nonce + 1, whatever
        // the account was delegated to.
        let key = KeyMaterial::from_private_key(&"42".repeat(32)).unwrap();
        let authorization = sign_authorization(&key, &constants, v3, other.nonce).unwrap();
        assert_eq!(authorization.nonce, 8);
        assert_eq!(authorization.address, v3);
        for refused in [constants.implementation_v1, Address::constant(FOREIGN)] {
            assert!(sign_authorization(&key, &constants, refused, other.nonce).is_err());
        }
        assert_eq!(authorization.chain_id, constants.chain_id);
    }
}
