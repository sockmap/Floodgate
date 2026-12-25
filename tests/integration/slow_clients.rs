use crate::support::{Rig, read_to_close};
use http_body_util::Channel;
use hyper::StatusCode;
use std::{
    convert::Infallible,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, time::sleep};

const SLOW: &str = "127.0.0.2";
const VISITOR: &str = "127.0.0.3";

#[tokio::test]
async fn dripping_headers_are_cut_off() {
    let rig = Rig::start("timeouts.headers = \"400ms\"").await;
    let stream = rig.dial(SLOW).await;
    let (mut reader, mut writer) = stream.into_split();
    let started = Instant::now();
    let drip = tokio::spawn(async move {
        let _ = writer
            .write_all(b"GET / HTTP/1.1\r\nHost: a\r\nX-Slow: ")
            .await;
        while writer.write_all(b"x").await.is_ok() {
            sleep(Duration::from_millis(50)).await;
        }
    });
    let mut answer = Vec::new();
    let closed = tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut answer);
    let _ = tokio::time::timeout(Duration::from_secs(5), closed)
        .await
        .expect("the connection stayed open");
    assert!(started.elapsed() >= Duration::from_millis(350));
    drip.abort();

    let snapshot = rig
        .until("the incident", |s| s["totals"]["slow_headers"] == 1)
        .await;
    assert_eq!(snapshot["totals"]["forwarded"], 0);
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn quiet_connections_close_without_a_strike() {
    let rig = Rig::start("timeouts.headers = \"300ms\"").await;
    let mut unused = rig.dial(SLOW).await;
    let mut reused = rig.dial(SLOW).await;
    reused
        .write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n")
        .await
        .unwrap();
    read_to_close(&mut unused).await;
    assert!(read_to_close(&mut reused).await.starts_with("HTTP/1.1 200"));
    let snapshot = rig
        .until("both to close", |s| s["totals"]["connections_open"] == 0)
        .await;
    assert_eq!(snapshot["totals"]["slow_headers"], 0);
}

#[tokio::test]
async fn a_body_that_stops_arriving_gives_408() {
    let rig = Rig::start("timeouts.body_idle = \"300ms\"").await;
    let mut stream = rig.dial(SLOW).await;
    stream
        .write_all(b"POST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: 1000\r\n\r\npartial")
        .await
        .unwrap();
    let answer = read_to_close(&mut stream).await;
    assert!(answer.starts_with("HTTP/1.1 408"), "{answer}");
    let snapshot = rig.snapshot().await;
    assert_eq!(snapshot["totals"]["slow_body"], 1);
    assert_eq!(snapshot["occupancy"]["in_flight"], 0);
}

#[tokio::test]
async fn a_dripping_body_is_cut_off_although_it_is_never_idle() {
    let rig = Rig::start(
        "timeouts.body_idle = \"5s\"\ntimeouts.body_grace = \"400ms\"\ntimeouts.min_body_rate = 1000",
    )
    .await;
    let (mut sender, body) = Channel::<_, Infallible>::new(1);
    let drip = tokio::spawn(async move {
        while sender.send_data("x".into()).await.is_ok() {
            sleep(Duration::from_millis(30)).await;
        }
    });
    let started = Instant::now();
    let reply = rig.connect(SLOW).await.post("/upload", body).await;
    assert_eq!(reply.status, StatusCode::REQUEST_TIMEOUT);
    assert!(started.elapsed() < Duration::from_secs(3));
    drip.abort();
}

#[tokio::test]
async fn a_steady_upload_may_outlast_every_timeout() {
    let rig = Rig::start(
        "timeouts.body_idle = \"500ms\"\ntimeouts.body_grace = \"300ms\"\ntimeouts.min_body_rate = 1000\nupstream.response_timeout = \"400ms\"",
    )
    .await;
    let (mut sender, body) = Channel::<_, Infallible>::new(1);
    tokio::spawn(async move {
        for _ in 0..30 {
            let _ = sender.send_data(vec![0; 500].into()).await;
            sleep(Duration::from_millis(50)).await;
        }
    });
    let started = Instant::now();
    let reply = rig.connect(VISITOR).await.post("/upload", body).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.text(), "15000");
    assert!(started.elapsed() > Duration::from_secs(1));
}

#[tokio::test]
async fn a_client_that_stops_reading_is_cut_off() {
    let rig = Rig::start("timeouts.write_stall = \"400ms\"").await;
    let mut stream = rig.dial(SLOW).await;
    stream
        .write_all(b"GET /endless HTTP/1.1\r\nHost: a\r\n\r\n")
        .await
        .unwrap();
    let snapshot = rig
        .until("the reader to be cut off", |s| {
            s["totals"]["slow_readers"] == 1
        })
        .await;
    assert_eq!(snapshot["occupancy"]["in_flight"], 0);
    drop(stream);
}

#[tokio::test]
async fn slow_connections_add_up_to_a_ban() {
    let rig = Rig::start("timeouts.headers = \"200ms\"\nbans.strikes = 5").await;
    let mut streams = Vec::new();
    for _ in 0..5 {
        let mut stream = rig.dial(SLOW).await;
        stream.write_all(b"GET / HTTP/1.1\r\nHo").await.unwrap();
        streams.push(stream);
    }
    let snapshot = rig
        .until("the ban", |s| s["occupancy"]["active_bans"] == 1)
        .await;
    assert_eq!(snapshot["bans"][0]["client"], SLOW);
    assert_eq!(rig.get(SLOW, "/").await.status, StatusCode::FORBIDDEN);
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);
}
