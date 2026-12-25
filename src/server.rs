use crate::{
    admin::Admin,
    client::ClientKey,
    config::{Config, ConfigError},
    guard::Guard,
    incidents::{IncidentKind, Incidents},
    metrics::Metrics,
    proxy::Proxy,
    stream::{ClientStream, ConnectionState},
};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::graceful::GracefulShutdown,
};
use std::{
    collections::HashMap,
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use thiserror::Error;
use tokio::{
    net::{TcpListener, TcpStream},
    time::{MissedTickBehavior, interval, sleep, timeout},
};

const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub enum StartError {
    #[error("cannot listen on {address}: {source}")]
    Listen {
        address: SocketAddr,
        source: io::Error,
    },
    #[error(transparent)]
    Config(#[from] ConfigError),
}

pub struct Server {
    proxy_listener: TcpListener,
    proxy_address: SocketAddr,
    admin_listener: Option<TcpListener>,
    admin_address: Option<SocketAddr>,
    proxy: Arc<Proxy>,
    config: Config,
}

impl Server {
    pub async fn bind(config: Config) -> Result<Self, StartError> {
        let authority = config
            .upstream
            .authority()
            .map_err(|problem| ConfigError::Invalid(vec![problem]))?;
        let (proxy_listener, proxy_address) = listen(config.server.listen).await?;
        let (admin_listener, admin_address) = if config.admin.enabled {
            let (listener, address) = listen(config.admin.listen).await?;
            (Some(listener), Some(address))
        } else {
            (None, None)
        };
        let proxy = Arc::new(Proxy::new(
            &config,
            authority,
            Guard::new(&config),
            Arc::new(Metrics::default()),
            Arc::new(Incidents::new(config.log.incidents)),
        ));
        Ok(Self {
            proxy_listener,
            proxy_address,
            admin_listener,
            admin_address,
            proxy,
            config,
        })
    }

    pub fn proxy_address(&self) -> SocketAddr {
        self.proxy_address
    }

    pub fn admin_address(&self) -> Option<SocketAddr> {
        self.admin_address
    }

    pub async fn run(self, stop: impl Future<Output = ()>) {
        let maintenance = tokio::spawn(maintain(Arc::clone(&self.proxy)));
        let admin = self.admin_listener.map(|listener| {
            let admin = Arc::new(Admin::new(Arc::clone(&self.proxy), self.config.clone()));
            tokio::spawn(admin.run(listener))
        });
        let frontend = Frontend::new(self.proxy, &self.config);
        let graceful = GracefulShutdown::new();
        tokio::select! {
            () = accept_loop(&self.proxy_listener, &frontend, &graceful) => {}
            () = stop => {}
        }
        drop(self.proxy_listener);
        let _ = timeout(self.config.server.shutdown_grace, graceful.shutdown()).await;
        maintenance.abort();
        if let Some(admin) = admin {
            admin.abort();
        }
    }
}

async fn listen(address: SocketAddr) -> Result<(TcpListener, SocketAddr), StartError> {
    let failed = |source| StartError::Listen { address, source };
    let listener = TcpListener::bind(address).await.map_err(failed)?;
    let bound = listener.local_addr().map_err(failed)?;
    Ok((listener, bound))
}

async fn maintain(proxy: Arc<Proxy>) {
    let mut ticks = interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        proxy.metrics.sample();
        proxy.guard.sweep(Instant::now());
    }
}

async fn accept_loop(
    listener: &TcpListener,
    frontend: &Arc<Frontend>,
    graceful: &GracefulShutdown,
) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => frontend.accept(stream, peer.ip().to_canonical(), graceful),
            Err(_) => sleep(ACCEPT_RETRY_DELAY).await,
        }
    }
}

struct Frontend {
    proxy: Arc<Proxy>,
    connections: Mutex<Connections>,
    http: http1::Builder,
    write_stall: Duration,
    drop_banned: bool,
}

