//! The sign, customize and revoke flows against the in-memory chain and
//! website (`common`), through the public API the CLI and the app use.

mod common;

use std::time::Duration;

use common::*;
use helix_signer_core::chain::Polling;
use helix_signer_core::constants::{self as c, GrantKind};
use helix_signer_core::custom::{self, CustomizeRequest};
use helix_signer_core::{flow, Address, ErrorKind, KeyMaterial, RevokeSource, Session, Website, U256};
use serde_json::{json, Value};

const WAD: u128 = 1_000_000_000_000_000_000;

struct World {
    fake: Fake,
    key: KeyMaterial,
    owner: Address,
}

fn world() -> World {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).unwrap();
    let key = KeyMaterial::from_private_key(&hex::encode(seed)).unwrap();
    let owner = key.address();
    let fake = Fake::new();
    {
        let mut state = fake.state.lock().unwrap();
        state.balances.insert(owner, U256::from(WAD));
        state.nonces.insert(owner, 3);
    }
    World { fake, key, owner }
}

fn quiet(_: &helix_signer_core::Message) {}

impl World {
    fn serve(&self, plan: Value) {
        self.fake.state.lock().unwrap().plans.insert(TOKEN.into(), plan);
    }

    fn prepare(&self) -> helix_signer_core::Result<Session> {
        flow::prepare_sign(TOKEN, API, RPC, &constants(), Some(&self.key), &self.fake.transport(), &quiet).map(fast)
    }

    fn sent(&self) -> Vec<Sent> {
        self.fake.state.lock().unwrap().sent.clone()
    }
}

fn fast(mut session: Session) -> Session {
    session.polling = Polling { timeout: Duration::from_secs(5), interval: Duration::from_millis(10) };
    session.report_delay = Duration::from_millis(1);
    session
}

#[test]
fn plain_eoa_signs_one_type4_with_nonce_plus_one() {
    let world = world();
    let plan = grant_plan(&world.owner, dai_power(), 7 * 86400, 256);
    world.serve(plan.clone());
    let lines = std::sync::Mutex::new(Vec::new());
    let log = |line: &helix_signer_core::Message| lines.lock().unwrap().push(line.text.clone());
    let session = fast(flow::prepare_sign(TOKEN, API, RPC, &constants(), Some(&world.key), &world.fake.transport(), &log).unwrap());
    assert_eq!(session.confirm_word(), "AUTHORIZE");
    let text = session.summary_text();
    for fragment in ["ONE EIP-7702 type-4", "approve on DAI", "spender: PowerLedger", "10 DAI per call", "participate on PowerLedger", "code hash verified"] {
        assert!(text.contains(fragment), "{fragment}\n{text}");
    }
    assert!(session.summary.grant.as_ref().unwrap().delegates);
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert!(outcome.reported);
    let sent = world.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].tx_type, sent[0].nonce, sent[0].sender, sent[0].to), (4, 3, world.owner, world.owner));
    assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(hex::encode(&sent[0].data), plan["data"].as_str().unwrap()[2..]);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.policy[&world.owner][plan["grantId"].as_str().unwrap()], session_key());
    assert_eq!(state.reports, vec![(TOKEN.to_string(), outcome.tx_hash.clone())]);
    let lines = lines.lock().unwrap();
    assert!(lines.iter().any(|line| line.starts_with("Gas limit 385000 (eth_estimateGas with authorizationList)")), "{lines:?}");
    assert!(lines.iter().any(|line| line.starts_with("Confirmed in block 101")));
}

#[test]
fn delegated_account_uses_a_type2_self_call() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    assert!(session.summary_text().contains("ordinary self-call installing the grant"));
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 2);
    assert!(world.sent()[0].authorities.is_empty());
}

#[test]
fn account_states_and_chains_that_are_refused() {
    type Setup = Box<dyn Fn(&World)>;
    let cases: Vec<(Setup, &str)> = vec![
        (Box::new(|w: &World| {
            w.fake.state.lock().unwrap().code.insert(w.owner, vec![0x60, 0x80]);
        }), "is a contract"),
        (Box::new(|w: &World| w.fake.state.lock().unwrap().chain_id = 1), "not Anubis Chain 6714"),
        (Box::new(|w: &World| {
            w.fake.state.lock().unwrap().code.insert(Address::constant(c::IMPLEMENTATION), b"\x00malicious".to_vec());
        }), "code hash"),
    ];
    for (prepare, fragment) in cases {
        let world = world();
        prepare(&world);
        world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
        let error = world.prepare().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Flow);
        assert!(error.message().contains(fragment), "{fragment}: {error}");
        assert!(world.sent().is_empty());
    }
}

#[test]
fn wrong_key_and_missing_gas_sign_nothing() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let other = key("another owner");
    let error = flow::prepare_sign(TOKEN, API, RPC, &constants(), Some(&other), &world.fake.transport(), &quiet).unwrap_err();
    assert!(error.message().contains(&format!("controls {}", other.address())), "{error}");
    let world = world_with_balance(1000);
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert!(error.message().starts_with("Not enough DAI for gas: the owner has 0.000000000000001 DAI"), "{error}");
    assert!(world.sent().is_empty());
}

fn world_with_balance(balance: u64) -> World {
    let world = world();
    world.fake.state.lock().unwrap().balances.insert(world.owner, U256::from(balance));
    world
}

#[test]
fn estimate_fallbacks() {
    for (with_list, with_override, how, gas) in [
        (false, true, "eth_estimateGas with a delegation override", 410_000u64),
        (false, false, "fixed fallback limit (the RPC could not estimate a type-4 transaction)", 840_000),
    ] {
        let world = world();
        {
            let mut state = world.fake.state.lock().unwrap();
            state.estimate_with_authorization = with_list;
            state.estimate_with_override = with_override;
        }
        world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
        let session = world.prepare().unwrap();
        let lines = std::sync::Mutex::new(Vec::new());
        flow::execute_sign(&session, world.key.clone(), &|line| lines.lock().unwrap().push(line.to_string())).unwrap();
        assert!(lines.lock().unwrap().iter().any(|line| line.starts_with(&format!("Gas limit {gas} ({how})"))), "{:?}", lines.lock().unwrap());
        assert_eq!(world.sent()[0].gas, U256::from(gas));
    }
}

#[test]
fn report_refused_still_succeeds_and_server_errors_are_retried() {
    for (status, attempts) in [(409u16, 1usize), (503, 3)] {
        let world = world();
        world.fake.state.lock().unwrap().report_status = status;
        world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
        let session = world.prepare().unwrap();
        let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
        assert!(!outcome.reported);
        assert_eq!(world.fake.state.lock().unwrap().reports.len(), attempts);
    }
}

#[test]
fn used_and_unknown_tokens() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    world.prepare().unwrap();
    assert!(world.prepare().unwrap_err().message().contains("expired (15 minutes) or was already fetched"));
    let error = flow::prepare_sign("tok_UUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUU", API, RPC, &constants(), None, &world.fake.transport(), &quiet).unwrap_err();
    assert!(error.message().contains("does not know this plan token"));
    let error = flow::prepare_sign("short", API, RPC, &constants(), None, &world.fake.transport(), &quiet).unwrap_err();
    assert_eq!(error.message(), "The plan token is malformed; copy the whole command again.");
    let error = flow::prepare_sign(TOKEN, "http://example.com", RPC, &constants(), None, &world.fake.transport(), &quiet).unwrap_err();
    assert!(error.message().contains("must use HTTPS"));
}

fn rebuild(plan: &Value, request: &Value) -> Value {
    // The website's customize: re-encode the planner's calldata with the requested values.
    let body = hex::decode(&plan["data"].as_str().unwrap()[10..]).unwrap();
    let mut call = helix_signer_core::abi::decode_install(&body).unwrap();
    if let Some(until) = request["validUntil"].as_u64() {
        call.valid_until = until;
    }
    if let Some(calls) = request["remainingCalls"].as_u64() {
        call.remaining_calls = calls;
    }
    for change in request["rules"].as_array().cloned().unwrap_or_default() {
        let rule = &mut call.rules[change["index"].as_u64().unwrap() as usize];
        let wei = |text: &Value| U256::from_str_radix(&custom::base_units(text.as_str().unwrap(), 18, "cap").unwrap(), 10).unwrap();
        rule.max_amount = wei(&change["maxPerCall"]);
        rule.max_daily = wei(&change["maxPerDay"]);
    }
    let mut answer = plan.clone();
    answer["data"] = json!(format!("{}{}", c::install_selector(), hex::encode(helix_signer_core::abi::encode_install(&call))));
    answer["validUntil"] = json!(call.valid_until);
    answer["remainingCalls"] = json!(call.remaining_calls);
    answer["customization"] = json!({"customized": ["edited"]});
    answer
}

#[test]
fn customize_verifies_the_new_plan_and_the_signed_transaction_carries_it() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    world.fake.state.lock().unwrap().customize = Some(Box::new(|plan, request| (200, rebuild(plan, request))));
    let session = world.prepare().unwrap();
    let until = (now() + 30 * 86400) as i64;
    let request = custom::with_changes(session.grant().unwrap(), Some(until), Some(200), &[(0, Some("15".into()), Some("30".into()))]).unwrap();
    let updated = flow::customize(&session, &request, &quiet).unwrap();
    let grant = updated.grant().unwrap();
    assert_eq!((grant.valid_until as i64, grant.remaining_calls), (until, 200));
    assert_eq!((grant.rules[0].max_amount, grant.rules[0].max_daily), (U256::from(15 * WAD), U256::from(30 * WAD)));
    assert!(updated.summary_text().contains("15 DAI per call, 30 DAI per UTC day"));
    assert!(updated.summary_text().contains("You customized: edited"));
    flow::execute_sign(&updated, world.key.clone(), &quiet).unwrap();
    assert_eq!(hex::encode(&world.sent()[0].data), grant.data[2..]);
    assert_eq!(world.fake.state.lock().unwrap().customized[0], serde_json::to_value(&request).unwrap());
}

#[test]
fn plan_requests_declare_the_account_version_of_the_loaded_constants() {
    // 0.10.0: the website serves a plan naming the version 3 Diamond only to a
    // signer that declares it, so the header follows the constants in use.
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    world.fake.state.lock().unwrap().customize = Some(Box::new(|plan, request| (200, rebuild(plan, request))));
    let session = world.prepare().unwrap();
    let request = custom::with_changes(session.grant().unwrap(), Some((now() + 30 * 86400) as i64), None, &[]).unwrap();
    flow::customize(&session, &request, &quiet).unwrap();
    let mut older = constants();
    older.implementation_v3 = None;
    older.implementation_v3_code_hash = None;
    let _ = flow::prepare_sign(TOKEN, API, RPC, &older, Some(&world.key), &world.fake.transport(), &quiet);
    let plan = format!("/api/signer/plans/{TOKEN}");
    let declared: Vec<_> = world.fake.state.lock().unwrap().accounts.clone();
    let expected = [(plan.clone(), "3"), (format!("{plan}/customize"), "3"), (plan, "2")].map(|(path, value)| (path, Some(value.to_string())));
    assert_eq!(declared, expected);
}

#[test]
fn customize_refusals() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    let request = CustomizeRequest { remaining_calls: Some(100), ..custom::request_of(session.grant().unwrap()) };
    let answers: Vec<(u16, Value, ErrorKind, &str)> = vec![
        (400, json!({"error": "超出範圍", "errorEn": "Rule 1: the per-call cap is out of range."}), ErrorKind::CustomizeRefused, "Rule 1: the per-call cap is out of range."),
        (400, json!({"error": "zh only"}), ErrorKind::CustomizeRefused, "zh only"),
        (429, json!({}), ErrorKind::CustomizeRefused, "Too many changes in a short time"),
        (410, json!({"error": "stopped"}), ErrorKind::Flow, "This plan can no longer be edited (stopped)."),
        (500, json!({}), ErrorKind::Flow, "The website refused the change: HTTP 500"),
    ];
    for (code, body, kind, fragment) in answers {
        world.fake.state.lock().unwrap().customize = Some(Box::new(move |_, _| (code, body.clone())));
        let error = flow::customize(&session, &request, &quiet).unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
        assert!(error.message().contains(fragment), "{fragment}: {error}");
    }
    // Answers that do anything but the request are refused (and are not CustomizeRefused).
    let other = grant_plan(&world.owner, dai_power(), 7 * 86400, 256);
    type Tamper = Box<dyn Fn(&Value, &Value) -> Value + Send>;
    let tampers: Vec<(Tamper, &str)> = vec![
        (Box::new(move |_, _| other.clone()), "may never change"),
        (Box::new(|plan, request| {
            let mut answer = rebuild(plan, request);
            answer["value"] = json!("0x1");
            answer
        }), "native value"),
        (Box::new(|plan, request| {
            let mut answer = rebuild(plan, request);
            answer["sessionKeyAttestation"] = Value::Null;
            answer
        }), "attestation"),
        (Box::new(|plan, _| rebuild(plan, &json!({"remainingCalls": 90}))), "number of calls you asked for"),
    ];
    for (tamper, fragment) in tampers {
        world.fake.state.lock().unwrap().customize = Some(Box::new(move |plan, request| (200, tamper(plan, request))));
        let error = flow::customize(&session, &request, &quiet).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Flow);
        assert!(error.message().starts_with("The website's new plan was refused: "), "{error}");
        assert!(error.message().contains(fragment), "{fragment}: {error}");
    }
    assert!(world.sent().is_empty());
}

