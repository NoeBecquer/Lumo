use std::{collections::BTreeMap, net::SocketAddrV4, sync::Arc, time::Duration};

use futures_util::{StreamExt, stream};
use tokio::{
    sync::{Mutex, RwLock, Semaphore, broadcast},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval},
};
use tracing::{debug, warn};

use crate::{
    Availability, Device, DeviceInfo, DeviceMode, DevicePatch, DeviceStatus, DiscoveredDevice,
    Error, Event, LightState, MacAddress, Room, RoomCommandResult, RoomDeviceResult, Settings,
    StatePatch, StateUpdate, Store, Transport, TransportError, model::checked_name,
    store::RegisteredDevice,
};

const DEVICE_BATCH: usize = 16;
const MAX_PENDING_PER_DEVICE: usize = 16;

#[derive(Clone)]
pub struct Controller(Arc<Inner>);

struct Inner {
    store: Store,
    transport: Arc<dyn Transport>,
    settings: Settings,
    events: broadcast::Sender<Event>,
    slots: Mutex<BTreeMap<MacAddress, Arc<Slot>>>,
    discovery: Mutex<()>,
}

struct Slot {
    // Tokio's FIFO mutex orders writes and excludes polls and address changes.
    order: Arc<Mutex<()>>,
    pending: Arc<Semaphore>,
    runtime: RwLock<Runtime>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            order: Arc::new(Mutex::new(())),
            pending: Arc::new(Semaphore::new(MAX_PENDING_PER_DEVICE)),
            runtime: RwLock::default(),
        }
    }
}

#[derive(Default)]
struct Runtime {
    endpoint: Option<SocketAddrV4>,
    status: DeviceStatus,
    checked_at: Option<Instant>,
    info_attempted_at: Option<Instant>,
}

/// Dropping this handle stops rediscovery and polling.
pub struct Background([JoinHandle<()>; 2]);

impl Drop for Background {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

impl Controller {
    pub fn new(
        store: Store,
        transport: Arc<dyn Transport>,
        settings: Settings,
    ) -> Result<Self, Error> {
        settings.validate()?;
        let (events, _) = broadcast::channel(128);
        Ok(Self(Arc::new(Inner {
            store,
            transport,
            settings,
            events,
            slots: Mutex::default(),
            discovery: Mutex::default(),
        })))
    }

    pub fn mode(&self) -> DeviceMode {
        self.0.transport.mode()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    pub fn start_background(&self) -> Background {
        let discovery = self.clone();
        let polling = self.clone();
        Background([
            tokio::spawn(async move {
                let mut timer = interval(Duration::from_millis(
                    discovery.0.settings.discovery_interval_ms,
                ));
                timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    timer.tick().await;
                    match discovery.scan().await {
                        Ok(found) => debug!(count = found.len(), "discovery completed"),
                        Err(Error::Busy(_)) => {}
                        Err(error) => warn!(?error, "background discovery failed"),
                    }
                }
            }),
            tokio::spawn(async move {
                let mut timer =
                    interval(Duration::from_millis(polling.0.settings.poll_interval_ms));
                timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    timer.tick().await;
                    if let Err(error) = polling.poll_due().await {
                        warn!(?error, "background state synchronization failed");
                    }
                }
            }),
        ])
    }

    pub async fn devices(&self) -> Result<Vec<Device>, Error> {
        let mut devices = Vec::new();
        for device in self.0.store.devices(self.mode()).await? {
            devices.push(self.view(device).await);
        }
        Ok(devices)
    }

    pub async fn device(&self, id: MacAddress) -> Result<Device, Error> {
        let device = self.0.store.device(self.mode(), id).await?;
        Ok(self.view(device).await)
    }

    pub async fn discover(&self) -> Result<Vec<Device>, Error> {
        let mut devices = Vec::new();
        for id in self.scan().await? {
            devices.push(self.device(id).await?);
        }
        Ok(devices)
    }

