use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum Error {
    #[error("invalid encoding: {0}")]
    Encoding(String),
    #[error("bad signature on {0}")]
    Signature(&'static str),
    /// `sigs` is not one Ed25519 entry. Whoever adds to it, or takes from it,
    /// gets another address for the same signed record.
    #[error("{0} does not have exactly one signature, by its pin's key")]
    NotOneSignature(&'static str),
    #[error("hash mismatch: {0}")]
    Hash(String),
    #[error("decryption failed: {0}")]
    Decrypt(&'static str),
    #[error("invalid record: {0}")]
    Record(String),
    #[error("expired: {0}")]
    Expired(String),
    #[error("too large: {0}")]
    TooLarge(String),
    #[error("invalid link: {0}")]
    Link(String),
    /// Something this kunai does not know and must not guess at: what it is.
    #[error("this was made by a newer kunai ({0}); update kunai to read it")]
    NeedsNewer(String),
    #[error("{0}")]
    Invalid(String),
}

impl Error {
    /// The code by which an instance reports it (docs/http-api.md, "Errors").
    pub fn code(&self) -> &'static str {
        match self {
            Error::Decrypt(_) => "key",
            Error::TooLarge(_) => "too_large",
            Error::Signature(_) => "signature",
            Error::NotOneSignature(_) => "not_one_signature",
            Error::Hash(_) => "hash",
            Error::NeedsNewer(_) => "needs_newer_kunai",
            _ => "invalid",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
