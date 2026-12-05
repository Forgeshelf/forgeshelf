use shelf_core::range::RangeError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    /// The bytes could not be read.
    #[error(transparent)]
    Range(#[from] RangeError),
    /// Not a package of the expected format, or a damaged one.
    #[error("invalid package: {0}")]
    Invalid(String),
    /// A valid package using a variant this parser does not support.
    #[error("unsupported package: {0}")]
    Unsupported(String),
    /// A field every package must have.
    #[error("missing field {0}")]
    MissingField(&'static str),
    /// The metadata decompresses to more than the allowed size.
    #[error("metadata larger than {limit} bytes once decompressed")]
    TooLarge { limit: u64 },
}

impl FormatError {
    pub(crate) fn invalid(msg: impl Into<String>) -> Self {
        Self::Invalid(msg.into())
    }

    /// Whether retrying later may succeed (the package itself is fine).
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Range(e) if e.is_transient())
    }
}