#[test]
fn revoke_with_a_plan_and_offline() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    let grant = format!("0x{}", "cd".repeat(32));
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    world.serve(revoke_plan(&world.owner, &grant, GrantKind::Policy));
    let transport = world.fake.transport();
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &transport, &quiet).unwrap());
    assert_eq!(session.confirm_word(), "REVOKE");
    assert!(session.summary_text().contains("Transaction: ordinary self-call revokePolicyGrant(bytes32)"));
    let outcome = flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 2);
    assert!(outcome.reported);
    assert!(!world.fake.state.lock().unwrap().policy[&world.owner].contains_key(&grant));
    // Offline: the kind is detected on chain.
    let session_grant = format!("0x{}", "ef".repeat(32));
    world.fake.state.lock().unwrap().session.entry(world.owner).or_default().insert(session_grant.clone(), Address([0x77; 20]));
    let offline = RevokeSource::Offline { owner: world.owner.to_checksum(), grant_id: session_grant.clone(), kind: None };
    let session = fast(flow::prepare_revoke(RPC, &constants(), offline.clone(), Some(&world.key), &transport, &quiet).unwrap());
    let outcome = flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.report_message, "offline revoke: nothing to report");
    assert_eq!(hex::encode(&world.sent()[1].data), format!("{}{}", &c::revoke_selector(GrantKind::Session)[2..], "ef".repeat(32)));
    let error = flow::prepare_revoke(RPC, &constants(), offline, Some(&world.key), &transport, &quiet).unwrap_err();
    assert!(error.message().contains("is not active on chain"), "{error}");
    // Not delegated and nothing stored: nothing to revoke.
    let plain = self::world();
    plain.serve(revoke_plan(&plain.owner, &grant, GrantKind::Policy));
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let error = flow::prepare_revoke(RPC, &constants(), source, Some(&plain.key), &plain.fake.transport(), &quiet).unwrap_err();
    assert!(error.message().contains("is not active on chain"), "{error}");
    assert!(plain.sent().is_empty());
}

#[test]
fn plan_schemas_and_revocations_of_grants_made_with_the_old_app() {
    let constants = constants();
    let world = world();
    let grant = format!("0x{}", "ab".repeat(32));
    // Grants: only anubisauto-signer-plan/2.
    let plan = grant_plan(&world.owner, dai_power(), 7 * 86400, 256);
    assert_eq!(plan["schema"], "anubisauto-signer-plan/2");
    helix_signer_core::verify_grant_plan(&plan, &constants, None).unwrap();
    for schema in ["anubisauto-signer-plan/1", "awake-helix-signer-plan/2", "awake-helix-signer-plan/1", "anubisauto-signer-plan/3"] {
        let mut plan = plan.clone();
        plan["schema"] = json!(schema);
        let error = helix_signer_core::verify_grant_plan(&plan, &constants, None).unwrap_err();
        assert!(error.message().starts_with(&format!("Unsupported plan schema '{schema}';")), "{schema}: {error}");
    }
    // Revocations: the new schemas and those of the signers before 0.7.0.
    let revoke = revoke_plan(&world.owner, &grant, GrantKind::Policy);
    assert_eq!(revoke["schema"], "anubisauto-signer-plan/1");
    for schema in ["anubisauto-signer-plan/1", "anubisauto-signer-plan/2", "awake-helix-signer-plan/1", "awake-helix-signer-plan/2"] {
        let mut plan = revoke.clone();
        plan["schema"] = json!(schema);
        let verified = helix_signer_core::verify_revoke_plan(&plan, &constants).unwrap_or_else(|error| panic!("{schema}: {error}"));
        assert_eq!(verified.grant_id, grant);
    }
    for schema in [
        json!("anubisauto-signer-plan/3"),
        json!("awake-helix-signer-plan/3"),
        json!("awake-helix-signer-plan"),
        json!("ANUBISAUTO-SIGNER-PLAN/1"),
        json!(" anubisauto-signer-plan/1"),
        json!("anubisauto-signer-plan/1 "),
        json!("awake-helix-signer-plan/1\n"),
        json!(["anubisauto-signer-plan/1"]),
        Value::Null,
    ] {
        let mut plan = revoke.clone();
        plan["schema"] = schema.clone();
        let error = helix_signer_core::verify_revoke_plan(&plan, &constants).unwrap_err();
        assert!(error.message().starts_with("Unsupported plan schema "), "{schema}: {error}");
    }
    // A revocation the old website wrote still revokes end to end.
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    let mut old = revoke.clone();
    old["schema"] = json!("awake-helix-signer-plan/1");
    world.serve(old);
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants, source, Some(&world.key), &world.fake.transport(), &quiet).unwrap());
    flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap();
    assert!(!world.fake.state.lock().unwrap().policy[&world.owner].contains_key(&grant));
}

/// A plain (un-delegated) owner whose storage still holds a dormant grant.
fn dormant(grant: &str) -> World {
    let world = world();
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.to_string(), session_key());
    world.fake.state.lock().unwrap().nonces.insert(world.owner, 4);
    world
}

