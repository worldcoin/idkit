//! Error types for `IDKit`

use thiserror::Error;

/// Result type alias for `IDKit` operations
pub type Result<T> = std::result::Result<T, Error>;

/// Errors that can occur when using `IDKit`
#[derive(Debug, Error)]
pub enum Error {
    /// Invalid configuration provided
    #[error("Invalid configuration: {0}")]
    InvalidConfiguration(String),

    /// Bridge communication error
    #[error("Bridge error: {0}")]
    BridgeError(String),

    /// JSON serialization/deserialization error
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Encryption/decryption error
    #[error("Cryptography error: {0}")]
    Crypto(String),

    /// Base64 encoding/decoding error
    #[error("Base64 error: {0}")]
    Base64(#[from] base64::DecodeError),

    /// URL parsing error
    #[error("URL error: {0}")]
    Url(#[from] url::ParseError),

    /// App-level error from World App
    #[error("App error: {0:?}")]
    AppError(AppError),

    /// Unexpected response from bridge
    #[error("Unexpected response from bridge")]
    UnexpectedResponse,

    /// Connection failed
    #[error("Connection to bridge failed")]
    ConnectionFailed,

    /// Request timed out
    #[error("Request timed out")]
    Timeout,

    /// Invalid proof
    #[error("Invalid proof: {0}")]
    InvalidProof(String),

    /// HTTP request error
    #[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

/// Errors returned by the World App
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "conformance", derive(strum::EnumIter))]
pub enum AppError {
    /// User rejected the request
    #[error("User rejected the request")]
    UserRejected,

    /// Verification rejected
    /// Legacy error, it's replaced by `UserRejected` in the new Bridge Protocol
    #[error("Verification rejected")]
    VerificationRejected,

    /// A requested challenge failed; `reason` may provide more detail.
    #[error("Challenge failed")]
    ChallengeFailed,

    /// Credential unavailable
    #[error("Requested credential is not available")]
    CredentialUnavailable,

    /// Requested feature is not enabled for the app
    #[error("Requested feature is not available")]
    FeatureUnavailable,

    /// World ID 4.0 credential is not available
    #[error("World ID 4.0 is not available")]
    #[serde(rename = "world_id_4_not_available")]
    WorldId4NotAvailable,

    /// World ID 3.0 credential is not available
    #[error("World ID 3.0 is not available")]
    #[serde(rename = "world_id_3_not_available")]
    WorldId3NotAvailable,

    /// Malformed request
    #[error("Request is malformed")]
    MalformedRequest,

    /// Invalid network
    #[error("Invalid network")]
    InvalidNetwork,

    /// Inclusion proof pending
    #[error("Inclusion proof is still pending")]
    InclusionProofPending,

    /// Inclusion proof failed
    #[error("Inclusion proof failed")]
    InclusionProofFailed,

    /// Unexpected response
    #[error("Unexpected response from World App")]
    UnexpectedResponse,

    /// Connection failed
    #[error("Failed to connect to World App")]
    ConnectionFailed,

    /// Maximum verifications reached
    #[error("Maximum verifications reached")]
    MaxVerificationsReached,

    /// Verification failed by host app
    #[error("Verification failed by host app")]
    FailedByHostApp,

    /// User presence check failed or was not completed
    #[error("User presence check failed")]
    UserPresenceFailed,

    /// RP signature is invalid
    #[error("Invalid RP signature")]
    InvalidRpSignature,

    /// Nullifier was already used
    #[error("Nullifier was already used")]
    NullifierReplayed,

    /// RP reused a signature nonce
    #[error("Duplicate RP signature nonce")]
    DuplicateNonce,

    /// RP is unknown to the registry
    #[error("Unknown RP")]
    UnknownRp,

    /// RP is inactive
    #[error("Inactive RP")]
    InactiveRp,

    /// RP request timestamp is too old
    #[error("Timestamp is too old")]
    TimestampTooOld,

    /// RP request timestamp is too far in the future
    #[error("Timestamp is too far in the future")]
    TimestampTooFarInFuture,

    /// RP request timestamp is invalid
    #[error("Invalid timestamp")]
    InvalidTimestamp,

    /// RP signature has expired
    #[error("RP signature expired")]
    RpSignatureExpired,

    /// Identity attributes did not match the required values
    #[error("Identity attributes not matched")]
    // An early android version using this error code instead of `identity_attributes_not_matched`
    #[serde(alias = "identity_attribute_mismatch")]
    IdentityAttributesNotMatched,

