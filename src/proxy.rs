use crate::{
    body::{BodyFault, BoxError, Pace, RequestBody, ResponseBody, Upload},
    client,
    config::Config,
    guard::{Guard, Lease, NewBan, Verdict, whole_seconds},
    headers,
    incidents::{IncidentKind, Incidents},
    metrics::{Metrics, Outcome},
    stream::ConnectionState,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode, Uri, Version,
    body::{Body, Incoming},
    header::{CACHE_CONTROL, CONNECTION, CONTENT_TYPE, HOST, HeaderValue, RETRY_AFTER},
    http::uri::PathAndQuery,
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioTimer},
};
use std::{
    convert::Infallible,
    net::IpAddr,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

pub type ResponseStream = UnsyncBoxBody<Bytes, BoxError>;

pub struct Proxy {
    pub guard: Arc<Guard>,
    pub metrics: Arc<Metrics>,
    pub incidents: Arc<Incidents>,
    client: Client<HttpConnector, RequestBody>,
    authority: String,
    pace: Pace,
    max_body_bytes: u64,
    response_timeout: Duration,
    response_idle: Duration,
}

struct Refusal {
    outcome: Outcome,
    status: StatusCode,
    message: &'static str,
    retry_after: Option<Duration>,
    close: bool,
}

impl Refusal {
    fn new(outcome: Outcome, status: StatusCode, message: &'static str) -> Self {
        Self {
            outcome,
            status,
            message,
            retry_after: None,
            close: false,
        }
    }

    fn retry_after(mut self, delay: Duration) -> Self {
        self.retry_after = Some(delay);
        self
    }

    fn closing(mut self) -> Self {
        self.close = true;
        self
    }

    fn into_response(self) -> Response<ResponseStream> {
        let text = Full::new(Bytes::from_static(self.message.as_bytes()));
        let mut response = Response::new(text.map_err(|never| match never {}).boxed_unsync());
        *response.status_mut() = self.status;
        let headers = response.headers_mut();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(delay) = self.retry_after {
            headers.insert(RETRY_AFTER, whole_seconds(delay).max(1).into());
        }
        if self.close {
            headers.insert(CONNECTION, HeaderValue::from_static("close"));
        }
        response
    }
}

impl Proxy {
    pub fn new(
        config: &Config,
        authority: String,
        guard: Arc<Guard>,
        metrics: Arc<Metrics>,
        incidents: Arc<Incidents>,
    ) -> Self {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(config.upstream.connect_timeout));
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(config.upstream.keep_alive)
            .build(connector);
        Self {
            guard,
            metrics,
            incidents,
            client,
            authority,
            pace: Pace {
                idle: config.timeouts.body_idle,
                grace: config.timeouts.body_grace,
                min_rate: config.timeouts.min_body_rate,
            },
            max_body_bytes: config.limits.max_body_bytes,
            response_timeout: config.upstream.response_timeout,
            response_idle: config.upstream.body_idle_timeout,
        }
    }

    pub async fn handle(
        &self,
        request: Request<Incoming>,
        peer: IpAddr,
        connection: &ConnectionState,
    ) -> Result<Response<ResponseStream>, Infallible> {
        connection.request_boundary();
        let has_body = !request.body().is_end_stream();
        let recorder = self.metrics.track();
        let result = self.serve(request, peer).await;
        connection.request_boundary();
        Ok(match result {
            Ok(response) => {
                recorder.finish(Outcome::Forwarded);
                response
            }
            Err(refusal) => {
                if has_body {
                    connection.linger_on_close();
                }
                recorder.finish(refusal.outcome);
                refusal.into_response()
            }
        })
    }

    pub fn announce(&self, ban: Option<NewBan>) {
        let Some(ban) = ban else { return };
        self.metrics.bans_issued.fetch_add(1, Relaxed);
        let detail = format!(
            "banned for {} s, offence {}",
            whole_seconds(ban.duration),
            ban.offences
        );
        self.incidents
            .record(IncidentKind::Banned, Some(ban.client), detail);
    }

    async fn serve(
        &self,
        request: Request<Incoming>,
        peer: IpAddr,
    ) -> Result<Response<ResponseStream>, Refusal> {
        let trusted = self.guard.trusts(peer);
        let client = client::resolve(peer, request.headers(), self.guard.trusted());
        let lease = self.admit(client)?;
        let (outgoing, upload) = self.outgoing(request, client, trusted)?;

        let response = tokio::select! {
            result = self.client.request(outgoing) => result.map_err(|error| {
                self.failure(client, upload.fault(), error.is_connect())
            })?,
            () = upload.upstream_silent_for(self.response_timeout) => {
                return Err(self.upstream_failure(
                    StatusCode::GATEWAY_TIMEOUT,
                    "The service took too long to answer.\n",
                    "no answer within the response timeout",
                ));
            }
        };
        self.incoming(response, lease)
    }

    fn admit(&self, client: IpAddr) -> Result<Lease, Refusal> {
        let too_many = |outcome, message, delay, ban: Option<NewBan>| {
            self.announce(ban);
            let refusal = Refusal::new(outcome, StatusCode::TOO_MANY_REQUESTS, message);
            match ban {
                Some(ban) => refusal.retry_after(ban.duration).closing(),
                None => refusal.retry_after(delay),
            }
        };
        match self.guard.admit(client, Instant::now()) {
            Verdict::Admitted(lease) => Ok(lease),
            Verdict::Denied => Err(Refusal::new(
                Outcome::Denied,
                StatusCode::FORBIDDEN,
                "Access from this address is not allowed.\n",
            )
            .closing()),
            Verdict::Banned { remaining } => Err(Refusal::new(
                Outcome::Banned,
                StatusCode::FORBIDDEN,
                "This address is temporarily banned.\n",
            )
            .retry_after(remaining)
            .closing()),
            Verdict::Overloaded => Err(Refusal::new(
                Outcome::Overloaded,
                StatusCode::SERVICE_UNAVAILABLE,
                "The service is at capacity.\n",
            )
            .retry_after(Duration::from_secs(1))),
            Verdict::Crowded { ban } => Err(too_many(
                Outcome::Crowded,
                "Too many requests at the same time.\n",
                Duration::from_secs(1),
                ban,
            )),
            Verdict::RateLimited { retry_after, ban } => Err(too_many(
                Outcome::RateLimited,
                "Too many requests.\n",
                retry_after,
                ban,
            )),
        }
    }

    fn outgoing(
        &self,
        request: Request<Incoming>,
        client: IpAddr,
        trusted: bool,
    ) -> Result<(Request<RequestBody>, Arc<Upload>), Refusal> {
        let (mut parts, body) = request.into_parts();
        let hosts = parts.headers.get_all(HOST).iter().count();
        if parts.method == Method::CONNECT
            || hosts > 1
            || (hosts == 0 && parts.version == Version::HTTP_11)
        {
            return Err(bad_request());
        }
        if body
            .size_hint()
            .exact()
            .is_some_and(|size| size > self.max_body_bytes)
        {
            return Err(self.body_refusal(client, BodyFault::TooLarge));
        }
        if let Some(authority) = parts.uri.authority() {
            let host = HeaderValue::from_str(authority.as_str()).map_err(|_| bad_request())?;
            parts.headers.insert(HOST, host);
        }
        let target = parts
            .uri
            .path_and_query()
            .cloned()
            .unwrap_or(PathAndQuery::from_static("/"));
        parts.uri = Uri::builder()
            .scheme("http")
            .authority(self.authority.as_str())
            .path_and_query(target)
            .build()
            .map_err(|_| bad_request())?;
        parts.version = Version::HTTP_11;
        headers::prepare_for_upstream(&mut parts.headers, client, trusted);

        let upload = Upload::new();
        let body = RequestBody::new(
            body,
            self.pace,
            self.max_body_bytes,
            Arc::clone(&upload),
            Arc::clone(&self.metrics),
        );
        Ok((Request::from_parts(parts, body), upload))
    }

    fn incoming(
        &self,
        response: Response<Incoming>,
        lease: Lease,
    ) -> Result<Response<ResponseStream>, Refusal> {
        if response.status() == StatusCode::SWITCHING_PROTOCOLS {
            return Err(self.upstream_failure(
                StatusCode::BAD_GATEWAY,
                "The service sent an answer that cannot be forwarded.\n",
                "unexpected protocol switch",
            ));
        }
        let (mut parts, body) = response.into_parts();
        headers::strip_hop_by_hop(&mut parts.headers);
        parts.version = Version::HTTP_11;
        let body = ResponseBody::new(body, self.response_idle, Arc::clone(&self.metrics), lease);
        Ok(Response::from_parts(parts, body.boxed_unsync()))
    }

    fn failure(&self, client: IpAddr, fault: Option<BodyFault>, connecting: bool) -> Refusal {
        match fault {
            Some(fault) => self.body_refusal(client, fault),
            None => self.upstream_failure(
                StatusCode::BAD_GATEWAY,
                "The service is not reachable.\n",
                if connecting {
                    "cannot connect to the upstream"
                } else {
                    "the exchange with the upstream broke off"
                },
            ),
        }
    }

    fn body_refusal(&self, client: IpAddr, fault: BodyFault) -> Refusal {
        match fault {
            BodyFault::TooSlow => {
                self.incidents.record(
                    IncidentKind::SlowBody,
                    Some(self.guard.key(client)),
                    fault.to_string(),
                );
                self.announce(self.guard.report_slow(client, Instant::now()));
                Refusal::new(
                    Outcome::SlowBody,
                    StatusCode::REQUEST_TIMEOUT,
                    "The request body arrived too slowly.\n",
                )
            }
            BodyFault::TooLarge => Refusal::new(
                Outcome::BodyTooLarge,
                StatusCode::PAYLOAD_TOO_LARGE,
                "The request body is too large.\n",
            ),
        }
        .closing()
    }

    fn upstream_failure(
        &self,
        status: StatusCode,
        message: &'static str,
        detail: &'static str,
    ) -> Refusal {
        self.incidents
            .record(IncidentKind::UpstreamFailed, None, detail.into());
        Refusal::new(Outcome::UpstreamFailed, status, message)
    }
}

fn bad_request() -> Refusal {
    Refusal::new(
        Outcome::BadRequest,
        StatusCode::BAD_REQUEST,
        "The request is not valid.\n",
    )
    .closing()
}
