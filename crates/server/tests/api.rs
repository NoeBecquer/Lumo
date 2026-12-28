#![allow(
    clippy::unwrap_used,
    reason = "this target contains integration tests and their fixtures"
)]

mod fixture;

use std::{sync::Arc, time::Duration};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use fixture::{Fixture, Lab, MAC_A, MAC_B, call, call_with, next, wait_until};
use futures_util::StreamExt;
use lumo_core::{Settings, SimulatedTransport, Store};
use lumo_server::{Access, router, serve_frontend};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::watch, time::timeout};
use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
use tower::ServiceExt;

#[tokio::test]
async fn device_and_room_routes_validate_inputs_and_return_confirmed_state() {
    let app = Fixture::simulated().await;
    let (status, health) = call(&app.router, "GET", "/api/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health, json!({"status":"ok","mode":"simulated"}));
    let (_, devices) = call(&app.router, "GET", "/api/devices", None).await;
    assert_eq!(devices, json!([]));
    let (status, found) = call(&app.router, "POST", "/api/devices/discover", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found.as_array().unwrap().len(), 2);
    assert_eq!(found[0]["id"], MAC_A);
    assert_eq!(found[0]["info"]["module"], "SIMULATED_RGB");
    let (status, room) = call(
        &app.router,
        "POST",
        "/api/rooms",
        Some(json!({"name":" Study "})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(room["name"], "Study");
    let id = room["id"].as_i64().unwrap();
    let room_path = format!("/api/rooms/{id}");
    let device_path = format!("/api/devices/{MAC_A}");
    let state_path = format!("{device_path}/state");

    let (status, device) = call(
        &app.router,
        "PATCH",
        &device_path,
        Some(json!({"name":"Desk", "room_id":id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(device["room_id"], id);
    assert_eq!(device["name"], "Desk");
    let (_, room) = call(
        &app.router,
        "PATCH",
        &room_path,
        Some(json!({"name":"Office"})),
    )
    .await;
    assert_eq!(room["name"], "Office");
    let (_, rooms) = call(&app.router, "GET", "/api/rooms", None).await;
    assert_eq!(rooms, json!([room]));

    let (status, state) = call(
        &app.router,
        "PATCH",
        &state_path,
        Some(json!({
            "power":true, "brightness":60, "rgb":{"red":20,"green":10,"blue":5}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state["confirmed_state"]["power"], true);
    assert_eq!(state["confirmed_state"]["brightness"], 60);
    assert_eq!(state["confirmed_state"]["rgb"]["green"], 10);
    let (_, state) = call(
        &app.router,
        "PATCH",
        &state_path,
        Some(json!({"temperature":3400})),
    )
    .await;
    assert_eq!(state["confirmed_state"]["temperature"], 3400);
    assert_eq!(state["confirmed_state"]["rgb"], Value::Null);

    let (status, _) = call(
        &app.router,
        "PATCH",
        &state_path,
        Some(json!({"brightness":0})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, invalid) = call(
        &app.router,
        "PATCH",
        &state_path,
        Some(json!({"temperature":2700,"scene":2})),
    )
    .await;
    assert_eq!(invalid["error"]["code"], "invalid_input");
    let (_, invalid) = call(
        &app.router,
        "PATCH",
        &state_path,
        Some(json!({"unused":true})),
    )
    .await;
    assert_eq!(invalid["error"]["code"], "invalid_json");
    let (_, invalid) = call(&app.router, "GET", "/api/devices/not-a-mac", None).await;
    assert_eq!(invalid["error"]["code"], "invalid_id");
    let (_, invalid) = call(
        &app.router,
        "PATCH",
        &device_path,
        Some(json!({"room_id":id + 1})),
    )
    .await;
    assert_eq!(invalid["error"]["code"], "not_found");
    let (_, detached) = call(
        &app.router,
        "PATCH",
        &device_path,
        Some(json!({"room_id":null})),
    )
    .await;
    assert!(detached["room_id"].is_null());
    call(
        &app.router,
        "PATCH",
        &device_path,
        Some(json!({"room_id":id})),
    )
    .await;
    let (status, _) = call(&app.router, "DELETE", &room_path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, device) = call(&app.router, "GET", &device_path, None).await;
    assert!(device["room_id"].is_null());
    assert_eq!(device["name"], "Desk");
    let (status, error) = call(&app.router, "PUT", "/api/devices", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(error["error"]["code"], "method_not_allowed");
}

#[tokio::test]
async fn sqlite_preserves_metadata_and_settings_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lumo.sqlite");
    let settings = Settings {
        request_timeout_ms: 1250,
        ..Settings::default()
    };
    let id;
    {
        let store = Store::open(&path).await.unwrap();
        store.save_settings(&settings).await.unwrap();
        let app = Fixture::application(
            store,
            Arc::new(SimulatedTransport::new().unwrap()),
            settings.clone(),
        )
        .await;
        app.controller.discover().await.unwrap();
        let (_, room) = call(
            &app.router,
            "POST",
            "/api/rooms",
            Some(json!({"name":"Kitchen"})),
        )
        .await;
        id = room["id"].as_i64().unwrap();
        let (status, _) = call(
            &app.router,
            "PATCH",
            &format!("/api/devices/{MAC_A}"),
            Some(json!({"name":"Island","room_id":id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.settings().await.unwrap(), settings);
    let app = Fixture::application(
        store.clone(),
        Arc::new(SimulatedTransport::new().unwrap()),
        settings.clone(),
    )
    .await;
    let (_, device) = call(&app.router, "GET", &format!("/api/devices/{MAC_A}"), None).await;
    assert_eq!(device["name"], "Island");
    assert_eq!(device["room_id"], id);
    assert_eq!(device["availability"], "unknown");
    assert!(device["confirmed_state"].is_null());
    let (_, rooms) = call(&app.router, "GET", "/api/rooms", None).await;
    assert_eq!(rooms, json!([{"id":id,"name":"Kitchen"}]));
    let (real, _) = Lab::new(false);
    let real_app = Fixture::application(store, Arc::new(real.in_real_mode()), settings).await;
    let (_, devices) = call(&real_app.router, "GET", "/api/devices", None).await;
    assert_eq!(devices, json!([]));
    let (_, rooms) = call(&real_app.router, "GET", "/api/rooms", None).await;
    assert_eq!(rooms, json!([]));
}

#[tokio::test]
async fn unavailable_devices_keep_last_confirmed_state_and_room_commands_report_partial_results() {
    let (lab, _) = Lab::new(false);
    let lab = Arc::new(lab);
    let app = Fixture::new(lab.clone(), Settings::default()).await;
    app.controller.discover().await.unwrap();
    let room = app.room_with_both_devices().await;
    lab.first().set_online(false);
    let (status, error) = call(
        &app.router,
        "PATCH",
        &format!("/api/devices/{MAC_A}/state"),
        Some(json!({"power":true})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error["error"]["code"], "device_unavailable");
    let (_, device) = call(&app.router, "GET", &format!("/api/devices/{MAC_A}"), None).await;
    assert_eq!(device["availability"], "unavailable");
    assert_eq!(device["confirmed_state"]["power"], false);
    let (status, result) = call(
        &app.router,
        "PATCH",
        &format!("/api/rooms/{room}/state"),
        Some(json!({"power":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["results"][0]["error"], "device_unavailable");
    assert_eq!(
        result["results"][1]["device"]["confirmed_state"]["power"],
        true
    );
}

#[tokio::test]
async fn device_writes_are_ordered_and_another_bulb_can_finish_while_one_is_waiting() {
    let (lab, mut writes) = Lab::new(true);
    let lab = Arc::new(lab);
    let app = Fixture::new(lab.clone(), Settings::default()).await;
    app.controller.discover().await.unwrap();
    let first = fixture::brightness(app.router.clone(), MAC_A, 31);
    assert_eq!(next(&mut writes).await, (MAC_A, 31));
    let second = fixture::brightness(app.router.clone(), MAC_A, 42);
    let other = fixture::brightness(app.router.clone(), MAC_B, 63);
    assert_eq!(next(&mut writes).await, (MAC_B, 63));
    lab.second().release();
    assert_eq!(
        timeout(Duration::from_secs(2), other)
            .await
            .unwrap()
            .unwrap()["confirmed_state"]["brightness"],
        63
    );
    assert!(!first.is_finished());
    assert!(!second.is_finished());
    lab.first().release();
    assert_eq!(next(&mut writes).await, (MAC_A, 42));
    lab.first().release();
    assert_eq!(first.await.unwrap()["confirmed_state"]["brightness"], 31);
    assert_eq!(second.await.unwrap()["confirmed_state"]["brightness"], 42);
}

#[tokio::test]
async fn room_commands_reach_both_bulbs_before_either_completes() {
    let (lab, mut writes) = Lab::new(true);
    let lab = Arc::new(lab);
    let app = Fixture::new(lab.clone(), Settings::default()).await;
    app.controller.discover().await.unwrap();
    let room = app.room_with_both_devices().await;
    let task = tokio::spawn(async move {
        call(
            &app.router,
            "PATCH",
            &format!("/api/rooms/{room}/state"),
            Some(json!({"brightness":80})),
        )
        .await
    });
    let mut started = [next(&mut writes).await, next(&mut writes).await];
    started.sort_unstable();
    assert_eq!(started, [(MAC_A, 80), (MAC_B, 80)]);
    lab.first().release();
    lab.second().release();
    let (status, result) = timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        result["results"][0]["device"]["confirmed_state"]["brightness"],
        80
    );
    assert_eq!(
        result["results"][1]["device"]["confirmed_state"]["brightness"],
        80
    );
}

#[tokio::test]
async fn polling_and_rediscovery_reconcile_state_and_preserve_identity_after_an_address_change() {
    let (lab, _) = Lab::new(false);
    let lab = Arc::new(lab);
    let settings = Settings {
        discovery_interval_ms: 1000,
        poll_interval_ms: 250,
        offline_poll_interval_ms: 250,
        ..Settings::default()
    };
    let app = Fixture::new(lab.clone(), settings).await;
    let _background = app.controller.start_background();
    let id = MAC_A.parse().unwrap();
    wait_until(|| async {
        app.controller
            .device(id)
            .await
            .is_ok_and(|device| device.status.confirmed_state.is_some())
    })
    .await;
    let path = format!("/api/devices/{MAC_A}");
    call(
        &app.router,
        "PATCH",
        &path,
        Some(json!({"name":"Test Lamp"})),
    )
    .await;
    lab.first().external_power(true).await;
    wait_until(|| async {
        app.controller
            .device(id)
            .await
            .unwrap()
            .status
            .confirmed_state
            .is_some_and(|state| state.power)
    })
    .await;
    lab.first().set_online(false);
    wait_until(|| async {
        app.controller.device(id).await.unwrap().status.availability
            == lumo_core::Availability::Unavailable
    })
    .await;
    lab.first().move_to(39003);
    lab.first().set_online(true);
    wait_until(|| async {
        let device = app.controller.device(id).await.unwrap();
        device.endpoint.port() == 39003
            && device.status.availability == lumo_core::Availability::Online
    })
    .await;
    let (_, device) = call(&app.router, "GET", &path, None).await;
    assert_eq!(device["id"], MAC_A);
    assert_eq!(device["name"], "Test Lamp");
    assert_eq!(device["confirmed_state"]["power"], true);
}

#[tokio::test]
async fn write_checks_mac_before_sending_to_a_reassigned_address() {
    let (lab, mut writes) = Lab::new(false);
    let lab = Arc::new(lab);
    let app = Fixture::new(lab.clone(), Settings::default()).await;
    app.controller.discover().await.unwrap();
    lab.first().move_to(39003);
    lab.second().move_to(39001);
    let (status, error) = call(
        &app.router,
        "PATCH",
        &format!("/api/devices/{MAC_A}/state"),
        Some(json!({"power":true})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error["error"]["code"], "device_unavailable");
    assert!(writes.try_recv().is_err());
}

#[tokio::test]
async fn lan_requires_explicit_opt_in_token_and_exact_origins() {
    const TOKEN: &str = "test-token-for-lan-fixture-only-123";
    let address = "0.0.0.0:8080".parse().unwrap();
    let origins = vec!["https://lights.example.test".to_owned()];
    assert!(Access::new(address, false, origins.clone(), Some(TOKEN.into())).is_err());
    assert!(Access::new(address, true, origins.clone(), None).is_err());
    assert!(
        Access::new(
            address,
            true,
            vec!["https://lights.example.test/".into()],
            Some(TOKEN.into())
        )
        .is_err()
    );
    let app = Fixture::simulated().await;
    let (_stop, shutdown) = watch::channel(false);
    let lan = router(
        app.controller.clone(),
        Access::new(address, true, origins, Some(TOKEN.into())).unwrap(),
        shutdown,
    );
    let auth = format!("Bearer {TOKEN}");
    let request = |origin: Option<&str>, bearer: Option<&str>| {
        let mut headers = vec![("host".into(), "lights.example.test".into())];
        headers.extend(origin.map(|value| ("origin".into(), value.into())));
        headers.extend(bearer.map(|value| ("authorization".into(), value.into())));
        headers
    };
    let (status, response) = call_with(&lan, "GET", "/api/health", None, request(None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(response["error"]["code"], "unauthorized");
    let (status, _) = call_with(
        &lan,
        "GET",
        "/api/health",
        None,
        request(Some("https://lights.example.test"), Some(&auth)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call_with(
        &lan,
        "GET",
        "/api/health",
        None,
        request(Some("https://lights.example.test.evil.test"), Some(&auth)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call_with(&lan, "GET", "/api/events", None, request(None, Some(&auth))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, error) = call_with(
        &app.router,
        "GET",
        "/api/health",
        None,
        vec![("host".into(), "untrusted.test:8080".into())],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"]["code"], "host_forbidden");
}

#[tokio::test]
async fn websocket_receives_initial_snapshot_and_confirmed_state_events() {
    const TOKEN: &str = "test-token-for-websocket-fixture-098";
    let app = Fixture::simulated().await;
    app.controller.discover().await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}");
    let (_stop, shutdown) = watch::channel(false);
    let access = Access::new(address, false, vec![origin.clone()], Some(TOKEN.into())).unwrap();
    let routes = router(app.controller.clone(), access, shutdown);
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

    let url = format!("ws://{address}/api/events");
    let unauthenticated = connect_async(url.as_str()).await.unwrap_err();
    assert!(
        matches!(unauthenticated, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == StatusCode::UNAUTHORIZED)
    );
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    request
        .headers_mut()
        .insert("origin", origin.parse().unwrap());
    let (mut socket, _) = connect_async(request).await.unwrap();
    let first = timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let snapshot: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["devices"].as_array().unwrap().len(), 2);
    let (status, _) = call(
        &app.router,
        "PATCH",
        &format!("/api/devices/{MAC_A}/state"),
        Some(json!({"power":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let message = timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "device_updated");
    assert_eq!(event["device"]["id"], MAC_A);
    assert_eq!(event["device"]["confirmed_state"]["power"], true);
    server.abort();
}

#[tokio::test]
async fn browser_session_requires_an_allowed_https_origin_and_protects_mutations() {
    const TOKEN: &str = "test-token-for-browser-session-only-12";
    let app = Fixture::simulated().await;
    let address = "127.0.0.1:8080".parse().unwrap();
    let origin = "https://lumo.example.test";
    let access = Access::new(
        address,
        false,
        vec![origin.into(), "https://other.example.test".into()],
        Some(TOKEN.into()),
    )
    .unwrap();
    let (_stop, shutdown) = watch::channel(false);
    let app = router(app.controller.clone(), access, shutdown);
    let login = |origin: &str| {
        Request::builder()
            .method("POST")
            .uri("/api/session")
            .header(header::HOST, "lumo.example.test")
            .header(header::ORIGIN, origin)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap()
    };

    for rejected in ["http://lumo.example.test", "https://other.example.test"] {
        let response = app.clone().oneshot(login(rejected)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }

    let response = app.clone().oneshot(login(origin)).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let session = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(session.starts_with("__Host-lumo-session="));
    for attr in ["Secure", "HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(session.contains(attr));
    }
    let cookie = session.split(';').next().unwrap();
    let headers = |origin: Option<&str>| {
        let mut headers = vec![
            ("host".into(), "lumo.example.test".into()),
            ("cookie".into(), cookie.into()),
        ];
        headers.extend(origin.map(|value| ("origin".into(), value.into())));
        headers
    };
    let (status, _) = call_with(&app, "GET", "/api/devices", None, headers(None)).await;
    assert_eq!(status, StatusCode::OK);
    for invalid in [None, Some("https://other.example.test")] {
        let (status, _) = call_with(
            &app,
            "POST",
            "/api/rooms",
            Some(json!({"name":"Study"})),
            headers(invalid),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = call_with(
        &app,
        "POST",
        "/api/rooms",
        Some(json!({"name":"Study"})),
        headers(Some(origin)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let logout = Request::builder()
        .method("DELETE")
        .uri("/api/session")
        .header(header::HOST, "lumo.example.test")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(logout).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
}

#[tokio::test]
async fn frontend_assets_are_host_checked_and_do_not_shadow_protected_api_routes() {
    let fixture = Fixture::simulated().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("index.html"),
        "<!doctype html><title>Lumo</title>",
    )
    .unwrap();
    let access = Access::new(
        "127.0.0.1:8080".parse().unwrap(),
        false,
        vec![],
        Some("test-token-for-static-assets-only-000".into()),
    )
    .unwrap();
    let (_stop, shutdown) = watch::channel(false);
    let app = serve_frontend(
        router(fixture.controller.clone(), access.clone(), shutdown),
        access,
        dir.path().into(),
    );

    let request = |path, host| {
        Request::builder()
            .uri(path)
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(request("/", "127.0.0.1:8080"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let response = app
        .clone()
        .oneshot(request("/", "unknown.example.test"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app
        .clone()
        .oneshot(request("/api/devices", "127.0.0.1:8080"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .oneshot(request("/api/missing", "127.0.0.1:8080"))
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
}
