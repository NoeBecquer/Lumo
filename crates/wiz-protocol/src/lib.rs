//! Asynchronous UDP discovery and control for WiZ lights.

mod client;
mod model;
mod wire;

use std::{io, net::SocketAddrV4};

pub use client::{Client, ClientOptions, DiscoveryOptions, PORT};
pub use model::{
    Capabilities, DeviceInfo, DiscoveredDevice, InvalidMac, KelvinRange, LightMode, LightState,
    MacAddress, Rgb, StateUpdate,
};

/// A local transport, protocol, or input error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid input: {0}")]
    InvalidInput(&'static str),
    #[error("UDP I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("could not encode WiZ request: {0}")]
    Encode(#[source] serde_json::Error),
    #[error("malformed response to {method} from {target}: {source}")]
    Decode {
        method: &'static str,
        target: SocketAddrV4,
        #[source]
        source: serde_json::Error,
    },
    #[error("response to {method} from {target} is missing a result")]
    MissingResult {
        method: &'static str,
        target: SocketAddrV4,
    },
    #[error("{target} rejected {method} with WiZ error {code}: {message}")]
    Remote {
        method: &'static str,
        target: SocketAddrV4,
        code: i32,
        message: String,
    },
    #[error("{target} did not acknowledge {method}")]
    Rejected {
        method: &'static str,
        target: SocketAddrV4,
    },
    #[error("{method} to {target} timed out after {attempts} attempt(s)")]
    Timeout {
        method: &'static str,
        target: SocketAddrV4,
        attempts: u8,
    },
}