#[test]
fn dormant_grant_of_an_undelegated_account_is_revoked_with_one_type4_redelegation() {
    let grant = format!("0x{}", "d0".repeat(32));
    let world = dormant(&grant);
    world.serve(revoke_plan(&world.owner, &grant, GrantKind::Policy));
    let transport = world.fake.transport();
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &transport, &quiet).unwrap());
    let text = session.summary_text();
    assert!(text.contains("Transaction: ONE EIP-7702 type-4 transaction from the owner to itself: re-delegate the account to Helix and revokePolicyGrant(bytes32)"), "{text}");
    assert!(text.contains("Delegation:  none now. The grant is inactive but still stored"), "{text}");
    assert!(session.summary.revoke.as_ref().unwrap().redelegates);
    let lines = std::cell::RefCell::new(Vec::<String>::new());
    let outcome = flow::execute_revoke(&session, world.key.clone(), &|line| lines.borrow_mut().push(line.to_string())).unwrap();
    let lines = lines.into_inner();
    assert_eq!(outcome.tx_type, 4);
    let sent = world.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].tx_type, sent[0].nonce, sent[0].to), (4, 4, world.owner));
    // The authority is the owner, for the pinned implementation, at nonce + 1.
    assert_eq!(sent[0].authorities, vec![(world.owner, 5, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(hex::encode(&sent[0].data), format!("{}{}", &c::revoke_selector(GrantKind::Policy)[2..], "d0".repeat(32)));
    // Verified after: delegated to Helix again and the key cleared.
    let state = world.fake.state.lock().unwrap();
    assert!(!state.policy[&world.owner].contains_key(&grant));
    assert_eq!(&state.code[&world.owner][..3], &[0xef, 0x01, 0x00]);
    drop(state);
    assert!(lines.iter().any(|line| line.contains("delegated to Helix again and the grant is revoked")), "{lines:?}");
    assert!(outcome.reported);
}

#[test]
fn dormant_revoke_is_verified_on_chain_after_the_transaction() {
    let grant = format!("0x{}", "d1".repeat(32));
    let world = dormant(&grant);
    world.fake.state.lock().unwrap().ignore_authorizations = true;
    let offline = RevokeSource::Offline { owner: world.owner.to_checksum(), grant_id: grant.clone(), kind: None };
    let session = fast(flow::prepare_revoke(RPC, &constants(), offline, Some(&world.key), &world.fake.transport(), &quiet).unwrap());
    // The node dropped the authorization, so nothing ran: the signer says so.
    let error = flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap_err();
    assert!(error.message().contains("not the Helix delegation"), "{error}");
    assert!(error.message().contains("(transaction 0x"), "{error}");
    assert_eq!(world.sent()[0].tx_type, 4);
}

#[test]
fn grants_view_revokes_a_dormant_grant_and_refuses_a_foreign_delegation() {
    let grant = format!("0x{}", "d2".repeat(32));
    let world = dormant(&grant);
    let transport = world.fake.transport();
    let site = Website::new(API, transport.website.clone()).unwrap();
    site.login(&world.key, &quiet).unwrap();
    let session = fast(flow::prepare_grant_revoke(&site, &grant, RPC, &constants(), &world.key, &transport, &quiet).unwrap().unwrap());
    let outcome = flow::execute_grant_revoke(&session, &world.key, &site, &quiet).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert_eq!(world.fake.state.lock().unwrap().confirmations, vec![(grant.clone(), outcome.tx_hash.clone())]);
    // Delegated to another contract: the website refuses and the signer explains.
    let foreign = format!("0x{}", "d3".repeat(32));
    let other = dormant(&foreign);
    other.fake.delegate(&other.owner, "0x9999999999999999999999999999999999999999");
    let transport = other.fake.transport();
    let site = Website::new(API, transport.website.clone()).unwrap();
    site.login(&other.key, &quiet).unwrap();
    let error = flow::prepare_grant_revoke(&site, &foreign, RPC, &constants(), &other.key, &transport, &quiet).unwrap_err();
    assert!(error.message().contains("cannot be revoked here") && error.message().contains("never overwrites"), "{error}");
    // A plan or an offline revoke is refused by the signer's own account check.
    let offline = RevokeSource::Offline { owner: other.owner.to_checksum(), grant_id: foreign.clone(), kind: None };
    let error = flow::prepare_revoke(RPC, &constants(), offline, Some(&other.key), &transport, &quiet).unwrap_err();
    assert!(error.message().contains("already delegated (EIP-7702) to another contract"), "{error}");
    assert!(other.sent().is_empty());
}

#[test]
fn grants_view_login_list_and_revoke() {
    let world = world();
    let owner = world.owner.to_lower();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    let grants = [format!("0x{}", "a1".repeat(32)), format!("0x{}", "b2".repeat(32))];
    {
        let mut state = world.fake.state.lock().unwrap();
        for grant in &grants {
            state.policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
        }
        state.grants.insert(owner.clone(), grants.iter().map(|grant| json!({"grantId": grant, "kind": "policy", "status": "active", "revocable": true, "key": session_key().to_checksum(), "keyOrigin": "hosted", "bot": {"id": 7, "script": "dai-power", "status": "active"}, "validUntilUnix": 1798705800, "remainingCalls": 256})).collect());
    }
    let transport = world.fake.transport();
    let site = Website::new(API, transport.website.clone()).unwrap();
    let lines = std::sync::Mutex::new(Vec::new());
    assert_eq!(site.login(&world.key, &|line| lines.lock().unwrap().push(line.to_string())).unwrap(), world.owner);
    assert!(lines.lock().unwrap()[0].contains("(a signature only; no transaction)"));
    let listing = site.grants().unwrap();
    assert_eq!(listing.active().len(), 2);
    assert_eq!(listing.rows[0].bot, "dai-power #7 (running)");
    assert!(!format!("{site:?}").contains("session-1"));
    let session = fast(flow::prepare_grant_revoke(&site, &grants[0], RPC, &constants(), &world.key, &transport, &quiet).unwrap().unwrap());
    let outcome = flow::execute_grant_revoke(&session, &world.key, &site, &quiet).unwrap();
    assert!(outcome.reported);
    assert_eq!(outcome.stopped_bots, vec![json!(7)]);
    assert!(!world.key.is_wiped(), "the key survives for the next grant");
    assert_eq!(world.fake.state.lock().unwrap().confirmations, vec![(grants[0].clone(), outcome.tx_hash.clone())]);
    // Already revoked: not an error, nothing to sign.
    assert!(flow::prepare_grant_revoke(&site, &grants[0], RPC, &constants(), &world.key, &transport, &quiet).unwrap().is_none());
    site.logout();
    assert!(!site.has_session());
    assert_eq!(world.fake.state.lock().unwrap().logged_out, 1);
    // A website message for another site is never signed.
    let hostile = self::world();
    hostile.fake.state.lock().unwrap().login_domain = "bank.example".into();
    let site = Website::new(API, hostile.fake.transport().website).unwrap();
    let error = site.login(&hostile.key, &quiet).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Login);
    assert!(!hostile.fake.state.lock().unwrap().requests.iter().any(|(_, path)| path == "/api/auth/verify"));
}

#[test]
fn dev_constants_only_on_loopback() {
    let folder = std::env::temp_dir().join(format!("helix-dev-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("dev.json");
    std::fs::write(&path, json!({"implementation": format!("0x{}", "12".repeat(20)), "attestationAddress": format!("0x{}", "34".repeat(20))}).to_string()).unwrap();
    let error = flow::load_constants(Some(&path), "https://rpc.anubispace.org").unwrap_err();
    assert!(error.message().contains("refused"));
    let loaded = flow::load_constants(Some(&path), "http://127.0.0.1:8545").unwrap();
    assert!(loaded.development);
    assert_eq!(loaded.implementation_code_hash, None);
    assert_eq!(flow::load_constants(None, "https://rpc.anubispace.org").unwrap(), helix_signer_core::production());
    std::fs::write(&path, "[1]").unwrap();
    assert_eq!(flow::load_constants(Some(&path), "http://127.0.0.1:8545").unwrap_err().message(), "--dev-constants must be a JSON object.");
    let missing = folder.join("missing.json");
    let error = flow::load_constants(Some(&missing), "http://localhost:8545").unwrap_err();
    assert!(error.message().starts_with(&format!("Cannot read {}: [Errno 2] No such file or directory", missing.display())), "{error}");
    let _ = std::fs::remove_dir_all(&folder);
}

// ------------------------------------------------- message codes (the app translates them)

#[test]
fn progress_lines_and_errors_carry_codes_and_params() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let lines = std::sync::Mutex::new(Vec::new());
    let log = |line: &helix_signer_core::Message| lines.lock().unwrap().push(line.clone());
    let session = fast(flow::prepare_sign(TOKEN, API, RPC, &constants(), Some(&world.key), &world.fake.transport(), &log).unwrap());
    flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    let lines = lines.lock().unwrap();
    let codes: Vec<&str> = lines.iter().map(|line| line.code).collect();
    for code in ["log.fetchingPlan", "log.planVerified", "log.gas", "log.broadcasting", "log.waitingReceipt", "log.confirmedGrant"] {
        assert!(codes.contains(&code), "{code}: {codes:?}");
    }
    let gas = lines.iter().find(|line| line.code == "log.gas").unwrap();
    assert_eq!(gas.param("gas"), Some("385000"));
    // The way the gas was estimated is a message of its own.
    let how = serde_json::to_value(gas).unwrap();
    assert_eq!(how["params"]["how"]["code"], "gas.authorizationList");
    let fetching = lines.iter().find(|line| line.code == "log.fetchingPlan").unwrap();
    assert_eq!((fetching.param("api"), fetching.text.as_str()), (Some(API), format!("Fetching plan from {API} ...").as_str()));

    // A wrong key: a code with the two addresses; the English text is unchanged.
    let other = key("another owner");
    let world = self::world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let error = flow::prepare_sign(TOKEN, API, RPC, &constants(), Some(&other), &world.fake.transport(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "flow.wrongKey");
    assert_eq!(error.msg().param("key"), Some(other.address().to_checksum().as_str()));
    assert_eq!(error.msg().param("owner"), Some(world.owner.to_checksum().as_str()));
    assert!(error.message().starts_with("Wrong key: it controls"), "{error}");

    // A plain plan error keeps its kind as the code (the app shows a translated
    // headline and this English text as the detail).
    let error = flow::prepare_sign("short", API, RPC, &constants(), None, &world.fake.transport(), &quiet).unwrap_err();
    assert_eq!((error.kind(), error.msg().code), (ErrorKind::Flow, "plan.badToken"));
}

#[test]
fn website_errors_keep_their_code_and_both_texts() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let body = json!({
        "error": "每日上限必須介於 10 與 40 之間。",
        "errorEn": "Rule 1 (DAI): the per-day cap must be between 10 and 40.",
        "code": "bounds.perDay",
        "params": {"rule": 1, "unit": "DAI", "min": "10", "max": "40", "factor": 4},
    });
    world.fake.state.lock().unwrap().customize = Some(Box::new(move |_, _| (400, body.clone())));
    let session = world.prepare().unwrap();
    let request = custom::with_changes(session.grant().unwrap(), None, None, &[(0, Some("10".into()), Some("99".into()))]).unwrap();
    let error = flow::customize(&session, &request, &quiet).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CustomizeRefused);
    // The command line prints the English text, the app translates the website's code.
    assert_eq!(error.message(), "Rule 1 (DAI): the per-day cap must be between 10 and 40.");
    let msg = serde_json::to_value(error.msg()).unwrap();
    assert_eq!(msg["code"], "website");
    assert_eq!(msg["site"]["code"], "bounds.perDay");
    assert_eq!(msg["site"]["status"], 400);
    assert_eq!(msg["site"]["params"]["max"], "40");
    assert_eq!(msg["site"]["zh"], "每日上限必須介於 10 與 40 之間。");
    assert_eq!(msg["site"]["en"], "Rule 1 (DAI): the per-day cap must be between 10 and 40.");

    // A plan that is gone: the signer's own message wraps the website's answer.
    world.fake.state.lock().unwrap().customize = Some(Box::new(|_, _| (410, json!({"error": "此簽署計畫已過期（15 分鐘）", "code": "plan.expired"}))));
    let error = flow::customize(&session, &request, &quiet).unwrap_err();
    let msg = serde_json::to_value(error.msg()).unwrap();
    assert_eq!(msg["code"], "flow.editGone");
    assert_eq!(msg["params"]["error"]["code"], "website");
    assert_eq!(msg["params"]["error"]["site"]["code"], "plan.expired");
    assert!(error.message().starts_with("This plan can no longer be edited (此簽署計畫已過期"), "{error}");
}

#[test]
fn structured_summary_names_every_contract() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    let grant = session.summary.grant.as_ref().unwrap();
    assert_eq!(grant.remaining_calls, 256);
    let approve = &grant.rules[0];
    assert_eq!((approve.method.as_str(), approve.target_name.as_str(), approve.spender_name.as_str()), ("approve", "DAI", "PowerLedger"));
    let json = serde_json::to_value(&session.summary).unwrap();
    assert_eq!(json["grant"]["rules"][0]["spenderName"], "PowerLedger");
    assert_eq!(json["kind"], "grant");
}

// ------------------------------------------------- version 1 and version 2 Diamonds

#[test]
fn plain_eoa_is_delegated_to_the_version_2_diamond() {
    let world = world();
    world.serve(grant_plan(&world.owner, origin_rules(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    assert!(session.summary_text().contains("delegate the account and install the grant"));
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert_eq!(world.sent()[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(world.fake.state.lock().unwrap().code[&world.owner], delegation(c::IMPLEMENTATION));
}

#[test]
fn version_2_wallet_installs_an_origin_grant_with_a_self_call() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    let plan = grant_plan(&world.owner, origin_rules(), 7 * 86400, 256);
    world.serve(plan.clone());
    let session = world.prepare().unwrap();
    assert!(session.summary_text().contains("ordinary self-call installing the grant"));
    assert!(session.summary_text().contains("participate on New Turbo 2.5x"));
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 2);
    assert!(world.sent()[0].authorities.is_empty());
    assert_eq!(world.fake.state.lock().unwrap().policy[&world.owner][plan["grantId"].as_str().unwrap()], session_key());
}

#[test]
fn version_1_wallet_moves_to_version_2_in_the_grant_transaction_and_keeps_its_grants() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION_V1);
    let old = format!("0x{}", "0a".repeat(32));
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(old.clone(), Address([0x55; 20]));
    let plan = grant_plan(&world.owner, origin_rules(), 7 * 86400, 256);
    world.serve(plan.clone());
    let session = world.prepare().unwrap();
    assert_eq!(session.state.kind, helix_signer_core::chain::AccountKind::V1);
    let text = session.summary_text();
    assert!(text.contains("move the account from the version 1 to the version 2 Helix Diamond and install the grant"), "{text}");
    assert!(text.contains(&format!("Moves from:  {}", c::IMPLEMENTATION_V1)), "{text}");
    assert!(session.summary.grant.as_ref().unwrap().delegates);
    let lines = std::sync::Mutex::new(Vec::new());
    let outcome = flow::execute_sign(&session, world.key.clone(), &|line| lines.lock().unwrap().push(line.clone())).unwrap();
    assert_eq!(outcome.tx_type, 4);
    let sent = world.sent();
    // One type-4 transaction: the owner's authorization for version 2 at nonce + 1, and the install.
    assert_eq!((sent.len(), sent[0].nonce), (1, 3));
    assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(hex::encode(&sent[0].data), plan["data"].as_str().unwrap()[2..]);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
    assert_eq!(state.policy[&world.owner][&old], Address([0x55; 20]), "the version 1 grant is kept");
    assert_eq!(state.policy[&world.owner][plan["grantId"].as_str().unwrap()], session_key());
    drop(state);
    let lines = lines.into_inner().unwrap();
    let confirmed = lines.iter().find(|line| line.code == "log.confirmedMovedGrant").expect("moved line");
    assert!(confirmed.text.contains("moved to the version 2 Diamond (its grants are kept)"), "{}", confirmed.text);
}

#[test]
fn a_grant_with_the_burn_moves_the_wallet_to_version_3_and_it_stays_there() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    let old = format!("0x{}", "0a".repeat(32));
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(old.clone(), Address([0x55; 20]));
    let plan = on_version_3(grant_plan(&world.owner, burn_rules(), 7 * 86400, 256));
    world.serve(plan.clone());
    let session = world.prepare().unwrap();
    assert!(session.summary_text().contains("move the account from the version 2 to the version 3 Helix Diamond"), "{}", session.summary_text());
    let (lines, log) = lines();
    assert_eq!(flow::execute_sign(&session, world.key.clone(), &log).unwrap().tx_type, 4);
    assert_eq!(world.sent()[0].authorities, vec![(world.owner, 4, Address::constant(IMPLEMENTATION_V3))]);
    {
        let state = world.fake.state.lock().unwrap();
        assert_eq!(state.code[&world.owner], delegation(IMPLEMENTATION_V3));
        assert_eq!(state.policy[&world.owner][&old], Address([0x55; 20]), "the version 2 grant is kept");
        assert_eq!(state.policy[&world.owner][plan["grantId"].as_str().unwrap()], session_key());
    }
    assert!(lines.lock().unwrap().iter().any(|line| line.text.contains("moved to the version 3 Diamond (its grants are kept)")));
    // Each plan below has its own code on the website.
    let serve = |plan: Value| {
        world.fake.state.lock().unwrap().fetched.clear();
        world.serve(plan);
    };
    // The next grant on version 3 is an ordinary self-call.
    serve(on_version_3(grant_plan(&world.owner, dai_power(), 7 * 86400, 256)));
    assert_eq!(flow::execute_sign(&world.prepare().unwrap(), world.key.clone(), &quiet).unwrap().tx_type, 2);
    // A plan that names version 2 would leave the burn grant unreadable: refused before anything is signed.
    serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    assert_eq!(world.prepare().unwrap_err().msg().code, "chain.olderDiamond");
    serve(restore_plan(&world.owner));
    assert_eq!(prepare_restore(&world).unwrap_err().msg().code, "chain.olderDiamond");
    assert_eq!(world.sent().len(), 2);
    // A revocation stays on version 3.
    serve(revoke_plan_naming(&world.owner, &old, GrantKind::Policy, IMPLEMENTATION_V3));
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &world.fake.transport(), &quiet).unwrap());
    assert_eq!(flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap().tx_type, 2);
    assert_eq!(world.fake.state.lock().unwrap().code[&world.owner], delegation(IMPLEMENTATION_V3));
}

