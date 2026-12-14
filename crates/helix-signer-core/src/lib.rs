//! Anubis Automation Script Signer core: verify hosted-bot plans against pinned constants,
//! show exactly what will be signed, sign EIP-7702 authorizations and grant
//! transactions with the owner's key on this device, broadcast them to Anubis
//! Chain 6714, and talk to the website (plans, reports, login, grants) and to
//! the dashboard (the loopback companion).
//!
//! The API is blocking; see `API.md` for the overview the CLI and the app
//! build on.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod abi;
pub mod address;
pub mod chain;
pub mod companion;
pub mod constants;
pub mod custom;
pub mod error;
pub mod flow;
pub mod icon;
pub mod integrate;
pub mod keys;
pub mod links;
pub mod message;
pub mod net;
pub mod ping;
pub mod plan;
pub mod pyfmt;
pub mod pyjson;
pub mod register;
pub mod secp;
pub mod summary;
pub mod topup;
pub mod tx;
pub mod website;

/// Version of the signer (``anubisauto-signer --version``).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use address::Address;
pub use chain::{AccountKind, AccountState, Cancel};
pub use constants::{production, Constants, GrantKind, CHAIN_ID, DEFAULT_API, DEFAULT_RPC, OFFICIAL_API_HOST};
pub use custom::{CustomizeRequest, RuleChange};
pub use error::{Error, ErrorKind, Result};
pub use flow::{
    customize, execute_grant_revoke, execute_restore, execute_revoke, execute_sign, forget_push, load_constants, prepare_grant_revoke,
    prepare_restore, prepare_revoke, prepare_sign, register_push, Confirmer, Outcome, RevokeSource, Session, VerifiedPlan,
};
pub use keys::{create_keystore, derivation_path, keystore_json, load_key, Kdf, KeyMaterial, KeySource, Prompter, MNEMONIC_WARNING};
pub use links::{is_official, parse_link, Link, LinkAction};
pub use message::{Message, Param, SiteText};
pub use net::{HttpClient, HttpRequest, HttpResponse, Transport, TransportError};
pub use ping::{send_ping, PingResult};
pub use plan::{
    amount, attestation_digest, check_token, offline_revoke, verify_attestation, verify_bundle_plan, verify_grant_plan,
    verify_restore_plan, verify_revoke_plan, BundlePlan, GrantPlan, RestorePlan, RevokePlan, Rule,
};
pub use ruint::aliases::U256;
pub use summary::{when, GrantSummary, PlanKind, Summary};
pub use website::{check_challenge, GrantRow, Listing, Website};
pub use zeroize::Zeroizing;
