use std::time::Duration;

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection},
    },
    response::Response,
};
use lumo_core::{Controller, Device, Event, Room};
use serde::Serialize;
use tokio::{
    sync::broadcast::error::RecvError,
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};
use tracing::warn;

use crate::{ApiError, App};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Update {
    Snapshot {
        devices: Vec<Device>,
        rooms: Vec<Room>,
    },
    DeviceUpdated {
        device: Device,
    },
}

pub(crate) async fn upgrade(
    State(app): State<App>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let upgrade = upgrade.map_err(|error| {
        ApiError::new(
            error.status(),
            "websocket_upgrade_required",
            error.body_text(),
        )
    })?;
    Ok(upgrade
        .max_frame_size(4096)
        .max_message_size(4096)
        .on_upgrade(move |socket| serve(socket, app)))
}

async fn serve(mut socket: WebSocket, mut app: App) {
    // Subscribe before reading the initial view. Notifications fetch current
    // values, so queued notifications cannot restore an older device state.
    let mut updates = app.controller.subscribe();
    if *app.shutdown.borrow() || !snapshot(&mut socket, &app.controller).await {
        return;
    }
    let period = Duration::from_secs(30);
    let mut heartbeat = interval_at(Instant::now() + period, period);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let open = tokio::select! {
            _ = async { let _ = app.shutdown.wait_for(|shutdown| *shutdown).await; } => break,
            _ = heartbeat.tick() => send(&mut socket, Message::Ping(Default::default())).await,
            message = socket.recv() => matches!(message, Some(Ok(Message::Ping(_) | Message::Pong(_)))),
            update = updates.recv() => match update {
                Ok(Event::DeviceChanged(id)) => match app.controller.device(id).await {
                    Ok(device) => publish(&mut socket, Update::DeviceUpdated { device }).await,
                    Err(error) => {
                        warn!(%id, ?error, "could not load WebSocket device update");
                        false
                    }
                },
                Ok(Event::CatalogChanged) | Err(RecvError::Lagged(_)) => snapshot(&mut socket, &app.controller).await,
                Err(RecvError::Closed) => false,
            }
        };
        if !open {
            break;
        }
    }
    send(&mut socket, Message::Close(None)).await;
}

async fn snapshot(socket: &mut WebSocket, controller: &Controller) -> bool {
    let result = tokio::try_join!(controller.devices(), controller.rooms());
    match result {
        Ok((devices, rooms)) => publish(socket, Update::Snapshot { devices, rooms }).await,
        Err(error) => {
            warn!(?error, "could not load WebSocket snapshot");
            false
        }
    }
}

async fn publish(socket: &mut WebSocket, update: Update) -> bool {
    match serde_json::to_string(&update) {
        Ok(text) => send(socket, Message::Text(text.into())).await,
        Err(error) => {
            warn!(?error, "could not serialize WebSocket event");
            false
        }
    }
}

async fn send(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        timeout(Duration::from_secs(5), socket.send(message)).await,
        Ok(Ok(()))
    )
}
