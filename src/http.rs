use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Extension, Json, Path, Query, Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{App, Held, client_address};
use crate::log;
use crate::names;
use crate::rules::Refusal;
use crate::socket;
use crate::store::{Added, StoreError};
use crate::util::{rfc3339, same_secret, unix_now};

const LOBBY_JS: &str = include_str!("../client/lobby.js");
const ADMIN_HTML: &str = include_str!("../web/index.html");
const ADMIN_CSS: &str = include_str!("../web/admin.css");
const ADMIN_JS: &str = include_str!("../web/admin.js");

pub const OPENAPI: &str = include_str!("../docs/openapi.json");

static ORIGIN_LOG: log::Throttle = log::Throttle::new();

#[derive(Clone)]
pub(crate) struct Peer {
    pub(crate) ip: IpAddr,
    pub(crate) held: Arc<Held>,
}

pub(crate) fn problem(status: StatusCode, kind: &str, title: &str) -> Response {
    let body = json!({
        "type": format!("https://github.com/umpty/lobbybox/blob/main/docs/errors.md#{kind}"),
        "title": title,
        "status": status.as_u16(),
        "code": kind,
    });
    let mut response = (status, body.to_string()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    response
}

fn retry(mut response: Response, seconds: u64) -> Response {
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, body.to_string()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn store_failure(error: &StoreError) -> Response {
    match error {
        StoreError::Busy => retry(
            problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "The server is busy",
            ),
            1,
        ),
        _ => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Storage is not available",
        ),
    }
}

fn allowed_origin(app: &App, headers: &HeaderMap) -> Option<HeaderValue> {
    let value = headers.get(header::ORIGIN)?;
    let text = value.to_str().ok()?;
    app.config.origin_allowed(text).then(|| value.clone())
}

pub(crate) fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok\n" }))
        .route("/readyz", get(ready))
        .route("/lobby.js", get(lobby_js))
        .route("/v1/name", get(name))
        .route("/v1/ws", get(upgrade))
        .route("/v1/games/{game}/rooms", get(rooms))
        .route("/v1/games/{game}/top", get(top))
        .route("/v1/games/{game}/scores", post(add_score))
        .route(
            "/admin",
            get(|| async { page("text/html; charset=utf-8", ADMIN_HTML) }),
        )
        .route(
            "/admin/admin.css",
            get(|| async { page("text/css; charset=utf-8", ADMIN_CSS) }),
        )
        .route(
            "/admin/admin.js",
            get(|| async { page("text/javascript; charset=utf-8", ADMIN_JS) }),
        )
        .route("/admin/api/status", get(admin_status))
        .route("/admin/api/scores", get(admin_scores))
        .route("/admin/api/scores/{id}", delete(admin_delete))
        .route(
            "/openapi.json",
            get(|| async { page("application/json", OPENAPI) }),
        )
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(Arc::clone(&app), common))
        .with_state(app)
}

