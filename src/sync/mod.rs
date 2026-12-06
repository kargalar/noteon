use serde::{Deserialize, Serialize};

use crate::error::Error;

pub(crate) mod assets;
mod assistant;
mod controller;
pub(crate) mod wire;

pub use assistant::{FLAG as ASSISTANT_RELAY_FLAG, serve_stdio as serve_assistant_relay};
pub use controller::{ApplyJob, Controller, Role, Status};
#[cfg(target_os = "android")]
pub(crate) use controller::run_background_mobile;

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

pub(crate) fn random<const SIZE: usize>() -> crate::error::Result<[u8; SIZE]> {
    let mut bytes = [0; SIZE];
    getrandom::fill(&mut bytes).map_err(|error| invalid(error.to_string()))?;
    Ok(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Key(String);

impl Key {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        (value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(value.to_ascii_lowercase()))
    }

    pub(crate) fn new() -> crate::error::Result<Self> {
        Ok(Self(hex::encode(random::<16>()?)))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
