//! `BridgeConnection` management for World ID verification with the [Wallet Bridge](https://github.com/worldcoin/wallet-bridge).

#[cfg(feature = "ffi")]
use crate::preset::Preset;
use crate::{
    crypto::{base64_decode, base64_encode, decrypt, encrypt},
    error::{AppError, Error, ErrorReason, Result},
    types::{
        AppId, BridgeResponseV1, BridgeUrl, CredentialType, IDKitResult, IdentityAttribute,
        IntegrityBundle, ResponseItem, RpContext, VerificationLevel,
    },
    ConstraintNode, Signal,
};
use serde::{Deserialize, Serialize};
use world_id_primitives::{
    ConstraintExpr as ProtocolConstraintExpr, ConstraintNode as ProtocolConstraintNode,
    FieldElement, OprfKeyId, ProofRequest, ProofResponse, ProofType, RequestItem, RequestVersion,
    ResponseItem as ProtocolResponseItem, SessionId, SessionRef,
};

#[cfg(feature = "native-crypto")]
use crate::crypto::CryptoKey;

use std::{
    str::FromStr,
    sync::{Arc, Mutex, PoisonError},
};

// ─────────────────────────────────────────────────────────────────────────────
// Environment
// ─────────────────────────────────────────────────────────────────────────────

/// Environment for the bridge request
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    Default,
    strum::AsRefStr,
    strum::Display,
)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[cfg_attr(feature = "conformance", derive(strum::EnumIter))]
pub enum Environment {
    #[default]
    Production,
    Staging,
    Sandbox,
}

impl Environment {
    #[must_use]
    pub const fn connect_base_url(self) -> &'static str {
        match self {
            Self::Production => "https://world.org/verify",
            Self::Staging => "https://staging.world.org/verify",
            Self::Sandbox => "https://sandbox.world.org/verify",
        }
    }
}

/// Controls the format of the connect URL returned by `IDKitRequestWrapper`
#[cfg(feature = "ffi")]
#[derive(Debug, Clone, uniffi::Enum)]
pub enum ConnectUrlMode {
    /// Return the standard World App connect URL
    Default,
    /// Wrap the connect URL inside an Apple App Clip invocation URL
    AppClip,
}

// ─────────────────────────────────────────────────────────────────────────────
// Request Kind (internal)
// ─────────────────────────────────────────────────────────────────────────────

/// Enum representing the type of proof request
pub enum RequestKind {
    /// Uniqueness proof
    Uniqueness { action: String },
    /// Uniqueness proof that also creates a session.
    UniquenessWithSession { action: String },
    /// Create a new session (returns `session_id` in response)
    CreateSession,
    /// Prove ownership of an existing session
    ProveSession { session_id: String },
}

#[cfg(any(feature = "ffi", feature = "wasm-bindings", feature = "conformance"))]
impl RequestKind {
    pub(crate) fn uniqueness(
        action: &str,
        session_id: Option<&str>,
        allow_legacy_proofs: bool,
    ) -> Result<Self> {
        match session_id {
            None => Ok(Self::Uniqueness {
                action: action.to_owned(),
            }),
            Some("create") if !allow_legacy_proofs => Ok(Self::UniquenessWithSession {
                action: action.to_owned(),
            }),
            Some("create") => Err(Error::InvalidConfiguration(
                "Session-bound uniqueness cannot allow legacy proofs".to_string(),
            )),
            Some(_) => Err(Error::InvalidConfiguration(
                "Uniqueness session_id must be create".to_string(),
            )),
        }
    }
}

/// Bridge request payload sent to initialize a session
#[derive(Debug, Serialize)]
#[allow(dead_code)]
struct BridgeRequestPayload {
    // ---------------------------------------------------
    // -- Legacy fields for World ID 3.0 compatibility --
    // ---------------------------------------------------
    /// Application ID from the Developer Portal
    app_id: String,

    /// Normalized SDK package identifier for request attribution.
    package_name: String,

    /// SDK package version for request attribution.
    package_version: String,

    /// Action ID from the Developer Portal.
    /// Session flows serialize this as an empty string for mobile bridge compatibility.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,

    /// Optional action description
    #[serde(skip_serializing_if = "Option::is_none")]
    action_description: Option<String>,

    /// Hashed signal for legacy compatibility (World App 3.0)
    /// Derived from the request with the max verification level credential type
    signal: String,

    /// Min verification level derived from requests (World App 3.0 compatibility)
    verification_level: VerificationLevel,

    /// RFC 3339 timestamp derived from `rp_context.created_at`.
    /// Only included for the native transport path — World App Android requires it
    /// for request freshness validation (±10 min window).
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<String>,

    // -----------------------------------------------
    // -- New Proof Request fields for World ID 4.0 --
    // -----------------------------------------------
    /// The protocol-level proof request.
    /// Only present for World ID 4.0 requests (constraint-based).
    /// Not included for legacy preset requests (World ID 3.0 only).
    #[serde(skip_serializing_if = "Option::is_none")]
    proof_request: Option<ProofRequest>,

    /// Optional identity attribute filters for identity-attestation presets.
    /// Only present for World ID 4.0 identity check requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    identity_attributes: Option<Vec<IdentityAttribute>>,

    /// Whether to accept legacy (v3) proofs as fallback.
    /// - `true`: Accept both v3 and v4 proofs. Use during migration.
    /// - `false`: Only accept v4 proofs. Use after migration cutoff or for new apps.
    allow_legacy_proofs: bool,

    /// Whether World App should require a user-presence check before verification.
    require_user_presence: bool,

    /// Environment for the bridge request
    environment: Environment,

    /// Optional deep-link callback URL for the World App to redirect to after verification.
    #[serde(skip_serializing_if = "Option::is_none", rename = "return_to_url")]
    return_to: Option<String>,
}

/// Encrypted payload sent to/from the bridge
#[derive(Debug, Serialize, Deserialize)]
pub struct EncryptedPayload {
    /// Base64-encoded initialization vector
    pub iv: String,

    /// Base64-encoded encrypted payload
    pub payload: String,
}

/// Body sent on `POST /request`. `request_id` is optional: when present, the
/// bridge stores under that key with NX semantics (409 on collision); when
/// absent, the bridge generates a UUID v4. Invite-code mode supplies
/// `Some(HKDF(C, "dx"))`; the URL/QR path leaves it `None` and accepts the
/// bridge's UUID.
#[derive(Debug, Serialize)]
struct CreateRequestBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    require_token_to_read_response: Option<bool>,
    iv: String,
    payload: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
}

/// Response from bridge when creating a request. `request_id` is now an
/// opaque string — UUID v4 in URL/QR mode, hex-encoded HKDF output in code
/// mode.
#[derive(Deserialize)]
struct BridgeCreateResponse {
    request_id: String,
    #[serde(default)]
    response_read_token: Option<String>,
}

/// TTL applied to an invite-code request by the bridge (`EXPIRE_AFTER_SECONDS`
/// in wallet-bridge). Used to compute `code_expires_at` locally since the
/// bridge no longer returns it on `POST /request`.
const INVITE_CODE_TTL_SECONDS: u64 = 900;

/// Response from bridge when polling for status
#[derive(Debug, Deserialize)]
struct BridgePollResponse {
    /// Current status
    status: String,

    /// Encrypted response (only present when status is "completed")
    response: Option<EncryptedPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BridgeDebugReport {
    pub transport: &'static str,
    pub generated_at: String,
    pub request_id: String,
    pub request_payload: serde_json::Value,
    /// Decrypted plaintext bridge response payload, captured only once the
    /// poll reaches `completed` and the response is successfully decoded and
    /// decrypted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_payload: Option<String>,
}

// ─────────────────────────────────────────────────────────────────────────────
// Internal Bridge Response Types (for deserialization)
// ─────────────────────────────────────────────────────────────────────────────

impl BridgeResponseV1 {
    fn into_response_item(self, signal_hash: String) -> ResponseItem {
        let identifier = match self.verification_level {
            VerificationLevel::Face => CredentialType::Selfie.to_string(),
            verification_level => verification_level.to_string(),
        };

        ResponseItem::V3 {
            identifier,
            signal_hash,
            proof: self.proof,
            merkle_root: self.merkle_root,
            nullifier: self.nullifier_hash,
            provekit_proof: self.provekit_proof,
        }
    }
}

/// Normalizes the historical app-facing name for schema 11 at the SDK result
/// boundary. The bridge payload remains untouched, and World ID 3.0 continues
/// to use the legacy `face` verification level.
fn normalize_response_identifier(identifier: String, issuer_schema_id: u64) -> String {
    if identifier == "face" && issuer_schema_id == CredentialType::Selfie.issuer_schema_id() {
        CredentialType::Selfie.to_string()
    } else {
        identifier
    }
}

impl ResponseItem {
    /// Converts a protocol `ResponseItem` to an `IDKit` `ResponseItem`.
    ///
    /// Keeps `"0x..."` hex format for nullifiers (not `"nil_..."`/`"snil_..."` canonical format).
    fn from_protocol_item(
        item: world_id_primitives::ResponseItem,
        signal_hash: Option<String>,
        sybil_score: Option<u64>,
    ) -> Result<Self> {
        let is_selfie = item.issuer_schema_id == CredentialType::Selfie.issuer_schema_id();
        let identifier = normalize_response_identifier(item.identifier, item.issuer_schema_id);

        if let Some(session_nullifier) = item.session_nullifier {
            let proof = item
                .proof
                .as_ethereum_representation()
                .map(|v| v.to_string())
                .to_vec();
            let session_nullifier = vec![
                session_nullifier.nullifier().to_string(),
                session_nullifier.action().to_string(),
            ];

            if is_selfie {
                Ok(Self::SelfieSession {
                    identifier,
                    signal_hash,
                    proof,
                    session_nullifier,
                    issuer_schema_id: item.issuer_schema_id,
                    expires_at_min: item.expires_at_min,
                    sybil_score: sybil_score.ok_or(Error::UnexpectedResponse)?,
                })
            } else {
                Ok(Self::Session {
                    identifier,
                    signal_hash,
                    proof,
                    session_nullifier,
                    issuer_schema_id: item.issuer_schema_id,
                    expires_at_min: item.expires_at_min,
                })
            }
        } else if let Some(nullifier) = item.nullifier {
            let proof = item
                .proof
                .as_ethereum_representation()
                .map(|v| v.to_string())
                .to_vec();

            if is_selfie {
                Ok(Self::SelfieV4 {
                    identifier,
                    signal_hash,
                    proof,
                    nullifier: nullifier.inner.to_string(),
                    issuer_schema_id: item.issuer_schema_id,
                    expires_at_min: item.expires_at_min,
                    sybil_score: sybil_score.ok_or(Error::UnexpectedResponse)?,
                })
            } else {
                Ok(Self::V4 {
                    identifier,
                    signal_hash,
                    proof,
                    nullifier: nullifier.inner.to_string(),
                    issuer_schema_id: item.issuer_schema_id,
                    expires_at_min: item.expires_at_min,
                })
            }
        } else {
            Err(Error::UnexpectedResponse)
        }
    }
}

/// A protocol proof response plus the claim extension introduced by Self Check
/// 4.0. The protocol crate intentionally does not model application-specific
/// claims, so this keeps its response as the core `inner` value and preserves
/// optional claims alongside the response item they arrived with.
#[derive(Debug)]
pub(crate) struct ProofResponseWithClaims {
    pub(crate) inner: ProofResponse,
    reason: Option<ErrorReason>,
    claims_by_response: Vec<Option<Vec<FieldElement>>>,
}

impl ProofResponseWithClaims {
    fn without_claims(inner: ProofResponse) -> Self {
        let claims_by_response = vec![None; inner.responses.len()];
        Self {
            inner,
            reason: None,
            claims_by_response,
        }
    }
}

#[derive(Deserialize)]
struct ResponseItemClaims {
    claims: Option<Vec<FieldElement>>,
}

impl<'de> Deserialize<'de> for ProofResponseWithClaims {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let claims_by_response = value
            .get("responses")
            .cloned()
            .map(serde_json::from_value::<Vec<ResponseItemClaims>>)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .unwrap_or_default()
            .into_iter()
            .map(|response| response.claims)
            .collect();
        let reason = value
            .get("reason")
            .cloned()
            .map(crate::error::deserialize_error_reason)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .flatten();
        let inner = serde_json::from_value(value).map_err(serde::de::Error::custom)?;

        Ok(Self {
            inner,
            reason,
            claims_by_response,
        })
    }
}

fn sybil_score_for_response(
    item: &ProtocolResponseItem,
    claims: Option<Vec<FieldElement>>,
) -> Result<Option<u64>> {
    if item.issuer_schema_id != CredentialType::Selfie.issuer_schema_id() {
        return Ok(None);
    }

    let claims = claims.ok_or(Error::UnexpectedResponse)?;
    claims
        .first()
        .map(|score| u64::try_from(*score).map_err(|_| Error::UnexpectedResponse))
        .transpose()
}

pub struct ProofResponseConversionContext<'a, S: std::hash::BuildHasher> {
    pub nonce: String,
    pub action: Option<String>,
    pub action_description: Option<String>,
    pub environment: Option<Environment>,
    pub signal_hashes: &'a std::collections::HashMap<String, String, S>,
    pub identity_attested: Option<bool>,
    pub user_presence_completed: Option<bool>,
    pub require_session: bool,
}

/// Converts a protocol `ProofResponse` to the public `IDKitResult` shape.
///
/// This keeps bridge and native `MiniKit` transports on the same parsing path for
/// proof encoding, nullifier encoding, session nullifiers, and signal hashes.
///
/// # Errors
///
/// Returns an error when the proof response carries a protocol-level error,
/// contains an unexpected response item shape, or contains a session ID that
/// cannot be serialized to the public string format.
pub fn proof_response_to_idkit_result<S: std::hash::BuildHasher>(
    proof_response: world_id_primitives::ProofResponse,
    context: ProofResponseConversionContext<'_, S>,
) -> Result<IDKitResult> {
    proof_response_with_claims_to_idkit_result(
        ProofResponseWithClaims::without_claims(proof_response),
        context,
    )
}