    async fn scan(&self) -> Result<Vec<MacAddress>, Error> {
        let _scan = self
            .0
            .discovery
            .try_lock()
            .map_err(|_| Error::Busy("device discovery is already running"))?;
        let found = self
            .0
            .transport
            .discover()
            .await
            .map_err(Error::Discovery)?;
        let results: Vec<_> = stream::iter(found)
            .map(|found| self.register_and_refresh(found))
            .buffer_unordered(DEVICE_BATCH)
            .collect()
            .await;
        let mut ids = results.into_iter().collect::<Result<Vec<_>, _>>()?;
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    async fn register_and_refresh(&self, found: DiscoveredDevice) -> Result<MacAddress, Error> {
        let slot = self.slot(found.mac).await;
        let _order = slot.order.lock().await;
        if self.0.store.register(self.mode(), found).await? {
            *slot.runtime.write().await = Runtime {
                endpoint: Some(found.endpoint),
                ..Runtime::default()
            };
            self.notify(Event::CatalogChanged);
        }
        self.refresh(found.mac, found.endpoint, &slot).await;
        Ok(found.mac)
    }

    pub async fn patch_device(
        &self,
        id: MacAddress,
        mut patch: DevicePatch,
    ) -> Result<Device, Error> {
        if patch.name.is_none() && patch.room_id.is_none() {
            return Err(Error::Invalid("a device patch needs a name or room_id"));
        }
        if let Some(name) = patch.name.as_deref() {
            patch.name = Some(checked_name(name)?.to_owned());
        }
        let device = self.0.store.patch_device(self.mode(), id, patch).await?;
        self.notify(Event::CatalogChanged);
        Ok(self.view(device).await)
    }

    pub async fn set_device(&self, id: MacAddress, patch: StatePatch) -> Result<Device, Error> {
        self.queue_update(id, patch.try_into()?).await
    }

    async fn queue_update(&self, id: MacAddress, update: StateUpdate) -> Result<Device, Error> {
        self.0.store.device(self.mode(), id).await?;
        let slot = self.slot(id).await;
        let permit = slot
            .pending
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy("device command queue is full"))?;
        let order = slot.order.clone().lock_owned().await;
        let controller = self.clone();
        // Once sent, finish reconciliation even if the HTTP caller disconnects.
        tokio::spawn(async move {
            let (_permit, _order) = (permit, order);
            controller.execute_update(id, update, &slot).await
        })
        .await?
    }

    async fn execute_update(
        &self,
        id: MacAddress,
        update: StateUpdate,
        slot: &Slot,
    ) -> Result<Device, Error> {
        let endpoint = self.0.store.device(self.mode(), id).await?.endpoint;
        let before = self.verified_state(id, endpoint).await;
        self.observe(id, endpoint, slot, before.as_ref().ok()).await;
        before?;

        match self.0.transport.set_state(endpoint, update).await {
            Ok(()) => {}
            Err(error @ (TransportError::Remote { .. } | TransportError::Rejected { .. })) => {
                debug!(%id, %endpoint, %error, "WiZ command rejected");
                return Err(Error::Rejected);
            }
            Err(error) => {
                debug!(%id, %endpoint, %error, "WiZ command failed");
                self.observe(id, endpoint, slot, None).await;
                return Err(Error::Unavailable);
            }
        }
        let after = self.verified_state(id, endpoint).await;
        self.observe(id, endpoint, slot, after.as_ref().ok()).await;
        after?;
        self.device(id).await
    }

    pub async fn rooms(&self) -> Result<Vec<Room>, Error> {
        self.0.store.rooms(self.mode()).await
    }

    pub async fn create_room(&self, name: &str) -> Result<Room, Error> {
        let room = self
            .0
            .store
            .create_room(self.mode(), checked_name(name)?)
            .await?;
        self.notify(Event::CatalogChanged);
        Ok(room)
    }

    pub async fn rename_room(&self, id: i64, name: &str) -> Result<Room, Error> {
        let room = self
            .0
            .store
            .rename_room(self.mode(), id, checked_name(name)?)
            .await?;
        self.notify(Event::CatalogChanged);
        Ok(room)
    }

    pub async fn delete_room(&self, id: i64) -> Result<(), Error> {
        self.0.store.delete_room(self.mode(), id).await?;
        self.notify(Event::CatalogChanged);
        Ok(())
    }

    pub async fn set_room(&self, id: i64, patch: StatePatch) -> Result<RoomCommandResult, Error> {
        let update = patch.try_into()?;
        let members = self.0.store.room_members(self.mode(), id).await?;
        let mut results: Vec<_> = stream::iter(members)
            .map(|mac| async move {
                match self.queue_update(mac, update).await {
                    Ok(device) => RoomDeviceResult {
                        id: mac,
                        device: Some(device),
                        error: None,
                    },
                    Err(error) => {
                        if error.code() == "internal_error" {
                            warn!(%mac, ?error, "room command failed");
                        }
                        RoomDeviceResult {
                            id: mac,
                            device: None,
                            error: Some(error.code()),
                        }
                    }
                }
            })
            .buffer_unordered(DEVICE_BATCH)
            .collect()
            .await;
        results.sort_unstable_by_key(|result| result.id);
        Ok(RoomCommandResult {
            room_id: id,
            results,
        })
    }

