//! What a sync worker may tell the user. Server text and authorization headers never enter an error.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Offline,
    SignIn,
    AccountChanged,
    Unavailable,
    Retry(u64),
    Invalid,
    Conflict,
    Save,
    Locked,
}

impl Fault {
    pub fn from_status(code: u16, retry_after: Option<u64>) -> Self {
        match code {
            401 | 403 => Self::SignIn,
            429 | 503 => Self::Retry(retry_after.unwrap_or(120).clamp(1, 86400)),
            500..=599 | 408 => Self::Offline,
            _ => Self::Invalid,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
}