pub(crate) fn proof_response_with_claims_to_idkit_result<S: std::hash::BuildHasher>(
    proof_response: ProofResponseWithClaims,
    context: ProofResponseConversionContext<'_, S>,
) -> Result<IDKitResult> {
    if let Some(error_code) = proof_response.inner.error.as_deref() {
        return Err(Error::AppError(AppError::from_code(error_code)));
    }

    if context.require_session
        && (context.action.is_none()
            || proof_response
                .inner
                .session_id
                .is_none_or(|id| id.commitment == FieldElement::ZERO)
            || proof_response.inner.responses.is_empty()
            || proof_response
                .inner
                .responses
                .iter()
                .any(|item| item.nullifier.is_none() || item.session_nullifier.is_some()))
    {
        return Err(Error::UnexpectedResponse);
    }

    let responses: Vec<ResponseItem> = proof_response
        .inner
        .responses
        .into_iter()
        .zip(proof_response.claims_by_response)
        .map(|item| {
            let (item, claims) = item;
            let incoming_identifier = item.identifier.clone();
            let normalized_identifier =
                normalize_response_identifier(incoming_identifier.clone(), item.issuer_schema_id);
            let signal_hash = context
                .signal_hashes
                .get(&normalized_identifier)
                .or_else(|| context.signal_hashes.get(&incoming_identifier))
                .cloned();
            let sybil_score = sybil_score_for_response(&item, claims)?;
            ResponseItem::from_protocol_item(item, signal_hash, sybil_score)
        })
        .collect::<Result<Vec<_>>>()?;

    let environment = context.environment.unwrap_or_default().to_string();

    if let Some(session_id) = proof_response.inner.session_id {
        let mut result = IDKitResult::new_session(
            context.nonce,
            serde_json::to_value(session_id)?
                .as_str()
                .ok_or_else(|| {
                    Error::InvalidConfiguration(
                        "SessionId did not serialize as a string".to_string(),
                    )
                })?
                .to_owned(),
            context.action_description,
            responses,
            context.user_presence_completed,
            environment,
        );
        if context.require_session {
            result.action = context.action;
            result.identity_attested = context.identity_attested;
        }
        Ok(result)
    } else {
        let mut result = IDKitResult::new(
            "4.0",
            context.nonce,
            context.action,
            context.action_description,
            responses,
            context.user_presence_completed,
            environment,
        );
        result.identity_attested = context.identity_attested;
        Ok(result)
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Bridge Response Types
// ─────────────────────────────────────────────────────────────────────────────

/// Decrypted response from the World App
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BridgeResponse {
    /// Error response
    Error {
        error_code: AppError,
        #[serde(default, deserialize_with = "crate::error::deserialize_error_reason")]
        reason: Option<ErrorReason>,
    },

    /// World ID 4.0 protocol response
    ResponseV2(BridgeResponseV2),

    /// World ID 4.0 protocol response with extensions
    ResponseV2_1 {
        proof_response: ProofResponseWithClaims,
        identity_attested: Option<bool>,
        #[serde(default)]
        user_presence_completed: bool,
        integrity_bundle: Option<IntegrityBundle>,
    },

    /// Multi-credential legacy: bridge sends v3 proofs via `legacy_responses`
    MultiLegacyResponse {
        legacy_responses: Vec<BridgeResponseV1>,
        #[serde(default)]
        user_presence_completed: bool,
        identity_attested: Option<bool>,
        integrity_bundle: Option<IntegrityBundle>,
    },

    /// V1 legacy (old World App 3.0, single credential)
    ResponseV1 {
        #[serde(flatten)]
        response: BridgeResponseV1,
        #[serde(default)]
        user_presence_completed: bool,
        identity_attested: Option<bool>,
        integrity_bundle: Option<IntegrityBundle>,
    },
}

#[derive(Debug, Deserialize)]
struct BridgeResponseV2 {
    /// The response id references request id
    id: String,
    /// Version corresponding to request version
    version: RequestVersion,
    /// Optional session identifier for session proofs
    #[serde(default)]
    session_id: Option<SessionId>,
    /// Protocol-level proof response error
    #[serde(default)]
    error: Option<String>,
    /// Optional application-level detail for a protocol error.
    #[serde(default, deserialize_with = "crate::error::deserialize_error_reason")]
    reason: Option<ErrorReason>,
    /// Per-credential proof responses
    responses: Vec<ResponseItemWithClaims>,
    /// Whether World App completed the requested user-presence check.
    #[serde(default)]
    user_presence_completed: bool,
}

impl BridgeResponseV2 {
    fn into_proof_response(self) -> ProofResponseWithClaims {
        let claims_by_response = self
            .responses
            .iter()
            .map(|response| response.claims.clone())
            .collect();
        let responses = self
            .responses
            .into_iter()
            .map(|response| response.inner)
            .collect();

        ProofResponseWithClaims {
            inner: ProofResponse {
                id: self.id,
                version: self.version,
                session_id: self.session_id,
                error: self.error,
                responses,
            },
            reason: self.reason,
            claims_by_response,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ResponseItemWithClaims {
    #[serde(flatten)]
    inner: ProtocolResponseItem,
    claims: Option<Vec<FieldElement>>,
}

fn user_presence_failure_status(
    require_user_presence: bool,
    user_presence_completed: bool,
) -> Option<Status> {
    if require_user_presence && !user_presence_completed {
        Some(Status::Failed {
            error: AppError::UserPresenceFailed,
            reason: None,
        })
    } else {
        None
    }
}

/// Status of a verification request
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Waiting for World App to retrieve the request
    WaitingForConnection,

    /// World App has retrieved the request, waiting for user confirmation
    AwaitingConfirmation,

    /// User has confirmed and provided proof(s)
    /// For session proofs, `IDKitResult.session_id` will be `Some(id)`
    Confirmed(IDKitResult),

    /// Request has failed
    Failed {
        error: AppError,
        reason: Option<ErrorReason>,
    },
}

/// Parameters for creating a `BridgeConnection`
pub struct BridgeConnectionParams {
    pub app_id: AppId,
    pub package_name: String,
    pub package_version: String,
    pub kind: RequestKind,
    /// Present only on in World ID 4.0 requests
    pub constraints: Option<ConstraintNode>,
    pub rp_context: RpContext,
    pub action_description: Option<String>,
    pub legacy_verification_level: VerificationLevel,
    pub legacy_signal: String,
    pub bridge_url: Option<BridgeUrl>,
    pub allow_legacy_proofs: bool,
    pub require_user_presence: bool,
    /// Optional connect base URL override; takes precedence over the environment mapping.
    pub override_connect_base_url: Option<String>,
    /// Optional deep-link callback URL appended as `return_to` on the connector URL
    pub return_to: Option<String>,
    /// Optional environment override (defaults to Production when not specified)
    pub environment: Option<Environment>,
    /// Present only on World ID 4.0 requests created from `IdentityCheck` presets
    pub identity_attributes: Option<Vec<IdentityAttribute>>,
}

/// A helper struct to cache the signal hashes of a request
/// used to include the signal hash back in the response for convenience, since the bridge does not return them
#[derive(serde::Serialize)]
pub struct CachedSignalHashes {
    /// Signal hashes computed from constraints, keyed by identifier
    pub(crate) signal_hashes: std::collections::HashMap<String, String>,
    /// Legacy signal hash for v3 compatibility
    /// **Note** In legacy bridge requests requesting VerificationLevel.Device
    /// could return an ORB ZKP we still want to return that signal hash
    pub(crate) legacy_signal_hash: String,
}

impl CachedSignalHashes {
    /// Computes signal hashes for both V4 and legacy V3 matching.
    ///
    /// Returns a struct containing:
    /// - `signal_hashes`: Map of `credential_type` → `signal_hash` for V4 response matching
    /// - `legacy_signal_hash`: Hashed legacy signal for V3 response matching (if applicable)
    #[must_use]
    pub fn compute(params: &BridgeConnectionParams) -> Self {
        let mut signal_hashes = std::collections::HashMap::new();

        // Compute signal hashes for V4 constraints (when present)
        if let Some(ref constraints) = params.constraints {
            for item in constraints.collect_items() {
                if let Some(ref signal) = item.signal {
                    let hash = crate::crypto::hash_signal(signal);
                    signal_hashes.insert(item.credential_type.to_string(), hash);
                }
            }
        }

        let legacy_signal_hash =
            crate::crypto::hash_signal(&Signal::from_string(params.legacy_signal.clone()));

        Self {
            signal_hashes,
            legacy_signal_hash,
        }
    }

    /// Gets the signal hash for a given credential type (used for V4 response matching)
    #[must_use]
    pub fn get(&self, identifier: &str) -> Option<String> {
        self.signal_hashes.get(identifier).cloned()
    }

    /// Gets the legacy signal hash (used for V3 response matching)
    #[must_use]
    pub fn legacy(&self) -> String {
        self.legacy_signal_hash.clone()
    }
}

/// A World ID verification connection to the bridge
///
/// Manages the verification flow with World App via the bridge.
pub struct BridgeConnection {
    bridge_url: BridgeUrl,
    #[cfg(feature = "native-crypto")]
    key: CryptoKey,
    key_bytes: Vec<u8>,
    request_id: String,
    response_read_token: Option<String>,
    /// Application ID, kept on the struct so `connect_url()` can stamp it
    /// onto the connector URL as the `a` query param (consumed by the
    /// `world.org/verify` landing page in invite-code mode).
    app_id: String,
    client: reqwest::Client,
    /// Cached signal hashes of the request
    /// Used to add the `signal_hash` back to the idkit response for convenience
    cached_signal_hashes: CachedSignalHashes,
    /// Action identifier (only for uniqueness proofs)
    action: Option<String>,
    /// Action description (only if provided in input)
    action_description: Option<String>,
    /// Nonce from the RP context
    nonce: String,
    /// Optional override for the connect base URL
    override_connect_base_url: Option<String>,
    /// Optional deep-link callback URL appended as `return_to` on the connector URL
    return_to: Option<String>,
    /// Resolved environment for this connection
    environment: Environment,
    /// Whether a successful response must prove user presence was completed.
    require_user_presence: bool,
    /// Whether this uniqueness proof must also create a session.
    require_session: bool,
    /// Decrypted request payload used to create this bridge request.
    request_payload: serde_json::Value,
    /// Latest decrypted bridge response payload captured during polling.
    latest_bridge_payload: Mutex<Option<String>>,
    // ─── Invite-code mode (WDP-73) — None for the legacy URL/QR path ────────
    /// Canonical 6-char Crockford Base32 invite code shown to the user.
    pub(crate) invite_code: Option<String>,
    /// Unix-seconds expiry of the unredeemed code.
    pub(crate) code_expires_at: Option<u64>,
}

/// Supplies deterministic connection state to the native oracle without HTTP or entropy.
/// Response parsing and connector formatting still run through production methods.
#[cfg(feature = "conformance")]
pub(crate) fn conformance_connection(
    context: crate::conformance::ConnectionContext,
) -> Result<BridgeConnection> {
    let key_bytes =
        hex::decode(&context.key_hex).map_err(|error| Error::Crypto(error.to_string()))?;
    let key: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Crypto("Key must be 32 bytes".to_string()))?;
    let app_id = AppId::new(context.app_id)?;
    let bridge_url = context
        .bridge_url
        .map(|url| BridgeUrl::new(url, &app_id))
        .transpose()?
        .unwrap_or_default();
    Ok(BridgeConnection {
        bridge_url,
        key: CryptoKey::new(key, [0; 12]),
        key_bytes,
        request_id: context.request_id,
        response_read_token: None,
        app_id: app_id.to_string(),
        client: reqwest::Client::new(),
        cached_signal_hashes: CachedSignalHashes {
            signal_hashes: context.signal_hashes,
            legacy_signal_hash: context.legacy_signal_hash,
        },
        action: context.action,
        action_description: context.action_description,
        nonce: context.nonce,
        override_connect_base_url: context.override_connect_base_url,
        return_to: context.return_to,
        environment: context.environment,
        require_user_presence: context.require_user_presence,
        require_session: context.session_id.as_deref() == Some("create"),
        request_payload: serde_json::Value::Null,
        latest_bridge_payload: Mutex::new(None),
        invite_code: context.invite_code,
        code_expires_at: None,
    })
}

/// Builds a `BridgeRequestPayload` from params without connecting to the bridge.
///
/// This is the single source of truth for payload construction, used by both
/// the bridge transport (encrypt + send) and the native transport (postMessage).
///
/// # Errors
///
/// Returns an error if constraints are invalid or the signature/nonce format is wrong.
fn build_request_payload(
    params: &BridgeConnectionParams,
    native: bool,
) -> Result<BridgeRequestPayload> {
    build_request_payload_with_id(params, native, None)
}

#[allow(clippy::too_many_lines)]
fn build_request_payload_with_id(
    params: &BridgeConnectionParams,
    native: bool,
    request_id: Option<&str>,
) -> Result<BridgeRequestPayload> {
    if let Some(ref constraints) = params.constraints {
        constraints.validate()?;
    }

    // Extract action and session_id from kind
    // TODO: Clean up session_id handling once the SDK surface can carry the
    // protocol SessionId type directly instead of adapting the `session_<hex>`
    // string form at this bridge boundary.
    let (proof_type, action_fe, session_id_fe, action_str) = match &params.kind {
        RequestKind::Uniqueness { action } | RequestKind::UniquenessWithSession { action } => {
            let bind_session = matches!(params.kind, RequestKind::UniquenessWithSession { .. });
            if bind_session && (params.allow_legacy_proofs || params.constraints.is_none()) {
                return Err(Error::InvalidConfiguration(
                    "Session-bound uniqueness requires World ID v4 without legacy fallback"
                        .to_string(),
                ));
            }
            let fe = FieldElement::from_arbitrary_raw_bytes(action.as_bytes());
            (
                ProofType::Uniqueness,
                Some(fe),
                if bind_session {
                    SessionRef::Create
                } else {
                    SessionRef::None
                },
                Some(action.clone()),
            )
        }
        RequestKind::CreateSession => (
            ProofType::Session,
            None,
            SessionRef::Create,
            Some(String::new()),
        ),
        RequestKind::ProveSession { session_id } => {
            let parsed =
                serde_json::from_value::<SessionId>(serde_json::Value::String(session_id.clone()))
                    .map_err(|_| {
                        Error::InvalidConfiguration("Invalid session_id format".to_string())
                    })?;
            (
                ProofType::Session,
                None,
                SessionRef::Existing(parsed),
                Some(String::new()),
            )
        }
    };

    // Build ProofRequest only when v4 constraints are present
    let proof_request = params
        .constraints
        .as_ref()
        .map(|constraints| -> Result<ProofRequest> {
            let (request_items, constraint_expr) = constraints.to_protocol_top_level()?;
            let signature = alloy_primitives::Signature::from_str(&params.rp_context.signature)
                .map_err(|_| Error::InvalidConfiguration("Invalid signature".to_string()))?;
            let nonce = FieldElement::from_str(&params.rp_context.nonce)
                .map_err(|_| Error::InvalidConfiguration("Invalid nonce format".to_string()))?;

            Ok(ProofRequest {
                id: request_id.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned),
                version: world_id_primitives::RequestVersion::V1,
                proof_type,
                created_at: params.rp_context.created_at,
                expires_at: params.rp_context.expires_at,
                rp_id: params.rp_context.rp_id,
                oprf_key_id: OprfKeyId::new(ruint::aliases::U160::from(
                    params.rp_context.rp_id.into_inner(),
                )),
                action: action_fe,
                session_id: session_id_fe,
                signature,
                nonce,
                requests: request_items,
                constraints: constraint_expr,
            })
        })
        .transpose()?;

    // Legacy v3 payloads send only the signal hash. `Signal::from_string`
    // intentionally mirrors JS `hashSignal`, including decoding valid `0x`
    // strings as bytes so address signals match `abi.encodePacked(address)`.
    let legacy_signal_hash =
        crate::crypto::hash_signal(&Signal::from_string(params.legacy_signal.clone()));

    let timestamp = if native {
        Some(
            time::OffsetDateTime::from_unix_timestamp(params.rp_context.created_at.cast_signed())
                .map_err(|_| Error::InvalidConfiguration("Invalid timestamp".to_string()))?
                .format(&time::format_description::well_known::Rfc3339)
                .map_err(|_| {
                    Error::InvalidConfiguration("Failed to format timestamp".to_string())
                })?,
        )
    } else {
        None
    };

    // Prepare the payload
    let payload = BridgeRequestPayload {
        app_id: params.app_id.as_str().to_string(),
        package_name: params.package_name.clone(),
        package_version: params.package_version.clone(),
        action: action_str,
        action_description: params.action_description.clone(),
        proof_request,
        identity_attributes: params.identity_attributes.clone(),
        verification_level: params.legacy_verification_level,
        signal: legacy_signal_hash,
        timestamp,
        allow_legacy_proofs: params.allow_legacy_proofs,
        require_user_presence: params.require_user_presence,
        environment: params.environment.unwrap_or_default(),
        return_to: params.return_to.clone(),
    };

    Ok(payload)
}

/// Serializes a [`BridgeRequestPayload`] built from `params` to wire JSON.
///
/// # Errors
///
/// Returns an error if payload construction fails or JSON serialization fails.
pub fn build_request_payload_json(
    params: &BridgeConnectionParams,
    native: bool,
) -> Result<serde_json::Value> {
    let payload = build_request_payload(params, native)?;
    serde_json::to_value(&payload).map_err(Into::into)
}

/// Deterministic payload seam; production and the oracle execute the same builder.
#[cfg(feature = "conformance")]
pub(crate) fn conformance_request_payload(
    params: &BridgeConnectionParams,
    native: bool,
    request_id: &str,
) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(build_request_payload_with_id(
        params,
        native,
        Some(request_id),
    )?)?)
}

/// Builds a v1 (`MiniKit` legacy) native payload from `BridgeConnectionParams`.
///
/// This produces the payload format expected by older World App versions that
/// only support verify command v1:
///
/// ```json
/// {
///   "verification_level": "orb",
///   "action": "my-action",
///   "signal": "0x..hashed..",
///   "timestamp": "2024-02-28T16:00:00Z"
/// }
/// ```
///
/// # Errors
///
/// Returns an error if the request kind is not a uniqueness proof.
pub fn build_native_v1_payload(params: &BridgeConnectionParams) -> Result<serde_json::Value> {
    let action = match &params.kind {
        RequestKind::Uniqueness { action } => action.clone(),
        _ => {
            return Err(Error::InvalidConfiguration(
                "v1 native payload only supports uniqueness proofs".to_string(),
            ))
        }
    };

    let signal_hash =
        crate::crypto::hash_signal(&Signal::from_string(params.legacy_signal.clone()));

    let timestamp =
        time::OffsetDateTime::from_unix_timestamp(params.rp_context.created_at.cast_signed())
            .map_err(|_| Error::InvalidConfiguration("Invalid timestamp".to_string()))?
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::InvalidConfiguration("Failed to format timestamp".to_string()))?;

    let payload = serde_json::json!({
        "verification_level": params.legacy_verification_level,
        "action": action,
        "signal": signal_hash,
        "timestamp": timestamp,
    });

    Ok(payload)
}

impl BridgeConnection {
    /// Creates a new bridge connection
    ///
    /// # Arguments
    ///
    /// * `params` - Parameters for creating the connection
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created or the bridge call fails
    #[allow(dead_code, clippy::too_many_lines)]
    pub(crate) async fn create(params: BridgeConnectionParams) -> Result<Self> {
        // Generate encryption key and IV
        #[cfg(feature = "native-crypto")]
        let (key_bytes, nonce_bytes) = crate::crypto::generate_key()?;

        #[cfg(feature = "native-crypto")]
        let key = CryptoKey::new(key_bytes, nonce_bytes);

        #[cfg(not(feature = "native-crypto"))]
        let (key_bytes, nonce_bytes) = crate::crypto::generate_key()?;

        // Build the payload using the shared function (borrows params).
        // Bridge path does not need the timestamp field.
        let payload = build_request_payload(&params, false)?;
        let request_payload = serde_json::to_value(&payload)?;
        let payload_json = serde_json::to_vec(&payload)?;

        // Compute signal hashes before partial moves
        let cached_signal_hashes = CachedSignalHashes::compute(&params);

        // Extract bridge_url after the borrow is done
        let bridge_url = params.bridge_url.unwrap_or_default();

        // Encrypt the payload
        #[cfg(feature = "native-crypto")]
        let encrypted = encrypt(&key_bytes, &nonce_bytes, &payload_json)?;

        #[cfg(not(feature = "native-crypto"))]
        let encrypted = encrypt(&key_bytes, &nonce_bytes, &payload_json)?;

        let body = CreateRequestBody {
            require_token_to_read_response: None,
            iv: base64_encode(&nonce_bytes),
            payload: base64_encode(&encrypted),
            // URL/QR mode lets the bridge mint the request_id (UUID v4).
            request_id: None,
        };

        // Send to bridge
        let client = reqwest::Client::builder()
            .user_agent(format!("idkit-core/{}", env!("CARGO_PKG_VERSION")))
            .build()?;

        let response = client
            .post(bridge_url.join("/request")?)
            .json(&body)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(Error::BridgeError(format!(
                "Bridge request failed with status {}: {}",
                status,
                if body.is_empty() {
                    "no error details"
                } else {
                    &body
                }
            )));
        }

        let create_response: BridgeCreateResponse = response.json().await?;

        // Extract action from kind for result
        let action = match &params.kind {
            RequestKind::Uniqueness { action } | RequestKind::UniquenessWithSession { action } => {
                Some(action.clone())
            }
            _ => None,
        };

        let app_id = params.app_id.as_str().to_string();

