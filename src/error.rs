//! Typed errors for `nsh-vecanim` mapped to stable NSH `JsError` codes.

use std::fmt;

use nsh_core::element::{JsError, codes, io_code};

/// Errors produced by VA01 decoding, Lottie/SVG compilation, or frame rasterization.
#[derive(Debug)]
#[non_exhaustive]
pub enum VecAnimError {
    /// Invalid animation parameter, dimension, or playback configuration.
    InvalidInput(String),
    /// Corrupt or out-of-bounds `VA01` asset bytes.
    InvalidAsset(String),
    /// Failed to compile Lottie JSON or SVG/SMIL source into `VA01`.
    Compile(String),
    /// Payload type cannot be rendered into the requested output (e.g., `BakedFrames` to raw RGBA without SVG rasterizer).
    UnsupportedPayload(String),
    /// Required optional Cargo feature (such as `compiler`) is disabled.
    FeatureUnavailable(String),
    /// Capability check denied local file access.
    AccessDenied {
        /// File path or URI requested.
        resource: String,
        /// Denial reason.
        message: String,
    },
    /// Referenced asset file was not found.
    NotFound(String),
    /// Underlying filesystem I/O failure.
    Io(std::io::Error),
}

impl fmt::Display for VecAnimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg)
            | Self::InvalidAsset(msg)
            | Self::Compile(msg)
            | Self::UnsupportedPayload(msg)
            | Self::FeatureUnavailable(msg)
            | Self::NotFound(msg) => f.write_str(msg),
            Self::AccessDenied { message, .. } => f.write_str(message),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for VecAnimError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for VecAnimError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<vecanim_ir::IrError> for VecAnimError {
    fn from(err: vecanim_ir::IrError) -> Self {
        Self::InvalidAsset(format!("{err:?}"))
    }
}

impl From<VecAnimError> for JsError {
    fn from(err: VecAnimError) -> Self {
        match err {
            VecAnimError::InvalidInput(msg) | VecAnimError::InvalidAsset(msg) => {
                JsError::Type(msg).with_code("EINVAL")
            },
            VecAnimError::Compile(msg) => JsError::Error(msg).with_code("ERR_NSH_VECANIM_COMPILE"),
            VecAnimError::UnsupportedPayload(msg) => JsError::Error(msg).with_code("ERR_UNSUPPORTED_PAYLOAD"),
            VecAnimError::FeatureUnavailable(msg) => JsError::Error(msg).with_code(codes::UNAVAILABLE),
            VecAnimError::AccessDenied { resource, message } => {
                JsError::access_denied(message, "fs", resource)
            },
            VecAnimError::NotFound(msg) => JsError::Error(msg).with_code("ENOENT"),
            VecAnimError::Io(io_err) => {
                let js = JsError::Error(io_err.to_string());
                match io_code(&io_err) {
                    Some(c) => js.with_code(c),
                    None => js,
                }
            },
        }
    }
}
