//! Device management and application logic for Lumo.

mod controller;
mod model;
mod store;
mod transport;

pub use controller::{Background, Controller};
pub use model::{
    Availability, Device, DevicePatch, DeviceStatus, Event, Room, RoomCommandResult,
    RoomDeviceResult, Settings, StatePatch,
};
pub use store::Store;
pub use transport::{DeviceMode, SimulatedTransport, Transport, WizTransport};
pub use wiz_protocol::{
    Capabilities, DeviceInfo, DiscoveredDevice, Error as TransportError, LightMode, LightState,
    MacAddress, Rgb, StateUpdate,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Busy(&'static str),
    #[error("the device is unavailable")]
    Unavailable,
    #[error("the device rejected the update")]
    Rejected,
    #[error("device discovery failed")]
    Discovery(#[source] TransportError),
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("the database contains invalid {0}")]
    InvalidRecord(&'static str),
    #[error("could not read or write stored settings")]
    Settings(#[from] serde_json::Error),
    #[error("device command task failed")]
    CommandTask(#[from] tokio::task::JoinError),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::Busy(_) => "busy",
            Self::Unavailable => "device_unavailable",
            Self::Rejected => "device_rejected",
            Self::Discovery(_) => "discovery_failed",
            Self::Database(_)
            | Self::InvalidRecord(_)
            | Self::Settings(_)
            | Self::CommandTask(_) => "internal_error",
        }
    }
}