        Ok(Self {
            bridge_url,
            #[cfg(feature = "native-crypto")]
            key,
            key_bytes: key_bytes.to_vec(),
            request_id: create_response.request_id,
            response_read_token: None,
            app_id,
            client,
            cached_signal_hashes,
            action,
            action_description: params.action_description,
            nonce: params.rp_context.nonce.clone(),
            override_connect_base_url: params.override_connect_base_url,
            return_to: params.return_to,
            environment: params.environment.unwrap_or_default(),
            require_user_presence: params.require_user_presence,
            require_session: matches!(params.kind, RequestKind::UniquenessWithSession { .. }),
            request_payload,
            latest_bridge_payload: Mutex::new(None),
            invite_code: None,
            code_expires_at: None,
        })
    }

    /// Creates a new bridge connection in invite-code mode (WDP-73).
    ///
    /// Generates a fresh 6-char Crockford Base32 code, derives `index` and
    /// `K` from it via HKDF-SHA256, encrypts the request payload with `K`,
    /// and posts the new shape to `POST /request`. The encryption key never
    /// reaches the bridge — only the index and ciphertext do.
    ///
    /// Retries once on a 409 conflict (vanishingly rare collision on the
    /// `code:idx:<index>` lookup; ~10⁻¹⁰ across two attempts at realistic
    /// active-code rates). Beyond that, surfaces the error — sustained
    /// collisions indicate a bridge or entropy-budget misconfiguration.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created or the bridge call
    /// fails after retries.
    #[allow(dead_code)]
    pub(crate) async fn create_for_invite_code(params: BridgeConnectionParams) -> Result<Self> {
        const MAX_ATTEMPTS: u8 = 2;

        // Silent retry: a single collision is statistically expected zero
        // times across the lifetime of a healthy deployment. If we ever burn
        // both attempts, the BridgeError surfaces with enough detail for the
        // caller's log infrastructure to flag it.
        for attempt in 1..=MAX_ATTEMPTS {
            match try_create_invite_code_request(&params).await {
                Ok(connection) => return Ok(connection),
                Err(CreateCodeError::Conflict) if attempt < MAX_ATTEMPTS => {}
                Err(CreateCodeError::Conflict) => {
                    return Err(Error::BridgeError(
                        "invite-code index collision after retries — bridge or entropy budget misconfigured"
                            .to_string(),
                    ));
                }
                Err(CreateCodeError::Other(e)) => return Err(e),
            }
        }
        unreachable!("loop returns or errors on the final attempt")
    }

    /// Returns the connect URL for World App.
    ///
    /// In URL/QR mode this is the deeplink that opens World App. In
    /// invite-code mode it is the same URL with `&c=<canonical_code>&a=<app_id>`
    /// appended; the `world.org/verify` server inspects those params and
    /// renders a landing page that displays the code (rather than redirecting
    /// straight into World App). Backwards-compatible: clients that ignore
    /// `c` / `a` see the original URL/QR-mode shape.
    #[must_use]
    pub fn connect_url(&self) -> String {
        let key_b64 = base64_encode(&self.key_bytes);
        let bridge_param = if self.bridge_url == BridgeUrl::default() {
            String::new()
        } else {
            format!("&b={}", urlencoding::encode(self.bridge_url.as_str()))
        };
        let return_to_param = self
            .return_to
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("&return_to={}", urlencoding::encode(value)))
            .unwrap_or_default();
        // Invite-code mode adds `c` (canonical code) and `a` (app id). The
        // canonical code is Crockford Base32, so it's URL-safe by construction
        // and doesn't need percent-encoding; the app id is too, but we encode
        // it defensively in case the format ever loosens.
        let invite_code_params = self
            .invite_code
            .as_deref()
            .map(|code| format!("&c={}&a={}", code, urlencoding::encode(&self.app_id)))
            .unwrap_or_default();

        let base_url = self
            .override_connect_base_url
            .as_deref()
            .unwrap_or_else(|| self.environment.connect_base_url());

        format!(
            "{}?t=wld&i={}&k={}{}{}{}",
            base_url,
            self.request_id,
            urlencoding::encode(&key_b64),
            return_to_param,
            bridge_param,
            invite_code_params
        )
    }

    fn store_bridge_payload(&self, payload: String) {
        *self
            .latest_bridge_payload
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(payload);
    }

    #[must_use]
    pub fn get_debug_report(&self) -> BridgeDebugReport {
        let response_payload = self
            .latest_bridge_payload
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();

        BridgeDebugReport {
            transport: "bridge",
            generated_at: current_timestamp_rfc3339(),
            request_id: self.request_id.clone(),
            request_payload: self.request_payload.clone(),
            response_payload,
        }
    }

    /// Polls the bridge for the current status (non-blocking)
    ///
    /// Client-provided request IDs use the response-read token when returned at
    /// creation. Server-generated IDs use unauthenticated polling.
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails or the response is invalid
    #[allow(clippy::too_many_lines)]
    pub async fn poll_for_status(&self) -> Result<Status> {
        let request = self.client.get(
            self.bridge_url
                .join(&format!("/response/{}", self.request_id))?,
        );
        let request = match &self.response_read_token {
            Some(token) => request.bearer_auth(token),
            None => request,
        };
        let response = request.send().await?;

        let status = response.status();
        if status == reqwest::StatusCode::REQUEST_TIMEOUT
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status.is_server_error()
        {
            return Err(Error::BridgeError(format!(
                "Polling bridge returned HTTP {status}"
            )));
        }

        if !response.status().is_success() {
            return Ok(Status::Failed {
                error: AppError::ConnectionFailed,
                reason: None,
            });
        }

        let poll_response: BridgePollResponse = response.json().await?;

        self.handle_poll_response(poll_response)
    }

    #[cfg(feature = "conformance")]
    pub(crate) fn conformance_poll_response(&self, response: &[u8]) -> Result<Status> {
        self.handle_poll_response(serde_json::from_slice(response)?)
    }

    fn handle_poll_response(&self, poll_response: BridgePollResponse) -> Result<Status> {
        match poll_response.status.as_str() {
            "initialized" => Ok(Status::WaitingForConnection),
            "retrieved" => Ok(Status::AwaitingConfirmation),
            "completed" => {
                let Some(encrypted) = poll_response.response else {
                    return Err(Error::UnexpectedResponse);
                };

                let iv = base64_decode(&encrypted.iv)?;
                let ciphertext = base64_decode(&encrypted.payload)?;

                // Both paths use the IV from the encrypted response (not stored nonce)
                // because the authenticator encrypts with its own nonce
                #[cfg(feature = "native-crypto")]
                let plaintext = decrypt(&self.key.key, &iv, &ciphertext)?;

                #[cfg(not(feature = "native-crypto"))]
                let plaintext = decrypt(&self.key_bytes, &iv, &ciphertext)?;

                // Capture the decrypted plaintext for debugging only once the
                // response is both decoded and decrypted successfully.
                self.store_bridge_payload(String::from_utf8_lossy(&plaintext).into_owned());

                self.handle_decrypted_response(&plaintext)
            }
            _ => Err(Error::UnexpectedResponse),
        }
    }

    fn requires_v4_proof(&self) -> bool {
        self.require_session
            || (self.request_payload["proof_request"].is_object()
                && self.request_payload["allow_legacy_proofs"].as_bool() == Some(false))
    }

    pub(crate) fn handle_decrypted_response(&self, plaintext: &[u8]) -> Result<Status> {
        let bridge_response: BridgeResponse = serde_json::from_slice(plaintext)?;

        match bridge_response {
            BridgeResponse::MultiLegacyResponse { .. } | BridgeResponse::ResponseV1 { .. }
                if self.requires_v4_proof() =>
            {
                Ok(Status::Failed {
                    error: AppError::UnexpectedResponse,
                    reason: Some(ErrorReason::LegacyProofNotAllowed),
                })
            }
            BridgeResponse::Error { error_code, reason } => Ok(Status::Failed {
                error: error_code,
                reason,
            }),
            BridgeResponse::ResponseV2(response) => {
                let user_presence_completed = response.user_presence_completed;
                self.handle_bridge_v2_response(
                    response.into_proof_response(),
                    None,
                    None,
                    user_presence_completed,
                )
            }
            BridgeResponse::ResponseV2_1 {
                proof_response,
                identity_attested,
                user_presence_completed,
                integrity_bundle,
            } => self.handle_bridge_v2_response(
                proof_response,
                identity_attested,
                integrity_bundle,
                user_presence_completed,
            ),
            BridgeResponse::MultiLegacyResponse {
                legacy_responses,
                user_presence_completed,
                integrity_bundle,
                identity_attested,
            } => {
                if let Some(status) = user_presence_failure_status(
                    self.require_user_presence,
                    user_presence_completed,
                ) {
                    return Ok(status);
                }
                let responses: Vec<ResponseItem> = legacy_responses
                    .into_iter()
                    .map(|item| {
                        // Search the `signal_hashes` or fallback to legacy signal hash for v3 responses since the bridge does not return signal hashes
                        let signal_hash = self
                            .cached_signal_hashes
                            .get(item.verification_level.as_ref())
                            .unwrap_or_else(|| self.cached_signal_hashes.legacy());
                        item.into_response_item(signal_hash)
                    })
                    .collect();

                let mut result = IDKitResult::new(
                    "3.0",
                    self.nonce.clone(),
                    self.action.clone(),
                    self.action_description.clone(),
                    responses,
                    self.require_user_presence
                        .then_some(user_presence_completed),
                    self.environment.as_ref(),
                );
                result.identity_attested = identity_attested;
                result.integrity_bundle = integrity_bundle;

                Ok(Status::Confirmed(result))
            }
            BridgeResponse::ResponseV1 {
                response,
                user_presence_completed,
                integrity_bundle,
                identity_attested,
            } => {
                if let Some(status) = user_presence_failure_status(
                    self.require_user_presence,
                    user_presence_completed,
                ) {
                    return Ok(status);
                }

                // V1 responses are always protocol 3.0
                // For V1 we don't have identifier, use verification_level as key
                let signal_hash = self.cached_signal_hashes.legacy();
                let item = response.into_response_item(signal_hash);
                let mut result = IDKitResult::new(
                    "3.0",
                    self.nonce.clone(),
                    self.action.clone(),
                    self.action_description.clone(),
                    vec![item],
                    self.require_user_presence
                        .then_some(user_presence_completed),
                    self.environment.as_ref(),
                );
                result.identity_attested = identity_attested;
                result.integrity_bundle = integrity_bundle;

                Ok(Status::Confirmed(result))
            }
        }
    }

    fn handle_bridge_v2_response(
        &self,
        proof_response: ProofResponseWithClaims,
        identity_attested: Option<bool>,
        integrity_bundle: Option<IntegrityBundle>,
        user_presence_completed: bool,
    ) -> Result<Status> {
        // Protocol-level errors take precedence over user-presence enforcement.
        if let Some(error_code) = proof_response.inner.error.as_deref() {
            return Ok(Status::Failed {
                error: AppError::from_code(error_code),
                reason: proof_response.reason,
            });
        }

        if let Some(status) =
            user_presence_failure_status(self.require_user_presence, user_presence_completed)
        {
            return Ok(status);
        }

        let mut result = proof_response_with_claims_to_idkit_result(
            proof_response,
            ProofResponseConversionContext {
                nonce: self.nonce.clone(),
                action: self.action.clone(),
                action_description: self.action_description.clone(),
                environment: Some(self.environment),
                signal_hashes: &self.cached_signal_hashes.signal_hashes,
                identity_attested,
                user_presence_completed: self
                    .require_user_presence
                    .then_some(user_presence_completed),
                require_session: self.require_session,
            },
        )?;
        result.integrity_bundle = integrity_bundle;

        Ok(Status::Confirmed(result))
    }

    /// Returns the request ID for this request.
    ///
    /// In URL/QR mode this is a UUID v4 generated by the bridge; in
    /// invite-code mode it is the lowercase-hex `HKDF(C, "dx")` the RP sent
    /// on `POST /request`.
    #[must_use]
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// Unix-seconds expiry of the unredeemed code, if this connection was
    /// created in invite-code mode.
    #[must_use]
    pub const fn code_expires_at(&self) -> Option<u64> {
        self.code_expires_at
    }
}

/// Internal error type for the invite-code create path. Lets the retry loop
/// distinguish 409-on-collision (retryable) from anything else (not).
enum CreateCodeError {
    Conflict,
    Other(Error),
}

impl From<Error> for CreateCodeError {
    fn from(e: Error) -> Self {
        Self::Other(e)
    }
}

/// Current Unix-seconds, branching on target. `std::time::SystemTime::now()`
/// panics on `wasm32-unknown-unknown` (no system clock); the WASM build uses
/// `js_sys::Date::now()` against the host's clock instead.
fn current_unix_seconds() -> Result<u64> {
    #[cfg(target_arch = "wasm32")]
    {
        let ms = js_sys::Date::now();
        if !ms.is_finite() || ms < 0.0 {
            return Err(Error::BridgeError(
                "host clock returned a non-finite or negative timestamp".into(),
            ));
        }
        Ok((ms / 1000.0) as u64)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .map_err(|_| Error::BridgeError("system time before UNIX epoch".into()))
    }
}

fn current_timestamp_rfc3339() -> String {
    let Ok(seconds) = current_unix_seconds() else {
        return "1970-01-01T00:00:00Z".to_string();
    };
    let Ok(seconds) = i64::try_from(seconds) else {
        return "1970-01-01T00:00:00Z".to_string();
    };
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(seconds) else {
        return "1970-01-01T00:00:00Z".to_string();
    };
    datetime
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

#[allow(dead_code)]
async fn try_create_invite_code_request(
    params: &BridgeConnectionParams,
) -> std::result::Result<BridgeConnection, CreateCodeError> {
    use crate::crypto::{
        generate_invite_code, generate_nonce, hkdf_invite_index_hex, hkdf_invite_key,
    };

    let code = generate_invite_code()?;
    let key_bytes = hkdf_invite_key(&code);
    // HKDF(C, "dx") becomes the request_id we hand to the bridge directly —
    // no separate `index` field. The bridge has been simplified to a generic
    // content-addressable single-use store keyed by any opaque string.
    let request_id = hkdf_invite_index_hex(&code);

    // The AES-GCM nonce is fresh-random per request. Deriving it from the
    // code would reuse the same (K, IV) pair across any retry for that code,
    // breaking AES-GCM's contract — and the code is single-use anyway, so
    // there's nothing to gain from determinism.
    let nonce_bytes = generate_nonce()?;

    let payload = build_request_payload(params, false)?;
    let request_payload = serde_json::to_value(&payload).map_err(Error::from)?;
    let payload_json = serde_json::to_vec(&payload).map_err(Error::from)?;
    let encrypted = encrypt(&key_bytes, &nonce_bytes, &payload_json)?;

    let body = CreateRequestBody {
        require_token_to_read_response: Some(true),
        iv: base64_encode(&nonce_bytes),
        payload: base64_encode(&encrypted),
        request_id: Some(request_id.clone()),
    };

    let cached_signal_hashes = CachedSignalHashes::compute(params);
    let bridge_url = params.bridge_url.clone().unwrap_or_default();
    let client = reqwest::Client::builder()
        .user_agent(format!("idkit-core/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Error::from)?;

    let response = client
        .post(bridge_url.join("/request")?)
        .json(&body)
        .send()
        .await
        .map_err(|e| Error::BridgeError(format!("Bridge request failed: {e}")))?;

    if response.status() == reqwest::StatusCode::CONFLICT {
        return Err(CreateCodeError::Conflict);
    }
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(Error::BridgeError(format!(
            "Bridge /request (code) failed with status {status}: {}",
            if body.is_empty() {
                "no error details"
            } else {
                &body
            }
        ))
        .into());
    }

    // Validate that the bridge stored the request under the id we sent.
    // World App will derive the same id from the user-typed code and read via
    // `GET /request/:request_id`; if a misbehaving bridge or proxy silently
    // assigned a different id, the request would never be retrievable from
    // the World App side and we'd fail in a confusing way much later in the
    // poll loop. Catching the mismatch here surfaces the contract violation
    // at creation time.
    let echoed: BridgeCreateResponse = response
        .json()
        .await
        .map_err(|e| Error::BridgeError(format!("Failed to parse bridge response: {e}")))?;
    if echoed.request_id != request_id {
        return Err(Error::BridgeError(format!(
            "Bridge echoed mismatched request_id (sent {request_id}, got {})",
            echoed.request_id
        ))
        .into());
    }

    // Bridge no longer reports the unredeemed-code expiry; it ships
    // `EXPIRE_AFTER_SECONDS` (900s) on every row, including code-mode rows,
    // so we synthesize the deadline here so adopters can still drive
    // countdowns off `code_expires_at()`.
    let code_expires_at = current_unix_seconds()? + INVITE_CODE_TTL_SECONDS;

    let action = match &params.kind {
        RequestKind::Uniqueness { action } | RequestKind::UniquenessWithSession { action } => {
            Some(action.clone())
        }
        _ => None,
    };

    #[cfg(feature = "native-crypto")]
    let key = CryptoKey::new(key_bytes, nonce_bytes);

    Ok(BridgeConnection {
        bridge_url,
        #[cfg(feature = "native-crypto")]
        key,
        key_bytes: key_bytes.to_vec(),
        request_id,
        response_read_token: echoed.response_read_token,
        app_id: params.app_id.as_str().to_string(),
        client,
        cached_signal_hashes,
        action,
        action_description: params.action_description.clone(),
        nonce: params.rp_context.nonce.clone(),
        override_connect_base_url: params.override_connect_base_url.clone(),
        return_to: params.return_to.clone(),
        environment: params.environment.unwrap_or_default(),
        require_user_presence: params.require_user_presence,
        require_session: matches!(params.kind, RequestKind::UniquenessWithSession { .. }),
        request_payload,
        latest_bridge_payload: Mutex::new(None),
        invite_code: Some(code),
        code_expires_at: Some(code_expires_at),
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// UniFFI bindings
// ─────────────────────────────────────────────────────────────────────────────

/// FFI projection of the plaintext bridge request payload, exposed for SDK
/// debug/contract inspection and fixture authoring.
///
/// This is a strongly-typed view of the private wire type [`BridgeRequestPayload`].
/// It re-declares the payload's fields as FFI-compatible types because a
/// `uniffi::Record` cannot reference the foreign `ProofRequest` or
/// `serde_json::Value` directly. Construct it via [`TryFrom<BridgeRequestPayload>`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct BridgeRequestPayloadWrapper {
    pub app_id: String,
    pub package_name: String,
    pub package_version: String,
    pub action: Option<String>,
    pub action_description: Option<String>,
    pub signal: String,
    pub verification_level: VerificationLevel,
    pub timestamp: Option<String>,
    pub proof_request: Option<ProofRequestWrapper>,
    /// Identity-attribute predicates, reusing the same native [`IdentityAttribute`]
    /// enum developers configure for presets like `identity_check`.
    pub identity_attributes: Option<Vec<IdentityAttribute>>,
    pub allow_legacy_proofs: bool,
    pub require_user_presence: bool,
    pub environment: Environment,
    pub return_to_url: Option<String>,
}

/// FFI projection of the protocol-level proof request embedded in
/// [`BridgeRequestPayloadWrapper`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ProofRequestWrapper {
    pub id: String,
    pub version: u8,
    pub proof_type: String,
    pub rp_id: String,
    pub oprf_key_id: String,
    pub session_id: Option<String>,
    pub action: Option<String>,
    pub signature: String,
    pub nonce: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub proof_requests: Vec<CredentialRequestWrapper>,
    pub constraints: Option<Arc<ConstraintNodeWrapper>>,
}

/// FFI projection of a credential request item inside
/// [`ProofRequestWrapper::proof_requests`].
///
/// Maps the protocol `RequestItem` 1:1.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CredentialRequestWrapper {
    /// RP-defined identifier matched against constraints and responses (e.g. `passport`).
    pub identifier: String,
    /// Credential schema + issuer pair from the `CredentialSchemaIssuerRegistry`.
    pub issuer_schema_id: u64,
    /// `0x`-prefixed hex signal bound into the proof, when present.
    pub signal: Option<String>,
    /// Minimum `genesis_issued_at` the credential must meet, when constrained.
    pub genesis_issued_at_min: Option<u64>,
    /// Minimum credential expiration required for the proof, when constrained.
    pub expires_at_min: Option<u64>,
}

/// Constraint tree branch kind exposed to mobile SDKs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum ConstraintKindWrapper {
    Type,
    All,
    Any,
    Enumerate,
}

/// Mobile-safe view of a protocol constraint node.
///
/// This is an object rather than a recursive enum because `UniFFI` clients cannot
/// consistently represent indirect recursive enums across Swift and Kotlin.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct ConstraintNodeWrapper {
    kind: ConstraintKindWrapper,
    identifier: Option<String>,
    children: Vec<Arc<Self>>,
}

