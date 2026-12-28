use std::{
    collections::BTreeMap,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    num::NonZeroU8,
    time::Duration,
};

use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    net::UdpSocket,
    time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout, timeout_at},
};

use crate::{DeviceInfo, DiscoveredDevice, Error, LightState, StateUpdate, wire};

pub const PORT: u16 = 38899;
// Receive a full IPv4 UDP payload, including packets from unexpected senders.
const MAX_DATAGRAM: usize = 65_507;

#[derive(Clone, Copy, Debug)]
pub struct ClientOptions {
    /// Local interface address. The default lets the OS select an interface.
    pub bind_ip: Ipv4Addr,
    /// Deadline for sending a request and waiting for its reply, per attempt.
    pub request_timeout: Duration,
    pub retry_delay: Duration,
    /// Total number of sends, including the first one.
    pub attempts: NonZeroU8,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            bind_ip: Ipv4Addr::UNSPECIFIED,
            request_timeout: Duration::from_millis(750),
            retry_delay: Duration::from_millis(100),
            attempts: NonZeroU8::new(3).unwrap_or(NonZeroU8::MIN),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DiscoveryOptions {
    /// Limited broadcast by default. A subnet broadcast or a single address also works.
    pub target: SocketAddrV4,
    /// Local UDP port. Set to zero for an ephemeral port.
    pub listen_port: u16,
    pub window: Duration,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            target: SocketAddrV4::new(Ipv4Addr::BROADCAST, PORT),
            listen_port: PORT,
            window: Duration::from_secs(3),
        }
    }
}

/// A WiZ client with no shared sockets or device state.
///
/// Independent calls can run concurrently. Callers should serialize writes to
/// the same bulb, since WiZ acknowledgements carry no reliable request ID.
#[derive(Clone, Copy, Debug, Default)]
pub struct Client {
    options: ClientOptions,
}

impl Client {
    pub fn new(options: ClientOptions) -> Result<Self, Error> {
        if options.request_timeout.is_zero()
            || Instant::now()
                .checked_add(options.request_timeout)
                .is_none()
            || Instant::now().checked_add(options.retry_delay).is_none()
        {
            return Err(Error::InvalidInput(
                "invalid request timeout or retry delay",
            ));
        }
        Ok(Self { options })
    }

    /// Collect registration replies over a fixed window and deduplicate by MAC.
    /// The latest reply for each MAC supplies the current endpoint.
    pub async fn discover(
        &self,
        options: DiscoveryOptions,
    ) -> Result<Vec<DiscoveredDevice>, Error> {
        let deadline = Instant::now()
            .checked_add(options.window)
            .filter(|_| !options.window.is_zero())
            .ok_or(Error::InvalidInput("invalid discovery window"))?;
        let socket = self.bind(options.listen_port).await?;
        socket.set_broadcast(true)?;
        let request = wire::discovery_request(self.options.bind_ip)?;
        let mut probes = interval(Duration::from_secs(1));
        probes.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let end = sleep_until(deadline);
        tokio::pin!(end);
        let mut devices = BTreeMap::new();
        let mut buffer = vec![0; MAX_DATAGRAM];
        loop {
            tokio::select! {
                biased;
                _ = &mut end => break,
                _ = probes.tick() => {
                    match timeout_at(deadline, socket.send_to(&request, options.target)).await {
                        Ok(result) => { result?; }
                        Err(_) => break,
                    }
                }
                received = socket.recv_from(&mut buffer) => {
                    match received {
                        Ok((size, SocketAddr::V4(endpoint))) if endpoint.port() == options.target.port() => {
                            if let Ok(Some(wire::Identity { mac })) =
                                wire::decode(&buffer[..size], wire::DISCOVER, endpoint)
                            {
                                devices.insert(mac, DiscoveredDevice { mac, endpoint });
                            }
                        }
                        Err(error) if !is_unreachable_reply(&error) => return Err(error.into()),
                        _ => {}
                    }
                }
            }
        }
        Ok(devices.into_values().collect())
    }

    pub async fn get_state(&self, target: SocketAddrV4) -> Result<LightState, Error> {
        let pilot: wire::Pilot = self
            .request(target, wire::GET_STATE, wire::Empty {})
            .await?;
        Ok(pilot.into())
    }

    /// Wait for a positive acknowledgement. Use get_state to read the resulting state.
    pub async fn set_state(&self, target: SocketAddrV4, update: StateUpdate) -> Result<(), Error> {
        let params = wire::PilotUpdate::try_from(update)?;
        let ack: wire::Ack = self.request(target, wire::SET_STATE, params).await?;
        if !ack.success {
            return Err(Error::Rejected {
                method: wire::SET_STATE,
                target,
            });
        }
        Ok(())
    }

    /// Get persistent identity and capability hints. Older firmware may omit model data.
    pub async fn device_info(&self, target: SocketAddrV4) -> Result<DeviceInfo, Error> {
        let system: wire::SystemConfig = self
            .request(target, wire::GET_SYSTEM, wire::Empty {})
            .await?;
        let model = match self.request(target, wire::GET_MODEL, wire::Empty {}).await {
            Ok(model) => model,
            Err(Error::Remote { code: -32601, .. } | Error::Timeout { .. }) => {
                wire::ModelConfig::default()
            }
            Err(error) => return Err(error),
        };
        Ok(system.into_info(model))
    }

    async fn bind(&self, port: u16) -> Result<UdpSocket, Error> {
        Ok(UdpSocket::bind(SocketAddrV4::new(self.options.bind_ip, port)).await?)
    }

    async fn request<T: DeserializeOwned>(
        &self,
        target: SocketAddrV4,
        method: &'static str,
        params: impl Serialize,
    ) -> Result<T, Error> {
        let request = wire::encode(method, params)?;
        let socket = self.bind(0).await?;
        let mut buffer = vec![0; MAX_DATAGRAM];
        let mut malformed = None;
        let attempts = self.options.attempts.get();
        for attempt in 1..=attempts {
            let result = timeout(self.options.request_timeout, async {
                socket.send_to(&request, target).await?;
                loop {
                    let (size, sender) = socket.recv_from(&mut buffer).await?;
                    if sender != SocketAddr::V4(target) {
                        continue;
                    }
                    match wire::decode(&buffer[..size], method, target) {
                        Ok(Some(reply)) => return Ok(reply),
                        Ok(None) => {}
                        Err(error @ (Error::Decode { .. } | Error::MissingResult { .. })) => {
                            malformed = Some(error);
                        }
                        Err(error) => return Err(error),
                    }
                }
            })
            .await;
            match result {
                Ok(Err(Error::Io(error))) if is_unreachable_reply(&error) => {}
                Ok(reply) => return reply,
                Err(_) => {}
            }
            if attempt < attempts {
                sleep(self.options.retry_delay).await;
            }
        }
        Err(malformed.unwrap_or(Error::Timeout {
            method,
            target,
            attempts,
        }))
    }
}

fn is_unreachable_reply(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
    )
}
