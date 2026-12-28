use std::{
    net::{Ipv4Addr, SocketAddrV4},
    num::NonZeroU8,
};

use serde::{Deserialize, Deserializer, Serialize};

use crate::{DeviceInfo, DeviceMode, Error, LightMode, LightState, MacAddress, Rgb, StateUpdate};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub wiz_bind_ip: Ipv4Addr,
    pub discovery_target: SocketAddrV4,
    pub discovery_listen_port: u16,
    pub discovery_window_ms: u64,
    pub request_timeout_ms: u64,
    pub request_attempts: NonZeroU8,
    pub retry_delay_ms: u64,
    pub discovery_interval_ms: u64,
    pub poll_interval_ms: u64,
    pub offline_poll_interval_ms: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wiz_bind_ip: Ipv4Addr::UNSPECIFIED,
            discovery_target: SocketAddrV4::new(Ipv4Addr::BROADCAST, wiz_protocol::PORT),
            discovery_listen_port: wiz_protocol::PORT,
            discovery_window_ms: 3_000,
            request_timeout_ms: 750,
            request_attempts: NonZeroU8::new(3).unwrap_or(NonZeroU8::MIN),
            retry_delay_ms: 100,
            discovery_interval_ms: 60_000,
            poll_interval_ms: 5_000,
            offline_poll_interval_ms: 30_000,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), Error> {
        if self.discovery_target.port() == 0
            || !(1..=60_000).contains(&self.discovery_window_ms)
            || !(1..=60_000).contains(&self.request_timeout_ms)
            || self.retry_delay_ms > 60_000
            || self.request_attempts.get() > 10
            || self.discovery_interval_ms < 1_000
            || self.poll_interval_ms < 250
            || self.offline_poll_interval_ms < self.poll_interval_ms
        {
            return Err(Error::Invalid(
                "invalid WiZ timeout, retry, discovery or polling settings",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    #[default]
    Unknown,
    Online,
    Unavailable,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeviceStatus {
    pub availability: Availability,
    /// The last state read from this MAC, which may be stale while unavailable.
    pub confirmed_state: Option<LightState>,
    pub info: Option<DeviceInfo>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub id: MacAddress,
    pub endpoint: SocketAddrV4,
    pub name: Option<String>,
    pub room_id: Option<i64>,
    pub mode: DeviceMode,
    #[serde(flatten)]
    pub status: DeviceStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Room {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePatch {
    pub name: Option<String>,
    /// An omitted field preserves the room. An explicit null unassigns it.
    #[serde(default, deserialize_with = "present")]
    pub room_id: Option<Option<i64>>,
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatePatch {
    pub power: Option<bool>,
    pub brightness: Option<u8>,
    pub rgb: Option<RgbInput>,
    pub temperature: Option<u16>,
    pub scene: Option<u16>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RgbInput {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl TryFrom<StatePatch> for StateUpdate {
    type Error = Error;

    fn try_from(patch: StatePatch) -> Result<Self, Error> {
        let mode = match (patch.rgb, patch.temperature, patch.scene) {
            (None, None, None) => None,
            (Some(rgb), None, None) => Some(LightMode::Rgb(Rgb {
                red: rgb.red,
                green: rgb.green,
                blue: rgb.blue,
            })),
            (None, Some(value @ 1000..=12000), None) => Some(LightMode::Temperature(value)),
            (None, Some(_), None) => {
                return Err(Error::Invalid("temperature must be 1000–12000 K"));
            }
            (None, None, Some(0)) => return Err(Error::Invalid("scene must be positive")),
            (None, None, Some(value)) => Some(LightMode::Scene(value)),
            _ => return Err(Error::Invalid("choose one of rgb, temperature, or scene")),
        };
        if patch
            .brightness
            .is_some_and(|value| !(1..=100).contains(&value))
        {
            return Err(Error::Invalid("brightness must be 1–100"));
        }
        if patch.power.is_none() && patch.brightness.is_none() && mode.is_none() {
            return Err(Error::Invalid("a state update needs at least one field"));
        }
        Ok(Self {
            power: patch.power,
            brightness: patch.brightness,
            mode,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    DeviceChanged(MacAddress),
    CatalogChanged,
}

#[derive(Debug, Serialize)]
pub struct RoomCommandResult {
    pub room_id: i64,
    pub results: Vec<RoomDeviceResult>,
}

#[derive(Debug, Serialize)]
pub struct RoomDeviceResult {
    pub id: MacAddress,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'static str>,
}

pub(crate) fn checked_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "name must contain 1–100 printable characters",
        ));
    }
    Ok(name)
}