#[cfg(feature = "ffi")]
#[uniffi::export]
impl ConstraintNodeWrapper {
    #[must_use]
    pub fn kind(&self) -> ConstraintKindWrapper {
        self.kind
    }

    #[must_use]
    pub fn identifier(&self) -> Option<String> {
        self.identifier.clone()
    }

    #[must_use]
    pub fn children(&self) -> Vec<Arc<Self>> {
        self.children.clone()
    }
}

fn proof_type_wire_name(proof_type: ProofType) -> &'static str {
    match proof_type {
        ProofType::Uniqueness => "uniqueness",
        ProofType::Session => "session",
    }
}

fn proof_request_wire_value(proof_request: &ProofRequest) -> Result<serde_json::Value> {
    serde_json::to_value(proof_request).map_err(Error::from)
}

fn scalar_wire_string(value: &serde_json::Value, field_name: &str) -> Result<String> {
    match value {
        serde_json::Value::String(value) => Ok(value.clone()),
        serde_json::Value::Number(value) => Ok(value.to_string()),
        serde_json::Value::Bool(value) => Ok(value.to_string()),
        _ => Err(Error::InvalidConfiguration(format!(
            "proof_request.{field_name} did not serialize as a scalar"
        ))),
    }
}

fn required_wire_scalar(wire: &serde_json::Value, field_name: &str) -> Result<String> {
    let value = wire.get(field_name).ok_or_else(|| {
        Error::InvalidConfiguration(format!("proof_request.{field_name} is missing"))
    })?;
    scalar_wire_string(value, field_name)
}

fn optional_wire_scalar(wire: &serde_json::Value, field_name: &str) -> Result<Option<String>> {
    match wire.get(field_name) {
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(value) => scalar_wire_string(value, field_name).map(Some),
    }
}

fn required_wire_u8(wire: &serde_json::Value, field_name: &str) -> Result<u8> {
    let value = wire.get(field_name).ok_or_else(|| {
        Error::InvalidConfiguration(format!("proof_request.{field_name} is missing"))
    })?;
    let number = value.as_u64().ok_or_else(|| {
        Error::InvalidConfiguration(format!(
            "proof_request.{field_name} did not serialize as an integer"
        ))
    })?;
    u8::try_from(number).map_err(|_| {
        Error::InvalidConfiguration(format!("proof_request.{field_name} is out of range"))
    })
}

impl TryFrom<RequestItem> for CredentialRequestWrapper {
    type Error = Error;

    fn try_from(item: RequestItem) -> Result<Self> {
        Ok(Self {
            identifier: item.identifier,
            issuer_schema_id: item.issuer_schema_id,
            signal: item
                .signal
                .map(|signal| format!("0x{}", hex::encode(signal))),
            genesis_issued_at_min: item.genesis_issued_at_min,
            expires_at_min: item.expires_at_min,
        })
    }
}

impl From<ProtocolConstraintExpr<'_>> for ConstraintNodeWrapper {
    fn from(expr: ProtocolConstraintExpr<'_>) -> Self {
        match expr {
            ProtocolConstraintExpr::All { all } => Self {
                kind: ConstraintKindWrapper::All,
                identifier: None,
                children: all.into_iter().map(Self::from).map(Arc::new).collect(),
            },
            ProtocolConstraintExpr::Any { any } => Self {
                kind: ConstraintKindWrapper::Any,
                identifier: None,
                children: any.into_iter().map(Self::from).map(Arc::new).collect(),
            },
            ProtocolConstraintExpr::Enumerate { enumerate } => Self {
                kind: ConstraintKindWrapper::Enumerate,
                identifier: None,
                children: enumerate
                    .into_iter()
                    .map(Self::from)
                    .map(Arc::new)
                    .collect(),
            },
        }
    }
}

impl From<ProtocolConstraintNode<'_>> for ConstraintNodeWrapper {
    fn from(node: ProtocolConstraintNode<'_>) -> Self {
        match node {
            ProtocolConstraintNode::Type(identifier) => Self {
                kind: ConstraintKindWrapper::Type,
                identifier: Some(identifier.into_owned()),
                children: Vec::new(),
            },
            ProtocolConstraintNode::Expr(expr) => Self::from(expr),
        }
    }
}

impl TryFrom<ProofRequest> for ProofRequestWrapper {
    type Error = Error;

    fn try_from(proof_request: ProofRequest) -> Result<Self> {
        let wire = proof_request_wire_value(&proof_request)?;
        let constraints = proof_request
            .constraints
            .map(ConstraintNodeWrapper::from)
            .map(Arc::new);

        Ok(Self {
            id: proof_request.id,
            version: required_wire_u8(&wire, "version")?,
            proof_type: proof_type_wire_name(proof_request.proof_type).to_string(),
            rp_id: proof_request.rp_id.to_string(),
            oprf_key_id: required_wire_scalar(&wire, "oprf_key_id")?,
            session_id: optional_wire_scalar(&wire, "session_id")?,
            action: optional_wire_scalar(&wire, "action")?,
            signature: required_wire_scalar(&wire, "signature")?,
            nonce: required_wire_scalar(&wire, "nonce")?,
            created_at: proof_request.created_at,
            expires_at: proof_request.expires_at,
            proof_requests: proof_request
                .requests
                .into_iter()
                .map(CredentialRequestWrapper::try_from)
                .collect::<Result<Vec<_>>>()?,
            constraints,
        })
    }
}

impl TryFrom<BridgeRequestPayload> for BridgeRequestPayloadWrapper {
    type Error = Error;

    fn try_from(payload: BridgeRequestPayload) -> Result<Self> {
        Ok(Self {
            app_id: payload.app_id,
            package_name: payload.package_name,
            package_version: payload.package_version,
            action: payload.action,
            action_description: payload.action_description,
            signal: payload.signal,
            verification_level: payload.verification_level,
            timestamp: payload.timestamp,
            proof_request: payload
                .proof_request
                .map(ProofRequestWrapper::try_from)
                .transpose()?,
            identity_attributes: payload.identity_attributes,
            allow_legacy_proofs: payload.allow_legacy_proofs,
            require_user_presence: payload.require_user_presence,
            environment: payload.environment,
            return_to_url: payload.return_to,
        })
    }
}

#[cfg(feature = "ffi")]
fn build_request_payload_wrapper(
    params: &BridgeConnectionParams,
) -> Result<BridgeRequestPayloadWrapper> {
    BridgeRequestPayloadWrapper::try_from(build_request_payload(params, false)?)
}

/// Configuration for `request()`
#[cfg(feature = "ffi")]
#[derive(Clone, uniffi::Record)]
pub struct IDKitRequestConfig {
    /// Application ID from the Developer Portal
    pub app_id: String,
    /// Normalized SDK package identifier, supplied by package wrappers.
    pub package_name: String,
    /// SDK package version, supplied by package wrappers.
    pub package_version: String,
    /// Action identifier
    pub action: String,
    /// RP context for building protocol-level `ProofRequest`
    pub rp_context: Arc<RpContext>,
    /// Optional action description shown to users
    pub action_description: Option<String>,
    /// Optional bridge URL (defaults to production)
    pub bridge_url: Option<String>,
    /// Whether to accept legacy (v3) proofs as fallback.
    /// - `true`: Accept both v3 and v4 proofs. Use during migration.
    /// - `false`: Only accept v4 proofs. Use after migration cutoff or for new apps.
    pub allow_legacy_proofs: bool,
    /// Optional user-presence requirement. Defaults to false when omitted.
    pub require_user_presence: Option<bool>,
    /// Optional connect base URL override; takes precedence over the environment mapping.
    pub override_connect_base_url: Option<String>,
    /// Optional deep-link callback URL appended as `return_to` on the connector URL
    pub return_to: Option<String>,
    /// Optional environment override (defaults to Production)
    pub environment: Option<Environment>,
    /// Optional connect URL mode (defaults to `Default`)
    pub connect_url_mode: Option<ConnectUrlMode>,
    /// Set to "create" to bind a new session to this uniqueness proof (v4 only).
    pub session_id: Option<String>,
}

/// Configuration for session requests (no action field, v4 only)
///
/// Sessions are always World ID v4 - there is no legacy (v3) session support.
#[cfg(feature = "ffi")]
#[derive(Clone, uniffi::Record)]
pub struct IDKitSessionConfig {
    /// Application ID from the Developer Portal
    pub app_id: String,
    /// Normalized SDK package identifier, supplied by package wrappers.
    pub package_name: String,
    /// SDK package version, supplied by package wrappers.
    pub package_version: String,
    /// RP context for building protocol-level `ProofRequest`
    pub rp_context: Arc<RpContext>,
    /// Optional action description shown to users
    pub action_description: Option<String>,
    /// Optional bridge URL (defaults to production)
    pub bridge_url: Option<String>,
    /// Optional user-presence requirement. Defaults to false when omitted.
    pub require_user_presence: Option<bool>,
    /// Optional connect base URL override; takes precedence over the environment mapping.
    pub override_connect_base_url: Option<String>,
    /// Optional deep-link callback URL appended as `return_to` on the connector URL
    pub return_to: Option<String>,
    /// Optional environment override (defaults to Production)
    pub environment: Option<Environment>,
}

/// Internal enum to store builder configuration
#[cfg(feature = "ffi")]
#[derive(Clone)]
enum IDKitConfig {
    Request(IDKitRequestConfig),
    CreateSession(IDKitSessionConfig),
    ProveSession {
        session_id: String,
        config: IDKitSessionConfig,
    },
}

#[cfg(feature = "ffi")]
impl IDKitConfig {
    fn connect_url_mode(&self) -> ConnectUrlMode {
        match self {
            Self::Request(config) => config
                .connect_url_mode
                .clone()
                .unwrap_or(ConnectUrlMode::Default),
            _ => ConnectUrlMode::Default,
        }
    }

    /// Converts config + constraints to `BridgeConnectionParams`
    fn to_params(
        &self,
        constraints: ConstraintNode,
    ) -> std::result::Result<BridgeConnectionParams, crate::error::IdkitError> {
        match self {
            Self::Request(config) => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::uniqueness(
                        &config.action,
                        config.session_id.as_deref(),
                        config.allow_legacy_proofs,
                    )?,
                    constraints: Some(constraints),
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    // Default to Device so existing World App versions can still parse
                    // the bridge payload. V4 requests use `proof_request` for real
                    // credential selection; this field is only for v3 backwards compat.
                    legacy_verification_level: VerificationLevel::Device,
                    legacy_signal: String::new(),
                    bridge_url,
                    allow_legacy_proofs: config.allow_legacy_proofs,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: None,
                })
            }
            Self::CreateSession(config) => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::CreateSession,
                    constraints: Some(constraints),
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    // Default to Device for v3 backwards compat — v4 uses proof_request instead.
                    legacy_verification_level: VerificationLevel::Device,
                    legacy_signal: String::new(),
                    bridge_url,
                    allow_legacy_proofs: false,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: None,
                })
            }
            Self::ProveSession { session_id, config } => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::ProveSession {
                        session_id: session_id.clone(),
                    },
                    constraints: Some(constraints),
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    // Default to Device for v3 backwards compat — v4 uses proof_request instead.
                    legacy_verification_level: VerificationLevel::Device,
                    legacy_signal: String::new(),
                    bridge_url,
                    allow_legacy_proofs: false,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: None,
                })
            }
        }
    }

    /// Converts config + preset to `BridgeConnectionParams` (works for requests only)
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    fn to_params_from_preset(
        &self,
        preset: Preset,
    ) -> std::result::Result<BridgeConnectionParams, crate::error::IdkitError> {
        if matches!(self, Self::CreateSession(_) | Self::ProveSession { .. }) {
            return Err(crate::error::IdkitError::BridgeError {
                details: "Presets are not supported for session flows. Use .constraints() instead."
                    .to_string(),
            });
        }

        let bridge_params = preset.into_bridge_params();

        // Default to Device so existing World App versions can still parse
        // the bridge payload. V4 requests use `proof_request` for real
        // credential selection; this field is only for v3 backwards compat.
        let legacy_verification_level = bridge_params
            .legacy_verification_level
            .unwrap_or(VerificationLevel::Device);

        match self {
            Self::Request(config) => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                let allow_legacy_proofs = config.session_id.is_none()
                    && bridge_params
                        .allow_legacy_proofs_override
                        .unwrap_or(match self {
                            Self::Request(config) => config.allow_legacy_proofs,
                            Self::CreateSession(_) | Self::ProveSession { .. } => false,
                        });

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::uniqueness(
                        &config.action,
                        config.session_id.as_deref(),
                        config.allow_legacy_proofs,
                    )?,
                    constraints: bridge_params.constraints,
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    legacy_verification_level,
                    legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
                    bridge_url,
                    allow_legacy_proofs,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: bridge_params.identity_attributes,
                })
            }
            Self::CreateSession(config) => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::CreateSession,
                    constraints: bridge_params.constraints,
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    legacy_verification_level,
                    legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
                    bridge_url,
                    allow_legacy_proofs: false,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: bridge_params.identity_attributes,
                })
            }
            Self::ProveSession { session_id, config } => {
                let app_id = AppId::new(&config.app_id)?;
                let bridge_url = config
                    .bridge_url
                    .as_ref()
                    .map(|url| BridgeUrl::new(url, &app_id))
                    .transpose()?;

                Ok(BridgeConnectionParams {
                    app_id,
                    package_name: config.package_name.clone(),
                    package_version: config.package_version.clone(),
                    kind: RequestKind::ProveSession {
                        session_id: session_id.clone(),
                    },
                    constraints: bridge_params.constraints,
                    rp_context: (*config.rp_context).clone(),
                    action_description: config.action_description.clone(),
                    legacy_verification_level,
                    legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
                    bridge_url,
                    allow_legacy_proofs: false,
                    require_user_presence: config.require_user_presence.unwrap_or(false),
                    override_connect_base_url: config.override_connect_base_url.clone(),
                    return_to: config.return_to.clone(),
                    environment: config.environment,
                    identity_attributes: bridge_params.identity_attributes,
                })
            }
        }
    }
}

#[cfg(feature = "ffi")]
fn bridge_payload_json(
    params: &BridgeConnectionParams,
) -> std::result::Result<String, crate::error::IdkitError> {
    let payload =
        build_request_payload_json(params, false).map_err(crate::error::IdkitError::from)?;
    serde_json::to_string(&payload).map_err(|err| crate::error::IdkitError::JsonError {
        details: err.to_string(),
    })
}
/// Unified builder for creating `IDKit` requests and sessions
#[cfg(feature = "ffi")]
#[derive(uniffi::Object)]
pub struct IDKitBuilder {
    config: IDKitConfig,
}

#[cfg(feature = "ffi")]
#[uniffi::export]
impl IDKitBuilder {
    /// Creates a new builder for uniqueness requests
    #[must_use]
    #[uniffi::constructor(name = "from_request")]
    pub fn from_request(config: IDKitRequestConfig) -> Arc<Self> {
        Arc::new(Self {
            config: IDKitConfig::Request(config),
        })
    }

    /// Creates a new builder for creating a new session
    #[must_use]
    #[uniffi::constructor(name = "from_create_session")]
    pub fn from_create_session(config: IDKitSessionConfig) -> Arc<Self> {
        Arc::new(Self {
            config: IDKitConfig::CreateSession(config),
        })
    }

    /// Creates a new builder for proving an existing session
    #[must_use]
    #[uniffi::constructor(name = "from_prove_session")]
    pub fn from_prove_session(session_id: String, config: IDKitSessionConfig) -> Arc<Self> {
        Arc::new(Self {
            config: IDKitConfig::ProveSession { session_id, config },
        })
    }

    /// Creates a `BridgeConnection` with the given constraints
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created
    #[allow(clippy::needless_pass_by_value)]
    pub fn constraints(
        &self,
        constraints: Arc<ConstraintNode>,
    ) -> std::result::Result<Arc<IDKitRequestWrapper>, crate::error::IdkitError> {
        let runtime =
            tokio::runtime::Runtime::new().map_err(|e| crate::error::IdkitError::BridgeError {
                details: format!("Failed to create runtime: {e}"),
            })?;

        let params = self.config.to_params((*constraints).clone())?;

        let inner = runtime
            .block_on(BridgeConnection::create(params))
            .map_err(crate::error::IdkitError::from)?;

        Ok(Arc::new(IDKitRequestWrapper {
            runtime,
            inner,
            connect_url_mode: self.config.connect_url_mode(),
        }))
    }

