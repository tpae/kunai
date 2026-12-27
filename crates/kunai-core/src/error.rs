use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum Error {
    #[error("invalid encoding: {0}")]
    Encoding(String),
    #[error("bad signature on {0}")]
    Signature(&'static str),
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

pub type Result<T> = std::result::Result<T, Error>;
