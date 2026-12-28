#![allow(
    clippy::unwrap_used,
    reason = "this target contains integration tests and their fixtures"
)]

use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    num::NonZeroU8,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{net::UdpSocket, time::timeout};
use wiz_protocol::{
    Client, ClientOptions, DiscoveryOptions, Error, KelvinRange, LightMode, Rgb, StateUpdate,
};

#[path = "../support/simulator.rs"]
mod simulator;

async fn local_socket() -> (UdpSocket, SocketAddrV4) {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let SocketAddr::V4(endpoint) = socket.local_addr().unwrap() else {
        unreachable!();
    };
    (socket, endpoint)
}

fn test_client(attempts: u8, timeout_ms: u64) -> Client {
    Client::new(ClientOptions {
        bind_ip: Ipv4Addr::LOCALHOST,
        request_timeout: Duration::from_millis(timeout_ms),
        retry_delay: Duration::from_millis(20),
        attempts: NonZeroU8::new(attempts).unwrap(),
    })
    .unwrap()
}

async fn receive(socket: &UdpSocket) -> (Value, SocketAddr) {
    let mut buffer = [0; 1024];
    let (size, sender) = timeout(Duration::from_secs(2), socket.recv_from(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    (serde_json::from_slice(&buffer[..size]).unwrap(), sender)
}

async fn reply(socket: &UdpSocket, sender: SocketAddr, message: Value) {
    socket
        .send_to(&serde_json::to_vec(&message).unwrap(), sender)
        .await
        .unwrap();
}

fn state_reply(state: bool) -> Value {
    json!({"method": "getPilot", "result": {"state": state}})
}

#[tokio::test]
async fn discovers_reads_and_controls_a_simulated_bulb() {
    let (socket, endpoint) = local_socket().await;
    let bulb = tokio::spawn(simulator::serve(socket));
    let client = test_client(2, 200);
    let devices = client
        .discover(DiscoveryOptions {
            target: endpoint,
            listen_port: 0,
            window: Duration::from_millis(250),
        })
        .await
        .unwrap();
    let [device] = devices.as_slice() else {
        panic!("expected exactly one device, got {devices:?}");
    };
    assert_eq!(device.endpoint, endpoint);
    assert_eq!(device.mac.to_string(), "02000000ab01");

    let info = client.device_info(endpoint).await.unwrap();
    assert_eq!(info.mac, device.mac);
    assert_eq!(info.module.as_deref(), Some("SIMULATED_RGB"));
    assert_eq!(info.capabilities.rgb, Some(true));
    assert_eq!(info.capabilities.tunable_white, Some(true));
    assert_eq!(info.capabilities.min_brightness, Some(10));
    assert_eq!(
        info.capabilities.temperature_range,
        Some(KelvinRange {
            min: 2700,
            max: 6500
        })
    );

    assert!(!client.get_state(endpoint).await.unwrap().power);
    let rgb = Rgb {
        red: 240,
        green: 40,
        blue: 0,
    };
    client
        .set_state(
            endpoint,
            StateUpdate {
                power: Some(true),
                brightness: Some(61),
                mode: Some(LightMode::Rgb(rgb)),
            },
        )
        .await
        .unwrap();
    let state = client.get_state(endpoint).await.unwrap();
    assert_eq!(state.mac, Some(device.mac));
    assert!(state.power);
    assert_eq!(state.brightness, Some(61));
    assert_eq!(state.rgb, Some(rgb));
    assert_eq!(state.temperature, None);

    for mode in [LightMode::Temperature(4000), LightMode::Scene(6)] {
        client
            .set_state(
                endpoint,
                StateUpdate {
                    mode: Some(mode),
                    ..StateUpdate::default()
                },
            )
            .await
            .unwrap();
        let state = client.get_state(endpoint).await.unwrap();
        assert_eq!(state.rgb, None);
        assert_eq!(state.brightness, Some(61));
        match mode {
            LightMode::Temperature(_) => {
                assert_eq!((state.temperature, state.scene), (Some(4000), None))
            }
            LightMode::Scene(_) => assert_eq!((state.temperature, state.scene), (None, Some(6))),
            LightMode::Rgb(_) => unreachable!(),
        }
    }

    client
        .set_state(
            endpoint,
            StateUpdate {
                power: Some(false),
                ..StateUpdate::default()
            },
        )
        .await
        .unwrap();
    assert!(!client.get_state(endpoint).await.unwrap().power);
    assert!(matches!(
        client
            .set_state(
                endpoint,
                StateUpdate {
                    brightness: Some(5),
                    ..StateUpdate::default()
                }
            )
            .await,
        Err(Error::Rejected {
            method: "setPilot",
            ..
        })
    ));
    bulb.abort();
}

#[tokio::test]
async fn discovery_ignores_invalid_responses_and_deduplicates_macs() {
    let (socket, endpoint) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (probe, sender) = receive(&socket).await;
        assert_eq!(probe["method"], "registration");
        assert_eq!(probe["params"]["register"], false);
        assert_eq!(probe["params"]["phoneIp"], "127.0.0.1");
        socket.send_to(b"broken JSON", sender).await.unwrap();
        for (method, mac) in [
            ("registration", "invalid"),
            ("syncPilot", "AABBCCDDEEFF"),
            ("registration", "02:00:00:00:AB:01"),
            ("registration", "02000000ab01"),
            ("registration", "02000000ab02"),
        ] {
            reply(
                &socket,
                sender,
                json!({"method": method, "result": {"mac": mac}}),
            )
            .await;
        }
    });
    let devices = test_client(1, 200)
        .discover(DiscoveryOptions {
            target: endpoint,
            listen_port: 0,
            window: Duration::from_millis(250),
        })
        .await
        .unwrap();
    fixture.await.unwrap();
    let macs: Vec<_> = devices
        .iter()
        .map(|device| device.mac.to_string())
        .collect();
    assert_eq!(macs, ["02000000ab01", "02000000ab02"]);
}