    /// Generic error
    #[error("An error occurred")]
    #[serde(other)]
    GenericError,
}

impl AppError {
    /// Parses a raw World App/bridge error code.
    #[must_use]
    pub fn from_code(code: &str) -> Self {
        match code {
            "user_rejected" => Self::UserRejected,
            "verification_rejected" => Self::VerificationRejected,
            "challenge_failed" => Self::ChallengeFailed,
            "credential_unavailable" => Self::CredentialUnavailable,
            "feature_unavailable" => Self::FeatureUnavailable,
            "world_id_4_not_available" => Self::WorldId4NotAvailable,
            "world_id_3_not_available" => Self::WorldId3NotAvailable,
            "malformed_request" => Self::MalformedRequest,
            "invalid_network" => Self::InvalidNetwork,
            "inclusion_proof_pending" => Self::InclusionProofPending,
            "inclusion_proof_failed" => Self::InclusionProofFailed,
            "unexpected_response" => Self::UnexpectedResponse,
            "connection_failed" => Self::ConnectionFailed,
            "max_verifications_reached" => Self::MaxVerificationsReached,
            "failed_by_host_app" => Self::FailedByHostApp,
            "user_presence_failed" => Self::UserPresenceFailed,
            "invalid_rp_signature" => Self::InvalidRpSignature,
            "nullifier_replayed" | "nullifier_replay" => Self::NullifierReplayed,
            "duplicate_nonce" => Self::DuplicateNonce,
            "unknown_rp" => Self::UnknownRp,
            "inactive_rp" => Self::InactiveRp,
            "timestamp_too_old" => Self::TimestampTooOld,
            "timestamp_too_far_in_future" => Self::TimestampTooFarInFuture,
            "invalid_timestamp" => Self::InvalidTimestamp,
            "rp_signature_expired" => Self::RpSignatureExpired,
            // An early android version using this error code instead of `identity_attributes_not_matched`
            "identity_attributes_not_matched" | "identity_attribute_mismatch" => {
                Self::IdentityAttributesNotMatched
            }
            _ => Self::GenericError,
        }
    }
}

/// Optional detail accompanying a bridge failure.
/// Unknown strings remain valid responses and deserialize as `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "conformance", derive(strum::EnumIter))]
#[serde(rename_all = "snake_case")]
pub enum ErrorReason {
    FaceChallengeQuality,
    FaceChallengeMismatch,
    FaceChallengeMissing,
    FaceChallengeIntegrity,
    FaceSelfieQuality,
    FaceSelfieMismatch,
    FaceSelfieTimeout,
    SpoofDetected,
    AgeBelowThreshold,
    UsernameMismatch,
    BiometricRejected,
    UserCancelled,
    ProofFailed,
    CredentialUnavailable,
    PcpMissing,
    FaceAuthUnavailable,
    FaceAuthFailed,
    MetadataFailed,
    NetworkError,
    ServerRejected,
    ClientError,
    ProcessChallengeFailed,
    // Older apps did not distinguish challenge-image and live-selfie failures.
    FaceQuality,
    FaceMismatch,
    FaceAuthTimeout,
    LegacyProofNotAllowed,
    #[serde(other)]
    Unknown,
}

// Serde enums also accept externally tagged objects. The bridge field is a
// string, so reject non-string values while retaining the enum's unknown fallback.
pub(crate) fn deserialize_error_reason<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<ErrorReason>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = <Option<String> as serde::Deserialize>::deserialize(deserializer)?;
    value
        .map(|value| {
            <ErrorReason as serde::Deserialize>::deserialize(
                serde::de::value::StringDeserializer::<D::Error>::new(value),
            )
        })
        .transpose()
}

// UniFFI error type wrapper
#[cfg(feature = "ffi")]
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum IdkitError {
    /// Invalid configuration provided
    #[error("Invalid configuration: {details}")]
    InvalidConfiguration { details: String },

    /// JSON serialization/deserialization error
    #[error("JSON error: {details}")]
    JsonError { details: String },

    /// Cryptographic operation error
    #[error("Cryptography error: {details}")]
    CryptoError { details: String },

    /// Base64 encoding/decoding error
    #[error("Base64 error: {details}")]
    Base64Error { details: String },

    /// URL parsing error
    #[error("URL error: {details}")]
    UrlError { details: String },

    /// Invalid proof provided
    #[error("Invalid proof: {details}")]
    InvalidProof { details: String },

    /// Bridge communication error
    #[error("Bridge error: {details}")]
    BridgeError { details: String },

    /// Application-level error
    #[error("App error: {details}")]
    AppError { details: String },

    /// Unexpected response from bridge
    #[error("Unexpected response from bridge")]
    UnexpectedResponse,

    /// Connection to bridge failed
    #[error("Connection to bridge failed")]
    ConnectionFailed,

    /// Request timed out
    #[error("Request timed out")]
    Timeout,
}

#[cfg(feature = "ffi")]
impl From<Error> for IdkitError {
    fn from(e: Error) -> Self {
        match e {
            Error::InvalidConfiguration(message) => Self::InvalidConfiguration { details: message },
            Error::Json(err) => Self::JsonError {
                details: err.to_string(),
            },
            Error::Crypto(message) => Self::CryptoError { details: message },
            Error::Base64(err) => Self::Base64Error {
                details: err.to_string(),
            },
            Error::Url(err) => Self::UrlError {
                details: err.to_string(),
            },
            Error::InvalidProof(message) => Self::InvalidProof { details: message },
            Error::BridgeError(message) => Self::BridgeError { details: message },
            Error::AppError(app_err) => Self::AppError {
                details: app_err.to_string(),
            },
            Error::UnexpectedResponse => Self::UnexpectedResponse,
            Error::ConnectionFailed => Self::ConnectionFailed,
            Error::Timeout => Self::Timeout,
            #[cfg(any(feature = "bridge", feature = "bridge-wasm"))]
            Error::Http(err) => Self::BridgeError {
                details: format!("HTTP error: {err}"),
            },
        }
    }
}

#[cfg(feature = "ffi")]
impl From<IdkitError> for Error {
    fn from(e: IdkitError) -> Self {
        match e {
            IdkitError::InvalidConfiguration { details } => Self::InvalidConfiguration(details),
            IdkitError::CryptoError { details } => Self::Crypto(details),
            IdkitError::InvalidProof { details } => Self::InvalidProof(details),
            IdkitError::JsonError { details }
            | IdkitError::Base64Error { details }
            | IdkitError::UrlError { details }
            | IdkitError::BridgeError { details }
            | IdkitError::AppError { details } => Self::BridgeError(details),
            IdkitError::UnexpectedResponse => Self::UnexpectedResponse,
            IdkitError::ConnectionFailed => Self::ConnectionFailed,
            IdkitError::Timeout => Self::Timeout,
        }
    }
}
