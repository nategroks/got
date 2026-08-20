//! Deterministic CBOR via ciborium. Same struct always encodes the same bytes
//! so content hashes are history-independent.

use serde::{de::DeserializeOwned, Serialize};

use crate::error::ModelError;

/// Encode `value` to CBOR.
pub fn to_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, ModelError> {
    let mut buf = Vec::new();
    ciborium::into_writer(value, &mut buf)?;
    Ok(buf)
}

/// Decode CBOR into `T`.
pub fn from_cbor<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ModelError> {
    Ok(ciborium::from_reader(bytes)?)
}
