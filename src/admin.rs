use crate::{
    assets,
    client::ClientKey,
    config::Config,
    guard::{BanView, ClientView, Occupancy, whole_seconds},
    incidents::{Incident, IncidentKind},
    metrics::{Sample, Totals},
    proxy::Proxy,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::Incoming,
    header::{
        ALLOW, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HOST, HeaderMap, HeaderValue,
        ORIGIN, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
    },
    http::uri::Authority,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    convert::Infallible,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Semaphore, time::sleep};

const LARGEST_COMMAND: usize = 4096;
const LISTED_CLIENTS: usize = 25;
const LISTED_BANS: usize = 100;
const LISTED_INCIDENTS: usize = 50;
const MAX_CONNECTIONS: usize = 64;
const DASHBOARD_POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'";
const NOT_BUILT: &str = "The dashboard was not built into this binary. Run \"npm ci\" and \"npm run build\" in the dashboard folder, then build Floodgate again.\n";

type Reply = Response<Full<Bytes>>;

pub struct Admin {
    proxy: Arc<Proxy>,
    config: Config,
    started: Instant,
}

#[derive(Serialize)]
struct Snapshot {
    version: &'static str,
    uptime_seconds: u64,
    listen: String,
    upstream: String,
    occupancy: Occupancy,
    totals: Totals,
    history: Vec<Sample>,
    clients: Vec<ClientView>,
    bans: Vec<BanView>,
    incidents: Vec<Incident>,
    limits: LimitsView,
}

#[derive(Serialize)]
struct LimitsView {
    requests_per_second: f64,
    burst: u32,
    concurrent_requests: usize,
    max_in_flight: usize,
    max_connections: usize,
    max_connections_per_peer: usize,
    max_tracked_clients: usize,
    max_ban_records: usize,
    max_body_bytes: u64,
    max_header_bytes: usize,
    header_timeout_ms: u64,
    body_idle_ms: u64,
    min_body_rate: u32,
    write_stall_ms: u64,
    bans_enabled: bool,
    ban_strikes: u32,
    ban_window_ms: u64,
    first_ban_seconds: u64,
    ban_factor: f64,
    longest_ban_seconds: u64,
    allow: Vec<String>,
    deny: Vec<String>,
    trusted_proxies: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BanCommand {
    address: String,
    seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiftCommand {
    address: String,
}

struct Problem(StatusCode, String);

impl Admin {
    pub fn new(proxy: Arc<Proxy>, config: Config) -> Self {
        Self {
            proxy,
            config,
            started: Instant::now(),
        }
    }

    pub async fn run(self: Arc<Self>, listener: TcpListener) {
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
                return;
            };
            let Ok((stream, _)) = listener.accept().await else {
                sleep(Duration::from_millis(50)).await;
                continue;
            };
            let admin = Arc::clone(&self);
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let admin = Arc::clone(&admin);
                    async move { Ok::<_, Infallible>(admin.answer(request).await) }
                });
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(10))
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
                drop(slot);
            });
        }
    }

    async fn answer(&self, request: Request<Incoming>) -> Reply {
        let mut reply = match self.route(request).await {
            Ok(reply) => reply,
            Err(Problem(status, message)) => reply_json(status, &json!({ "error": message })),
        };
        let headers = reply.headers_mut();
        headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(DASHBOARD_POLICY),
        );
        headers
            .entry(CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
        reply
    }

    async fn route(&self, request: Request<Incoming>) -> Result<Reply, Problem> {
        if !is_local_host(request.headers()) {
            return Err(Problem(
                StatusCode::FORBIDDEN,
                "the admin interface only answers to localhost".into(),
            ));
        }
        let path = request.uri().path().to_owned();
        match (request.method(), path.as_str()) {
            (&Method::GET, "/healthz") => Ok(reply_text("ok\n")),
            (&Method::GET, "/metrics") => Ok(reply_text(&self.prometheus())),
            (&Method::GET, "/api/snapshot") => Ok(reply_json(StatusCode::OK, &self.snapshot())),
            (&Method::POST, "/api/bans") => self.ban(command(request).await?),
            (&Method::POST, "/api/bans/lift") => self.lift(command(request).await?),
            (&Method::GET, _) => static_file(&path),
            (_, "/api/bans" | "/api/bans/lift") => Ok(method_not_allowed("POST")),
            _ => Ok(method_not_allowed("GET")),
        }
    }

    fn ban(&self, command: BanCommand) -> Result<Reply, Problem> {
        let address = self.client_address(&command.address)?;
        let ban = self
            .proxy
            .guard
            .ban(
                address,
                Duration::from_secs(command.seconds),
                Instant::now(),
            )
            .map_err(|refusal| Problem(StatusCode::UNPROCESSABLE_ENTITY, refusal.to_string()))?;
        self.proxy.incidents.record(
            IncidentKind::BannedByHand,
            Some(ban.client),
            format!("banned for {} s", whole_seconds(ban.duration)),
        );
        Ok(reply_json(
            StatusCode::CREATED,
            &json!({ "client": ban.client, "seconds": whole_seconds(ban.duration) }),
        ))
    }

    fn lift(&self, command: LiftCommand) -> Result<Reply, Problem> {
        let address = self.client_address(&command.address)?;
        let client = self
            .proxy
            .guard
            .unban(address, Instant::now())
            .ok_or_else(|| Problem(StatusCode::NOT_FOUND, "this address is not banned".into()))?;
        self.proxy.incidents.record(
            IncidentKind::BanLifted,
            Some(client),
            "ban lifted by hand".into(),
        );
        Ok(reply_json(StatusCode::OK, &json!({ "client": client })))
    }

    fn client_address(&self, text: &str) -> Result<IpAddr, Problem> {
        let text = text.trim();
        if let Ok(address) = text.parse::<IpAddr>() {
            return Ok(address);
        }
        let network: IpNet = text.parse().map_err(|_| {
            Problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "enter an IP address such as 203.0.113.7".into(),
            )
        })?;
        let key: ClientKey = self.proxy.guard.key(network.addr());
        if key.covers_exactly(&network) {
            Ok(network.addr())
        } else {
            Err(Problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "whole networks belong in access.deny in the configuration".into(),
            ))
        }
    }

    fn prometheus(&self) -> String {
        let occupancy = self.proxy.guard.occupancy(Instant::now());
        self.proxy.metrics.prometheus(&[
            ("requests_in_flight", occupancy.in_flight as u64),
            ("tracked_clients", occupancy.tracked_clients as u64),
            ("active_bans", occupancy.active_bans as u64),
        ])
    }

    fn snapshot(&self) -> Snapshot {
        let now = Instant::now();
        let guard = &self.proxy.guard;
        Snapshot {
            version: env!("CARGO_PKG_VERSION"),
            uptime_seconds: self.started.elapsed().as_secs(),
            listen: self.config.server.listen.to_string(),
            upstream: self.config.upstream.url.clone(),
            occupancy: guard.occupancy(now),
            totals: self.proxy.metrics.totals(),
            history: self.proxy.metrics.history(),
            clients: guard.busiest(LISTED_CLIENTS, now),
            bans: guard.bans(LISTED_BANS, now),
            incidents: self.proxy.incidents.latest(LISTED_INCIDENTS),
            limits: LimitsView::new(&self.config),
        }
    }
}