#[test]
fn a_restore_naming_version_3_brings_the_wallet_back_to_it() {
    for previous in [None, Some(c::IMPLEMENTATION), Some(IMPLEMENTATION_V3)] {
        let world = world();
        if let Some(target) = previous {
            world.fake.delegate(&world.owner, target);
        }
        world.serve(on_version_3(restore_plan(&world.owner)));
        let session = prepare_restore(&world).unwrap();
        if previous == Some(IMPLEMENTATION_V3) {
            assert!(session.nothing_to_sign());
            assert!(session.summary_text().contains("already the version 3 Diamond: nothing to sign"), "{}", session.summary_text());
            assert_eq!(flow::execute_restore(&session, world.key.clone(), &quiet).unwrap_err().msg().code, "flow.alreadyConnected");
            continue;
        }
        assert!(session.summary_text().contains("delegate the account to the version 3 Helix Diamond again"), "{}", session.summary_text());
        assert_eq!(flow::execute_restore(&session, world.key.clone(), &quiet).unwrap().tx_type, 4);
        assert_eq!(world.fake.state.lock().unwrap().code[&world.owner], delegation(IMPLEMENTATION_V3));
    }
}

#[test]
fn a_changed_version_3_diamond_is_refused_before_signing() {
    let world = world();
    world.fake.state.lock().unwrap().code.insert(Address::constant(IMPLEMENTATION_V3), b"\x00malicious".to_vec());
    world.serve(on_version_3(grant_plan(&world.owner, burn_rules(), 7 * 86400, 256)));
    assert_eq!(world.prepare().unwrap_err().msg().code, "chain.codeHash");
    assert!(world.sent().is_empty());
}

#[test]
fn a_grant_left_on_version_1_is_not_accepted_as_installed() {
    // The node drops the authorization: the install runs on version 1. With an
    // Origin rule it reverts there; with HELIX rules it lands, but the account is
    // not on version 2, so the signer does not report success.
    for (rules, fragment) in [(origin_rules(), "reverted on chain"), (dai_power(), "not the Helix delegation (version 2 Diamond")] {
        let world = world();
        world.fake.delegate(&world.owner, c::IMPLEMENTATION_V1);
        world.fake.state.lock().unwrap().ignore_authorizations = true;
        world.serve(grant_plan(&world.owner, rules, 7 * 86400, 256));
        let session = world.prepare().unwrap();
        let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
        assert!(error.message().contains(fragment), "{fragment}: {error}");
        assert!(world.fake.state.lock().unwrap().reports.is_empty());
    }
}

#[test]
fn version_1_wallet_revokes_in_place_without_redelegation() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION_V1);
    let grants = [format!("0x{}", "1a".repeat(32)), format!("0x{}", "1b".repeat(32)), format!("0x{}", "1c".repeat(32))];
    for grant in &grants {
        world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    }
    let transport = world.fake.transport();
    // A website plan naming the version 1 Diamond.
    world.serve(revoke_plan_naming(&world.owner, &grants[0], GrantKind::Policy, c::IMPLEMENTATION_V1));
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &transport, &quiet).unwrap());
    let text = session.summary_text();
    assert!(text.contains("Transaction: ordinary self-call revokePolicyGrant(bytes32)"), "{text}");
    assert!(text.contains(&format!("Delegation:  {} (stays in place", c::IMPLEMENTATION_V1.to_lowercase())), "{text}");
    let revoke = session.summary.revoke.as_ref().unwrap();
    assert_eq!((revoke.redelegates, revoke.delegate), (false, Address::constant(c::IMPLEMENTATION_V1)));
    let outcome = flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 2);
    // Offline, the kind detected through the version 1 getters.
    let offline = RevokeSource::Offline { owner: world.owner.to_checksum(), grant_id: grants[1].clone(), kind: None };
    let session = fast(flow::prepare_revoke(RPC, &constants(), offline, Some(&world.key), &transport, &quiet).unwrap());
    assert_eq!(flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap().tx_type, 2);
    // From the grants view (the website's revocation call names no Diamond).
    let site = Website::new(API, transport.website.clone()).unwrap();
    site.login(&world.key, &quiet).unwrap();
    let session = fast(flow::prepare_grant_revoke(&site, &grants[2], RPC, &constants(), &world.key, &transport, &quiet).unwrap().unwrap());
    assert_eq!(flow::execute_grant_revoke(&session, &world.key, &site, &quiet).unwrap().tx_type, 2);
    let sent = world.sent();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|item| item.tx_type == 2 && item.authorities.is_empty()));
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION_V1), "still on version 1");
    assert!(grants.iter().all(|grant| !state.policy[&world.owner].contains_key(grant)));
}

#[test]
fn version_2_wallet_revokes_without_redelegation() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    let grant = format!("0x{}", "2a".repeat(32));
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    world.serve(revoke_plan(&world.owner, &grant, GrantKind::Policy));
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let session = fast(flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &world.fake.transport(), &quiet).unwrap());
    assert_eq!(session.summary.revoke.as_ref().unwrap().delegate, Address::constant(c::IMPLEMENTATION));
    assert_eq!(flow::execute_revoke(&session, world.key.clone(), &quiet).unwrap().tx_type, 2);
    assert!(world.sent()[0].authorities.is_empty());
    assert_eq!(world.fake.state.lock().unwrap().code[&world.owner], delegation(c::IMPLEMENTATION));
}

#[test]
fn revocations_must_name_the_wallets_own_diamond_and_its_code_is_checked() {
    let grant = format!("0x{}", "3a".repeat(32));
    // A plan naming version 2 for a wallet on version 1, and version 1 for a plain
    // wallet (whose revocation re-delegates it to version 2).
    for (delegated, named) in [(Some(c::IMPLEMENTATION_V1), c::IMPLEMENTATION), (None, c::IMPLEMENTATION_V1), (Some(c::IMPLEMENTATION), c::IMPLEMENTATION_V1)] {
        let world = world();
        if let Some(target) = delegated {
            world.fake.delegate(&world.owner, target);
        }
        world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
        world.serve(revoke_plan_naming(&world.owner, &grant, GrantKind::Policy, named));
        let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
        let error = flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &world.fake.transport(), &quiet).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Flow);
        assert!(error.message().starts_with(&format!("Wrong delegate {named}: this account's grants run on")), "{error}");
    }
    // The version 1 Diamond's code is checked against its reviewed hash when the wallet stays on it.
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION_V1);
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    world.fake.state.lock().unwrap().code.insert(Address::constant(c::IMPLEMENTATION_V1), b"\x00malicious".to_vec());
    let offline = RevokeSource::Offline { owner: world.owner.to_checksum(), grant_id: grant.clone(), kind: None };
    let error = flow::prepare_revoke(RPC, &constants(), offline, Some(&world.key), &world.fake.transport(), &quiet).unwrap_err();
    assert!(error.message().contains("code hash"), "{error}");
    assert_eq!(error.msg().code, "chain.codeHash");
    // ... but a grant moving that wallet to version 2 does not depend on it.
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    world.prepare().unwrap();
    assert!(world.sent().is_empty());
}

// ------------------------------------------- another platform's delegation

/// The contract of a "gasless swap" platform that delegated customers' wallets.
const FOREIGN: &str = "0xd3135d98a7036605c1dd0117524f22d689b6852a";
const FOREIGN_B: &str = "0x9999999999999999999999999999999999999999";

fn lines() -> (std::sync::Arc<std::sync::Mutex<Vec<helix_signer_core::Message>>>, impl Fn(&helix_signer_core::Message)) {
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&lines);
    (lines, move |line: &helix_signer_core::Message| sink.lock().unwrap().push(line.clone()))
}

#[test]
fn a_grant_over_another_platforms_delegation_is_signed_only_after_the_owner_confirms_replacing_it() {
    let world = world();
    world.fake.delegate(&world.owner, FOREIGN);
    let plan = grant_plan(&world.owner, dai_power(), 7 * 86400, 256);
    world.serve(plan.clone());
    // The plan is verified and the replacement is shown, not refused.
    let mut session = world.prepare().unwrap();
    assert_eq!(session.foreign_delegation(), Some(FOREIGN));
    assert_eq!(session.summary.grant.as_ref().unwrap().replaces.as_deref(), Some(FOREIGN));
    assert!(session.summary.grant.as_ref().unwrap().delegates);
    let text = session.summary_text();
    assert!(text.contains("replace another platform's delegation with the version 2 Helix Diamond and install the grant"), "{text}");
    assert!(text.contains(&format!("Replaces:    {FOREIGN} (another platform's contract")), "{text}");
    assert_eq!(serde_json::to_value(&session.summary).unwrap()["grant"]["replaces"], FOREIGN);
    // Without the confirmation: the refusal of before, and nothing is sent.
    let refused = session.require_replace_confirmation().unwrap_err();
    assert_eq!((refused.kind(), refused.msg().code), (ErrorKind::Flow, "chain.otherDelegationReplace"));
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!((error.kind(), error.msg().code), (ErrorKind::Flow, "chain.otherDelegationReplace"), "{error}");
    assert!(world.sent().is_empty());
    // Confirmed: one type-4 transaction with the owner's authorization for the
    // version 2 Diamond at nonce + 1 (the sender is the authority), like a plain account.
    session.confirm_replace_foreign();
    assert!(session.require_replace_confirmation().is_ok());
    let (lines, log) = lines();
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert!(outcome.reported);
    let sent = world.sent();
    assert_eq!((sent.len(), sent[0].nonce, sent[0].to), (1, 3, world.owner));
    assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(hex::encode(&sent[0].data), plan["data"].as_str().unwrap()[2..]);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
    assert_eq!(state.policy[&world.owner][plan["grantId"].as_str().unwrap()], session_key());
    drop(state);
    let lines = lines.lock().unwrap();
    let confirmed = lines.iter().find(|line| line.code == "log.confirmedReplacedGrant").expect("replaced line");
    assert_eq!(confirmed.param("foreign"), Some(FOREIGN));
}

#[test]
fn only_the_delegation_the_owner_saw_is_replaced_and_a_wallet_taken_after_the_check_is_refused() {
    // Confirmed for one platform; another one took the wallet before signing.
    let world = world();
    world.fake.delegate(&world.owner, FOREIGN);
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let mut session = world.prepare().unwrap();
    session.confirm_replace_foreign();
    world.fake.delegate(&world.owner, FOREIGN_B);
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "chain.otherDelegationReplace");
    assert_eq!(error.msg().param("target"), Some(FOREIGN_B));
    assert!(world.sent().is_empty());
    // Plain when checked (nothing confirmed), delegated elsewhere when signed.
    let world = self::world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    assert_eq!(session.foreign_delegation(), None);
    world.fake.delegate(&world.owner, FOREIGN);
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "chain.otherDelegationReplace");
    assert!(world.sent().is_empty());
    // The confirmation never applies to a revocation, nor to a contract.
    let world = self::world();
    let grant = format!("0x{}", "cd".repeat(32));
    world.fake.delegate(&world.owner, FOREIGN);
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
    world.serve(revoke_plan(&world.owner, &grant, GrantKind::Policy));
    let source = RevokeSource::Plan { token: TOKEN.into(), api: API.into() };
    let error = flow::prepare_revoke(RPC, &constants(), source, Some(&world.key), &world.fake.transport(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "chain.otherDelegation");
    let world = self::world();
    world.fake.state.lock().unwrap().code.insert(world.owner, vec![0x60, 0x80]);
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    assert_eq!(world.prepare().unwrap_err().msg().code, "chain.contractAccount");
}

// ----------------------------------------------------------------- restore

fn prepare_restore(world: &World) -> helix_signer_core::Result<Session> {
    flow::prepare_restore(TOKEN, API, RPC, &constants(), Some(&world.key), &world.fake.transport(), &quiet).map(fast)
}

