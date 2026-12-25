use bytes::Bytes;
use floodgate::{Config, Server, StartError};
use http_body_util::{BodyExt, Channel, Full, combinators::BoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Incoming},
    client::conn::http1::SendRequest,
    header::{CONTENT_TYPE, HOST},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{Notify, oneshot},
    task::JoinHandle,
    time::timeout,
};

const FIRST_PORT: u16 = 41020;
const PORTS: u16 = 80;
pub const CLOSED_PORT: u16 = 41019;
pub const PATIENCE: Duration = Duration::from_secs(10);

static NEXT_PORT: AtomicU16 = AtomicU16::new(0);

fn next_port() -> u16 {
    FIRST_PORT + NEXT_PORT.fetch_add(1, SeqCst) % PORTS
}

pub type TestBody = BoxBody<Bytes, Infallible>;

pub fn full(bytes: impl Into<Bytes>) -> TestBody {
    Full::new(bytes.into()).boxed()
}

#[derive(Default)]
pub struct Upstream {
    pub requests: AtomicUsize,
    pub first_chunk: Notify,
    pub release: Notify,
}

impl Upstream {
    async fn start() -> (Arc<Self>, u16) {
        let (listener, port) = loop {
            let port = next_port();
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                break (listener, port);
            }
        };
        let upstream = Arc::new(Self::default());
        let shared = Arc::clone(&upstream);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let upstream = Arc::clone(&shared);
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let upstream = Arc::clone(&upstream);
                        async move { Ok::<_, Infallible>(upstream.answer(request).await) }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        (upstream, port)
    }

    async fn answer(self: Arc<Self>, request: Request<Incoming>) -> Response<TestBody> {
        self.requests.fetch_add(1, SeqCst);
        match request.uri().path() {
            "/hold" => {
                self.release.notified().await;
                Response::new(full("released"))
            }
            "/stream" => {
                let (mut sender, body) = Channel::new(1);
                tokio::spawn(async move {
                    let _ = sender.send_data("first ".into()).await;
                    self.release.notified().await;
                    let _ = sender.send_data("second".into()).await;
                });
                Response::new(body.boxed())
            }
            "/endless" => {
                let (mut sender, body) = Channel::new(1);
                tokio::spawn(async move {
                    let chunk = Bytes::from(vec![b'x'; 64 * 1024]);
                    while sender.send_data(chunk.clone()).await.is_ok() {}
                });
                Response::new(body.boxed())
            }
            "/upload" => {
                let mut body = request.into_body();
                let mut total = 0;
                while let Some(Ok(frame)) = body.frame().await {
                    total += frame.data_ref().map_or(0, Bytes::len);
                    self.first_chunk.notify_one();
                }
                Response::new(full(total.to_string()))
            }
            _ => describe(request).await,
        }
    }
}

async fn describe(request: Request<Incoming>) -> Response<TestBody> {
    let (parts, body) = request.into_parts();
    let headers: BTreeMap<String, Vec<String>> = parts
        .headers
        .keys()
        .map(|name| {
            let values = parts.headers.get_all(name).iter();
            let values = values.map(|value| String::from_utf8_lossy(value.as_bytes()).into());
            (name.to_string(), values.collect())
        })
        .collect();
    let body = body.collect().await.map(|body| body.to_bytes());
    let description = json!({
        "method": parts.method.as_str(),
        "target": parts.uri.to_string(),
        "headers": headers,
        "body": String::from_utf8_lossy(&body.unwrap_or_default()),
    });
    Response::builder()
        .header("x-upstream", "yes")
        .header("connection", "x-internal")
        .header("x-internal", "secret")
        .body(full(description.to_string()))
        .unwrap()
}

pub struct Rig {
    pub upstream: Arc<Upstream>,
    pub proxy: SocketAddr,
    pub admin: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    pub running: JoinHandle<()>,
}

impl Rig {
    pub async fn start(settings: &str) -> Self {
        let (upstream, port) = Upstream::start().await;
        Self::start_against(upstream, port, settings).await
    }

    pub async fn start_without_upstream(settings: &str) -> Self {
        Self::start_against(Arc::default(), CLOSED_PORT, settings).await
    }

