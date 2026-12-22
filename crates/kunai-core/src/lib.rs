//! kunai-core: everything that touches bytes.
//!
//! This crate is shared by the server, the CLI and the browser (through
//! `kunai-wasm`), so hash, signature and encryption parity is a property of
//! the build. It does no I/O: callers fetch bytes and pass them in.

pub mod build;
pub mod car;
pub mod cids;
pub mod crypto;
pub mod diff;
pub mod error;
pub mod fetch;
pub mod git;
pub mod ipns;
pub mod keychain;
pub mod keys;
pub mod lang;
pub mod links;
pub mod pinid;
pub mod records;
pub mod scan;
pub mod tree;
pub mod util;
pub mod verify;
pub mod wire;

pub use error::{Error, Result};

/// Record format version written into every signed record.
pub const SCHEMA: u64 = 1;

/// Largest block kunai stores. Larger files are split into chunks of at
/// most this size (see [`tree`]).
pub const MAX_BLOCK: usize = 1024 * 1024;

/// Encryption overhead of a sealed value: 24-byte nonce plus 16-byte tag.
pub const SEAL_OVERHEAD: usize = 24 + 16;

/// Largest plaintext for a public pin.
pub const MAX_PUBLIC_TEXT: usize = MAX_BLOCK;

/// Largest plaintext for a private pin, so that the sealed block still fits.
pub const MAX_PRIVATE_TEXT: usize = MAX_BLOCK - SEAL_OVERHEAD;

/// Largest signed record (version, head, command) accepted.
pub const MAX_RECORD: usize = 64 * 1024;