#[test]
fn restore_redelegates_a_plain_version_1_or_confirmed_foreign_wallet_with_an_empty_type4_self_call() {
    let grant = format!("0x{}", "0b".repeat(32));
    for previous in [None, Some(c::IMPLEMENTATION_V1), Some(FOREIGN)] {
        let world = world();
        if let Some(target) = previous {
            world.fake.delegate(&world.owner, target);
        }
        // The bot's grant is still stored in the account.
        world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(grant.clone(), session_key());
        world.serve(restore_plan(&world.owner));
        let mut session = prepare_restore(&world).unwrap();
        assert_eq!(session.confirm_word(), "RESTORE");
        assert!(!session.nothing_to_sign());
        let restore = session.summary.restore.clone().unwrap();
        assert_eq!(restore.delegate, Address::constant(c::IMPLEMENTATION));
        assert!(restore.code_hash_verified && !restore.already_connected);
        let text = session.summary_text();
        assert!(text.contains("Call:        none (no data): only the delegation changes"), "{text}");
        assert!(text.contains("No funds move."), "{text}");
        assert_eq!(serde_json::to_value(&session.summary).unwrap()["kind"], "restore");
        if previous == Some(FOREIGN) {
            assert!(restore.replaces_foreign);
            assert_eq!(session.foreign_delegation(), Some(FOREIGN));
            assert!(text.contains("replace another platform's delegation with the version 2 Helix Diamond"), "{text}");
            assert_eq!(flow::execute_restore(&session, world.key.clone(), &quiet).unwrap_err().msg().code, "chain.otherDelegationReplace");
            assert!(world.sent().is_empty());
            session.confirm_replace_foreign();
        } else {
            assert!(!restore.replaces_foreign);
            assert_eq!(session.foreign_delegation(), None);
            assert!(text.contains("delegate the account to the version 2 Helix Diamond again"), "{text}");
        }
        let (lines, log) = lines();
        let outcome = flow::execute_restore(&session, world.key.clone(), &log).unwrap();
        assert_eq!(outcome.tx_type, 4);
        assert!(outcome.reported);
        let sent = world.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].sender, sent[0].to, sent[0].nonce), (world.owner, world.owner, 3));
        assert!(sent[0].data.is_empty(), "a restore sends no call data");
        assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
        let state = world.fake.state.lock().unwrap();
        assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
        // Reported like the other kinds: POST reportUrl {"txHash": ...}.
        assert_eq!(state.reports, vec![(TOKEN.to_string(), outcome.tx_hash.clone())]);
        drop(state);
        // The stored grant acts again (read through the Diamond's getter).
        let rpc = helix_signer_core::net::Rpc::new(RPC, world.fake.transport().rpc.clone()).unwrap();
        assert_eq!(helix_signer_core::chain::read_grant_key(&rpc, &world.owner, &grant, GrantKind::Policy).unwrap(), session_key());
        assert!(lines.lock().unwrap().iter().any(|line| line.code == "log.confirmedRestore"));
    }
}

#[test]
fn restore_of_a_wallet_already_connected_signs_nothing() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    world.serve(restore_plan(&world.owner));
    let (lines, log) = lines();
    let session = fast(flow::prepare_restore(TOKEN, API, RPC, &constants(), None, &world.fake.transport(), &log).unwrap());
    assert!(session.nothing_to_sign());
    assert!(session.summary.restore.as_ref().unwrap().already_connected);
    assert!(session.summary_text().contains("already the version 2 Diamond: nothing to sign"));
    assert!(lines.lock().unwrap().iter().any(|line| line.code == "flow.alreadyConnected"));
    let error = flow::execute_restore(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "flow.alreadyConnected");
    assert!(world.sent().is_empty());
    assert!(world.fake.state.lock().unwrap().reports.is_empty());
}

#[test]
fn restore_plans_are_checked_like_the_others() {
    // Another owner's key, a contract, a wrong or tampered Diamond, an expired plan.
    let world = world();
    world.serve(restore_plan(&world.owner));
    let other = key("another owner");
    let error = flow::prepare_restore(TOKEN, API, RPC, &constants(), Some(&other), &world.fake.transport(), &quiet).unwrap_err();
    assert_eq!(error.msg().code, "flow.wrongKey");
    // The key is checked again when it signs.
    let world = self::world();
    world.serve(restore_plan(&world.owner));
    let session = fast(flow::prepare_restore(TOKEN, API, RPC, &constants(), None, &world.fake.transport(), &quiet).unwrap());
    assert_eq!(flow::execute_restore(&session, other.clone(), &quiet).unwrap_err().msg().code, "flow.wrongKey");
    assert!(world.sent().is_empty());
    type Change = Box<dyn Fn(&World, &mut Value)>;
    let cases: Vec<(Change, &str)> = vec![
        (Box::new(|w: &World, _: &mut Value| { w.fake.state.lock().unwrap().code.insert(w.owner, vec![0x60, 0x80]); }), "is a contract"),
        (Box::new(|_: &World, plan: &mut Value| plan["implementation"] = json!(c::IMPLEMENTATION_V1)), "version 1 Diamond"),
        (Box::new(|_: &World, plan: &mut Value| plan["data"] = json!("0x12345678")), "exactly 0x"),
        (Box::new(|_: &World, plan: &mut Value| plan["expiresAt"] = json!("2026-01-01T00:00:00+00:00")), "has expired"),
        (Box::new(|_: &World, plan: &mut Value| plan["schema"] = json!(c::REVOKE_PLAN_SCHEMA)), "Unsupported plan schema"),
        (Box::new(|w: &World, _: &mut Value| {
            w.fake.state.lock().unwrap().code.insert(Address::constant(c::IMPLEMENTATION), b"\x00malicious".to_vec());
        }), "code hash"),
    ];
    for (change, fragment) in cases {
        let world = self::world();
        let mut plan = restore_plan(&world.owner);
        change(&world, &mut plan);
        world.serve(plan);
        let error = prepare_restore(&world).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Flow);
        assert!(error.message().contains(fragment), "{fragment}: {error}");
        assert!(world.sent().is_empty());
    }
    // A grant plan opened as a restore (and the other way round) is refused.
    let world = self::world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    assert!(prepare_restore(&world).unwrap_err().message().contains("not a 'restore' plan"));
    let world = self::world();
    world.serve(restore_plan(&world.owner));
    assert!(world.prepare().unwrap_err().message().contains("not a 'grant' plan"));
}

#[test]
fn a_grant_may_last_10_years_and_allow_every_uint32_call_count() {
    // 0.7.6: the owner may choose up to 10 years (3653 days; 90 before) and
    // the call count follows the days up to the contract's uint32 (65536
    // from 0.7.3, 4096 before).
    assert_eq!(c::MAX_CALLS, 4_294_967_295);
    assert_eq!((c::MAX_GRANT_DAYS, c::MAX_VALIDITY_SECONDS), (3653, 3653 * 86400 + 3600));
    let world = world();
    for (calls, accepted) in [(4_294_967_295u64, true), (65537, true), (0, false)] {
        let plan = grant_plan(&world.owner, dai_power(), 3652 * 86400, calls);
        let verified = helix_signer_core::verify_grant_plan(&plan, &constants(), None);
        match (accepted, verified) {
            (true, Ok(plan)) => assert_eq!(plan.remaining_calls, calls),
            (false, Err(error)) => assert!(error.message().contains("Grant allows 0 calls; the maximum is 4294967295."), "{error}"),
            (_, other) => panic!("{calls}: {other:?}"),
        }
    }
    let ten_years = grant_plan(&world.owner, dai_power(), 3653 * 86400 + 3000, 256);
    assert!(helix_signer_core::verify_grant_plan(&ten_years, &constants(), None).is_ok());
    let longer = grant_plan(&world.owner, dai_power(), 3653 * 86400 + 3700, 256);
    let error = helix_signer_core::verify_grant_plan(&longer, &constants(), None).unwrap_err();
    assert!(error.message().contains("Grant lasts too long") && error.message().contains("(3653 days)"), "{error}");
}

// ------------------------------------------------------------------ bundles

#[test]
fn a_bundle_is_confirmed_once_and_sent_one_grant_at_a_time() {
    let world = world();
    let plan = bundle_plan(&world.owner, vec![dai_power(), dai_power(), dai_power()], 365 * 86400);
    world.serve(plan.clone());
    let session = world.prepare().unwrap();
    assert_eq!(session.kind, helix_signer_core::PlanKind::Bundle);
    assert_eq!(session.confirm_word(), "AUTHORIZE");
    assert!(session.grant().is_none());
    let text = session.summary_text();
    for fragment in ["3 transactions from the owner to itself", "--- Grant 1 of 3 ---", "--- Grant 3 of 3 ---", "participate on PowerLedger"] {
        assert!(text.contains(fragment), "{fragment}\n{text}");
    }
    let items = session.summary.bundle.as_ref().unwrap();
    assert_eq!(items.iter().map(|item| item.delegates).collect::<Vec<_>>(), vec![true, false, false]);
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.items.len(), 3);
    let sent = world.sent();
    // The first delegates the account (its own nonce 3, the authorization's 4);
    // the others are ordinary self-calls on the next nonces.
    assert_eq!(sent.iter().map(|tx| (tx.tx_type, tx.nonce)).collect::<Vec<_>>(), vec![(4, 3), (2, 5), (2, 6)]);
    assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    let state = world.fake.state.lock().unwrap();
    for (index, item) in plan["items"].as_array().unwrap().iter().enumerate() {
        assert_eq!(hex::encode(&sent[index].data), item["data"].as_str().unwrap()[2..]);
        assert_eq!(state.policy[&world.owner][item["grantId"].as_str().unwrap()], session_key());
        assert_eq!(state.report_bodies[index]["grantId"], item["grantId"]);
        assert_eq!(state.report_bodies[index]["txHash"].as_str().unwrap(), outcome.items[index].tx_hash);
    }
    assert_eq!(outcome.tx_hash, outcome.items[2].tx_hash);
}

#[test]
fn a_bundle_stops_at_the_first_failure_and_says_how_many_were_authorized() {
    let world = world();
    let plan = bundle_plan(&world.owner, vec![dai_power(), dai_power(), dai_power()], 30 * 86400);
    world.serve(plan.clone());
    world.fake.state.lock().unwrap().revert_grant = Some(plan["items"][1]["grantId"].as_str().unwrap().to_string());
    let session = world.prepare().unwrap();
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert!(error.message().contains("authorized 1 of 3 before this"), "{}", error.message());
    // The third was never sent; the first was reported with its grant.
    assert_eq!(world.sent().len(), 2);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.report_bodies.len(), 1);
    assert_eq!(state.report_bodies[0]["grantId"], plan["items"][0]["grantId"]);
}

#[test]
fn bundles_that_are_refused() {
    let world = world();
    let refused = |plan: Value, fragment: &str| {
        world.fake.state.lock().unwrap().fetched.clear();
        world.serve(plan);
        let error = world.prepare().unwrap_err();
        assert!(error.message().contains(fragment), "{fragment}: {}", error.message());
    };
    let good = bundle_plan(&world.owner, vec![dai_power(), dai_power()], 30 * 86400);
    let mut later = good.clone();
    later["items"][1] = grant_plan_at(&world.owner, dai_power(), now(), 31 * 86400, 256);
    refused(later, "do not all end at the same time");
    let mut repeated = good.clone();
    repeated["items"][1] = repeated["items"][0].clone();
    refused(repeated, "repeats a grant or a bot");
    let mut stranger = good.clone();
    let other = key("stranger").address();
    stranger["items"][1] = grant_plan_at(&other, dai_power(), now(), 30 * 86400, 256);
    refused(stranger, "Grant 2 of 2");
    let mut many = good.clone();
    many["items"] = json!(vec![good["items"][0].clone(); 9]);
    refused(many, "1 to 8 grants");
    let mut empty = good.clone();
    empty["items"] = json!([]);
    refused(empty, "1 to 8 grants");
    let mut schema = good.clone();
    schema["schema"] = json!("anubisauto-signer-plan/bundle-3");
    refused(schema, "Unsupported plan schema");
    let mut delegate = good.clone();
    delegate["implementation"] = json!("0x6666666666666666666666666666666666666666");
    refused(delegate, "Wrong delegate");
    let mut item = good.clone();
    item["items"][1]["grantId"] = json!(format!("0x{}", "ab".repeat(32)));
    refused(item, "Grant 2 of 2: Plan grantId does not match the calldata.");
}