#[tokio::test]
async fn discovery_without_replies_returns_an_empty_list() {
    let (_socket, endpoint) = local_socket().await;
    let devices = test_client(1, 200)
        .discover(DiscoveryOptions {
            target: endpoint,
            listen_port: 0,
            window: Duration::from_millis(50),
        })
        .await
        .unwrap();
    assert!(devices.is_empty());
}

#[tokio::test]
async fn retries_after_packet_loss() {
    let (socket, endpoint) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (first, original_sender) = receive(&socket).await;
        let (second, sender) = receive(&socket).await;
        assert_eq!(first, json!({"method": "getPilot", "params": {}}));
        assert_eq!(first, second);
        assert_eq!(sender, original_sender);
        reply(&socket, sender, state_reply(true)).await;
    });
    assert!(test_client(2, 100).get_state(endpoint).await.unwrap().power);
    fixture.await.unwrap();
}

#[tokio::test]
async fn silent_bulb_receives_only_the_configured_number_of_attempts() {
    let (socket, endpoint) = local_socket().await;
    let client = test_client(3, 60);
    assert!(matches!(
        client.get_state(endpoint).await,
        Err(Error::Timeout { attempts: 3, .. })
    ));
    for _ in 0..3 {
        assert_eq!(receive(&socket).await.0["method"], "getPilot");
    }
    let mut buffer = [0; 256];
    assert!(
        timeout(Duration::from_millis(50), socket.recv_from(&mut buffer))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_unresponsive_bulb_does_not_block_another_endpoint() {
    let (silent_socket, silent_endpoint) = local_socket().await;
    let (active_socket, active_endpoint) = local_socket().await;
    let bulb = tokio::spawn(simulator::serve(active_socket));
    let client = test_client(1, 2000);
    let unanswered = tokio::spawn(async move { client.get_state(silent_endpoint).await });
    assert_eq!(receive(&silent_socket).await.0["method"], "getPilot");

    let state = timeout(Duration::from_secs(1), client.get_state(active_endpoint))
        .await
        .unwrap()
        .unwrap();
    assert!(!state.power);
    assert!(!unanswered.is_finished());
    unanswered.abort();
    bulb.abort();
}

#[tokio::test]
async fn ignores_other_senders_wrong_methods_and_malformed_replies_until_valid_state() {
    let (socket, endpoint) = local_socket().await;
    let (other, _) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (_, sender) = receive(&socket).await;
        reply(&other, sender, state_reply(false)).await;
        reply(
            &socket,
            sender,
            json!({"method": "syncPilot", "result": {"state": false}}),
        )
        .await;
        reply(
            &socket,
            sender,
            json!({"method": "getPilot", "result": {"state": 1}}),
        )
        .await;
        socket.send_to(b"not-json", sender).await.unwrap();
        reply(&socket, sender, state_reply(true)).await;
    });
    assert!(test_client(1, 200).get_state(endpoint).await.unwrap().power);
    fixture.await.unwrap();
}

#[tokio::test]
async fn reports_malformed_reply_if_no_valid_state_follows() {
    let (socket, endpoint) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (_, sender) = receive(&socket).await;
        socket.send_to(b"not-json", sender).await.unwrap();
    });
    assert!(matches!(
        test_client(1, 100).get_state(endpoint).await,
        Err(Error::Decode {
            method: "getPilot",
            ..
        })
    ));
    fixture.await.unwrap();
}

#[tokio::test]
async fn surfaces_remote_errors() {
    let (socket, endpoint) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (_, sender) = receive(&socket).await;
        reply(
            &socket,
            sender,
            json!({
                "method": "setPilot",
                "error": {"code": -32602, "message": "Invalid params"}
            }),
        )
        .await;
    });
    let update = StateUpdate {
        power: Some(true),
        ..StateUpdate::default()
    };
    let result = test_client(2, 100).set_state(endpoint, update).await;
    assert!(
        matches!(result, Err(Error::Remote { code: -32602, message, .. }) if message == "Invalid params")
    );
    fixture.await.unwrap();
}

#[tokio::test]
async fn older_bulbs_can_report_identity_without_model_config() {
    let (socket, endpoint) = local_socket().await;
    let fixture = tokio::spawn(async move {
        let (request, sender) = receive(&socket).await;
        assert_eq!(request["method"], "getSystemConfig");
        reply(
            &socket,
            sender,
            json!({
                "method": "getSystemConfig",
            "result": {"mac": "A1B2C3D4E5F6", "moduleName": "ESP01_SHDW1C_31"}
            }),
        )
        .await;
        let (request, sender) = receive(&socket).await;
        assert_eq!(request["method"], "getModelConfig");
        reply(
            &socket,
            sender,
            json!({"method": "getModelConfig", "error": {"code": -32601}}),
        )
        .await;
    });
    let info = test_client(1, 200).device_info(endpoint).await.unwrap();
    assert_eq!(info.mac.to_string(), "a1b2c3d4e5f6");
    assert_eq!(info.capabilities.brightness, Some(true));
    assert_eq!(info.capabilities.rgb, Some(false));
    assert_eq!(info.capabilities.tunable_white, Some(false));
    assert_eq!(info.capabilities.temperature_range, None);
    fixture.await.unwrap();
}
