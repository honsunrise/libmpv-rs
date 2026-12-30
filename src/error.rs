//! Error types and stable error codes for `libmpv-rs`.

#![forbid(unsafe_code)]

use std::fmt;

#[cfg(feature = "nsh")]
use nsh_core::element::{JsError, codes};

/// Convenient result alias for `libmpv-rs` operations.
pub type Result<T> = std::result::Result<T, MpvError>;

/// Error returned by `libmpv-rs` and `nsh-mpv` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpvError {
    /// Dynamic `libmpv` shared library could not be located or loaded at runtime.
    LibraryNotFound(String),
    /// A required C symbol was missing from the loaded `libmpv` binary.
    LibrarySymbol(String),
    /// A `libmpv` C API call returned a negative error status code.
    MpvApi {
        /// Raw `mpv_error` integer code returned by `libmpv`.
        code: i32,
        /// Human-readable diagnostic message from `mpv_error_string`.
        message: String,
    },
    /// Operation was attempted after the player instance was destroyed.
    PlayerDestroyed,
    /// Caller supplied an invalid argument, option value, or URL.
    InvalidArgument(String),
    /// Requested media file, cover art index, or path was not found.
    NotFound(String),
    /// Underlying filesystem I/O failure.
    Io(String),
    /// Media container or tag metadata could not be read or parsed.
    Metadata(String),
    /// Subtitle stream could not be detected, parsed, or converted.
    Subtitle(String),
    /// Host or NSH capability sandbox refused the requested operation.
    AccessDenied {
        /// Human-readable refusal reason.
        message: String,
        /// Capability category (`"fs.read"`, `"fs.write"`, `"network"`, or `"application"`).
        capability: String,
        /// Denied path, URL, or operation target.
        target: String,
    },
    /// Feature or operation is unavailable on the current platform.
    Unsupported(String),
}

impl MpvError {
    /// Returns a stable, machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::LibraryNotFound(_) => "ERR_LIBMPV_NOT_FOUND",
            Self::LibrarySymbol(_) => "ERR_LIBMPV_SYMBOL",
            Self::MpvApi { .. } => "ERR_MPV_API",
            Self::PlayerDestroyed => "ERR_PLAYER_DESTROYED",
            Self::InvalidArgument(_) => "EINVAL",
            Self::NotFound(_) => "ENOENT",
            Self::Io(_) => "EIO",
            Self::Metadata(_) => "ERR_METADATA",
            Self::Subtitle(_) => "ERR_SUBTITLE",
            Self::AccessDenied { .. } => "ERR_ACCESS_DENIED",
            Self::Unsupported(_) => "ERR_UNSUPPORTED",
        }
    }
}

impl fmt::Display for MpvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LibraryNotFound(msg)
            | Self::LibrarySymbol(msg)
            | Self::InvalidArgument(msg)
            | Self::NotFound(msg)
            | Self::Io(msg)
            | Self::Metadata(msg)
            | Self::Subtitle(msg)
            | Self::Unsupported(msg) => f.write_str(msg),
            Self::MpvApi { code, message } => write!(f, "libmpv error ({code}): {message}"),
            Self::PlayerDestroyed => f.write_str("mpv player instance has been destroyed"),
            Self::AccessDenied { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for MpvError {}

impl From<std::io::Error> for MpvError {
    fn from(err: std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound(err.to_string()),
            _ => Self::Io(err.to_string()),
        }
    }
}

impl From<lofty::error::FileParseError> for MpvError {
    fn from(err: lofty::error::FileParseError) -> Self {
        Self::Metadata(err.to_string())
    }
}

#[cfg(feature = "nsh")]
impl From<MpvError> for JsError {
    fn from(error: MpvError) -> Self {
        let code = error.code();
        match error {
            MpvError::AccessDenied {
                message,
                capability,
                target,
            } => JsError::access_denied(message, &capability, target),
            MpvError::InvalidArgument(msg) => JsError::Type(msg).with_code(code),
            MpvError::Unsupported(msg) => JsError::Error(msg).with_code(codes::UNAVAILABLE),
            other => JsError::Error(other.to_string()).with_code(code),
        }
    }
}