#[test]
fn a_bundle_edit_changes_every_grant_s_expiry_and_nothing_else() {
    let world = world();
    world.serve(bundle_plan(&world.owner, vec![dai_power(), dai_power()], 30 * 86400));
    world.fake.state.lock().unwrap().customize = Some(Box::new(|plan, request| {
        let mut answer = plan.clone();
        for item in answer["items"].as_array_mut().unwrap() {
            *item = rebuild(item, request);
        }
        (200, answer)
    }));
    let session = world.prepare().unwrap();
    let until = (now() + 365 * 86400) as i64;
    let request = CustomizeRequest { valid_until: Some(until), remaining_calls: None, rules: Vec::new() };
    let updated = flow::customize(&session, &request, &quiet).unwrap();
    let bundle = updated.bundle().unwrap();
    assert_eq!(bundle.valid_until as i64, until);
    assert!(bundle.items.iter().all(|item| item.valid_until as i64 == until));
    assert_eq!(world.fake.state.lock().unwrap().customized[0], json!({"validUntil": until}));
    // An answer that changes anything else is refused.
    world.fake.state.lock().unwrap().customize = Some(Box::new(|plan, request| {
        let mut answer = plan.clone();
        for item in answer["items"].as_array_mut().unwrap() {
            *item = rebuild(item, &json!({"validUntil": request["validUntil"], "remainingCalls": 9}));
        }
        (200, answer)
    }));
    let changed = flow::customize(&updated, &request, &quiet);
    assert!(changed.is_ok(), "the call count follows the expiry: {:?}", changed.err());
    let mut swapped = world.fake.state.lock().unwrap();
    swapped.customize = Some(Box::new(|plan, request| {
        let mut answer = plan.clone();
        let items = answer["items"].as_array_mut().unwrap();
        items.swap(0, 1);
        for item in items.iter_mut() {
            *item = rebuild(item, request);
        }
        (200, answer)
    }));
    drop(swapped);
    let error = flow::customize(&updated, &request, &quiet).unwrap_err();
    assert!(error.message().contains("may never change"), "{}", error.message());
    let error = flow::customize(&updated, &CustomizeRequest::default(), &quiet).unwrap_err();
    assert!(error.message().contains("only the expiry"), "{}", error.message());
}

// --------------------------------------- bundles that revoke old grants (0.9.3)

/// A world whose account runs a bot on an old policy grant (on ``diamond``).
fn running(diamond: &str) -> (World, String) {
    let world = world();
    world.fake.delegate(&world.owner, diamond);
    let old = format!("0x{}", "0d".repeat(32));
    world.fake.state.lock().unwrap().policy.entry(world.owner).or_default().insert(old.clone(), session_key());
    (world, old)
}

#[test]
fn verify_accepts_a_bundle_2_with_revocations_and_refuses_anything_else() {
    let owner = key("bundle owner").address();
    let old = format!("0x{}", "0d".repeat(32));
    let verify = |plan: &Value| helix_signer_core::verify_bundle_plan(plan, &constants(), None);
    let good = bundle_plan_revoking(&owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&owner, &old, Some(c::IMPLEMENTATION))]);
    let verified = verify(&good).unwrap();
    assert_eq!(verified.items.len(), 1);
    assert_eq!(verified.revokes.len(), 1);
    assert_eq!((verified.revokes[0].grant_id.as_str(), verified.revokes[0].grant_kind), (old.as_str(), GrantKind::Policy));
    assert_eq!(verified.revokes[0].data, format!("{}{}", c::revoke_selector(GrantKind::Policy), &old[2..]));
    // Serializable like the other plans, the revocations included.
    assert_eq!(serde_json::to_value(&verified).unwrap()["revokes"][0]["grantId"], json!(old));
    // A bundle-2 may revoke nothing, a session grant, or name no Diamond (a revocation names the wallet's own, or none).
    let mut none = good.clone();
    none["revokes"] = json!([]);
    assert!(verify(&none).unwrap().revokes.is_empty());
    let mut session_grant = good.clone();
    session_grant["revokes"][0] = revoke_plan(&owner, &old, GrantKind::Session);
    assert_eq!(verify(&session_grant).unwrap().revokes[0].grant_kind, GrantKind::Session);
    let unnamed = bundle_plan_revoking(&owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&owner, &old, None)]);
    assert_eq!(verify(&unnamed).unwrap().revokes[0].named_implementation, None);
    // A bundle-1 is unchanged and revokes nothing.
    assert!(verify(&bundle_plan(&owner, vec![dai_power()], 30 * 86400)).unwrap().revokes.is_empty());

    let refused = |plan: Value, fragment: &str| {
        let error = verify(&plan).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Plan);
        assert!(error.message().contains(fragment), "{fragment}: {}", error.message());
    };
    // A bundle-1 that carries revocations (even none).
    let mut first = good.clone();
    first["schema"] = json!(c::BUNDLE_PLAN_SCHEMA);
    refused(first.clone(), "cannot revoke grants");
    first["revokes"] = json!([]);
    refused(first, "cannot revoke grants");
    // An unknown schema.
    let mut unknown = good.clone();
    unknown["schema"] = json!("anubisauto-signer-plan/bundle-3");
    refused(unknown, "Unsupported plan schema");
    // revokes missing, not a list, or too long.
    let mut missing = good.clone();
    missing.as_object_mut().unwrap().remove("revokes");
    refused(missing, "revokes 0 to 8 grants");
    let mut object = good.clone();
    object["revokes"] = good["revokes"][0].clone();
    refused(object, "revokes 0 to 8 grants");
    let mut many = good.clone();
    many["revokes"] = json!((0..9).map(|index| bundle_revoke(&owner, &format!("0x{:064x}", index + 1), None)).collect::<Vec<_>>());
    refused(many, "revokes 0 to 8 grants");
    // A revocation for another owner (its own plan is consistent, the bundle's owner is not its).
    let stranger = key("stranger").address();
    let mut other = good.clone();
    other["revokes"][0] = bundle_revoke(&stranger, &old, None);
    refused(other, "Revocation 1 of 1 is for another owner.");
    // A revocation of a grant the bundle installs.
    let mut own = good.clone();
    let installed = good["items"][0]["grantId"].as_str().unwrap().to_string();
    own["revokes"][0] = bundle_revoke(&owner, &installed, None);
    refused(own.clone(), "revokes a grant this bundle installs");
    own["revokes"][0] = bundle_revoke(&owner, &installed.to_uppercase().replace("0X", "0x"), None);
    refused(own, "revokes a grant this bundle installs");
    // The same grant twice.
    let mut twice = good.clone();
    twice["revokes"] = json!([bundle_revoke(&owner, &old, None), bundle_revoke(&owner, &old, None)]);
    refused(twice, "revokes a grant twice");
    // Calldata, selector, kind, target, value and Diamond: exactly the rules of a single revoke plan.
    let changed = |field: &str, value: Value| {
        let mut plan = good.clone();
        plan["revokes"][0][field] = value;
        plan
    };
    refused(changed("data", json!(format!("{}{}", c::revoke_selector(GrantKind::Policy), "ee".repeat(32)))), "Revocation 1 of 1: Revoke calldata does not name the plan's grant ID exactly.");
    refused(changed("data", json!(format!("{}{}", c::install_selector(), &old[2..]))), "Revocation 1 of 1: Wrong method selector");
    refused(changed("data", json!(format!("{}{}", c::revoke_selector(GrantKind::Session), &old[2..]))), "Wrong method selector");
    refused(changed("data", json!("0xzz")), "Plan calldata is not hex.");
    refused(changed("grantKind", json!("bundle")), "Unknown grant kind");
    refused(changed("grantId", json!("0x1234")), "Grant ID must be a 0x-prefixed 32-byte hex value.");
    refused(changed("kind", json!("grant")), "Revocation 1 of 1: This is a 'grant' plan, not a 'revoke' plan.");
    refused(changed("schema", json!("anubisauto-signer-plan/bundle-2")), "Revocation 1 of 1: Unsupported plan schema");
    refused(changed("to", json!(stranger.to_checksum())), "not the owner's own address");
    refused(changed("value", json!("0x1")), "moves native value");
    refused(changed("chainId", json!(1)), "Wrong chain");
    refused(changed("implementation", json!("0x6666666666666666666666666666666666666666")), "Wrong delegate");
}

#[test]
fn a_bundle_2_installs_the_new_grant_first_then_revokes_the_old_one_with_one_confirmation() {
    let (world, old) = running(c::IMPLEMENTATION);
    let plan = bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, Some(c::IMPLEMENTATION))]);
    world.serve(plan.clone());
    let session = world.prepare().unwrap();
    assert_eq!(session.kind, helix_signer_core::PlanKind::Bundle);
    assert_eq!(session.confirm_word(), "AUTHORIZE");
    let revokes = session.summary.bundle_revokes.as_ref().unwrap();
    assert_eq!(revokes.len(), 1);
    assert_eq!((revokes[0].grant_id.as_str(), revokes[0].bot_script.as_deref()), (old.as_str(), Some("dai-power")));
    assert_eq!(revokes[0].method, "revokePolicyGrant(bytes32)");
    let text = session.summary_text();
    for fragment in [
        "Transaction: 2 ordinary self-calls, one per grant, then one per old grant revoked (already delegated to Helix)",
        "--- Grant 1 of 1 ---",
        "Revokes:     1 old grant right after the grants above, in the same confirmation: the new settings take over first, then the old grant is revoked",
        "--- Revoke 1 of 1 ---",
        "Bot:         dai-power (its old grant)",
        &format!("Grant ID:    {old} (policy grant)"),
        "Call:        ordinary self-call revokePolicyGrant(bytes32)",
    ] {
        assert!(text.contains(fragment), "{fragment}\n{text}");
    }
    let summary = serde_json::to_value(&session.summary).unwrap();
    assert_eq!(summary["bundleRevokes"][0]["botScript"], "dai-power");
    let (lines, log) = lines();
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    // The grant, then the revocation: two ordinary self-calls on the next nonces.
    let sent = world.sent();
    assert_eq!(sent.iter().map(|tx| (tx.tx_type, tx.nonce)).collect::<Vec<_>>(), vec![(2, 3), (2, 4)]);
    assert_eq!(hex::encode(&sent[0].data), plan["items"][0]["data"].as_str().unwrap()[2..]);
    assert_eq!(format!("0x{}", hex::encode(&sent[1].data)), format!("{}{}", c::revoke_selector(GrantKind::Policy), &old[2..]));
    assert_eq!(outcome.items.len(), 2);
    assert_eq!((outcome.items[0].revoked.as_deref(), outcome.items[1].revoked.as_deref()), (None, Some(old.as_str())));
    assert_eq!(outcome.tx_hash, outcome.items[1].tx_hash);
    let state = world.fake.state.lock().unwrap();
    let new = plan["items"][0]["grantId"].as_str().unwrap();
    assert_eq!(state.policy[&world.owner][new], session_key());
    assert!(!state.policy[&world.owner].contains_key(&old), "the old grant is revoked");
    // Each reported to the bundle's report URL with the grant it installs or revokes.
    assert_eq!(state.report_bodies, vec![
        json!({"txHash": outcome.items[0].tx_hash, "grantId": new}),
        json!({"txHash": outcome.items[1].tx_hash, "grantId": old}),
    ]);
    drop(state);
    let lines = lines.lock().unwrap();
    let codes: Vec<&str> = lines.iter().map(|line| line.code).collect();
    let item = codes.iter().position(|code| *code == "log.bundleItem").unwrap();
    let revoke = codes.iter().position(|code| *code == "log.bundleRevoke").unwrap();
    assert!(item < revoke && codes[revoke..].contains(&"log.confirmedRevoke"), "{codes:?}");
    assert_eq!(lines[revoke].text, "Revoking old grant 1 of 1 (dai-power) ...");
}

#[test]
fn a_version_1_account_moves_with_the_grant_and_revokes_the_old_grant_on_version_2() {
    // The website names the account's Diamond as it is (version 1), or the
    // version 2 one the grant moves it to; both are bound to version 2 when sent.
    for named in [Some(c::IMPLEMENTATION_V1), Some(c::IMPLEMENTATION), None] {
        let (world, old) = running(c::IMPLEMENTATION_V1);
        world.serve(bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, named)]));
        let session = world.prepare().unwrap();
        assert!(session.summary_text().contains("the first is an EIP-7702 type-4 transaction that moves the account from the version 1 to the version 2 Helix Diamond"));
        assert_eq!(session.bundle().unwrap().revokes[0].implementation, Address::constant(c::IMPLEMENTATION));
        let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
        assert_eq!(outcome.items.iter().map(|item| item.tx_type).collect::<Vec<_>>(), vec![4, 2], "{named:?}");
        let state = world.fake.state.lock().unwrap();
        assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
        assert!(!state.policy[&world.owner].contains_key(&old));
    }
    // A plan naming version 1 for an account on version 2 is refused before anything is signed.
    let (world, old) = running(c::IMPLEMENTATION);
    world.serve(bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, Some(c::IMPLEMENTATION_V1))]));
    let error = world.prepare().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Flow);
    assert!(error.message().starts_with(&format!("Wrong delegate {}: this account's grants run on", c::IMPLEMENTATION_V1)), "{error}");
    assert!(world.sent().is_empty());
}

