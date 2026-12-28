use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::Mutex;
use wiz_protocol::{Client, ClientOptions, DiscoveryOptions, KelvinRange};

use crate::{
    Capabilities, DeviceInfo, DiscoveredDevice, LightMode, LightState, MacAddress, Settings,
    StateUpdate, TransportError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    Real,
    Simulated,
}

impl DeviceMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Real => "real",
            Self::Simulated => "simulated",
        }
    }
}

#[async_trait]
pub trait Transport: Send + Sync + 'static {
    fn mode(&self) -> DeviceMode;
    async fn discover(&self) -> Result<Vec<DiscoveredDevice>, TransportError>;
    async fn get_state(&self, endpoint: SocketAddrV4) -> Result<LightState, TransportError>;
    async fn set_state(
        &self,
        endpoint: SocketAddrV4,
        update: StateUpdate,
    ) -> Result<(), TransportError>;
    async fn device_info(&self, endpoint: SocketAddrV4) -> Result<DeviceInfo, TransportError>;
}

pub struct WizTransport {
    client: Client,
    discovery: DiscoveryOptions,
}

impl WizTransport {
    pub fn new(settings: &Settings) -> Result<Self, TransportError> {
        Ok(Self {
            client: Client::new(ClientOptions {
                bind_ip: settings.wiz_bind_ip,
                request_timeout: Duration::from_millis(settings.request_timeout_ms),
                retry_delay: Duration::from_millis(settings.retry_delay_ms),
                attempts: settings.request_attempts,
            })?,
            discovery: DiscoveryOptions {
                target: settings.discovery_target,
                listen_port: settings.discovery_listen_port,
                window: Duration::from_millis(settings.discovery_window_ms),
            },
        })
    }
}

#[async_trait]
impl Transport for WizTransport {
    fn mode(&self) -> DeviceMode {
        DeviceMode::Real
    }

    async fn discover(&self) -> Result<Vec<DiscoveredDevice>, TransportError> {
        self.client.discover(self.discovery).await
    }

    async fn get_state(&self, endpoint: SocketAddrV4) -> Result<LightState, TransportError> {
        self.client.get_state(endpoint).await
    }

    async fn set_state(
        &self,
        endpoint: SocketAddrV4,
        update: StateUpdate,
    ) -> Result<(), TransportError> {
        self.client.set_state(endpoint, update).await
    }

    async fn device_info(&self, endpoint: SocketAddrV4) -> Result<DeviceInfo, TransportError> {
        self.client.device_info(endpoint).await
    }
}

/// Two in-memory bulbs with synthetic MAC addresses. No sockets are opened.
pub struct SimulatedTransport {
    bulbs: [Bulb; 2],
}

struct Bulb {
    identity: DiscoveredDevice,
    state: Mutex<LightState>,
}

impl SimulatedTransport {
    pub fn new() -> Result<Self, wiz_protocol::InvalidMac> {
        Ok(Self {
            bulbs: [
                Bulb::new("02000000ab01".parse()?, 39001),
                Bulb::new("02000000ab02".parse()?, 39002),
            ],
        })
    }

    fn bulb(&self, endpoint: SocketAddrV4, method: &'static str) -> Result<&Bulb, TransportError> {
        self.bulbs
            .iter()
            .find(|bulb| bulb.identity.endpoint == endpoint)
            .ok_or(TransportError::Timeout {
                method,
                target: endpoint,
                attempts: 1,
            })
    }
}

impl Bulb {
    fn new(mac: MacAddress, port: u16) -> Self {
        Self {
            identity: DiscoveredDevice {
                mac,
                endpoint: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            },
            state: Mutex::new(LightState {
                mac: Some(mac),
                power: false,
                brightness: Some(50),
                rgb: None,
                temperature: Some(3000),
                scene: None,
            }),
        }
    }
}

#[async_trait]
impl Transport for SimulatedTransport {
    fn mode(&self) -> DeviceMode {
        DeviceMode::Simulated
    }

    async fn discover(&self) -> Result<Vec<DiscoveredDevice>, TransportError> {
        Ok(self.bulbs.iter().map(|bulb| bulb.identity).collect())
    }

    async fn get_state(&self, endpoint: SocketAddrV4) -> Result<LightState, TransportError> {
        Ok(self.bulb(endpoint, "getPilot")?.state.lock().await.clone())
    }

    async fn set_state(
        &self,
        endpoint: SocketAddrV4,
        update: StateUpdate,
    ) -> Result<(), TransportError> {
        let mut state = self.bulb(endpoint, "setPilot")?.state.lock().await;
        if let Some(power) = update.power {
            state.power = power;
        }
        if let Some(brightness) = update.brightness {
            state.brightness = Some(brightness);
        }
        if let Some(mode) = update.mode {
            state.rgb = None;
            state.temperature = None;
            state.scene = None;
            match mode {
                LightMode::Rgb(rgb) => state.rgb = Some(rgb),
                LightMode::Temperature(temperature) => state.temperature = Some(temperature),
                LightMode::Scene(scene) => state.scene = Some(scene),
            }
        }
        Ok(())
    }

    async fn device_info(&self, endpoint: SocketAddrV4) -> Result<DeviceInfo, TransportError> {
        Ok(DeviceInfo {
            mac: self.bulb(endpoint, "getSystemConfig")?.identity.mac,
            module: Some("SIMULATED_RGB".into()),
            firmware: Some("simulated".into()),
            capabilities: Capabilities {
                brightness: Some(true),
                rgb: Some(true),
                tunable_white: Some(true),
                min_brightness: Some(1),
                temperature_range: Some(KelvinRange {
                    min: 1000,
                    max: 12000,
                }),
            },
        })
    }
}
