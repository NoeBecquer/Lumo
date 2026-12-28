use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};
use subtle::ConstantTimeEq;

use crate::ApiError;

const SESSION_COOKIE: &str = "__Host-lumo-session";
const COOKIE_OPTIONS: &str = "; Path=/; Secure; HttpOnly; SameSite=Strict";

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

    fn check_host(&self, headers: &HeaderMap) -> Result<(Authority, bool), ApiError> {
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
        Ok((host, local_host))
    }

    fn check(&self, headers: &HeaderMap, method: &Method, path: &str) -> Result<bool, ApiError> {
        let policy = &self.inner;
        let (host, local_host) = self.check_host(headers)?;
        let websocket = path == "/events";
        let session_login = path == "/session" && *method == Method::POST;
        let mut browser_session = false;

        if let Some(token) = &policy.token {
            if headers.contains_key(header::AUTHORIZATION) || session_login {
                if !valid_bearer(headers, token) {
                    return Err(unauthorized());
                }
            } else if valid_session_cookie(headers, token) {
                browser_session = true;
            } else {
                return Err(unauthorized());
            }
        }

        if headers.contains_key(header::ORIGIN) {
            let origin = single_header(headers, header::ORIGIN).ok_or_else(origin_forbidden)?;
            let local_origin = !policy.lan && local_host && origin == format!("http://{host}");
            if !local_origin && !policy.origins.iter().any(|allowed| origin == allowed) {
                return Err(origin_forbidden());
            }
        } else if websocket && (policy.lan || policy.token.is_some()) {
            return Err(origin_forbidden());
        }

        let mutation = !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
        if (session_login || (browser_session && (mutation || websocket)))
            && !self.secure_session_origin(headers, &host)
        {
            return Err(origin_forbidden());
        }
        Ok(browser_session)
    }

    fn secure_session_origin(&self, headers: &HeaderMap, host: &Authority) -> bool {
        single_header(headers, header::ORIGIN).is_some_and(|origin| {
            origin.starts_with("https://")
                && self.inner.origins.iter().any(|allowed| origin == allowed)
                && origin_authority(origin)
                    .is_some_and(|authority| authority.as_str().eq_ignore_ascii_case(host.as_str()))
        })
    }

    pub(crate) fn start_session(&self) -> Result<Response, ApiError> {
        match &self.inner.token {
            Some(token) => session_response(&format!("{SESSION_COOKIE}={token}{COOKIE_OPTIONS}")),
            None => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "session_unavailable",
                "browser sessions require a configured API token",
            )),
        }
    }
}

fn valid_bearer(headers: &HeaderMap, token: &str) -> bool {
    single_header(headers, header::AUTHORIZATION)
        .and_then(|value| value.split_once(' '))
        .is_some_and(|(scheme, supplied)| {
            scheme.eq_ignore_ascii_case("Bearer") && token_matches(token, supplied)
        })
}

fn valid_session_cookie(headers: &HeaderMap, token: &str) -> bool {
    let mut supplied = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .filter_map(|(name, value)| (name == SESSION_COOKIE).then_some(value));
    supplied
        .next()
        .is_some_and(|value| token_matches(token, value))
        && supplied.next().is_none()
}

fn token_matches(token: &str, supplied: &str) -> bool {
    bool::from(token.as_bytes().ct_eq(supplied.as_bytes()))
}

fn unauthorized() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "a valid bearer token or browser session is required",
    )
}

fn origin_forbidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "origin_forbidden",
        "request Origin is not allowed",
    )
}

pub(crate) fn end_session() -> Result<Response, ApiError> {
    session_response(&format!("{SESSION_COOKIE}={COOKIE_OPTIONS}; Max-Age=0"))
}

fn session_response(cookie: &str) -> Result<Response, ApiError> {
    let value = header::HeaderValue::from_str(cookie).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "could not set browser session",
        )
    })?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, value);
    Ok(response)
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
    let mut response = match access.check(request.headers(), request.method(), request.uri().path())
    {
        Ok(browser_session) => {
            let mut response = next.run(request).await;
            if browser_session {
                response
                    .headers_mut()
                    .insert("x-lumo-session", header::HeaderValue::from_static("active"));
            }
            response
        }
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

pub(crate) async fn assets_guard(
    State(access): State<Access>,
    request: Request,
    next: Next,
) -> Response {
    if let Err(error) = access.check_host(request.headers()) {
        return error.into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    response
}