#[test]
fn a_bundle_whose_revocation_fails_keeps_the_new_grants_and_says_the_old_one_is_left() {
    let (world, old) = running(c::IMPLEMENTATION);
    let plan = bundle_plan_revoking(&world.owner, vec![dai_power(), dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, None)]);
    world.serve(plan.clone());
    world.fake.state.lock().unwrap().revert_revoke = Some(old.clone());
    let session = world.prepare().unwrap();
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Flow);
    assert_eq!(error.msg().code, "flow.bundleRevokePartial");
    assert!(error.message().contains("reverted on chain"), "{error}");
    assert!(
        error.message().ends_with("(the new grants are installed and the bot keeps running; the old grant was not revoked: the website shows it, and it can be revoked there)"),
        "{error}"
    );
    assert_eq!(world.sent().len(), 3);
    let state = world.fake.state.lock().unwrap();
    for item in plan["items"].as_array().unwrap() {
        assert_eq!(state.policy[&world.owner][item["grantId"].as_str().unwrap()], session_key());
    }
    assert!(state.policy[&world.owner].contains_key(&old));
    // Only the grants were reported.
    assert_eq!(state.report_bodies.len(), 2);
    drop(state);
    // A grant that fails stops the bundle before any revocation: the old grant keeps the bot running.
    let (world, old) = running(c::IMPLEMENTATION);
    let plan = bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, None)]);
    world.serve(plan.clone());
    world.fake.state.lock().unwrap().revert_grant = Some(plan["items"][0]["grantId"].as_str().unwrap().to_string());
    let session = world.prepare().unwrap();
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert!(error.message().contains("reverted on chain"), "{error}");
    assert_eq!(world.sent().len(), 1);
    assert!(world.fake.state.lock().unwrap().policy[&world.owner].contains_key(&old));
}

#[test]
fn an_old_grant_already_gone_is_skipped_and_one_of_another_kind_is_refused() {
    // Revoked elsewhere since the plan was made: nothing to send for it.
    let (world, old) = running(c::IMPLEMENTATION);
    world.serve(bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, None)]));
    let session = world.prepare().unwrap();
    world.fake.state.lock().unwrap().policy.get_mut(&world.owner).unwrap().remove(&old);
    let (lines, log) = lines();
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    assert_eq!(outcome.items.len(), 1);
    assert_eq!(outcome.items[0].revoked, None);
    assert_eq!(world.sent().len(), 1);
    assert!(lines.lock().unwrap().iter().any(|line| line.code == "log.alreadyRevoked"));
    // A plan revoking a policy grant that is a session grant on chain is refused before signing.
    let (world, old) = running(c::IMPLEMENTATION);
    {
        let mut state = world.fake.state.lock().unwrap();
        state.policy.get_mut(&world.owner).unwrap().remove(&old);
        state.session.entry(world.owner).or_default().insert(old.clone(), session_key());
    }
    world.serve(bundle_plan_revoking(&world.owner, vec![dai_power()], 30 * 86400, vec![bundle_revoke(&world.owner, &old, None)]));
    let error = world.prepare().unwrap_err();
    assert_eq!(error.msg().code, "flow.kindMismatch");
    assert!(world.sent().is_empty());
}

#[test]
fn a_bundle_2_edit_must_revoke_the_same_grants() {
    let (world, old) = running(c::IMPLEMENTATION);
    let other = format!("0x{}", "0e".repeat(32));
    world.fake.state.lock().unwrap().policy.get_mut(&world.owner).unwrap().insert(other.clone(), session_key());
    let owner = world.owner;
    let revokes = vec![bundle_revoke(&owner, &old, None), bundle_revoke(&owner, &other, None)];
    world.serve(bundle_plan_revoking(&owner, vec![dai_power()], 30 * 86400, revokes));
    let answer = |change: fn(&mut Value)| -> CustomizeAnswer {
        Box::new(move |plan, request| {
            let mut answer = plan.clone();
            for item in answer["items"].as_array_mut().unwrap() {
                *item = rebuild(item, request);
            }
            change(&mut answer);
            (200, answer)
        })
    };
    let session = world.prepare().unwrap();
    let until = (now() + 90 * 86400) as i64;
    let request = CustomizeRequest { valid_until: Some(until), remaining_calls: None, rules: Vec::new() };
    // The same revocations: the edit is accepted and they stay.
    world.fake.state.lock().unwrap().customize = Some(answer(|_| {}));
    let updated = flow::customize(&session, &request, &quiet).unwrap();
    let revoked: Vec<&str> = updated.bundle().unwrap().revokes.iter().map(|revoke| revoke.grant_id.as_str()).collect();
    assert_eq!(revoked, vec![old.as_str(), other.as_str()]);
    assert_eq!(updated.summary.bundle_revokes.as_ref().unwrap().len(), 2);
    // Dropped, swapped, replaced or added revocations are refused.
    let changes: [fn(&mut Value); 4] = [
        |plan| {
            plan["revokes"].as_array_mut().unwrap().pop();
        },
        |plan| plan["revokes"].as_array_mut().unwrap().swap(0, 1),
        |plan| {
            let owner = Address::parse(plan["owner"].as_str().unwrap()).unwrap();
            plan["revokes"][1] = bundle_revoke(&owner, &format!("0x{}", "0f".repeat(32)), None);
        },
        |plan| {
            plan["schema"] = json!(c::BUNDLE_PLAN_SCHEMA);
            plan.as_object_mut().unwrap().remove("revokes");
        },
    ];
    for change in changes {
        world.fake.state.lock().unwrap().customize = Some(answer(change));
        let error = flow::customize(&updated, &request, &quiet).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Flow);
        assert!(error.message().contains("The website's new plan changes the grants the bundle revokes."), "{error}");
    }
}

#[test]
fn the_app_registers_its_push_token_with_the_plan_code_and_can_forget_it() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    flow::register_push(&session, "android", "fcm-token:abc", "zh-Hant").unwrap();
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.push_devices.len(), 1);
    assert_eq!(state.push_devices[0].0, TOKEN);
    assert_eq!(state.push_devices[0].1, json!({"platform": "android", "token": "fcm-token:abc", "language": "zh-Hant"}));
    drop(state);
    helix_signer_core::forget_push(API, "fcm-token:abc", &world.fake.transport()).unwrap();
    assert_eq!(world.fake.state.lock().unwrap().forgotten_push, vec!["fcm-token:abc".to_string()]);
}

#[test]
fn a_cancel_before_the_broadcast_sends_nothing() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    session.clone().cancel.cancel(); // a clone (the app's copy) cancels the same signing
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(error.msg().code, "flow.cancelled");
    assert!(world.sent().is_empty());
    assert!(world.fake.state.lock().unwrap().reports.is_empty());
}

#[test]
fn a_cancel_while_waiting_for_the_receipt_stops_waiting_and_names_the_transaction() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let mut session = world.prepare().unwrap();
    session.polling = Polling { timeout: Duration::from_secs(60), interval: Duration::from_millis(10) };
    world.fake.state.lock().unwrap().hold_receipts = true;
    let cancel = session.cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        cancel.cancel();
    });
    let started = std::time::Instant::now();
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    canceller.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(error.msg().code, "chain.waitCancelled");
    let sent = world.sent();
    assert_eq!(sent.len(), 1, "broadcast before the cancel");
    assert!(error.message().contains("already broadcast and may still be confirmed"), "{}", error.message());
    assert!(world.fake.state.lock().unwrap().reports.is_empty());
}

// ------------------------------------------------------------ auto top-up

fn limits() -> helix_signer_core::topup::TopUpConfig {
    helix_signer_core::topup::TopUpConfig {
        gas_wallet: key("auto top-up: gas wallet").address(),
        amount: 20 * WAD,
        below_balance: 60 * WAD,
        daily_cap: 40 * WAD,
        weekly_cap: 60 * WAD,
        total_cap: 200 * WAD,
        valid_until: now() + 365 * 86400,
    }
}

fn connected() -> World {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION);
    world
}

fn on_chain(config: &helix_signer_core::topup::TopUpConfig, sent: u128) -> FakeTopUp {
    FakeTopUp {
        routed: true,
        gas_wallet: config.gas_wallet,
        amount: config.amount,
        below_balance: config.below_balance,
        daily_cap: config.daily_cap,
        weekly_cap: config.weekly_cap,
        total_cap: config.total_cap,
        valid_until: config.valid_until,
        sent,
        used_day: 20 * WAD,
        used_week: 40 * WAD,
    }
}

fn again(world: &World, plan: Value) {
    world.fake.state.lock().unwrap().fetched.clear();
    world.serve(plan);
}

#[test]
fn turning_auto_top_up_on_adds_the_facet_with_the_limits_shown_in_one_self_call() {
    let world = connected();
    let config = limits();
    world.serve(top_up_plan(&world.owner, "enable", Some(&config), &attestor()));
    let session = world.prepare().unwrap();
    assert_eq!(session.kind, helix_signer_core::PlanKind::TopUp);
    assert_eq!(session.confirm_word(), "AUTHORIZE");
    let text = session.summary_text();
    for fragment in [
        "adding the reviewed auto top-up facet",
        "code hash verified",
        &format!("Recipient:   {} (your gas wallet, attested by the platform key)", config.gas_wallet),
        "Top-up:      20 DAI from this account when the gas wallet holds less than 60 DAI",
        "Daily limit: 40 DAI in any 24 hours",
        "Weekly limit: 60 DAI in any 168 hours",
        "Total left:  200 DAI more at most (0 DAI already sent)",
    ] {
        assert!(text.contains(fragment), "{fragment}\n{text}");
    }
    assert!(!text.contains("WARNING"), "{text}");
    flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    let sent = world.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].tx_type, sent[0].to), (2, world.owner), "an ordinary self-call, no new delegation");
    assert_eq!(
        helix_signer_core::address::hex0x(&sent[0].data),
        helix_signer_core::address::hex0x(&helix_signer_core::topup::enable_calldata(&Address::constant(helix_signer_core::topup::FACET), &config))
    );
    let state = world.fake.state.lock().unwrap();
    let top_up = &state.top_up[&world.owner];
    assert!(top_up.routed && top_up.gas_wallet == config.gas_wallet && top_up.total_cap == config.total_cap && top_up.daily_cap == config.daily_cap);
}

#[test]
fn a_website_change_keeps_the_total_and_warns_when_it_raises_a_limit() {
    let world = connected();
    let config = limits();
    world.fake.state.lock().unwrap().top_up.insert(world.owner, on_chain(&config, 150 * WAD));
    // A website plan that names a total is refused, whatever it is.
    let mut raised = config.clone();
    raised.weekly_cap = 100 * WAD;
    let mut plan = top_up_plan(&world.owner, "update", Some(&raised), &attestor());
    plan["config"]["totalCap"] = json!((200 * WAD).to_string());
    again(&world, plan);
    let error = world.prepare().unwrap_err();
    assert!(error.message().contains("may not set its total"), "{}", error.message());
    // Without it: the chain's total stays, and the raise is flagged.
    again(&world, top_up_plan(&world.owner, "update", Some(&raised), &attestor()));
    let session = world.prepare().unwrap();
    let text = session.summary_text();
    assert!(text.contains("WARNING:     the website raises the daily or weekly limit"), "{text}");
    assert!(text.contains("Total left:  50 DAI more at most (150 DAI already sent)"), "{text}");
    flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    let state = world.fake.state.lock().unwrap();
    assert_eq!((state.top_up[&world.owner].weekly_cap, state.top_up[&world.owner].total_cap), (100 * WAD, 200 * WAD));
}

#[test]
fn turning_it_on_again_after_off_names_a_total_and_only_then() {
    let world = connected();
    let config = limits();
    // Off: the facet stays, the limits are cleared, what was sent stays counted.
    world.fake.state.lock().unwrap().top_up.insert(world.owner, FakeTopUp { routed: true, sent: 60 * WAD, ..FakeTopUp::default() });
    // A change without a total cannot turn it on again (the chain's total is 0).
    again(&world, top_up_plan(&world.owner, "update", Some(&config), &attestor()));
    assert!(world.prepare().unwrap_err().message().contains("must name its total"));
    // With one, it can: the room is the total minus what was sent.
    let mut plan = top_up_plan(&world.owner, "update", Some(&config), &attestor());
    plan["config"]["totalCap"] = json!((200 * WAD).to_string());
    plan["data"] = json!(helix_signer_core::address::hex0x(&helix_signer_core::topup::configure_calldata(&config)));
    again(&world, plan);
    let session = world.prepare().unwrap();
    assert!(session.summary_text().contains("Total left:  140 DAI more at most (60 DAI already sent)"), "{}", session.summary_text());
}

