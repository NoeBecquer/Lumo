use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use lumo_core::{
    Capabilities, Controller, DeviceInfo, DeviceMode, DiscoveredDevice, LightState, MacAddress,
    Settings, SimulatedTransport, StateUpdate, Store, Transport, TransportError,
};
use lumo_server::{Access, router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    sync::{Mutex, Semaphore, mpsc, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};
use tower::ServiceExt;

pub const MAC_A: &str = "02000000ab01";
pub const MAC_B: &str = "02000000ab02";

pub struct Fixture {
    pub controller: Controller,
    pub router: Router,
    _stop: watch::Sender<bool>,
    _dir: Option<TempDir>,
}

impl Fixture {
    pub async fn new(transport: Arc<dyn Transport>, settings: Settings) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("lumo.sqlite")).await.unwrap();
        let mut fixture = Self::application(store, transport, settings).await;
        fixture._dir = Some(dir);
        fixture
    }

    pub async fn simulated() -> Self {
        Self::new(
            Arc::new(SimulatedTransport::new().unwrap()),
            Settings::default(),
        )
        .await
    }

    pub async fn application(
        store: Store,
        transport: Arc<dyn Transport>,
        settings: Settings,
    ) -> Self {
        let controller = Controller::new(store, transport, settings).unwrap();
        let access = Access::new("127.0.0.1:8080".parse().unwrap(), false, vec![], None).unwrap();
        let (stop, shutdown) = watch::channel(false);
        Self {
            router: router(controller.clone(), access, shutdown),
            controller,
            _stop: stop,
            _dir: None,
        }
    }

    pub async fn room_with_both_devices(&self) -> i64 {
        let (status, room) = call(
            &self.router,
            "POST",
            "/api/rooms",
            Some(json!({"name":"Room"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = room["id"].as_i64().unwrap();
        for mac in [MAC_A, MAC_B] {
            let (status, _) = call(
                &self.router,
                "PATCH",
                &format!("/api/devices/{mac}"),
                Some(json!({"room_id":id})),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        id
    }
}

pub async fn call(
    app: &Router,
    method: &str,
    path: &str,
    json: Option<Value>,
) -> (StatusCode, Value) {
    call_with(
        app,
        method,
        path,
        json,
        vec![("host".into(), "127.0.0.1:8080".into())],
    )
    .await
}

pub async fn call_with(
    app: &Router,
    method: &str,
    path: &str,
    json: Option<Value>,
    headers: Vec<(String, String)>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let body = if let Some(value) = json {
        request = request.header("content-type", "application/json");
        Body::from(value.to_string())
    } else {
        Body::empty()
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

pub fn brightness(app: Router, mac: &'static str, brightness: u8) -> JoinHandle<Value> {
    tokio::spawn(async move {
        let (status, json) = call(
            &app,
            "PATCH",
            &format!("/api/devices/{mac}/state"),
            Some(json!({"brightness":brightness})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{json}");
        json
    })
}

pub async fn next(writes: &mut mpsc::UnboundedReceiver<(&'static str, u8)>) -> (&'static str, u8) {
    timeout(Duration::from_secs(2), writes.recv())
        .await
        .unwrap()
        .unwrap()
}

pub async fn wait_until<F, Check>(mut check: F)
where
    F: FnMut() -> Check,
    Check: Future<Output = bool>,
{
    timeout(Duration::from_secs(4), async {
        while !check().await {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

pub struct Lab {
    mode: DeviceMode,
    bulbs: [Bulb; 2],
    gated: bool,
    writes: mpsc::UnboundedSender<(&'static str, u8)>,
}

pub struct Bulb {
    label: &'static str,
    mac: MacAddress,
    port: AtomicU16,
    online: AtomicBool,
    gate: Semaphore,
    state: Mutex<LightState>,
}

impl Lab {
    pub fn new(gated: bool) -> (Self, mpsc::UnboundedReceiver<(&'static str, u8)>) {
        let (writes, received) = mpsc::unbounded_channel();
        (
            Self {
                mode: DeviceMode::Simulated,
                bulbs: [Bulb::new(MAC_A, 39001), Bulb::new(MAC_B, 39002)],
                gated,
                writes,
            },
            received,
        )
    }

    pub fn in_real_mode(mut self) -> Self {
        self.mode = DeviceMode::Real;
        self
    }

    pub fn first(&self) -> &Bulb {
        &self.bulbs[0]
    }

    pub fn second(&self) -> &Bulb {
        &self.bulbs[1]
    }

    fn bulb(&self, endpoint: SocketAddrV4, method: &'static str) -> Result<&Bulb, TransportError> {
        self.bulbs
            .iter()
            .find(|bulb| bulb.endpoint() == endpoint && bulb.online.load(Ordering::SeqCst))
            .ok_or(TransportError::Timeout {
                method,
                target: endpoint,
                attempts: 1,
            })
    }
}

impl Bulb {
    fn new(label: &'static str, port: u16) -> Self {
        let mac = label.parse().unwrap();
        Self {
            label,
            mac,
            port: AtomicU16::new(port),
            online: AtomicBool::new(true),
            gate: Semaphore::new(0),
            state: Mutex::new(LightState {
                mac: Some(mac),
                power: false,
                brightness: Some(50),
                rgb: None,
                temperature: None,
                scene: None,
            }),
        }
    }

    fn endpoint(&self) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port.load(Ordering::SeqCst))
    }

    pub fn release(&self) {
        self.gate.add_permits(1);
    }

    pub fn move_to(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    pub fn set_online(&self, online: bool) {
        self.online.store(online, Ordering::SeqCst);
    }

    pub async fn external_power(&self, power: bool) {
        self.state.lock().await.power = power;
    }
}

#[async_trait]
impl Transport for Lab {
    fn mode(&self) -> DeviceMode {
        self.mode
    }

    async fn discover(&self) -> Result<Vec<DiscoveredDevice>, TransportError> {
        Ok(self
            .bulbs
            .iter()
            .filter(|bulb| bulb.online.load(Ordering::SeqCst))
            .map(|bulb| DiscoveredDevice {
                mac: bulb.mac,
                endpoint: bulb.endpoint(),
            })
            .collect())
    }

    async fn get_state(&self, endpoint: SocketAddrV4) -> Result<LightState, TransportError> {
        Ok(self.bulb(endpoint, "getPilot")?.state.lock().await.clone())
    }

    async fn set_state(
        &self,
        endpoint: SocketAddrV4,
        update: StateUpdate,
    ) -> Result<(), TransportError> {
        let bulb = self.bulb(endpoint, "setPilot")?;
        let _ = self
            .writes
            .send((bulb.label, update.brightness.unwrap_or(0)));
        if self.gated {
            bulb.gate.acquire().await.unwrap().forget();
        }
        let mut state = bulb.state.lock().await;
        if let Some(brightness) = update.brightness {
            state.brightness = Some(brightness);
        }
        if let Some(power) = update.power {
            state.power = power;
        }
        Ok(())
    }

    async fn device_info(&self, endpoint: SocketAddrV4) -> Result<DeviceInfo, TransportError> {
        Ok(DeviceInfo {
            mac: self.bulb(endpoint, "getSystemConfig")?.mac,
            module: Some("TEST_FIXTURE".into()),
            firmware: None,
            capabilities: Capabilities::default(),
        })
    }
}
