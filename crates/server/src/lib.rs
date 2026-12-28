//! HTTP and WebSocket entry points for the Lumo application.

mod access;
mod events;

use std::path::PathBuf;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Path, Request, State},
    http::{StatusCode, header, request::Parts},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, get_service, patch, post},
};
use lumo_core::{
    Controller, Device, DeviceMode, DevicePatch, Error, MacAddress, Room, RoomCommandResult,
    StatePatch,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::watch;
use tower_http::{
    services::ServeDir,
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::{Level, error, info_span};

pub use access::Access;

#[derive(Clone)]
struct App {
    controller: Controller,
    shutdown: watch::Receiver<bool>,
    access: Access,
}

pub fn router(controller: Controller, access: Access, shutdown: watch::Receiver<bool>) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/devices", get(devices))
        .route("/devices/discover", post(discover))
        .route("/devices/{id}", get(device).patch(patch_device))
        .route("/devices/{id}/state", patch(set_device))
        .route("/rooms", get(rooms).post(create_room))
        .route("/rooms/{id}", patch(rename_room).delete(delete_room))
        .route("/rooms/{id}/state", patch(set_room))
        .route("/events", get(events::upgrade))
        .route("/session", post(login).delete(logout))
        .fallback(|| async { ApiError::new(StatusCode::NOT_FOUND, "not_found", "route not found") })
        .method_not_allowed_fallback(|| async {
            ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "method not allowed")
        })
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(access.clone(), access::guard))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|request: &Request| info_span!("http_request", method = %request.method(), path = request.uri().path()))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(App { controller, shutdown, access });
    Router::new().nest("/api", api)
}

pub fn serve_frontend(app: Router, access: Access, directory: PathBuf) -> Router {
    app.fallback_service(
        get_service(ServeDir::new(directory))
            .layer(middleware::from_fn_with_state(access, access::assets_guard)),
    )
}

async fn login(State(app): State<App>) -> Result<Response, ApiError> {
    app.access.start_session()
}

async fn logout() -> Result<Response, ApiError> {
    access::end_session()
}

struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
}

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        let status = match &error {
            Error::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Busy(_) => StatusCode::CONFLICT,
            Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Error::Rejected => StatusCode::UNPROCESSABLE_ENTITY,
            Error::Discovery(_) => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        if status.is_server_error() && !matches!(error, Error::Unavailable) {
            error!(?error, "API operation failed");
        }
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
            "internal server error".into()
        } else {
            error.to_string()
        };
        Self::new(status, error.code(), message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body =
            Json(serde_json::json!({ "error": { "code": self.code, "message": self.message } }));
        let mut response = (self.status, body).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer"),
            );
        }
        response
    }
}

struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(request, state)
            .await
            .map_err(|error| ApiError::new(error.status(), "invalid_json", error.body_text()))?;
        Ok(Self(value))
    }
}

struct Id(String);

impl<S: Send + Sync> FromRequestParts<S> for Id {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Path(value) = Path::<String>::from_request_parts(parts, state)
            .await
            .map_err(|error| ApiError::new(error.status(), "invalid_id", error.body_text()))?;
        Ok(Self(value))
    }
}

impl Id {
    fn mac(&self) -> Result<MacAddress, ApiError> {
        self.0.parse().map_err(|_| {
            ApiError::new(StatusCode::BAD_REQUEST, "invalid_id", "invalid MAC address")
        })
    }

    fn room(&self) -> Result<i64, ApiError> {
        self.0.parse().ok().filter(|id| *id > 0).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_id",
                "room ID must be a positive integer",
            )
        })
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    mode: DeviceMode,
}

async fn health(State(app): State<App>) -> Json<Health> {
    Json(Health {
        status: "ok",
        mode: app.controller.mode(),
    })
}

async fn devices(State(app): State<App>) -> Result<Json<Vec<Device>>, ApiError> {
    Ok(Json(app.controller.devices().await?))
}

async fn discover(State(app): State<App>) -> Result<Json<Vec<Device>>, ApiError> {
    Ok(Json(app.controller.discover().await?))
}

async fn device(State(app): State<App>, id: Id) -> Result<Json<Device>, ApiError> {
    Ok(Json(app.controller.device(id.mac()?).await?))
}

async fn patch_device(
    State(app): State<App>,
    id: Id,
    Body(patch): Body<DevicePatch>,
) -> Result<Json<Device>, ApiError> {
    Ok(Json(app.controller.patch_device(id.mac()?, patch).await?))
}

async fn set_device(
    State(app): State<App>,
    id: Id,
    Body(patch): Body<StatePatch>,
) -> Result<Json<Device>, ApiError> {
    Ok(Json(app.controller.set_device(id.mac()?, patch).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoomName {
    name: String,
}

async fn rooms(State(app): State<App>) -> Result<Json<Vec<Room>>, ApiError> {
    Ok(Json(app.controller.rooms().await?))
}

async fn create_room(
    State(app): State<App>,
    Body(room): Body<RoomName>,
) -> Result<(StatusCode, Json<Room>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(app.controller.create_room(&room.name).await?),
    ))
}

async fn rename_room(
    State(app): State<App>,
    id: Id,
    Body(room): Body<RoomName>,
) -> Result<Json<Room>, ApiError> {
    Ok(Json(
        app.controller.rename_room(id.room()?, &room.name).await?,
    ))
}

async fn delete_room(State(app): State<App>, id: Id) -> Result<StatusCode, ApiError> {
    app.controller.delete_room(id.room()?).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_room(
    State(app): State<App>,
    id: Id,
    Body(patch): Body<StatePatch>,
) -> Result<Json<RoomCommandResult>, ApiError> {
    Ok(Json(app.controller.set_room(id.room()?, patch).await?))
}