#[test]
fn a_website_change_cannot_move_the_recipient_and_off_asks_for_revoke() {
    let world = connected();
    let config = limits();
    world.fake.state.lock().unwrap().top_up.insert(world.owner, on_chain(&config, 0));
    let mut moved = config.clone();
    moved.gas_wallet = key("another wallet").address();
    again(&world, top_up_plan(&world.owner, "update", Some(&moved), &attestor()));
    assert!(world.prepare().unwrap_err().message().contains("may not change its recipient"));
    again(&world, top_up_plan(&world.owner, "off", None, &attestor()));
    let session = world.prepare().unwrap();
    assert_eq!(session.confirm_word(), "REVOKE");
    assert!(session.summary_text().contains("no more top-ups; the 0 DAI already sent stay counted"));
    flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.top_up[&world.owner].gas_wallet, Address::default());
    assert_eq!(helix_signer_core::address::hex0x(&state.sent.last().unwrap().data), c::selector("autoTopUpOff()"));
}

#[test]
fn the_app_changes_the_total_as_what_remains_without_the_website() {
    let world = connected();
    let config = limits();
    world.fake.state.lock().unwrap().top_up.insert(world.owner, on_chain(&config, 150 * WAD));
    let current = flow::read_top_up(RPC, &constants(), &world.owner, &world.fake.transport()).unwrap().unwrap();
    assert_eq!((current.sent, current.total_cap, current.used_day, current.used_week), (150 * WAD, 200 * WAD, 20 * WAD, 40 * WAD));
    let edit = helix_signer_core::topup::AppEdit {
        remaining: 300 * WAD,
        daily_cap: 40 * WAD,
        weekly_cap: 80 * WAD,
        below_balance: 60 * WAD,
        amount: 20 * WAD,
    };
    let session = flow::prepare_app_top_up(RPC, &constants(), &world.owner, &edit, Some(&world.key), &world.fake.transport(), &quiet).unwrap();
    let text = session.summary_text();
    assert!(text.contains("Total left:  300 DAI more at most (150 DAI already sent)"), "{text}");
    assert!(!text.contains("WARNING"), "the owner's own change: {text}");
    flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    let state = world.fake.state.lock().unwrap();
    assert_eq!((state.top_up[&world.owner].total_cap, state.top_up[&world.owner].weekly_cap), (450 * WAD, 80 * WAD));
    assert!(state.requests.iter().all(|(_, path)| !path.contains("/report")), "nothing reported to a website");
}

#[test]
fn a_top_up_plan_that_hides_anything_or_names_another_recipient_is_refused() {
    let world = connected();
    let config = limits();
    let refused = |plan: Value| {
        again(&world, plan);
        world.prepare().unwrap_err().message().to_string()
    };
    // Call data other than the limits shown (here: a larger amount).
    let mut plan = top_up_plan(&world.owner, "enable", Some(&config), &attestor());
    let mut bigger = config.clone();
    bigger.amount = 39 * WAD;
    plan["data"] = json!(helix_signer_core::address::hex0x(&helix_signer_core::topup::enable_calldata(
        &Address::constant(helix_signer_core::topup::FACET),
        &bigger
    )));
    assert!(refused(plan).contains("not exactly the auto top-up it describes"));
    // A recipient the platform key did not attest.
    assert!(refused(top_up_plan(&world.owner, "enable", Some(&config), &key("not the platform"))).contains("gas wallet attestation was signed by"));
    // Another facet.
    let mut plan = top_up_plan(&world.owner, "enable", Some(&config), &attestor());
    plan["facet"] = json!(Address::constant("0x000000000000000000000000000000000000dEaD").to_checksum());
    assert!(refused(plan).contains("only the reviewed facet"));
    // Limits the facet would refuse.
    let mut daily = config.clone();
    daily.daily_cap = 10 * WAD;
    assert!(refused(top_up_plan(&world.owner, "enable", Some(&daily), &attestor())).contains("daily auto top-up limit is less than one top-up"));
    let mut weekly = config.clone();
    weekly.weekly_cap = 30 * WAD;
    assert!(refused(top_up_plan(&world.owner, "enable", Some(&weekly), &attestor())).contains("weekly auto top-up limit is less than the daily limit"));
    // Turning on twice, or changing what was never added.
    world.fake.state.lock().unwrap().top_up.insert(world.owner, FakeTopUp { routed: true, ..FakeTopUp::default() });
    assert!(refused(top_up_plan(&world.owner, "enable", Some(&config), &attestor())).contains("already added"));
    world.fake.state.lock().unwrap().top_up.clear();
    assert!(refused(top_up_plan(&world.owner, "update", Some(&config), &attestor())).contains("not added to this account yet"));
    // A facet whose code is not the reviewed one.
    world.fake.state.lock().unwrap().code.insert(Address::constant(helix_signer_core::topup::FACET), b"other code".to_vec());
    assert!(refused(top_up_plan(&world.owner, "enable", Some(&config), &attestor())).contains("differs from the reviewed"));
    assert!(world.sent().is_empty());
}

#[test]
fn a_plain_account_is_connected_and_gets_auto_top_up_in_one_type4_transaction() {
    let world = world();
    let config = limits();
    world.serve(top_up_plan(&world.owner, "enable", Some(&config), &attestor()));
    let session = world.prepare().unwrap();
    assert!(session.connects());
    assert_eq!(session.foreign_delegation(), None);
    let summary = session.summary.top_up.as_ref().unwrap();
    assert!(summary.connects && summary.moves_from.is_none() && summary.replaces.is_none());
    assert_eq!(summary.delegate, Address::constant(c::IMPLEMENTATION));
    let text = session.summary_text();
    assert!(text.contains("connect the account to Anubis Automation (delegate it to the version 2 Helix Diamond), then add the reviewed auto top-up facet"), "{text}");
    assert!(text.contains("connects the account to Anubis Automation"), "{text}");
    assert_eq!(serde_json::to_value(&session.summary).unwrap()["topUp"]["connects"], true);
    let (lines, log) = lines();
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert!(outcome.reported);
    let sent = world.sent();
    assert_eq!((sent.len(), sent[0].nonce, sent[0].to), (1, 3, world.owner));
    // The owner's authorization for the version 2 Diamond at nonce + 1, then the cut itself.
    assert_eq!(sent[0].authorities, vec![(world.owner, 4, Address::constant(c::IMPLEMENTATION))]);
    assert_eq!(
        hex::encode(&sent[0].data),
        hex::encode(helix_signer_core::topup::enable_calldata(&Address::constant(helix_signer_core::topup::FACET), &config))
    );
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
    assert!(state.top_up[&world.owner].routed && state.top_up[&world.owner].gas_wallet == config.gas_wallet);
    drop(state);
    assert!(lines.lock().unwrap().iter().any(|line| line.code == "log.confirmedTopUpConnected"));
}

#[test]
fn a_version_1_account_moves_to_version_2_when_auto_top_up_is_turned_on() {
    let world = world();
    world.fake.delegate(&world.owner, c::IMPLEMENTATION_V1);
    world.serve(top_up_plan(&world.owner, "enable", Some(&limits()), &attestor()));
    let session = world.prepare().unwrap();
    assert!(session.connects());
    assert_eq!(session.summary.top_up.as_ref().unwrap().moves_from, Some(Address::constant(c::IMPLEMENTATION_V1)));
    assert!(session.summary_text().contains("Moves from:"), "{}", session.summary_text());
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 4);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
    assert!(state.top_up[&world.owner].routed);
}

#[test]
fn auto_top_up_over_another_platform_s_delegation_needs_the_owner_s_confirmation() {
    let world = world();
    world.fake.delegate(&world.owner, FOREIGN);
    world.serve(top_up_plan(&world.owner, "enable", Some(&limits()), &attestor()));
    let mut session = world.prepare().unwrap();
    assert_eq!(session.foreign_delegation(), Some(FOREIGN));
    assert_eq!(session.summary.top_up.as_ref().unwrap().replaces.as_deref(), Some(FOREIGN));
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!((error.kind(), error.msg().code), (ErrorKind::Flow, "chain.otherDelegationReplace"), "{error}");
    assert!(world.sent().is_empty());
    session.confirm_replace_foreign();
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert_eq!(world.fake.state.lock().unwrap().code[&world.owner], delegation(c::IMPLEMENTATION));
}

#[test]
fn auto_top_up_kept_from_an_earlier_connection_is_changed_not_added_again() {
    // Turned off, then the account lost its delegation: the routes stay in its storage.
    let world = world();
    world.fake.state.lock().unwrap().top_up.insert(world.owner, FakeTopUp { routed: true, sent: 20 * WAD, ..FakeTopUp::default() });
    let config = limits();
    world.serve(top_up_plan(&world.owner, "enable", Some(&config), &attestor()));
    let error = world.prepare().unwrap_err();
    assert!(error.message().contains("already added"), "{}", error.message());
    // Turning it on again is a change naming a total (the routes are kept).
    let mut plan = top_up_plan(&world.owner, "update", Some(&config), &attestor());
    plan["config"]["totalCap"] = json!(config.total_cap.to_string());
    again(&world, plan);
    let session = world.prepare().unwrap();
    assert!(session.connects());
    assert!(session.summary_text().contains("connect the account to Anubis Automation again"), "{}", session.summary_text());
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_type, 4);
    let state = world.fake.state.lock().unwrap();
    assert_eq!(state.code[&world.owner], delegation(c::IMPLEMENTATION));
    assert_eq!((state.top_up[&world.owner].gas_wallet, state.top_up[&world.owner].sent), (config.gas_wallet, 20 * WAD));
}

#[test]
fn turning_auto_top_up_off_needs_the_connection() {
    let world = world();
    world.fake.state.lock().unwrap().top_up.insert(world.owner, on_chain(&limits(), 0));
    world.serve(top_up_plan(&world.owner, "off", None, &attestor()));
    let error = world.prepare().unwrap_err();
    assert_eq!(error.msg().code, "topup.notConnected", "{error}");
    assert!(world.sent().is_empty());
}

// ------------------------------------------- an earlier transaction waiting

#[test]
fn an_earlier_transaction_still_waiting_is_awaited_before_signing() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    world.fake.state.lock().unwrap().waiting.insert(world.owner, 3);
    let (lines, log) = lines();
    let outcome = flow::execute_sign(&session, world.key.clone(), &log).unwrap();
    assert_eq!(outcome.tx_type, 4);
    assert_eq!(world.sent()[0].nonce, 3);
    assert!(lines.lock().unwrap().iter().any(|line| line.code == "log.waitingEarlier"));
}

#[test]
fn an_earlier_transaction_that_keeps_waiting_signs_nothing_and_says_why() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    world.fake.state.lock().unwrap().waiting.insert(world.owner, 1000);
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!((error.kind(), error.msg().code), (ErrorKind::Flow, "chain.earlierWaiting"), "{error}");
    assert_eq!(error.msg().param("nonce"), Some("3"));
    assert!(error.message().contains("Do not get a new plan code"), "{}", error.message());
    assert!(world.sent().is_empty());
}

#[test]
fn the_node_s_one_waiting_transaction_rule_is_explained_not_called_a_network_failure() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    world.fake.state.lock().unwrap().send_error = Some("in-flight transaction limit reached for delegated accounts".into());
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert_eq!((error.kind(), error.msg().code), (ErrorKind::Flow, "chain.inFlight"), "{error}");
    assert!(error.message().contains("nothing was sent"), "{}", error.message());
    assert!(world.fake.state.lock().unwrap().reports.is_empty());
}

#[test]
fn a_transaction_the_node_already_holds_is_waited_for() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let session = world.prepare().unwrap();
    world.fake.state.lock().unwrap().send_error = Some("already known".into());
    let outcome = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap();
    assert_eq!(outcome.tx_hash, helix_signer_core::address::hex0x(&helix_signer_core::address::keccak(&world.sent()[0].raw)));
    assert!(outcome.reported);
}

#[test]
fn a_receipt_that_never_comes_says_the_transaction_may_still_be_mined() {
    let world = world();
    world.serve(grant_plan(&world.owner, dai_power(), 7 * 86400, 256));
    let mut session = world.prepare().unwrap();
    session.polling = Polling { timeout: Duration::from_millis(50), interval: Duration::from_millis(10) };
    world.fake.state.lock().unwrap().hold_receipts = true;
    let error = flow::execute_sign(&session, world.key.clone(), &quiet).unwrap_err();
    assert!(error.message().contains("may still be mined later"), "{}", error.message());
    assert!(error.message().contains("do not sign again with a new plan code"), "{}", error.message());
}