    /// Builds the plaintext bridge payload JSON for the given constraints without
    /// creating a bridge request.
    ///
    /// # Errors
    ///
    /// Returns an error if constraints are invalid or payload construction fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn bridge_request_payload_json(
        &self,
        constraints: Arc<ConstraintNode>,
    ) -> std::result::Result<String, crate::error::IdkitError> {
        let params = self.config.to_params((*constraints).clone())?;
        bridge_payload_json(&params)
    }

    /// Builds the plaintext bridge payload for the given constraints without
    /// creating a bridge request.
    ///
    /// # Errors
    ///
    /// Returns an error if constraints are invalid or payload construction fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn bridge_request_payload(
        &self,
        constraints: Arc<ConstraintNode>,
    ) -> std::result::Result<BridgeRequestPayloadWrapper, crate::error::IdkitError> {
        let params = self.config.to_params((*constraints).clone())?;
        build_request_payload_wrapper(&params).map_err(Into::into)
    }

    /// Creates a `BridgeConnection` from a preset (works for all request types)
    ///
    /// Presets provide a simplified way to create requests with predefined
    /// credential configurations.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created
    #[allow(clippy::needless_pass_by_value)]
    pub fn preset(
        &self,
        preset: Preset,
    ) -> std::result::Result<Arc<IDKitRequestWrapper>, crate::error::IdkitError> {
        let runtime =
            tokio::runtime::Runtime::new().map_err(|e| crate::error::IdkitError::BridgeError {
                details: format!("Failed to create runtime: {e}"),
            })?;

        let params = self.config.to_params_from_preset(preset)?;

        let inner = runtime
            .block_on(BridgeConnection::create(params))
            .map_err(crate::error::IdkitError::from)?;

        Ok(Arc::new(IDKitRequestWrapper {
            runtime,
            inner,
            connect_url_mode: self.config.connect_url_mode(),
        }))
    }

    /// Builds the plaintext bridge payload JSON for the given preset without
    /// creating a bridge request.
    ///
    /// # Errors
    ///
    /// Returns an error if the preset is invalid or payload construction fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn bridge_request_payload_json_from_preset(
        &self,
        preset: Preset,
    ) -> std::result::Result<String, crate::error::IdkitError> {
        let params = self.config.to_params_from_preset(preset)?;
        bridge_payload_json(&params)
    }

    /// Builds the plaintext bridge payload for the given preset without
    /// creating a bridge request.
    ///
    /// # Errors
    ///
    /// Returns an error if the preset is invalid or payload construction fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn bridge_request_payload_from_preset(
        &self,
        preset: Preset,
    ) -> std::result::Result<BridgeRequestPayloadWrapper, crate::error::IdkitError> {
        let params = self.config.to_params_from_preset(preset)?;
        build_request_payload_wrapper(&params).map_err(Into::into)
    }

    /// Creates an invite-code mode `BridgeConnection` with the given constraints (WDP-73).
    ///
    /// Same proof-request shape as `constraints()`; the only difference is the
    /// transport layer — the user types a 6-char code into World App instead
    /// of scanning a QR. Returns the displayable code via `IDKitInviteCodeRequest::code()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created.
    #[allow(clippy::needless_pass_by_value)]
    pub fn constraints_with_invite_code(
        &self,
        constraints: Arc<ConstraintNode>,
    ) -> std::result::Result<Arc<IDKitInviteCodeRequest>, crate::error::IdkitError> {
        let runtime =
            tokio::runtime::Runtime::new().map_err(|e| crate::error::IdkitError::BridgeError {
                details: format!("Failed to create runtime: {e}"),
            })?;

        let params = self.config.to_params((*constraints).clone())?;

        let inner = runtime
            .block_on(BridgeConnection::create_for_invite_code(params))
            .map_err(crate::error::IdkitError::from)?;

        Ok(Arc::new(IDKitInviteCodeRequest { runtime, inner }))
    }

    /// Creates an invite-code mode `BridgeConnection` from a preset (WDP-73).
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be created or the request type
    /// doesn't support presets (sessions only support `constraints()`).
    #[allow(clippy::needless_pass_by_value)]
    pub fn preset_with_invite_code(
        &self,
        preset: Preset,
    ) -> std::result::Result<Arc<IDKitInviteCodeRequest>, crate::error::IdkitError> {
        let runtime =
            tokio::runtime::Runtime::new().map_err(|e| crate::error::IdkitError::BridgeError {
                details: format!("Failed to create runtime: {e}"),
            })?;

        let params = self.config.to_params_from_preset(preset)?;

        let inner = runtime
            .block_on(BridgeConnection::create_for_invite_code(params))
            .map_err(crate::error::IdkitError::from)?;

        Ok(Arc::new(IDKitInviteCodeRequest { runtime, inner }))
    }
}

/// Entry point for creating `IDKit` requests
#[cfg(feature = "ffi")]
#[must_use]
#[uniffi::export]
pub fn request(config: IDKitRequestConfig) -> Arc<IDKitBuilder> {
    IDKitBuilder::from_request(config)
}

/// Entry point for creating a new session (no existing `session_id`)
#[cfg(feature = "ffi")]
#[must_use]
#[uniffi::export]
pub fn create_session(config: IDKitSessionConfig) -> Arc<IDKitBuilder> {
    IDKitBuilder::from_create_session(config)
}

/// Entry point for proving an existing session
#[cfg(feature = "ffi")]
#[must_use]
#[uniffi::export]
pub fn prove_session(session_id: String, config: IDKitSessionConfig) -> Arc<IDKitBuilder> {
    IDKitBuilder::from_prove_session(session_id, config)
}

// UniFFI wrapper for BridgeConnection with tokio runtime
#[cfg(feature = "ffi")]
#[derive(uniffi::Object)]
pub struct IDKitRequestWrapper {
    runtime: tokio::runtime::Runtime,
    inner: BridgeConnection,
    connect_url_mode: ConnectUrlMode,
}

#[cfg(feature = "ffi")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, uniffi::Enum)]
pub enum StatusWrapper {
    /// Waiting for World App to retrieve the request
    WaitingForConnection,
    /// World App has retrieved the request, waiting for user confirmation
    AwaitingConfirmation,
    /// User has confirmed and provided proof(s)
    /// For session proofs, `IDKitResult.session_id` will be `Some(id)`
    Confirmed { result: IDKitResult },
    /// Request has failed
    Failed {
        error: AppError,
        reason: Option<ErrorReason>,
    },
    /// Network/transport error — safe to retry
    NetworkingError { error: AppError },
}

#[cfg(feature = "ffi")]
impl From<Status> for StatusWrapper {
    fn from(status: Status) -> Self {
        match status {
            Status::WaitingForConnection => Self::WaitingForConnection,
            Status::AwaitingConfirmation => Self::AwaitingConfirmation,
            Status::Confirmed(result) => Self::Confirmed { result },
            Status::Failed { error, reason } => Self::Failed { error, reason },
        }
    }
}

#[cfg(feature = "ffi")]
fn to_app_error(error: &Error) -> AppError {
    match error {
        Error::InvalidConfiguration(_) => AppError::MalformedRequest,
        Error::BridgeError(_) => AppError::ConnectionFailed,
        Error::Json(_) => AppError::UnexpectedResponse,
        Error::Crypto(_) => AppError::UnexpectedResponse,
        Error::Base64(_) => AppError::UnexpectedResponse,
        Error::Url(_) => AppError::ConnectionFailed,
        Error::AppError(app_error) => *app_error,
        Error::UnexpectedResponse => AppError::UnexpectedResponse,
        Error::ConnectionFailed => AppError::ConnectionFailed,
        Error::Timeout => AppError::ConnectionFailed,
        Error::InvalidProof(_) => AppError::UnexpectedResponse,
        #[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
        Error::Http(_) => AppError::ConnectionFailed,
    }
}

/// Networking errors are network/transport-level failures where the bridge
/// never returned a meaningful response. These are safe to retry because
/// the request itself is valid — only the delivery failed.
#[cfg(feature = "ffi")]
fn is_networking_error(error: &Error) -> bool {
    match error {
        Error::Timeout | Error::ConnectionFailed | Error::BridgeError(_) => true,
        #[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
        Error::Http(err) => err.is_timeout() || err.is_request(),
        _ => false,
    }
}

#[cfg(feature = "ffi")]
#[uniffi::export]
#[allow(clippy::needless_pass_by_value)]
impl IDKitRequestWrapper {
    /// Returns the connect URL for World App
    #[must_use]
    pub fn connect_url(&self) -> String {
        let url = self.inner.connect_url();
        match self.connect_url_mode {
            ConnectUrlMode::AppClip => {
                let encoded = crate::crypto::base64_url_encode(url.as_bytes());
                format!("https://appclip.apple.com/id?p=org.worldcoin.insight.Clip&experience={encoded}")
            }
            ConnectUrlMode::Default => url,
        }
    }

    /// Returns the request ID for this request
    #[must_use]
    pub fn request_id(&self) -> String {
        self.inner.request_id().to_string()
    }

    /// Polls the request once for the current status.
    ///
    /// This method preserves the existing FFI signature for compatibility.
    /// `poll_interval_ms` and `timeout_ms` are ignored.
    pub fn poll_status(
        &self,
        poll_interval_ms: Option<u64>,
        timeout_ms: Option<u64>,
    ) -> StatusWrapper {
        let _ = (poll_interval_ms, timeout_ms);
        self.poll_status_once()
    }