    async fn start_against(upstream: Arc<Upstream>, port: u16, settings: &str) -> Self {
        let server = loop {
            let text = format!(
                "server.listen = \"127.0.0.1:{}\"\nadmin.listen = \"127.0.0.1:{}\"\nupstream.url = \"http://127.0.0.1:{port}\"\nlog.incidents = false\n{settings}",
                next_port(),
                next_port(),
            );
            match Server::bind(Config::parse(&text).unwrap()).await {
                Ok(server) => break server,
                Err(StartError::Listen { .. }) => {}
                Err(error) => panic!("{error}"),
            }
        };
        let proxy = server.proxy_address();
        let admin = server.admin_address().unwrap();
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            upstream,
            proxy,
            admin,
            stop: Some(stop),
            running,
        }
    }

    pub fn stop(&mut self) {
        self.stop.take();
    }

    pub async fn dial(&self, source: &str) -> TcpStream {
        dial(source, self.proxy).await
    }

    pub async fn connect(&self, source: &str) -> Client {
        Client::connect(source, self.proxy).await
    }

    pub async fn get(&self, source: &str, path: &str) -> Reply {
        self.connect(source).await.get(path, &[]).await
    }

    pub async fn snapshot(&self) -> Value {
        let mut client = Client::connect("127.0.0.1", self.admin).await;
        client.get("/api/snapshot", &[]).await.json()
    }

    pub async fn command(&self, path: &str, body: Value) -> Reply {
        let mut client = Client::connect("127.0.0.1", self.admin).await;
        let request = Request::post(path)
            .header(HOST, self.admin.to_string())
            .header(CONTENT_TYPE, "application/json")
            .body(full(body.to_string()))
            .unwrap();
        client.send(request).await
    }

    pub async fn until(&self, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        within(what, async {
            loop {
                let snapshot = self.snapshot().await;
                if check(&snapshot) {
                    return snapshot;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.running.abort();
    }
}

pub async fn within<T>(what: &str, work: impl Future<Output = T>) -> T {
    match timeout(PATIENCE, work).await {
        Ok(value) => value,
        Err(_) => panic!("timed out: {what}"),
    }
}

async fn dial(source: &str, target: SocketAddr) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::new(source.parse().unwrap(), 0))
        .unwrap();
    within("connect", socket.connect(target)).await.unwrap()
}

pub async fn read_to_close(stream: &mut TcpStream) -> String {
    let mut received = Vec::new();
    let mut chunk = [0; 4096];
    within("the connection to close", async {
        while let Ok(size @ 1..) = stream.read(&mut chunk).await {
            received.extend_from_slice(&chunk[..size]);
        }
    })
    .await;
    String::from_utf8_lossy(&received).into_owned()
}

pub struct Client {
    sender: SendRequest<TestBody>,
}

impl Client {
    pub async fn connect(source: &str, target: SocketAddr) -> Self {
        let stream = dial(source, target).await;
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        Self { sender }
    }

    pub async fn get(&mut self, path: &str, headers: &[(&str, &str)]) -> Reply {
        let mut request = Request::get(path).header(HOST, "127.0.0.1");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.send(request.body(full("")).unwrap()).await
    }

    pub async fn post<B>(&mut self, path: &str, body: B) -> Reply
    where
        B: Body<Data = Bytes, Error = Infallible> + Send + Sync + 'static,
    {
        let request = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(HOST, "shop.test");
        self.send(request.body(body.boxed()).unwrap()).await
    }

    pub async fn send(&mut self, request: Request<TestBody>) -> Reply {
        let response = self.open(request).await;
        let (parts, body) = response.into_parts();
        let body = within("the response body", body.collect()).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: body.to_bytes(),
        }
    }

    pub async fn open(&mut self, request: Request<TestBody>) -> Response<Incoming> {
        within("a response", async {
            self.sender.ready().await.unwrap();
            self.sender.send_request(request).await.unwrap()
        })
        .await
    }
}

#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: hyper::HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn seen_header(&self, name: &str) -> Value {
        self.json()["headers"][name].clone()
    }
}