impl LimitsView {
    fn new(config: &Config) -> Self {
        let names = |networks: &[crate::config::Network]| {
            networks
                .iter()
                .map(|network| network.0.to_string())
                .collect()
        };
        let millis = |duration: Duration| duration.as_millis() as u64;
        Self {
            requests_per_second: config.limits.requests_per_second,
            burst: config.limits.burst,
            concurrent_requests: config.limits.concurrent_requests,
            max_in_flight: config.server.max_in_flight,
            max_connections: config.server.max_connections,
            max_connections_per_peer: config.server.max_connections_per_peer,
            max_tracked_clients: config.limits.max_tracked_clients,
            max_ban_records: config.bans.max_tracked,
            max_body_bytes: config.limits.max_body_bytes,
            max_header_bytes: config.limits.max_header_bytes,
            header_timeout_ms: millis(config.timeouts.headers),
            body_idle_ms: millis(config.timeouts.body_idle),
            min_body_rate: config.timeouts.min_body_rate,
            write_stall_ms: millis(config.timeouts.write_stall),
            bans_enabled: config.bans.enabled,
            ban_strikes: config.bans.strikes,
            ban_window_ms: millis(config.bans.window),
            first_ban_seconds: whole_seconds(config.bans.first),
            ban_factor: config.bans.factor,
            longest_ban_seconds: whole_seconds(config.bans.longest),
            allow: names(&config.access.allow),
            deny: names(&config.access.deny),
            trusted_proxies: names(&config.server.trusted_proxies),
        }
    }
}

async fn command<T: for<'a> Deserialize<'a>>(request: Request<Incoming>) -> Result<T, Problem> {
    let headers = request.headers();
    let is_json = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
    if !is_json {
        return Err(Problem(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send the command as application/json".into(),
        ));
    }
    if !is_same_origin(headers) {
        return Err(Problem(
            StatusCode::FORBIDDEN,
            "commands from another origin are refused".into(),
        ));
    }
    let body = Limited::new(request.into_body(), LARGEST_COMMAND)
        .collect()
        .await
        .map_err(|_| {
            Problem(
                StatusCode::PAYLOAD_TOO_LARGE,
                "the command is too large".into(),
            )
        })?
        .to_bytes();
    serde_json::from_slice(&body)
        .map_err(|error| Problem(StatusCode::BAD_REQUEST, format!("invalid command: {error}")))
}

fn is_local_host(headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<Authority>().ok())
    else {
        return false;
    };
    let name = host.host().trim_start_matches('[').trim_end_matches(']');
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn is_same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let host = headers.get(HOST).and_then(|value| value.to_str().ok());
    origin
        .to_str()
        .ok()
        .and_then(|origin| origin.strip_prefix("http://"))
        .is_some_and(|origin| Some(origin) == host)
}

fn static_file(path: &str) -> Result<Reply, Problem> {
    if path == "/" && assets::FILES.is_empty() {
        return Ok(reply_text(NOT_BUILT));
    }
    let asset = assets::find(path)
        .ok_or_else(|| Problem(StatusCode::NOT_FOUND, "there is nothing here".into()))?;
    let mut reply = Response::new(Full::new(Bytes::from_static(asset.bytes)));
    let headers = reply.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if asset.immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    Ok(reply)
}

fn method_not_allowed(allowed: &'static str) -> Reply {
    let mut reply = reply_json(
        StatusCode::METHOD_NOT_ALLOWED,
        &json!({ "error": "this method is not supported here" }),
    );
    reply
        .headers_mut()
        .insert(ALLOW, HeaderValue::from_static(allowed));
    reply
}

fn reply_text(text: &str) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::copy_from_slice(text.as_bytes())));
    reply.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    reply
}

fn reply_json(status: StatusCode, value: &impl Serialize) -> Reply {
    let (status, bytes) = match serde_json::to_vec(value) {
        Ok(bytes) => (status, bytes),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, b"{}".to_vec()),
    };
    let mut reply = Response::new(Full::new(Bytes::from(bytes)));
    *reply.status_mut() = status;
    reply
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    reply
}
