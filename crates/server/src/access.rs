use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};
use subtle::ConstantTimeEq;

use crate::ApiError;

/// Policy for the HTTP listener and any trusted same-origin reverse proxy.
#[derive(Clone)]
pub struct Access {
    inner: Arc<Policy>,
}

struct Policy {
    listener: SocketAddr,
    lan: bool,
    origins: Vec<String>,
    token: Option<String>,
}

impl Access {
    pub fn new(
        listener: SocketAddr,
        allow_lan: bool,
        origins: Vec<String>,
        token: Option<String>,
    ) -> Result<Self, &'static str> {
        let lan = !listener.ip().is_loopback();
        if lan && !allow_lan {
            return Err("a non-loopback listener requires --allow-lan");
        }
        if lan && (origins.is_empty() || token.is_none()) {
            return Err("LAN access requires at least one --origin and LUMO_API_TOKEN");
        }
        if origins
            .iter()
            .any(|origin| origin_authority(origin).is_none())
        {
            return Err("--origin must be an exact http:// or https:// origin without a path");
        }
        if token.is_none()
            && origins
                .iter()
                .filter_map(|origin| origin_authority(origin))
                .any(|host| !is_loopback(&host))
        {
            return Err("a non-loopback origin requires LUMO_API_TOKEN");
        }
        if token.as_ref().is_some_and(|token| {
            token.len() < 32
                || !token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))
        }) {
            return Err("LUMO_API_TOKEN must contain at least 32 URL-safe characters");
        }
        Ok(Self {
            inner: Arc::new(Policy {
                listener,
                lan,
                origins,
                token,
            }),
        })
    }

    fn check(&self, headers: &HeaderMap, websocket: bool) -> Result<(), ApiError> {
        let policy = &self.inner;
        let host = single_header(headers, header::HOST)
            .and_then(parse_authority)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::FORBIDDEN,
                    "host_forbidden",
                    "request Host is not allowed",
                )
            })?;
        let hostname = host.host().trim_matches(['[', ']']);
        let host_ip = hostname.parse::<IpAddr>().ok();
        let port = host.port_u16().unwrap_or(80);
        let local_host = is_loopback(&host) && port == policy.listener.port();
        let listener_host = !policy.listener.ip().is_unspecified()
            && host_ip == Some(policy.listener.ip())
            && port == policy.listener.port();
        let configured_host = policy.origins.iter().any(|origin| {
            origin_authority(origin)
                .is_some_and(|authority| authority.as_str().eq_ignore_ascii_case(host.as_str()))
        });
        if !local_host && !listener_host && !configured_host {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "host_forbidden",
                "request Host is not allowed",
            ));
        }

        if let Some(token) = &policy.token {
            let authorized = single_header(headers, header::AUTHORIZATION)
                .and_then(|value| value.split_once(' '))
                .is_some_and(|(scheme, supplied)| {
                    scheme.eq_ignore_ascii_case("Bearer")
                        && bool::from(token.as_bytes().ct_eq(supplied.as_bytes()))
                });
            if !authorized {
                return Err(ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "a valid bearer token is required",
                ));
            }
        }

        let origin_error = || {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "origin_forbidden",
                "request Origin is not allowed",
            )
        };
        if headers.contains_key(header::ORIGIN) {
            let origin = single_header(headers, header::ORIGIN).ok_or_else(origin_error)?;
            let local_origin = !policy.lan && local_host && origin == format!("http://{host}");
            if !local_origin && !policy.origins.iter().any(|allowed| origin == allowed) {
                return Err(origin_error());
            }
        } else if websocket && (policy.lan || policy.token.is_some()) {
            return Err(origin_error());
        }
        Ok(())
    }
}

fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn is_loopback(authority: &Authority) -> bool {
    let host = authority.host().trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn parse_authority(raw: &str) -> Option<Authority> {
    if raw.contains(['@', '/', '?', '#', '*']) {
        return None;
    }
    let authority = raw.parse::<Authority>().ok()?;
    if raw != authority.host() && authority.port_u16().is_none() {
        return None;
    }
    Some(authority)
}

fn origin_authority(origin: &str) -> Option<Authority> {
    let (scheme, raw) = origin.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    parse_authority(raw)
}

pub(crate) async fn guard(State(access): State<Access>, request: Request, next: Next) -> Response {
    let websocket = request.uri().path() == "/api/events";
    let mut response = match access.check(request.headers(), websocket) {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