    async fn poll_due(&self) -> Result<(), Error> {
        let devices = self.0.store.devices(self.mode()).await?;
        stream::iter(devices)
            .for_each_concurrent(DEVICE_BATCH, |device| async move {
                if let Err(error) = self.poll_device(device.id).await {
                    warn!(id = %device.id, ?error, "could not poll device");
                }
            })
            .await;
        Ok(())
    }

    async fn poll_device(&self, id: MacAddress) -> Result<(), Error> {
        let slot = self.slot(id).await;
        let Ok(_order) = slot.order.try_lock() else {
            return Ok(());
        };
        let settings = &self.0.settings;
        {
            let runtime = slot.runtime.read().await;
            let interval_ms = if runtime.status.availability == Availability::Unavailable {
                settings.offline_poll_interval_ms
            } else {
                settings.poll_interval_ms
            };
            if runtime
                .checked_at
                .is_some_and(|checked| checked.elapsed() < Duration::from_millis(interval_ms))
            {
                return Ok(());
            }
        }
        let device = self.0.store.device(self.mode(), id).await?;
        self.refresh(id, device.endpoint, &slot).await;
        Ok(())
    }

    async fn refresh(&self, id: MacAddress, endpoint: SocketAddrV4, slot: &Slot) {
        let mut read = self.verified_state(id, endpoint).await;
        self.observe(id, endpoint, slot, read.as_ref().ok()).await;
        if let Ok((_, info)) = &mut read {
            {
                let mut runtime = slot.runtime.write().await;
                if runtime.status.info.is_some()
                    || runtime
                        .info_attempted_at
                        .is_some_and(|previous| previous.elapsed() < Duration::from_secs(60))
                {
                    return;
                }
                runtime.info_attempted_at = Some(Instant::now());
            }
            match self.0.transport.device_info(endpoint).await {
                Ok(metadata) if metadata.mac == id => *info = Some(metadata),
                Ok(metadata) => {
                    warn!(%id, %endpoint, actual = %metadata.mac, "WiZ address belongs to another device");
                    self.observe(id, endpoint, slot, None).await;
                    return;
                }
                Err(error) => debug!(%id, %endpoint, %error, "could not read WiZ capabilities"),
            }
            self.observe(id, endpoint, slot, read.as_ref().ok()).await;
        }
    }

    async fn verified_state(
        &self,
        id: MacAddress,
        endpoint: SocketAddrV4,
    ) -> Result<(LightState, Option<DeviceInfo>), Error> {
        let unavailable = |error: TransportError| {
            debug!(%id, %endpoint, %error, "could not read WiZ state or identity");
            Error::Unavailable
        };
        let state = self
            .0
            .transport
            .get_state(endpoint)
            .await
            .map_err(unavailable)?;
        let (actual, info) = match state.mac {
            Some(mac) => (mac, None),
            None => {
                let info = self
                    .0
                    .transport
                    .device_info(endpoint)
                    .await
                    .map_err(unavailable)?;
                (info.mac, Some(info))
            }
        };
        if actual != id {
            warn!(%id, %endpoint, %actual, "WiZ address belongs to another device");
            return Err(Error::Unavailable);
        }
        Ok((state, info))
    }

    async fn observe(
        &self,
        id: MacAddress,
        endpoint: SocketAddrV4,
        slot: &Slot,
        reply: Option<&(LightState, Option<DeviceInfo>)>,
    ) {
        let mut runtime = slot.runtime.write().await;
        if runtime.endpoint != Some(endpoint) {
            *runtime = Runtime {
                endpoint: Some(endpoint),
                ..Runtime::default()
            };
        }
        runtime.checked_at = Some(Instant::now());
        let status = &mut runtime.status;
        let old = status.clone();
        match reply {
            Some((state, info)) => {
                status.availability = Availability::Online;
                status.confirmed_state = Some(state.clone());
                if let Some(info) = info {
                    status.info = Some(info.clone());
                }
            }
            None => status.availability = Availability::Unavailable,
        }
        if old != *status {
            self.notify(Event::DeviceChanged(id));
        }
    }

    async fn view(&self, device: RegisteredDevice) -> Device {
        let slot = self.slot(device.id).await;
        let runtime = slot.runtime.read().await;
        let status = if runtime.endpoint == Some(device.endpoint) {
            runtime.status.clone()
        } else {
            DeviceStatus::default()
        };
        Device {
            id: device.id,
            endpoint: device.endpoint,
            name: device.name,
            room_id: device.room_id,
            mode: self.mode(),
            status,
        }
    }

    async fn slot(&self, id: MacAddress) -> Arc<Slot> {
        self.0.slots.lock().await.entry(id).or_default().clone()
    }

    fn notify(&self, event: Event) {
        let _ = self.0.events.send(event);
    }
}
