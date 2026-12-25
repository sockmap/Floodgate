use bytes::Bytes;
use floodgate::{Config, Server};
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, StatusCode, body::Incoming, header::HOST, service::service_fn};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    error::Error,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

const CONNECTIONS: usize = 32;
const RUN: Duration = Duration::from_secs(4);
const UPSTREAM: &str = "127.0.0.1:41010";
const OPEN_GATE: &str = "127.0.0.1:41011";
const CLOSED_GATE: &str = "127.0.0.1:41012";

type Failure = Box<dyn Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let listener = TcpListener::bind(UPSTREAM).await?;
    tokio::spawn(serve_upstream(listener));
    start_gate(OPEN_GATE, "requests_per_second = 1e9\nburst = 4000000000").await?;
    start_gate(CLOSED_GATE, "requests_per_second = 0.01\nburst = 1").await?;

    println!(
        "{CONNECTIONS} connections, {} s per run, 1 KiB answers",
        RUN.as_secs()
    );
    println!("{:<22}{:>12}{:>12}{:>12}", "", "requests/s", "p50", "p99");
    measure("upstream directly", UPSTREAM, StatusCode::OK).await?;
    measure("through floodgate", OPEN_GATE, StatusCode::OK).await?;
    measure(
        "refused with 429",
        CLOSED_GATE,
        StatusCode::TOO_MANY_REQUESTS,
    )
    .await
}

async fn start_gate(listen: &str, limits: &str) -> Result<(), Failure> {
    let text = format!(
        "server.listen = \"{listen}\"\nupstream.url = \"http://{UPSTREAM}\"\nadmin.enabled = false\nlog.incidents = false\nbans.enabled = false\n[limits]\nconcurrent_requests = 1000\n{limits}"
    );
    let server = Server::bind(Config::parse(&text)?).await?;
    tokio::spawn(server.run(std::future::pending()));
    Ok(())
}

async fn serve_upstream(listener: TcpListener) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let answer = service_fn(|_: Request<Incoming>| async {
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(&[b'x'; 1024]))))
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), answer)
                .await;
        });
    }
}

async fn measure(name: &str, target: &str, expected: StatusCode) -> Result<(), Failure> {
    let target: SocketAddr = target.parse()?;
    let mut workers = JoinSet::new();
    for _ in 0..CONNECTIONS {
        workers.spawn(work(target));
    }
    let mut times = Vec::new();
    let mut unexpected = 0;
    while let Some(result) = workers.join_next().await {
        for (status, time) in result?? {
            unexpected += usize::from(status != expected);
            times.push(time);
        }
    }
    if unexpected > 1 {
        return Err(format!("{name}: {unexpected} answers were not {expected}").into());
    }
    times.sort_unstable();
    let rate = times.len() as f64 / RUN.as_secs_f64();
    let percentile = |share: f64| times[((times.len() - 1) as f64 * share) as usize];
    println!(
        "{name:<22}{rate:>12.0}{:>9} us{:>9} us",
        percentile(0.5).as_micros(),
        percentile(0.99).as_micros()
    );
    Ok(())
}

async fn work(target: SocketAddr) -> Result<Vec<(StatusCode, Duration)>, Failure> {
    let stream = TcpStream::connect(target).await?;
    stream.set_nodelay(true)?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let mut results = Vec::new();
    let end = Instant::now() + RUN;
    while Instant::now() < end {
        let request = Request::get("/")
            .header(HOST, "bench")
            .body(Full::<Bytes>::default())?;
        let started = Instant::now();
        sender.ready().await?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        response.into_body().collect().await?;
        results.push((status, started.elapsed()));
    }
    Ok(results)
}