fn page(kind: &'static str, body: &'static str) -> Response {
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

async fn common(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let origin = allowed_origin(&app, request.headers());
    let method = request.method().clone();
    let admin = request.uri().path().starts_with("/admin");
    let mut response = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let status = response.status();
    let plain = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_none_or(|kind| {
            kind.to_str()
                .is_ok_and(|kind| kind.starts_with("text/plain"))
        });
    if (status.is_client_error() || status.is_server_error()) && plain {
        let (kind, title) = match status {
            StatusCode::NOT_FOUND => ("not_found", "Not found"),
            StatusCode::METHOD_NOT_ALLOWED => ("method", "That method is not allowed here"),
            StatusCode::PAYLOAD_TOO_LARGE => ("too_big", "The request is too large"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE => ("media_type", "Send application/json"),
            _ => ("bad_request", "The request is not valid"),
        };
        let mut replaced = problem(status, kind, title);
        for (name, value) in response.headers() {
            if name == header::ALLOW {
                replaced.headers_mut().insert(name.clone(), value.clone());
            }
        }
        response = replaced;
    }
    let headers = response.headers_mut();
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("strict-transport-security", "max-age=63072000"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
        (
            "cross-origin-resource-policy",
            if admin { "same-origin" } else { "cross-origin" },
        ),
    ] {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    if admin {
        headers.insert(
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'"),
        );
        headers.insert(
            HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else {
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        if let Some(origin) = origin {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
            if method == Method::OPTIONS {
                headers.insert(
                    header::ACCESS_CONTROL_ALLOW_METHODS,
                    HeaderValue::from_static("GET, POST, OPTIONS"),
                );
                headers.insert(
                    header::ACCESS_CONTROL_ALLOW_HEADERS,
                    HeaderValue::from_static("content-type"),
                );
                headers.insert(
                    header::ACCESS_CONTROL_MAX_AGE,
                    HeaderValue::from_static("600"),
                );
            }
        }
    }
    response
}

async fn ready(State(app): State<Arc<App>>) -> Response {
    match app.store.ping().await {
        Ok(()) if app.store.failing_since().is_none() => "ready\n".into_response(),
        Ok(()) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Storage is not available",
        ),
        Err(error) => store_failure(&error),
    }
}

async fn lobby_js() -> Response {
    let mut response = page("text/javascript; charset=utf-8", LOBBY_JS);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

async fn name() -> Response {
    json_response(StatusCode::OK, &json!({ "name": names::assigned() }))
}

async fn upgrade(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    if allowed_origin(&app, &headers).is_none() {
        app.stats
            .refused
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if ORIGIN_LOG.allow() {
            let seen = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("none");
            log::event(
                "a page was refused: its origin is not one given to --origin",
                &[("origin", seen)],
            );
        }
        return problem(
            StatusCode::FORBIDDEN,
            "origin",
            "This origin may not connect",
        );
    }
    let Ok(ws) = ws else {
        return problem(
            StatusCode::BAD_REQUEST,
            "upgrade",
            "This address speaks WebSocket",
        );
    };
    let address = client_address(&app, peer.ip, &headers);
    let guard = if app.config.trusts(peer.ip) {
        match app.limits.open(address, Instant::now()) {
            Ok(guard) => Some(guard),
            Err(denied) => {
                app.stats
                    .refused
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return retry(
                    problem(
                        StatusCode::TOO_MANY_REQUESTS,
                        "rate",
                        "Too many connections from here",
                    ),
                    denied.retry_after,
                );
            }
        }
    } else {
        None
    };
    let limit = app.config.max_message;
    ws.max_message_size(limit)
        .max_frame_size(limit)
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(limit * 2)
        .on_upgrade(move |socket| async move {
            let _held = (peer.held, guard);
            socket::run(socket, app, address).await;
        })
}

fn game_rules(app: &App, game: &str) -> Result<crate::rules::Rules, Response> {
    app.config
        .games
        .get(game)
        .copied()
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "no_game", "No such game"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paging {
    limit: Option<u32>,
    cursor: Option<String>,
    days: Option<u32>,
}

fn paging(query: Result<Query<Paging>, QueryRejection>) -> Result<Paging, Response> {
    query
        .map(|Query(paging)| paging)
        .map_err(|_| problem(StatusCode::BAD_REQUEST, "query", "The query is not valid"))
}

async fn rooms(
    State(app): State<Arc<App>>,
    Path(game): Path<String>,
    query: Result<Query<Paging>, QueryRejection>,
) -> Response {
    if let Err(response) = game_rules(&app, &game) {
        return response;
    }
    let paging = match paging(query) {
        Ok(paging) if paging.days.is_none() => paging,
        Ok(_) => return problem(StatusCode::BAD_REQUEST, "query", "The query is not valid"),
        Err(response) => return response,
    };
    let limit = paging.limit.unwrap_or(20).clamp(1, 50) as usize;
    let (found, more) = app.hub.public(&game, paging.cursor.as_deref(), limit);
    let next = if more {
        found.last().map(|room| room.code.clone())
    } else {
        None
    };
    let rooms: Vec<Value> = found
        .iter()
        .map(|room| json!({ "code": room.code, "players": room.players, "max": room.max }))
        .collect();
    json_response(StatusCode::OK, &json!({ "rooms": rooms, "next": next }))
}

async fn top(
    State(app): State<Arc<App>>,
    Path(game): Path<String>,
    query: Result<Query<Paging>, QueryRejection>,
) -> Response {
    if let Err(response) = game_rules(&app, &game) {
        return response;
    }
    let paging = match paging(query) {
        Ok(paging) => paging,
        Err(response) => return response,
    };
    let limit = paging.limit.unwrap_or(10);
    let offset = match paging.cursor.as_deref().map(str::parse::<u32>) {
        None => 0,
        Some(Ok(offset)) if offset <= 10_000 => offset,
        Some(_) => return problem(StatusCode::BAD_REQUEST, "query", "The cursor is not valid"),
    };
    if !(1..=100).contains(&limit) || paging.days.is_some_and(|days| !(1..=3650).contains(&days)) {
        return problem(StatusCode::BAD_REQUEST, "query", "The query is not valid");
    }
    let now = unix_now();
    let since = paging.days.map_or(0, |days| now - i64::from(days) * 86_400);
    match app.store.top(game, since, limit + 1, offset).await {
        Ok(mut entries) => {
            let more = entries.len() > limit as usize;
            entries.truncate(limit as usize);
            let next = more.then(|| (offset + limit).to_string());
            let scores: Vec<Value> = entries
                .iter()
                .map(|entry| json!({ "name": entry.name, "value": entry.value, "at": rfc3339(entry.at) }))
                .collect();
            json_response(StatusCode::OK, &json!({ "scores": scores, "next": next }))
        }
        Err(error) => store_failure(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewScore {
    name: String,
    value: serde_json::Number,
}

fn refusal(why: Refusal) -> Response {
    match why {
        Refusal::TooLow => problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "score_low",
            "The score is below what the game allows",
        ),
        Refusal::TooHigh => problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "score_high",
            "The score is above what the game allows",
        ),
        Refusal::TooMany => retry(
            problem(
                StatusCode::TOO_MANY_REQUESTS,
                "score_rate",
                "Too many scores in a minute",
            ),
            60,
        ),
        Refusal::Repeat => problem(
            StatusCode::CONFLICT,
            "score_repeat",
            "That score was sent a moment ago",
        ),
    }
}

fn score_input(
    app: &App,
    payload: Result<Json<NewScore>, JsonRejection>,
) -> Result<(String, i64), Response> {
    let Json(new) = payload.map_err(|rejection| match rejection {
        JsonRejection::MissingJsonContentType(_) => problem(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "media_type",
            "Send application/json",
        ),
        JsonRejection::BytesRejection(_) => problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_big",
            "The request is too large",
        ),
        _ => problem(StatusCode::BAD_REQUEST, "body", "The body is not a score"),
    })?;
    let value = new.value.as_i64().ok_or_else(|| {
        problem(
            StatusCode::BAD_REQUEST,
            "value",
            "The value is a whole number",
        )
    })?;
    if !names::score_name_ok(&new.name, app.config.free_names) {
        return Err(problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "name",
            "That name is not allowed",
        ));
    }
    Ok((new.name, value))
}

async fn add_score(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    Path(game): Path<String>,
    headers: HeaderMap,
    payload: Result<Json<NewScore>, JsonRejection>,
) -> Response {
    if allowed_origin(&app, &headers).is_none() {
        return problem(
            StatusCode::FORBIDDEN,
            "origin",
            "This origin may not post scores",
        );
    }
    let rules = match game_rules(&app, &game) {
        Ok(rules) => rules,
        Err(response) => return response,
    };
    let address = client_address(&app, peer.ip, &headers);
    if let Err(denied) = app.limits.score(address, Instant::now()) {
        app.stats
            .refused
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return retry(
            problem(
                StatusCode::TOO_MANY_REQUESTS,
                "rate",
                "Too many scores from here",
            ),
            denied.retry_after,
        );
    }
    let (name, value) = match score_input(&app, payload) {
        Ok(input) => input,
        Err(response) => return response,
    };
    match app.store.add(game, name, value, rules, unix_now()).await {
        Ok(Added::Accepted { rank }) => {
            app.stats
                .scores
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            json_response(StatusCode::CREATED, &json!({ "rank": rank }))
        }
        Ok(Added::Refused(why)) => {
            app.stats
                .refused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            refusal(why)
        }
        Err(error) => store_failure(&error),
    }
}

fn admin_check(app: &App, peer: &Peer, headers: &HeaderMap) -> Result<(), Response> {
    let address = client_address(app, peer.ip, headers);
    let now = Instant::now();
    if let Err(denied) = app.limits.check_blocked(address, now) {
        return Err(retry(
            problem(StatusCode::TOO_MANY_REQUESTS, "rate", "Too many wrong keys"),
            denied.retry_after,
        ));
    }
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if given.is_some_and(|key| same_secret(key, &app.admin_key)) {
        return Ok(());
    }
    app.limits.fail(address, now);
    let mut response = problem(
        StatusCode::UNAUTHORIZED,
        "key",
        "The key is missing or wrong",
    );
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    Err(response)
}

async fn admin_status(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = admin_check(&app, &peer, &headers) {
        return response;
    }
    let load = std::sync::atomic::Ordering::Relaxed;
    let metas = app.hub.all();
    let rooms: Vec<Value> = metas
        .iter()
        .take(500)
        .map(|meta| {
            json!({
                "code": meta.code,
                "game": meta.game,
                "public": meta.public,
                "players": meta.players.load(load),
                "here": meta.present.load(load),
                "max": meta.max,
                "messages": meta.messages.load(load),
                "age": meta.created.elapsed().as_secs(),
            })
        })
        .collect();
    let total = app.store.count().await.ok();
    let players_here: u32 = metas.iter().map(|meta| meta.present.load(load)).sum();
    let body = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime": app.started.elapsed().as_secs(),
        "games": app.config.games.keys().collect::<Vec<_>>(),
        "rooms": rooms,
        "rooms_open": metas.len(),
        "rooms_asleep": app.hub.asleep(),
        "rooms_shown": metas.len().min(500),
        "players_here": players_here,
        "sockets": app.stats.sockets.load(load),
        "storage_failing_since": app.store.failing_since().map(rfc3339),
        "addresses": app.limits.known(),
        "scores_stored": total,
        "since_start": {
            "connections": app.stats.connections.load(load),
            "tuned": app.stats.tuned.load(load),
            "rooms": app.stats.rooms_created.load(load),
            "joins": app.stats.joins.load(load),
            "scores": app.stats.scores.load(load),
            "refused": app.stats.refused.load(load),
        },
    });
    json_response(StatusCode::OK, &body)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScoreList {
    game: Option<String>,
    before: Option<i64>,
    limit: Option<u32>,
}

async fn admin_scores(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    query: Result<Query<ScoreList>, QueryRejection>,
) -> Response {
    if let Err(response) = admin_check(&app, &peer, &headers) {
        return response;
    }
    let Ok(Query(list)) = query else {
        return problem(StatusCode::BAD_REQUEST, "query", "The query is not valid");
    };
    let limit = list.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return problem(StatusCode::BAD_REQUEST, "query", "The query is not valid");
    }
    match app.store.list(list.game, list.before, limit + 1).await {
        Ok(mut entries) => {
            let more = entries.len() > limit as usize;
            entries.truncate(limit as usize);
            let next = more.then(|| entries.last().map(|entry| entry.id)).flatten();
            let scores: Vec<Value> = entries
                .iter()
                .map(|e| json!({ "id": e.id, "game": e.game, "name": e.name, "value": e.value, "at": rfc3339(e.at) }))
                .collect();
            json_response(StatusCode::OK, &json!({ "scores": scores, "next": next }))
        }
        Err(error) => store_failure(&error),
    }
}

async fn admin_delete(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(response) = admin_check(&app, &peer, &headers) {
        return response;
    }
    match app.store.delete(id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "no_score", "No such score"),
        Err(error) => store_failure(&error),
    }
}