    /// Polls the request exactly once for updates.
    pub fn poll_status_once(&self) -> StatusWrapper {
        match self.runtime.block_on(self.inner.poll_for_status()) {
            Ok(status) => status.into(),
            Err(err) => {
                let app_error = to_app_error(&err);
                if is_networking_error(&err) {
                    StatusWrapper::NetworkingError { error: app_error }
                } else {
                    StatusWrapper::Failed {
                        error: app_error,
                        reason: None,
                    }
                }
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Invite-code mode UniFFI wrapper (WDP-73)
// ─────────────────────────────────────────────────────────────────────────────

/// FFI handle for an invite-code mode bridge session.
///
/// Sibling to `IDKitRequestWrapper` for the URL/QR path. Method names mirror
/// the URL wrapper exactly so adopters writing a code-mode integration write
/// the same poll loop they wrote in URL mode — only the constructor and the
/// displayable `code()` differ.
#[cfg(feature = "ffi")]
#[derive(uniffi::Object)]
pub struct IDKitInviteCodeRequest {
    runtime: tokio::runtime::Runtime,
    inner: BridgeConnection,
}

#[cfg(feature = "ffi")]
#[uniffi::export]
#[allow(clippy::needless_pass_by_value)]
impl IDKitInviteCodeRequest {
    /// Returns the connector URL the RP should display to the user.
    ///
    /// Same URL shape as URL/QR mode (`https://world.org/verify?t=wld&i=…&k=…`),
    /// with two extra query params (`c=<canonical_code>`, `a=<app_id>`) the
    /// `world.org/verify` landing page uses to render an invite-code-aware view.
    #[must_use]
    pub fn connect_url(&self) -> String {
        self.inner.connect_url()
    }

    /// Unix-seconds expiry of the unredeemed code.
    ///
    /// # Panics
    ///
    /// Never panics in correct use — see `connect_url()`.
    #[must_use]
    pub fn expires_at(&self) -> u64 {
        self.inner
            .code_expires_at()
            .expect("invite-code wrapper always has code_expires_at populated")
    }

    /// Returns the request ID for this request.
    #[must_use]
    pub fn request_id(&self) -> String {
        self.inner.request_id().to_string()
    }

    /// Polls the request once for the current status.
    ///
    /// `poll_interval_ms` and `timeout_ms` are accepted for signature parity
    /// with `IDKitRequestWrapper::poll_status` and ignored.
    pub fn poll_status(
        &self,
        poll_interval_ms: Option<u64>,
        timeout_ms: Option<u64>,
    ) -> StatusWrapper {
        let _ = (poll_interval_ms, timeout_ms);
        self.poll_status_once()
    }

    /// Polls the request exactly once for updates.
    pub fn poll_status_once(&self) -> StatusWrapper {
        match self.runtime.block_on(self.inner.poll_for_status()) {
            Ok(status) => status.into(),
            Err(err) => {
                let app_error = to_app_error(&err);
                if is_networking_error(&err) {
                    StatusWrapper::NetworkingError { error: app_error }
                } else {
                    StatusWrapper::Failed {
                        error: app_error,
                        reason: None,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        str::FromStr,
    };

    use super::*;
    use crate::types::{CredentialRequest, CredentialType, IntegritySignatureFormat, Signal};

    fn payload_json(params: &BridgeConnectionParams, native: bool) -> serde_json::Value {
        build_request_payload_json(params, native).unwrap()
    }

    #[test]
    fn test_bridge_request_payload_serialization() {
        let item = CredentialRequest::new(
            CredentialType::ProofOfHuman,
            Some(Signal::from_string("test")),
        );
        let constraints = ConstraintNode::item(item);

        // Create a test RpContext with valid hex nonce and signature
        // Note: Signature must be 65 bytes (130 hex chars) in ECDSA format
        let sig_65_bytes = "0x".to_string() + &"00".repeat(64) + "1b"; // r(32) + s(32) + v(1)
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001", // valid field element
            1_700_000_000,
            1_700_003_600,
            &sig_65_bytes,
        )
        .unwrap();

        // Extract protocol types from constraints
        let (request_items, constraint_expr) = constraints.to_protocol_top_level().unwrap();

        // Build proof request - action is converted to field element from raw bytes
        let action = FieldElement::from_arbitrary_raw_bytes(b"test-action");
        let signature = alloy_primitives::Signature::from_str(&sig_65_bytes).unwrap();
        let nonce = FieldElement::from_str(&rp_context.nonce).unwrap();
        let proof_request = ProofRequest {
            id: uuid::Uuid::new_v4().to_string(),
            version: world_id_primitives::RequestVersion::V1,
            proof_type: ProofType::Uniqueness,
            created_at: rp_context.created_at,
            expires_at: rp_context.expires_at,
            rp_id: rp_context.rp_id,
            oprf_key_id: OprfKeyId::new(ruint::aliases::U160::from(rp_context.rp_id.into_inner())),
            action: Some(action),
            session_id: SessionRef::None,
            signature,
            nonce,
            requests: request_items,
            constraints: constraint_expr,
        };

        let payload = BridgeRequestPayload {
            app_id: "app_test".to_string(),
            package_name: "idkit_core".to_string(),
            package_version: "1.2.3".to_string(),
            action: Some("test-action".to_string()),
            action_description: Some("Test description".to_string()),
            signal: String::new(),
            verification_level: VerificationLevel::Device,
            timestamp: None,
            proof_request: Some(proof_request),
            identity_attributes: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            environment: Environment::Production,
            return_to: None,
        };

        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("app_test"));
        assert!(json.contains("idkit_core"));
        assert!(json.contains("1.2.3"));
        assert!(json.contains("test-action"));
        assert!(json.contains("verification_level"));
        assert!(json.contains("proof_request"));
        assert!(json.contains("rp_1234567890abcdef"));
        assert!(json.contains("allow_legacy_proofs"));
        assert!(json.contains("require_user_presence"));
    }

    #[test]
    fn test_selfie_v4_request_and_response_use_normalized_identifier_and_signal_hash() {
        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();
        let constraints = ConstraintNode::item(CredentialRequest::new(
            CredentialType::Selfie,
            Some(Signal::from_string("selfie-signal")),
        ));

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "9.9.9".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: Some("Selfie check".to_string()),
            legacy_verification_level: VerificationLevel::Device,
            legacy_signal: String::new(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        let proof_request = payload.get("proof_request").unwrap();
        assert_eq!(payload["package_name"], serde_json::json!("idkit_test"));
        assert_eq!(payload["package_version"], serde_json::json!("9.9.9"));
        assert_eq!(payload["action"], serde_json::json!("test-action"));
        assert_eq!(proof_request["proof_type"], serde_json::json!("uniqueness"));
        assert!(proof_request.get("action").is_some());
        assert_eq!(proof_request["session_id"], serde_json::Value::Null);
        assert_eq!(
            proof_request["proof_requests"][0]["identifier"],
            serde_json::json!("selfie")
        );
        assert_eq!(
            proof_request["proof_requests"][0]["issuer_schema_id"],
            serde_json::json!(11)
        );
        assert_eq!(payload["verification_level"], serde_json::json!("device"));

        let cached_signal_hashes = CachedSignalHashes::compute(&params);
        let expected_signal_hash =
            crate::crypto::hash_signal(&Signal::from_string("selfie-signal".to_string()));
        assert_eq!(
            cached_signal_hashes.signal_hashes.get("selfie"),
            Some(&expected_signal_hash)
        );
        assert!(!cached_signal_hashes.signal_hashes.contains_key("face"));

        let response = bridge_selfie_response("face", true);
        let BridgeResponse::ResponseV2(proof_response) = response else {
            panic!("Expected ResponseV2");
        };
        let result = proof_response_with_claims_to_idkit_result(
            proof_response.into_proof_response(),
            ProofResponseConversionContext {
                nonce: "1".to_string(),
                action: Some("test-action".to_string()),
                action_description: Some("Selfie check".to_string()),
                environment: Some(Environment::Production),
                signal_hashes: &cached_signal_hashes.signal_hashes,
                identity_attested: None,
                user_presence_completed: None,
                require_session: false,
            },
        )
        .unwrap();

        match &result.responses[0] {
            ResponseItem::SelfieV4 {
                identifier,
                signal_hash,
                issuer_schema_id,
                ..
            } => {
                assert_eq!(identifier, "selfie");
                assert_eq!(signal_hash.as_ref(), Some(&expected_signal_hash));
                assert_eq!(*issuer_schema_id, 11);
            }
            other => panic!("Expected V4 response, got: {other:?}"),
        }
    }

    #[test]
    fn test_build_request_payload_includes_empty_top_level_action_for_sessions() {
        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();
        let constraints = ConstraintNode::item(CredentialRequest::new(
            CredentialType::ProofOfHuman,
            Some(Signal::from_string("session-signal")),
        ));

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::CreateSession,
            constraints: Some(constraints),
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Device,
            legacy_signal: String::new(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        let proof_request = payload.get("proof_request").unwrap();
        assert_eq!(payload["action"], serde_json::json!(""));
        assert_eq!(proof_request["proof_type"], serde_json::json!("session"));
        assert_eq!(proof_request["session_id"], serde_json::json!("create"));

        let session_id = serde_json::to_value(SessionId::default())
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        let prove_params = BridgeConnectionParams {
            app_id: AppId::new("app_test").unwrap(),
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::ProveSession { session_id },
            constraints: Some(ConstraintNode::item(CredentialRequest::new(
                CredentialType::ProofOfHuman,
                Some(Signal::from_string("session-signal")),
            ))),
            rp_context: RpContext::new(
                "rp_1234567890abcdef",
                "0x0000000000000000000000000000000000000000000000000000000000000001",
                1_700_000_000,
                1_700_003_600,
                &signature,
            )
            .unwrap(),
            action_description: None,
            legacy_verification_level: VerificationLevel::Device,
            legacy_signal: String::new(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let prove_payload = payload_json(&prove_params, false);
        assert_eq!(prove_payload["action"], serde_json::json!(""));
        assert_eq!(
            prove_payload["proof_request"]["proof_type"],
            serde_json::json!("session")
        );
    }

    #[test]
    fn test_build_request_payload_serializes_identity_attributes() {
        let app_id = AppId::new("app_test").unwrap();
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &("0x".to_string() + &"00".repeat(64) + "1b"),
        )
        .unwrap();
        let constraints = ConstraintNode::any(vec![
            ConstraintNode::item(CredentialRequest::new(CredentialType::Passport, None)),
            ConstraintNode::item(CredentialRequest::new(CredentialType::Mnc, None)),
        ]);

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_swift".to_string(),
            package_version: "4.0.9".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: Some("Identity check".to_string()),
            legacy_verification_level: VerificationLevel::Device,
            legacy_signal: String::new(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: Some(vec![
                IdentityAttribute::MinimumAge(21),
                IdentityAttribute::Nationality("JPN".to_string()),
            ]),
        };

        let payload = payload_json(&params, false);

        assert_eq!(
            payload["identity_attributes"],
            serde_json::json!([
                {"type": "minimum_age", "value": 21},
                {"type": "nationality", "value": "JPN"}
            ])
        );
        assert!(payload.get("proof_request").is_some());
    }

    #[test]
    fn test_build_bridge_request_payload_wrapper_identity_check() {
        let app_id = AppId::new("app_staging_1234567890abcdef").unwrap();
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &("0x".to_string() + &"00".repeat(64) + "1b"),
        )
        .unwrap();
        let constraints = ConstraintNode::any(vec![
            ConstraintNode::item(CredentialRequest::new(CredentialType::Passport, None)),
            ConstraintNode::item(CredentialRequest::new(CredentialType::Mnc, None)),
        ]);

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_swift".to_string(),
            package_version: "4.0.9".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: Some("Identity check".to_string()),
            legacy_verification_level: VerificationLevel::Document,
            legacy_signal: String::new(),
            bridge_url: None,
            allow_legacy_proofs: true,
            require_user_presence: true,
            override_connect_base_url: None,
            return_to: Some("idkitsample://callback".to_string()),
            environment: Some(Environment::Staging),
            identity_attributes: Some(vec![
                IdentityAttribute::MinimumAge(21),
                IdentityAttribute::Nationality("JPN".to_string()),
            ]),
        };

        let payload =
            BridgeRequestPayloadWrapper::try_from(build_request_payload(&params, false).unwrap())
                .unwrap();

        assert_eq!(payload.app_id, "app_staging_1234567890abcdef");
        assert_eq!(payload.package_name, "idkit_swift");
        assert_eq!(payload.package_version, "4.0.9");
        assert_eq!(payload.action.as_deref(), Some("test-action"));
        assert_eq!(
            payload.action_description.as_deref(),
            Some("Identity check")
        );
        assert_eq!(payload.verification_level, VerificationLevel::Document);
        assert!(payload.timestamp.is_none());
        assert!(payload.allow_legacy_proofs);
        assert!(payload.require_user_presence);
        assert_eq!(payload.environment, Environment::Staging);
        assert_eq!(
            payload.return_to_url.as_deref(),
            Some("idkitsample://callback")
        );

        let attributes = payload.identity_attributes.unwrap();
        assert_eq!(
            attributes,
            vec![
                IdentityAttribute::MinimumAge(21),
                IdentityAttribute::Nationality("JPN".to_string()),
            ]
        );

        let proof_request = payload.proof_request.unwrap();
        assert_eq!(proof_request.version, 1);
        assert_eq!(proof_request.proof_type, "uniqueness");
        assert_eq!(proof_request.rp_id, "rp_1234567890abcdef");
        assert_eq!(proof_request.created_at, 1_700_000_000);
        assert_eq!(proof_request.expires_at, 1_700_003_600);
        assert!(!proof_request.id.is_empty());
        let constraints = proof_request.constraints.unwrap();
        assert_eq!(constraints.kind, ConstraintKindWrapper::Any);
        assert_eq!(constraints.children.len(), 2);
        assert_eq!(constraints.children[0].kind, ConstraintKindWrapper::Type);
        assert_eq!(
            constraints.children[0].identifier.as_deref(),
            Some("passport")
        );
        assert_eq!(constraints.children[1].kind, ConstraintKindWrapper::Type);
        assert_eq!(constraints.children[1].identifier.as_deref(), Some("mnc"));
        assert_eq!(
            proof_request
                .proof_requests
                .iter()
                .map(|item| item.identifier.as_str())
                .collect::<Vec<_>>(),
            vec!["passport", "mnc"]
        );
    }

    #[test]
    fn test_session_id_sdk_round_trip_uses_protocol_format() {
        let session_id = SessionId::default();

        let serialized = serde_json::to_value(session_id)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            serialized,
            format!("session_{}", hex::encode(session_id.to_compressed_bytes()))
        );

        let parsed =
            serde_json::from_value::<SessionId>(serde_json::Value::String(serialized)).unwrap();
        assert_eq!(parsed, session_id);
    }

    #[test]
    fn test_invalid_session_id_format_is_rejected() {
        assert!(
            serde_json::from_value::<SessionId>(serde_json::Value::String("session_1".into()))
                .is_err()
        );
        assert!(
            serde_json::from_value::<SessionId>(serde_json::Value::String("0x1234".into()))
                .is_err()
        );
    }

    #[test]
    fn test_encrypted_payload() {
        #[cfg(feature = "native-crypto")]
        {
            let (key_bytes, nonce_bytes) = crate::crypto::generate_key().unwrap();
            let plaintext = b"test payload";

            let encrypted = encrypt(&key_bytes, &nonce_bytes, plaintext).unwrap();

            let payload = EncryptedPayload {
                iv: base64_encode(&nonce_bytes),
                payload: base64_encode(&encrypted),
            };

            assert!(!payload.iv.is_empty());
            assert!(!payload.payload.is_empty());

            // Verify we can decrypt
            let decrypted_iv = base64_decode(&payload.iv).unwrap();
            let decrypted_cipher = base64_decode(&payload.payload).unwrap();
            let decrypted = decrypt(&key_bytes, &decrypted_iv, &decrypted_cipher).unwrap();

            assert_eq!(decrypted, plaintext);
        }

        #[cfg(not(feature = "native-crypto"))]
        {
            let (key, iv) = crate::crypto::generate_key().unwrap();
            let plaintext = b"test payload";

            let encrypted = encrypt(&key, &iv, plaintext).unwrap();

            let payload = EncryptedPayload {
                iv: base64_encode(&iv),
                payload: base64_encode(&encrypted),
            };

            assert!(!payload.iv.is_empty());
            assert!(!payload.payload.is_empty());

            // Verify we can decrypt
            let decrypted_iv = base64_decode(&payload.iv).unwrap();
            let decrypted_cipher = base64_decode(&payload.payload).unwrap();
            let decrypted = decrypt(&key, &decrypted_iv, &decrypted_cipher).unwrap();

            assert_eq!(decrypted, plaintext);
        }
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Bridge Response V2 Parsing Tests
    // ─────────────────────────────────────────────────────────────────────────

    #[test]
    fn test_bridge_response_v1_deserialization() {
        let json = r#"{
            "proof": "0xproof",
            "merkle_root": "0xroot",
            "nullifier_hash": "0xnull",
            "verification_level": "orb"
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        assert!(matches!(response, BridgeResponse::ResponseV1 { .. }));
    }

    /// Android World App sends `credential_type` instead of `verification_level`
    /// in legacy v1 bridge responses. The serde alias ensures both field names work.
    #[test]
    fn test_bridge_response_v1_android_credential_type_field() {
        let json = r#"{
            "proof": "0xproof",
            "merkle_root": "0xroot",
            "nullifier_hash": "0xnull",
            "credential_type": "device"
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV1 { response: v1, .. } => {
                assert_eq!(v1.verification_level, VerificationLevel::Device);
                assert_eq!(v1.proof, "0xproof");
                assert_eq!(v1.merkle_root, "0xroot");
                assert_eq!(v1.nullifier_hash, "0xnull");
            }
            other => panic!("Expected ResponseV1, got: {other:?}"),
        }
    }

    /// iOS World App sends both `credential_type` and `verification_level`.
    #[test]
    fn test_bridge_response_v1_ios_both_fields() {
        let json = r#"{
            "proof": "0xproof",
            "merkle_root": "0xroot",
            "nullifier_hash": "0xnull",
            "credential_type": "orb",
            "verification_level": "orb"
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV1 { response: v1, .. } => {
                assert_eq!(v1.verification_level, VerificationLevel::Orb);
            }
            other => panic!("Expected ResponseV1, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v1_integrity_bundle() {
        let json = r#"{
            "proof": "0xproof",
            "merkle_root": "0xroot",
            "nullifier_hash": "0xnull",
            "verification_level": "orb",
            "integrity_bundle": {
                "version": 1,
                "signature_format": "apple_app_attest",
                "timestamp": 1709901234,
                "signature": "304502210",
                "jwt": "eyJhbGciOiJFUzI1NiIs"
            }
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV1 {
                response: v1,
                integrity_bundle,
                identity_attested,
                user_presence_completed,
            } => {
                assert_eq!(v1.verification_level, VerificationLevel::Orb);
                assert!(!user_presence_completed);
                let bundle = integrity_bundle.expect("integrity bundle");
                assert_eq!(bundle.version, 1);
                assert_eq!(
                    bundle.signature_format,
                    IntegritySignatureFormat::AppleAppAttest
                );
                assert_eq!(bundle.timestamp, 1_709_901_234);
                assert_eq!(bundle.signature, "304502210");
                assert_eq!(bundle.jwt, "eyJhbGciOiJFUzI1NiIs");
                assert!(identity_attested.is_none());
            }
            other => panic!("Expected ResponseV1, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v2_user_presence_defaults_false() {
        let json = r#"{
            "id": "request-id",
            "version": 1,
            "responses": []
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV2(v2) => {
                assert!(!v2.user_presence_completed);
            }
            other => panic!("Expected ResponseV2, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v2_user_presence_explicit_true() {
        let json = r#"{
            "id": "request-id",
            "version": 1,
            "responses": [],
            "user_presence_completed": true
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV2(v2) => {
                assert!(v2.user_presence_completed);
            }
            other => panic!("Expected ResponseV2, got: {other:?}"),
        }
    }

    #[test]
    fn test_required_user_presence_fails_when_not_completed() {
        assert_eq!(
            user_presence_failure_status(true, false),
            Some(Status::Failed {
                error: AppError::UserPresenceFailed,
                reason: None
            })
        );
        assert_eq!(user_presence_failure_status(true, true), None);
        assert_eq!(user_presence_failure_status(false, false), None);
    }

    #[test]
    fn test_unrequested_user_presence_is_omitted_from_result() {
        let connection = sample_connection(None);
        let proof_response = ProofResponse {
            id: "req_success".to_string(),
            version: RequestVersion::V1,
            session_id: None,
            error: None,
            responses: vec![],
        };

        let status = connection
            .handle_bridge_v2_response(
                ProofResponseWithClaims::without_claims(proof_response),
                None,
                None,
                true,
            )
            .unwrap();

        let Status::Confirmed(result) = status else {
            panic!("expected confirmed result");
        };
        assert_eq!(result.user_presence_completed, None);
        assert!(!serde_json::to_string(&result)
            .unwrap()
            .contains("user_presence_completed"));
    }

    #[test]
    fn test_requested_user_presence_is_preserved_for_uniqueness_and_session_results() {
        let mut connection = sample_connection(None);
        connection.require_user_presence = true;
        let uniqueness_response = ProofResponse {
            id: "req_success".to_string(),
            version: RequestVersion::V1,
            session_id: None,
            error: None,
            responses: vec![],
        };

        let status = connection
            .handle_bridge_v2_response(
                ProofResponseWithClaims::without_claims(uniqueness_response),
                None,
                None,
                true,
            )
            .unwrap();
        let Status::Confirmed(result) = status else {
            panic!("expected confirmed uniqueness result");
        };
        assert_eq!(result.user_presence_completed, Some(true));

        let session_response = ProofResponse {
            id: "req_session".to_string(),
            version: RequestVersion::V1,
            session_id: Some(SessionId::default()),
            error: None,
            responses: vec![],
        };
        let signal_hashes = std::collections::HashMap::<String, String>::new();
        let session_result = proof_response_to_idkit_result(
            session_response,
            ProofResponseConversionContext {
                nonce: "nonce".to_string(),
                action: None,
                action_description: None,
                environment: None,
                signal_hashes: &signal_hashes,
                identity_attested: None,
                user_presence_completed: Some(true),
                require_session: false,
            },
        )
        .unwrap();
        assert!(session_result.is_session());
        assert_eq!(session_result.user_presence_completed, Some(true));
    }

    #[test]
    fn test_protocol_error_takes_precedence_over_user_presence_failure() {
        let mut connection = sample_connection(None);
        connection.require_user_presence = true;

        let proof_response = ProofResponse {
            id: "req_failed".to_string(),
            version: RequestVersion::V1,
            session_id: None,
            error: Some("invalid_rp_signature".to_string()),
            responses: vec![],
        };

        let status = connection
            .handle_bridge_v2_response(
                ProofResponseWithClaims::without_claims(proof_response),
                None,
                None,
                false,
            )
            .unwrap();

        assert_eq!(
            status,
            Status::Failed {
                error: AppError::InvalidRpSignature,
                reason: None
            }
        );
    }

    #[test]
    fn bridge_error_reasons_survive_decoding_and_ffi() {
        let mut connection = sample_connection(None);
        connection.require_user_presence = true;
        for (code, expected_code) in [
            ("challenge_failed", AppError::ChallengeFailed),
            ("user_rejected", AppError::UserRejected),
            ("future_error", AppError::GenericError),
        ] {
            for (wire_reason, expected_reason) in [
                (
                    Some("face_challenge_mismatch"),
                    Some(ErrorReason::FaceChallengeMismatch),
                ),
                (Some("face_mismatch"), Some(ErrorReason::FaceMismatch)),
                (Some("future_reason"), Some(ErrorReason::Unknown)),
                (Some(""), Some(ErrorReason::Unknown)),
                (None, None),
            ] {
                let mut response = serde_json::json!({"error_code": code});
                if let Some(reason) = wire_reason {
                    response["reason"] = serde_json::json!(reason);
                }
                let expected = Status::Failed {
                    error: expected_code,
                    reason: expected_reason,
                };
                let status = connection
                    .handle_decrypted_response(&serde_json::to_vec(&response).unwrap())
                    .unwrap();
                assert_eq!(status, expected);
                #[cfg(feature = "ffi")]
                {
                    let StatusWrapper::Failed { error, reason } = StatusWrapper::from(status)
                    else {
                        panic!("expected failed status");
                    };
                    assert_eq!(error, expected_code);
                    assert_eq!(reason, expected_reason);
                }
            }
        }
        let status = connection
            .handle_decrypted_response(br#"{"error_code":"challenge_failed","reason":null}"#)
            .unwrap();
        assert_eq!(
            status,
            Status::Failed {
                error: AppError::ChallengeFailed,
                reason: None
            }
        );
        #[cfg(feature = "ffi")]
        assert!(matches!(
            StatusWrapper::from(status),
            StatusWrapper::Failed {
                error: AppError::ChallengeFailed,
                reason: None,
            }
        ));
    }

    #[test]
    fn protocol_error_reasons_survive_raw_and_wrapped_responses() {
        let connection = sample_connection(None);
        for (detail, expected_reason) in [
            (
                serde_json::json!({"reason": "face_selfie_timeout"}),
                Some(ErrorReason::FaceSelfieTimeout),
            ),
            (
                serde_json::json!({"reason": "future_reason"}),
                Some(ErrorReason::Unknown),
            ),
            (serde_json::json!({"reason": null}), None),
            (serde_json::json!({}), None),
        ] {
            let mut response = serde_json::json!({
                "id": "request", "version": 1, "responses": [],
                "error": "challenge_failed",
            });
            response
                .as_object_mut()
                .unwrap()
                .extend(detail.as_object().unwrap().clone());
            for payload in [
                response.clone(),
                serde_json::json!({"proof_response": response}),
            ] {
                let status = connection
                    .handle_decrypted_response(&serde_json::to_vec(&payload).unwrap())
                    .unwrap();
                assert_eq!(
                    status,
                    Status::Failed {
                        error: AppError::ChallengeFailed,
                        reason: expected_reason
                    }
                );
                #[cfg(feature = "ffi")]
                {
                    let StatusWrapper::Failed { error, reason } = StatusWrapper::from(status)
                    else {
                        panic!("expected failed status");
                    };
                    assert_eq!(error, AppError::ChallengeFailed);
                    assert_eq!(reason, expected_reason);
                }
            }
        }
    }

    #[test]
    fn test_bridge_response_error_deserialization() {
        let json = r#"{"error_code": "user_rejected"}"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        assert!(matches!(response, BridgeResponse::Error { .. }));
    }

    // ─────────────────────────────────────────────────────────────────────────
    // BridgeResponse::ResponseV2 Parsing Tests
    // ─────────────────────────────────────────────────────────────────────────

    const ZERO_PROOF: &str = "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
    const ZERO_NULLIFIER: &str =
        "nil_0000000000000000000000000000000000000000000000000000000000000000";

    fn bridge_selfie_response(identifier: &str, include_claims: bool) -> BridgeResponse {
        let claims = include_claims.then_some(
            r#", "claims": ["0x000000000000000000000000000000000000000000000000000000000000000a"]"#,
        );
        serde_json::from_str(&format!(
            r#"{{
                "id": "req_selfie",
                "version": 1,
                "responses": [{{
                    "identifier": "{identifier}",
                    "issuer_schema_id": 11,
                    "proof": "{ZERO_PROOF}",
                    "nullifier": "{ZERO_NULLIFIER}",
                    "expires_at_min": 1735689600{}
                }}]
            }}"#,
            claims.unwrap_or_default(),
        ))
        .unwrap()
    }

    #[test]
    fn test_non_selfie_face_identifier_is_preserved() {
        assert_eq!(normalize_response_identifier("face".to_string(), 1), "face");
    }

    #[test]
    fn test_selfie_response_falls_back_to_incoming_identifier_signal_hash() {
        let response = bridge_selfie_response("face", true);
        let BridgeResponse::ResponseV2(proof_response) = response else {
            panic!("Expected ResponseV2");
        };
        let signal_hashes =
            std::collections::HashMap::from([("face".to_string(), "signal-hash".to_string())]);

        let result = proof_response_with_claims_to_idkit_result(
            proof_response.into_proof_response(),
            ProofResponseConversionContext {
                nonce: "1".to_string(),
                action: Some("test-action".to_string()),
                action_description: None,
                environment: Some(Environment::Production),
                signal_hashes: &signal_hashes,
                identity_attested: None,
                user_presence_completed: None,
                require_session: false,
            },
        )
        .unwrap();

        assert!(matches!(
            &result.responses[0],
            ResponseItem::SelfieV4 {
                identifier,
                signal_hash,
                ..
            } if identifier == "selfie" && signal_hash.as_deref() == Some("signal-hash")
        ));
    }

    #[test]
    fn test_legacy_face_response_uses_public_selfie_identifier() {
        let response = BridgeResponseV1 {
            proof: "proof".to_string(),
            merkle_root: "root".to_string(),
            nullifier_hash: "nullifier".to_string(),
            verification_level: VerificationLevel::Face,
            provekit_proof: None,
        };

        let item = response.into_response_item("signal-hash".to_string());

        assert!(matches!(
            item,
            ResponseItem::V3 {
                identifier,
                signal_hash,
                ..
            } if identifier == "selfie" && signal_hash == "signal-hash"
        ));
    }

    #[test]
    fn test_v3_response_passes_provekit_proof_through() {
        let provekit_proof = serde_json::json!("prvk1_AQMAAAABAgMEBQ==");
        let mut payload = serde_json::json!({
            "proof": "proof",
            "merkle_root": "root",
            "nullifier_hash": "nullifier",
            "verification_level": "orb",
        });
        let without: BridgeResponseV1 = serde_json::from_value(payload.clone()).unwrap();
        let item = serde_json::to_value(without.into_response_item("signal".to_string())).unwrap();
        assert!(item.get("provekit_proof").is_none());

        payload["provekit_proof"] = provekit_proof.clone();
        let with: BridgeResponseV1 = serde_json::from_value(payload.clone()).unwrap();
        let item = serde_json::to_value(with.into_response_item("signal".to_string())).unwrap();
        assert_eq!(item["provekit_proof"], provekit_proof);

        payload["provekit_proof"] = serde_json::json!({"narg_string": "AQID", "hints": "BAU="});
        assert!(serde_json::from_value::<BridgeResponseV1>(payload).is_err());
    }

    #[test]
    fn test_bridge_response_v2_single_uniqueness_proof() {
        let json = format!(
            r#"{{
                "id": "req_abc123",
                "version": 1,
                "responses": [{{
                    "identifier": "orb",
                    "issuer_schema_id": 1,
                    "proof": "{ZERO_PROOF}",
                    "nullifier": "{ZERO_NULLIFIER}",
                    "expires_at_min": 1735689600
                }}]
            }}"#
        );

        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        match response {
            BridgeResponse::ResponseV2(proof_response) => {
                assert_eq!(proof_response.id, "req_abc123");
                assert!(proof_response.error.is_none());
                assert_eq!(proof_response.responses.len(), 1);
                assert_eq!(proof_response.responses[0].inner.identifier, "orb");
                assert_eq!(proof_response.responses[0].inner.issuer_schema_id, 1);
                assert!(proof_response.responses[0].inner.nullifier.is_some());
                assert!(proof_response.responses[0]
                    .inner
                    .session_nullifier
                    .is_none());
            }
            other => panic!("Expected ResponseV2, got: {other:?}"),
        }
    }

    #[test]
    fn test_selfie_claim_is_exposed_as_sybil_score() {
        let json = format!(
            r#"{{
                "id": "req_selfie",
                "version": 1,
                "responses": [{{
                    "identifier": "selfie",
                    "issuer_schema_id": 11,
                    "proof": "{ZERO_PROOF}",
                    "nullifier": "{ZERO_NULLIFIER}",
                    "expires_at_min": 1735689600,
                    "claims": ["0x000000000000000000000000000000000000000000000000000000000000000a"]
                }}]
            }}"#
        );
        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        let BridgeResponse::ResponseV2(proof_response) = response else {
            panic!("Expected ResponseV2");
        };
        let signal_hashes = std::collections::HashMap::<String, String>::new();
        let result = proof_response_with_claims_to_idkit_result(
            proof_response.into_proof_response(),
            ProofResponseConversionContext {
                nonce: "nonce".to_string(),
                action: Some("action".to_string()),
                action_description: None,
                environment: None,
                signal_hashes: &signal_hashes,
                identity_attested: None,
                user_presence_completed: None,
                require_session: false,
            },
        )
        .unwrap();

        assert!(matches!(
            result.responses.as_slice(),
            [ResponseItem::SelfieV4 {
                identifier,
                sybil_score: 10,
                ..
            }] if identifier == "selfie"
        ));
    }

    #[test]
    fn test_selfie_response_requires_sybil_score_claim() {
        let json = format!(
            r#"{{
                "id": "req_selfie",
                "version": 1,
                "responses": [{{
                    "identifier": "selfie",
                    "issuer_schema_id": 11,
                    "proof": "{ZERO_PROOF}",
                    "nullifier": "{ZERO_NULLIFIER}",
                    "expires_at_min": 1735689600
                }}]
            }}"#
        );
        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        let BridgeResponse::ResponseV2(proof_response) = response else {
            panic!("Expected ResponseV2");
        };
        let signal_hashes = std::collections::HashMap::<String, String>::new();

        let error = proof_response_with_claims_to_idkit_result(
            proof_response.into_proof_response(),
            ProofResponseConversionContext {
                nonce: "nonce".to_string(),
                action: Some("action".to_string()),
                action_description: None,
                environment: None,
                signal_hashes: &signal_hashes,
                identity_attested: None,
                user_presence_completed: None,
                require_session: false,
            },
        )
        .unwrap_err();

        assert!(matches!(error, Error::UnexpectedResponse));
    }

    #[test]
    fn test_claims_are_not_exposed_for_non_selfie_responses() {
        let json = format!(
            r#"{{
                "id": "req_orb",
                "version": 1,
                "responses": [{{
                    "identifier": "orb",
                    "issuer_schema_id": 1,
                    "proof": "{ZERO_PROOF}",
                    "nullifier": "{ZERO_NULLIFIER}",
                    "expires_at_min": 1735689600,
                    "claims": ["0x000000000000000000000000000000000000000000000000000000000000000a"]
                }}]
            }}"#
        );
        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        let BridgeResponse::ResponseV2(proof_response) = response else {
            panic!("Expected ResponseV2");
        };
        let signal_hashes = std::collections::HashMap::<String, String>::new();
        let result = proof_response_with_claims_to_idkit_result(
            proof_response.into_proof_response(),
            ProofResponseConversionContext {
                nonce: "nonce".to_string(),
                action: Some("action".to_string()),
                action_description: None,
                environment: None,
                signal_hashes: &signal_hashes,
                identity_attested: None,
                user_presence_completed: None,
                require_session: false,
            },
        )
        .unwrap();