struct Connections {
    open: usize,
    per_peer: HashMap<ClientKey, usize>,
    max_open: usize,
    max_per_peer: usize,
}

struct ConnectionSlot {
    frontend: Arc<Frontend>,
    peer: ClientKey,
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.frontend
            .proxy
            .metrics
            .connections_open
            .fetch_sub(1, Relaxed);
        let mut connections = self
            .frontend
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        connections.open -= 1;
        if let Some(count) = connections.per_peer.get_mut(&self.peer) {
            *count -= 1;
            if *count == 0 {
                connections.per_peer.remove(&self.peer);
            }
        }
    }
}

impl Frontend {
    fn new(proxy: Arc<Proxy>, config: &Config) -> Arc<Self> {
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new())
            .header_read_timeout(config.timeouts.headers)
            .max_buf_size(config.limits.max_header_bytes);
        Arc::new(Self {
            proxy,
            connections: Mutex::new(Connections {
                open: 0,
                per_peer: HashMap::new(),
                max_open: config.server.max_connections,
                max_per_peer: config.server.max_connections_per_peer,
            }),
            http,
            write_stall: config.timeouts.write_stall,
            drop_banned: config.bans.drop_connections,
        })
    }

    fn accept(self: &Arc<Self>, stream: TcpStream, peer: IpAddr, graceful: &GracefulShutdown) {
        let Some(slot) = self.claim_slot(peer) else {
            self.proxy.metrics.connections_refused.fetch_add(1, Relaxed);
            return;
        };
        let _ = stream.set_nodelay(true);
        let state = Arc::new(ConnectionState::default());
        let io = ClientStream::new(stream, Arc::clone(&state), self.write_stall);
        let proxy = Arc::clone(&self.proxy);
        let request_state = Arc::clone(&state);
        let service = service_fn(move |request| {
            let proxy = Arc::clone(&proxy);
            let state = Arc::clone(&request_state);
            async move { proxy.handle(request, peer, &state).await }
        });
        let connection = graceful.watch(self.http.serve_connection(TokioIo::new(io), service));
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                slot.frontend.report(peer, &state, &error);
            }
            drop(slot);
        });
    }

    fn claim_slot(self: &Arc<Self>, peer: IpAddr) -> Option<ConnectionSlot> {
        let guard = &self.proxy.guard;
        let trusted = guard.trusts(peer);
        let banned = || self.drop_banned && guard.ban_remaining(peer, Instant::now()).is_some();
        if !trusted && (guard.denied(peer) || banned()) {
            return None;
        }
        let unlimited = trusted || guard.exempt(peer);
        let key = guard.key(peer);
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let from_peer = connections.per_peer.get(&key).copied().unwrap_or(0);
        if connections.open >= connections.max_open
            || (!unlimited && from_peer >= connections.max_per_peer)
        {
            return None;
        }
        connections.open += 1;
        connections.per_peer.insert(key, from_peer + 1);
        let metrics = &self.proxy.metrics;
        metrics.connections_accepted.fetch_add(1, Relaxed);
        metrics.connections_open.fetch_add(1, Relaxed);
        Some(ConnectionSlot {
            frontend: Arc::clone(self),
            peer: key,
        })
    }

    fn report(&self, peer: IpAddr, state: &ConnectionState, error: &hyper::Error) {
        let proxy = &self.proxy;
        let (counter, kind, detail) = if state.write_stalled() {
            (
                &proxy.metrics.slow_readers,
                IncidentKind::SlowReader,
                "stopped reading the response",
            )
        } else if error.is_timeout() && state.received_part_of_a_request() {
            (
                &proxy.metrics.slow_headers,
                IncidentKind::SlowHeaders,
                "did not finish the request headers in time",
            )
        } else {
            return;
        };
        counter.fetch_add(1, Relaxed);
        proxy
            .incidents
            .record(kind, Some(proxy.guard.key(peer)), detail.into());
        proxy.announce(proxy.guard.report_slow(peer, Instant::now()));
    }
}
