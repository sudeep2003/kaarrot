use serde::{de::DeserializeOwned, Serialize};

use super::error::IpcError;

pub fn encode_message<T: Serialize>(value: &T) -> Result<Vec<u8>, IpcError> {
    serde_json::to_vec(value).map_err(IpcError::Encode)
}

pub fn decode_message<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, IpcError> {
    serde_json::from_slice(bytes).map_err(IpcError::Decode)
}