        assert!(matches!(
            result.responses.as_slice(),
            [ResponseItem::V4 { .. }]
        ));
    }

    #[test]
    fn test_bridge_response_v2_multiple_credentials() {
        let json = format!(
            r#"{{
                "id": "req_multi",
                "version": 1,
                "responses": [
                    {{
                        "identifier": "orb",
                        "issuer_schema_id": 1,
                        "proof": "{ZERO_PROOF}",
                        "nullifier": "{ZERO_NULLIFIER}",
                        "expires_at_min": 1735689600
                    }},
                    {{
                        "identifier": "passport",
                        "issuer_schema_id": 9303,
                        "proof": "{ZERO_PROOF}",
                        "nullifier": "{ZERO_NULLIFIER}",
                        "expires_at_min": 1735689600
                    }}
                ]
            }}"#
        );

        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        match response {
            BridgeResponse::ResponseV2(proof_response) => {
                assert_eq!(proof_response.responses.len(), 2);
                assert_eq!(proof_response.responses[0].inner.identifier, "orb");
                assert_eq!(proof_response.responses[1].inner.identifier, "passport");
                assert_eq!(proof_response.responses[1].inner.issuer_schema_id, 9303);
            }
            other => panic!("Expected ResponseV2, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v2_protocol_level_error() {
        let json = r#"{
            "id": "req_failed",
            "version": 1,
            "error": "credential_not_found",
            "responses": []
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV2(proof_response) => {
                assert!(proof_response.error.is_some());
                assert_eq!(
                    proof_response.error.as_deref(),
                    Some("credential_not_found")
                );
                assert!(proof_response.responses.is_empty());
            }
            other => panic!("Expected ResponseV2, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v2_1_integrity_bundle() {
        let json = format!(
            r#"{{
                "proof_response": {{
                    "id": "req_integrity",
                    "version": 1,
                    "responses": [{{
                        "identifier": "face",
                        "issuer_schema_id": 11,
                        "proof": "{ZERO_PROOF}",
                        "nullifier": "{ZERO_NULLIFIER}",
                        "expires_at_min": 1735689600
                    }}]
                }},
                "identity_attested": true,
                "integrity_bundle": {{
                    "version": 1,
                    "signature_format": "android_keystore",
                    "timestamp": 1709901234,
                    "signature": "304502210",
                    "jwt": "eyJhbGciOiJFUzI1NiIs"
                }}
            }}"#
        );

        let response: BridgeResponse = serde_json::from_str(&json).unwrap();
        match response {
            BridgeResponse::ResponseV2_1 {
                proof_response,
                identity_attested,
                integrity_bundle,
                user_presence_completed,
            } => {
                assert_eq!(proof_response.inner.id, "req_integrity");
                assert_eq!(proof_response.inner.responses.len(), 1);
                assert_eq!(proof_response.inner.responses[0].identifier, "face");
                assert_eq!(identity_attested, Some(true));
                assert!(!user_presence_completed);
                let bundle = integrity_bundle.expect("integrity bundle");
                assert_eq!(
                    bundle.signature_format,
                    IntegritySignatureFormat::AndroidKeystore
                );
                assert_eq!(bundle.timestamp, 1_709_901_234);
            }
            other => panic!("Expected ResponseV2_1, got: {other:?}"),
        }
    }

    // ─────────────────────────────────────────────────────────────────────────
    // BridgeResponse::MultiLegacyResponse Parsing Tests
    // ─────────────────────────────────────────────────────────────────────────

    #[test]
    fn test_bridge_response_multi_legacy_single() {
        let json = r#"{
            "legacy_responses": [
                {
                    "proof": "0xproof",
                    "merkle_root": "0xroot",
                    "nullifier_hash": "0xnull",
                    "verification_level": "orb"
                }
            ]
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::MultiLegacyResponse {
                legacy_responses,
                user_presence_completed,
                ..
            } => {
                assert_eq!(legacy_responses.len(), 1);
                assert!(!user_presence_completed);
                assert_eq!(
                    legacy_responses[0].verification_level,
                    VerificationLevel::Orb
                );
                assert_eq!(legacy_responses[0].proof, "0xproof");
            }
            other => panic!("Expected MultiLegacyResponse, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_multi_legacy_multiple() {
        let json = r#"{
            "legacy_responses": [
                {
                    "proof": "0xproof1",
                    "merkle_root": "0xroot1",
                    "nullifier_hash": "0xnull1",
                    "verification_level": "orb"
                },
                {
                    "proof": "0xproof2",
                    "merkle_root": "0xroot2",
                    "nullifier_hash": "0xnull2",
                    "credential_type": "device"
                }
            ]
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::MultiLegacyResponse {
                legacy_responses,
                user_presence_completed,
                ..
            } => {
                assert_eq!(legacy_responses.len(), 2);
                assert!(!user_presence_completed);
                assert_eq!(
                    legacy_responses[0].verification_level,
                    VerificationLevel::Orb
                );
                assert_eq!(
                    legacy_responses[1].verification_level,
                    VerificationLevel::Device
                );
            }
            other => panic!("Expected MultiLegacyResponse, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_multi_legacy_identity_attested() {
        let json = r#"{
            "legacy_responses": [
                {
                    "proof": "0xproof",
                    "merkle_root": "0xroot",
                    "nullifier_hash": "0xnull",
                    "verification_level": "orb"
                }
            ],
            "identity_attested": true
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::MultiLegacyResponse {
                legacy_responses,
                identity_attested,
                integrity_bundle,
                ..
            } => {
                assert_eq!(legacy_responses.len(), 1);
                assert_eq!(identity_attested, Some(true));
                assert!(integrity_bundle.is_none());
            }
            other => panic!("Expected MultiLegacyResponse, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_v1_identity_attested() {
        let json = r#"{
            "proof": "0xproof",
            "merkle_root": "0xroot",
            "nullifier_hash": "0xnull",
            "verification_level": "orb",
            "identity_attested": true
        }"#;

        let response: BridgeResponse = serde_json::from_str(json).unwrap();
        match response {
            BridgeResponse::ResponseV1 {
                response: v1,
                identity_attested,
                integrity_bundle,
                ..
            } => {
                assert_eq!(v1.verification_level, VerificationLevel::Orb);
                assert_eq!(identity_attested, Some(true));
                assert!(integrity_bundle.is_none());
            }
            other => panic!("Expected ResponseV1, got: {other:?}"),
        }
    }

    #[test]
    fn test_bridge_response_new_error_codes_deserialization() {
        let invalid_signature: BridgeResponse =
            serde_json::from_str(r#"{"error_code": "invalid_rp_signature"}"#).unwrap();
        assert!(matches!(
            invalid_signature,
            BridgeResponse::Error {
                error_code: AppError::InvalidRpSignature,
                reason: None,
            }
        ));

        let nullifier_replayed: BridgeResponse =
            serde_json::from_str(r#"{"error_code": "nullifier_replayed"}"#).unwrap();
        assert!(matches!(
            nullifier_replayed,
            BridgeResponse::Error {
                error_code: AppError::NullifierReplayed,
                reason: None,
            }
        ));
        assert_eq!(
            AppError::from_code("nullifier_replay"),
            AppError::NullifierReplayed
        );

        let cases = [
            ("feature_unavailable", AppError::FeatureUnavailable),
            ("world_id_4_not_available", AppError::WorldId4NotAvailable),
            ("world_id_3_not_available", AppError::WorldId3NotAvailable),
            ("duplicate_nonce", AppError::DuplicateNonce),
            ("unknown_rp", AppError::UnknownRp),
            ("inactive_rp", AppError::InactiveRp),
            ("timestamp_too_old", AppError::TimestampTooOld),
            (
                "timestamp_too_far_in_future",
                AppError::TimestampTooFarInFuture,
            ),
            ("invalid_timestamp", AppError::InvalidTimestamp),
            ("rp_signature_expired", AppError::RpSignatureExpired),
            (
                "identity_attributes_not_matched",
                AppError::IdentityAttributesNotMatched,
            ),
            (
                "identity_attribute_mismatch",
                AppError::IdentityAttributesNotMatched,
            ),
        ];

        for (code, expected) in cases {
            let response: BridgeResponse =
                serde_json::from_str(&format!(r#"{{"error_code": "{code}"}}"#)).unwrap();
            match response {
                BridgeResponse::Error { error_code, .. } => assert_eq!(error_code, expected),
                other => panic!("Expected error response for {code}, got: {other:?}"),
            }
        }
    }

    #[cfg(feature = "ffi")]
    #[test]
    fn test_request_config_defaults_and_session_validation() {
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();
        let mut config = IDKitRequestConfig {
            app_id: "app_test".to_string(),
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            action: "test-action".to_string(),
            rp_context: std::sync::Arc::new(rp_context),
            action_description: None,
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: None,
            override_connect_base_url: None,
            return_to: None,
            environment: None,
            connect_url_mode: None,
            session_id: None,
        };

        let params = IDKitConfig::Request(config.clone())
            .to_params(ConstraintNode::Any { any: Vec::new() })
            .unwrap();

        assert!(!params.require_user_presence);
        assert_eq!(params.package_name.as_str(), "idkit_test");
        assert_eq!(params.package_version.as_str(), "1.0.0");

        for (session_id, allow_legacy_proofs, preset) in [
            ("existing-session", false, Preset::proof_of_human(None)),
            ("create", true, Preset::proof_of_human(None)),
            ("create", false, Preset::orb_legacy(None)),
        ] {
            config.session_id = Some(session_id.to_string());
            config.allow_legacy_proofs = allow_legacy_proofs;
            assert!(IDKitBuilder::from_request(config.clone())
                .bridge_request_payload_from_preset(preset)
                .is_err());
        }
    }

    #[test]
    fn test_selfie_check_legacy_preset_serializes_face_verification_level() {
        let preset = crate::preset::Preset::selfie_check_legacy(Some("face-signal".to_string()));
        let bridge_params = preset.into_bridge_params();

        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: bridge_params.constraints,
            rp_context,
            action_description: Some("Selfie check".to_string()),
            legacy_verification_level: bridge_params
                .legacy_verification_level
                .expect("this preset should return legacy_verification_level"),
            legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,

            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["verification_level"], serde_json::json!("face"));
    }

    #[test]
    fn test_device_legacy_preset_serializes_device_verification_level() {
        let preset = crate::preset::Preset::device_legacy(Some("device-signal".to_string()));
        let bridge_params = preset.into_bridge_params();

        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: bridge_params.constraints,
            rp_context,
            action_description: Some("Device check".to_string()),
            legacy_verification_level: bridge_params
                .legacy_verification_level
                .expect("this preset should return legacy_verification_level"),
            legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,

            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["verification_level"], serde_json::json!("device"));
    }

    #[test]
    fn test_selfie_check_preset_serializes_v4_request_with_device_verification_level() {
        let preset = crate::preset::Preset::selfie_check(Some("selfie-signal".to_string()));
        let bridge_params = preset.into_bridge_params();

        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: bridge_params.constraints,
            rp_context,
            action_description: Some("Selfie check".to_string()),
            legacy_verification_level: bridge_params
                .legacy_verification_level
                .expect("this preset should return legacy_verification_level"),
            legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
            bridge_url: None,
            allow_legacy_proofs: bridge_params.allow_legacy_proofs_override.unwrap_or(false),
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["verification_level"], serde_json::json!("device"));
        assert_eq!(payload["allow_legacy_proofs"], serde_json::json!(false));
        assert_eq!(
            payload["proof_request"]["proof_requests"][0]["identifier"],
            serde_json::json!("selfie")
        );
        assert_eq!(
            payload["proof_request"]["proof_requests"][0]["issuer_schema_id"],
            serde_json::json!(11)
        );
    }

    #[test]
    fn test_proof_of_human_preset_serializes_v4_request_with_legacy_fallback() {
        let preset = crate::preset::Preset::proof_of_human(Some("poh-signal".to_string()));
        let bridge_params = preset.into_bridge_params();

        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: bridge_params.constraints,
            rp_context,
            action_description: Some("Proof of human".to_string()),
            legacy_verification_level: bridge_params
                .legacy_verification_level
                .expect("this preset should return legacy_verification_level"),
            legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
            bridge_url: None,
            allow_legacy_proofs: bridge_params.allow_legacy_proofs_override.unwrap_or(false),
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["verification_level"], serde_json::json!("orb"));
        assert_eq!(payload["allow_legacy_proofs"], serde_json::json!(true));
        assert_eq!(
            payload["proof_request"]["proof_requests"][0]["identifier"],
            serde_json::json!("proof_of_human")
        );
    }

    #[test]
    fn test_passport_preset_serializes_v4_request_with_legacy_fallback() {
        let preset = crate::preset::Preset::passport(Some("passport-signal".to_string()));
        let bridge_params = preset.into_bridge_params();

        let app_id = AppId::new("app_test").unwrap();
        let signature = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &signature,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "test-action".to_string(),
            },
            constraints: bridge_params.constraints,
            rp_context,
            action_description: Some("Passport".to_string()),
            legacy_verification_level: bridge_params
                .legacy_verification_level
                .expect("this preset should return legacy_verification_level"),
            legacy_signal: bridge_params.legacy_signal.unwrap_or_default(),
            bridge_url: None,
            allow_legacy_proofs: bridge_params.allow_legacy_proofs_override.unwrap_or(false),
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: Some(Environment::Production),
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["verification_level"], serde_json::json!("document"));
        assert_eq!(payload["allow_legacy_proofs"], serde_json::json!(true));
        assert_eq!(
            payload["proof_request"]["proof_requests"][0]["identifier"],
            serde_json::json!("passport")
        );
    }

    #[test]
    fn test_issuer_schema_id_to_credential_type() {
        assert_eq!(
            CredentialType::from_issuer_schema_id(1),
            Some(CredentialType::ProofOfHuman)
        );
        assert_eq!(
            CredentialType::from_issuer_schema_id(11),
            Some(CredentialType::Selfie)
        );
        assert_eq!(
            CredentialType::from_issuer_schema_id(9303),
            Some(CredentialType::Passport)
        );
        assert_eq!(
            CredentialType::from_issuer_schema_id(9310),
            Some(CredentialType::Mnc)
        );
        assert_eq!(CredentialType::from_issuer_schema_id(99), None);
    }

    #[test]
    fn test_build_native_v1_payload() {
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let item = CredentialRequest::new(
            CredentialType::ProofOfHuman,
            Some(Signal::from_string("test")),
        );
        let constraints = ConstraintNode::item(item);

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: "test-signal".to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,

            override_connect_base_url: None,
            return_to: None,
            environment: None,
            identity_attributes: None,
        };

        let payload = build_native_v1_payload(&params).unwrap();

        assert_eq!(payload["verification_level"], "orb");
        assert_eq!(payload["action"], "my-action");
        assert_eq!(payload["timestamp"], "2023-11-14T22:13:20Z");
        assert!(payload["signal"].as_str().unwrap().starts_with("0x"));
    }

    #[test]
    fn test_build_request_payload_native_includes_timestamp() {
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let item = CredentialRequest::new(
            CredentialType::ProofOfHuman,
            Some(Signal::from_string("test")),
        );
        let constraints = ConstraintNode::item(item);

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: "test-signal".to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: None,
            identity_attributes: None,
        };

        // native=true includes timestamp
        let payload = payload_json(&params, true);
        assert_eq!(payload["timestamp"], "2023-11-14T22:13:20Z");
        assert_eq!(payload["require_user_presence"], serde_json::json!(false));

        // native=false omits timestamp
        let payload_bridge = payload_json(&params, false);
        assert!(payload_bridge.get("timestamp").is_none());
        assert_eq!(
            payload_bridge["require_user_presence"],
            serde_json::json!(false)
        );
    }

    #[test]
    fn test_build_request_payload_serializes_user_presence_requirement() {
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let item = CredentialRequest::new(
            CredentialType::ProofOfHuman,
            Some(Signal::from_string("test")),
        );
        let constraints = ConstraintNode::item(item);

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: Some(constraints),
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: "test-signal".to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: true,
            override_connect_base_url: None,
            return_to: None,
            environment: None,
            identity_attributes: None,
        };

        let bridge_payload = payload_json(&params, false);
        assert_eq!(
            bridge_payload["require_user_presence"],
            serde_json::json!(true)
        );

        let native_payload = payload_json(&params, true);
        assert_eq!(
            native_payload["require_user_presence"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn test_build_request_payload_includes_return_to_when_provided() {
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: None,
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: "test-signal".to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: Some("idkitsample://callback".to_string()),
            environment: None,
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert_eq!(payload["return_to_url"], "idkitsample://callback");
        assert!(payload.get("return_to").is_none());
    }

    #[test]
    fn test_build_request_payload_omits_return_to_when_none() {
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: None,
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: "test-signal".to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,
            override_connect_base_url: None,
            return_to: None,
            environment: None,
            identity_attributes: None,
        };

        let payload = payload_json(&params, false);
        assert!(payload.get("return_to_url").is_none());
    }

    #[test]
    fn test_legacy_payload_hashes_address_shaped_signal_as_raw_bytes() {
        let address = "0x3df41d9d0ba00d8fbe5a9896bb01efc4b3787b7c";
        let address_bytes = hex::decode(address.strip_prefix("0x").unwrap()).unwrap();
        let expected = crate::crypto::hash_signal(&Signal::from_bytes(address_bytes));
        let utf8_hash = crate::crypto::hash_signal(&Signal::from_bytes(address.as_bytes()));

        assert_ne!(expected, utf8_hash);
        let app_id = AppId::new("app_test").unwrap();
        let sig = "0x".to_string() + &"00".repeat(64) + "1b";
        let rp_context = RpContext::new(
            "rp_1234567890abcdef",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
            1_700_000_000,
            1_700_003_600,
            &sig,
        )
        .unwrap();

        let params = BridgeConnectionParams {
            app_id,
            package_name: "idkit_test".to_string(),
            package_version: "1.0.0".to_string(),
            kind: RequestKind::Uniqueness {
                action: "my-action".to_string(),
            },
            constraints: None,
            rp_context,
            action_description: None,
            legacy_verification_level: VerificationLevel::Orb,
            legacy_signal: address.to_string(),
            bridge_url: None,
            allow_legacy_proofs: false,
            require_user_presence: false,

            override_connect_base_url: None,
            return_to: None,
            environment: None,
            identity_attributes: None,
        };

        let cached = CachedSignalHashes::compute(&params);
        assert_eq!(cached.legacy_signal_hash, expected);

        let bridge_payload = payload_json(&params, false);
        assert_eq!(bridge_payload["signal"], expected);

        let native_payload = payload_json(&params, true);
        assert_eq!(native_payload["signal"], expected);

        let native_v1_payload = build_native_v1_payload(&params).unwrap();
        assert_eq!(native_v1_payload["signal"], expected);
    }

    #[test]
    fn test_legacy_response_respects_proof_request_policy() {
        let mut connection = sample_connection(None);
        let legacy = serde_json::json!({
            "proof": "0x01", "merkle_root": "0x02",
            "nullifier_hash": "0x03", "verification_level": "orb",
        });
        let multi_legacy = serde_json::json!({"legacy_responses": [legacy]});

        for (request_payload, accepts_legacy) in [
            (
                serde_json::json!({"proof_request": {}, "allow_legacy_proofs": false}),
                false,
            ),
            (
                serde_json::json!({"proof_request": {}, "allow_legacy_proofs": true}),
                true,
            ),
            (serde_json::json!({"allow_legacy_proofs": false}), true),
        ] {
            connection.request_payload = request_payload;
            for response in [&legacy, &multi_legacy] {
                let result =
                    connection.handle_decrypted_response(&serde_json::to_vec(response).unwrap());
                if accepts_legacy {
                    let Status::Confirmed(result) = result.unwrap() else {
                        panic!(
                            "expected a legacy result for {}",
                            connection.request_payload
                        );
                    };
                    assert!(matches!(result.responses[0], ResponseItem::V3 { .. }));
                } else {
                    assert_eq!(
                        result.unwrap(),
                        Status::Failed {
                            error: AppError::UnexpectedResponse,
                            reason: Some(ErrorReason::LegacyProofNotAllowed),
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn test_bound_uniqueness_preserves_session_and_rejects_unbound_success() {
        let mut connection = sample_connection(None);
        connection.require_session = true;
        let session_id = SessionId {
            commitment: FieldElement::from(1u64),
            ..SessionId::default()
        };
        let response = serde_json::json!({
            "proof_response": {
                "id": "bound-request", "version": 1, "session_id": session_id,
                "responses": [{
                    "identifier": "proof_of_human", "issuer_schema_id": 1,
                    "proof": ZERO_PROOF, "nullifier": ZERO_NULLIFIER,
                    "expires_at_min": 1_735_689_600,
                }],
            },
            "identity_attested": true,
        });
        let parse = |value: &serde_json::Value| {
            connection.handle_decrypted_response(&serde_json::to_vec(value).unwrap())
        };
        let Status::Confirmed(result) = parse(&response).unwrap() else {
            panic!("expected bound uniqueness result");
        };
        assert_eq!(result.action.as_deref(), Some("test-action"));
        assert_eq!(
            serde_json::to_value(&result).unwrap()["session_id"],
            serde_json::json!(session_id)
        );
        assert_eq!(result.identity_attested, Some(true));
        assert!(matches!(result.responses[0], ResponseItem::V4 { .. }));
        assert!(!result.is_session());

        for invalid_session in [
            serde_json::Value::Null,
            serde_json::json!(SessionId::default()),
        ] {
            let mut invalid = response.clone();
            invalid["proof_response"]["session_id"] = invalid_session;
            assert!(matches!(parse(&invalid), Err(Error::UnexpectedResponse)));
        }
        let mut invalid = response;
        invalid["proof_response"]["responses"][0]["session_nullifier"] =
            serde_json::json!(world_id_primitives::SessionNullifier::default());
        assert!(matches!(parse(&invalid), Err(Error::UnexpectedResponse)));
        invalid["proof_response"]["responses"] = serde_json::json!([]);
        assert!(matches!(parse(&invalid), Err(Error::UnexpectedResponse)));
        invalid["proof_response"]["error"] = serde_json::json!("credential_unavailable");
        assert!(matches!(
            parse(&invalid),
            Ok(Status::Failed {
                error: AppError::CredentialUnavailable,
                reason: None
            })
        ));

        let legacy = serde_json::json!({
            "proof": "0xproof", "merkle_root": "0xroot",
            "nullifier_hash": "0xnull", "verification_level": "orb",
        });
        for response in [&legacy, &serde_json::json!({"legacy_responses": [legacy]})] {
            assert_eq!(
                parse(response).unwrap(),
                Status::Failed {
                    error: AppError::UnexpectedResponse,
                    reason: Some(ErrorReason::LegacyProofNotAllowed),
                }
            );
        }
    }

    #[test]
    fn creation_accepts_an_optional_response_read_token() {
        for token in [
            None,
            Some(serde_json::Value::Null),
            Some(serde_json::json!("")),
            Some(serde_json::json!("opaque-read-token")),
        ] {
            let mut body = serde_json::json!({"request_id":"id"});
            if let Some(token) = token {
                body["response_read_token"] = token;
            }
            let response: BridgeCreateResponse = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(
                response.response_read_token.as_deref(),
                body.get("response_read_token")
                    .and_then(serde_json::Value::as_str)
            );
        }
    }

    #[test]
    fn creation_only_requests_protection_with_a_client_provided_id() {
        for supplied in [false, true] {
            let body = CreateRequestBody {
                require_token_to_read_response: supplied.then_some(true),
                iv: "iv".into(),
                payload: "ciphertext".into(),
                request_id: supplied.then(|| "client-id".into()),
            };
            let json = serde_json::to_value(body).unwrap();
            assert_eq!(
                json.get("require_token_to_read_response"),
                supplied.then_some(&serde_json::Value::Bool(true))
            );
            assert_eq!(json.get("request_id").is_some(), supplied);
        }
    }

    fn sample_connection(return_to: Option<String>) -> BridgeConnection {
        BridgeConnection {
            bridge_url: BridgeUrl::default(),
            #[cfg(feature = "native-crypto")]
            key: crate::crypto::CryptoKey::new([0; 32], [0; 12]),
            key_bytes: vec![0; 32],
            request_id: "64e0ec6b-b4ca-47cc-8f70-504a95189e26".to_string(),
            response_read_token: None,
            app_id: "app_test".to_string(),
            client: reqwest::Client::new(),
            cached_signal_hashes: CachedSignalHashes {
                signal_hashes: std::collections::HashMap::new(),
                legacy_signal_hash: String::new(),
            },
            action: Some("test-action".to_string()),
            action_description: None,
            nonce: "0x01".to_string(),
            override_connect_base_url: None,
            return_to,
            environment: Environment::Production,
            require_user_presence: false,
            require_session: false,
            request_payload: serde_json::json!({
                "app_id": "app_test",
                "action": "test-action",
            }),
            latest_bridge_payload: Mutex::new(None),
            invite_code: None,
            code_expires_at: None,
        }
    }

    fn serve_bridge_http_response(status: &str, body: String) -> BridgeUrl {
        let status = status.to_string();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request_buffer = [0; 1024];
            let _ = stream.read(&mut request_buffer);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });

        let app_id = AppId::new("app_staging_test").unwrap();
        BridgeUrl::new(format!("http://{addr}"), &app_id).unwrap()
    }

    fn serve_bridge_response(body: String) -> BridgeUrl {
        serve_bridge_http_response("200 OK", body)
    }

    #[test]
    fn test_poll_distinguishes_transient_http_errors() {
        for status in [
            "400 Bad Request",
            "401 Unauthorized",
            "403 Forbidden",
            "404 Not Found",
        ] {
            let mut connection = sample_connection(None);
            connection.bridge_url = serve_bridge_http_response(status, String::new());
            assert_eq!(
                poll_once(&connection).unwrap(),
                Status::Failed {
                    error: AppError::ConnectionFailed,
                    reason: None
                }
            );
        }
        for status in [
            "408 Request Timeout",
            "429 Too Many Requests",
            "500 Internal Server Error",
            "502 Bad Gateway",
            "503 Service Unavailable",
            "504 Gateway Timeout",
        ] {
            let mut connection = sample_connection(None);
            connection.bridge_url = serve_bridge_http_response(status, String::new());
            assert!(matches!(poll_once(&connection), Err(Error::BridgeError(_))));
        }
    }

    fn poll_once(connection: &BridgeConnection) -> Result<Status> {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(connection.poll_for_status())
    }

    #[test]
    fn test_connect_url_includes_return_to_when_provided() {
        let connection = sample_connection(Some("idkitsample://callback?step=proof".to_string()));
        let url = connection.connect_url();

        assert!(url.contains("return_to=idkitsample%3A%2F%2Fcallback%3Fstep%3Dproof"));
    }

    #[test]
    fn test_connect_url_omits_return_to_when_not_provided() {
        let connection = sample_connection(None);
        let url = connection.connect_url();

        assert!(!url.contains("return_to="));
    }

    #[test]
    fn test_connect_url_uses_environment_base_url() {
        for (environment, expected_base_url) in [
            (Environment::Production, "https://world.org/verify"),
            (Environment::Staging, "https://staging.world.org/verify"),
            (Environment::Sandbox, "https://sandbox.world.org/verify"),
        ] {
            let mut connection = sample_connection(None);
            connection.environment = environment;

            assert!(connection
                .connect_url()
                .starts_with(&format!("{expected_base_url}?t=wld")));
        }
    }

    #[test]
    fn test_connect_url_override_takes_precedence_over_environment() {
        let mut connection = sample_connection(None);
        connection.environment = Environment::Sandbox;
        connection.override_connect_base_url =
            Some("https://custom.example.com/verify".to_string());

        assert!(connection
            .connect_url()
            .starts_with("https://custom.example.com/verify?t=wld"));
    }

    #[test]
    fn test_sandbox_environment_serializes_to_snake_case() {
        assert_eq!(Environment::Sandbox.to_string(), "sandbox");
    }

    #[test]
    fn test_debug_report_omits_response_payload_until_completed() {
        let mut connection = sample_connection(None);
        let report = connection.get_debug_report();

        assert_eq!(report.request_id, "64e0ec6b-b4ca-47cc-8f70-504a95189e26");
        assert_eq!(report.request_payload["app_id"], "app_test");
        assert_eq!(report.response_payload, None);

        // Non-completed statuses don't carry a decrypted payload, so the report
        // leaves `response_payload` empty.
        connection.bridge_url = serve_bridge_response(r#"{"status":"initialized"}"#.to_string());
        let status = poll_once(&connection).unwrap();
        assert_eq!(status, Status::WaitingForConnection);

        assert_eq!(connection.get_debug_report().response_payload, None);
    }
}
