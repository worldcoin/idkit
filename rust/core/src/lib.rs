//! # `IDKit` Core
//!
//! Core Rust implementation of the World ID SDK for Relying Parties.
//! This library provides the core types and logic for interacting with
//! the World ID protocol, including constraint evaluation, proof verification,
//! and cryptographic operations.

#![deny(clippy::all, clippy::pedantic, clippy::nursery)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_const_for_fn)]
#![cfg_attr(target_arch = "wasm32", allow(clippy::future_not_send))]

#[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
pub mod bridge;
pub mod constraints;
pub mod crypto;
pub mod error;
mod nullifier;
pub mod preset;
#[cfg(feature = "rp-signature")]
pub mod rp_signature;
pub mod types;

#[cfg(feature = "conformance")]
pub mod conformance;
#[cfg(any(feature = "wasm-bindings", feature = "conformance"))]
mod request_config;

#[cfg(feature = "wasm-bindings")]
pub mod wasm_bindings;

#[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
pub use bridge::{BridgeConnection, Status};
#[cfg(all(any(feature = "bridge", feature = "bridge-wasm"), feature = "ffi"))]
pub use bridge::{IDKitBuilder, IDKitRequestConfig};
pub use constraints::ConstraintNode;
#[cfg(any(feature = "native-crypto", feature = "wasm-crypto"))]
pub use crypto::CryptoKey;
pub use error::{Error, ErrorReason, Result};
pub use nullifier::Nullifier;
pub use preset::Preset;
pub use types::{
    AppId, BridgeResponseV1, BridgeUrl, CredentialRequest, CredentialType, IDKitResult,
    IntegrityBundle, IntegritySignatureFormat, ProveKitProof, ResponseItem, RpContext, Signal,
    VerificationLevel,
};

// UniFFI scaffolding for core types
#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!("idkit_core");
