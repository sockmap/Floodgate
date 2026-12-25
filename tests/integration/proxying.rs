use crate::support::{Rig, full, read_to_close, within};
use http_body_util::{BodyExt, Channel};
use hyper::{Request, StatusCode, header::HOST};
use serde_json::json;
use std::{convert::Infallible, sync::atomic::Ordering::SeqCst, time::Duration};
use tokio::io::AsyncWriteExt;

const HOME: &str = "127.0.0.1";

#[tokio::test]
async fn requests_and_answers_pass_through_unchanged() {
    let rig = Rig::start("").await;
    let request = Request::put("/items/1?sort=a%20b&x=%2F")
        .header(HOST, "shop.test")
        .header("x-custom", "kept")
        .header("connection", "x-hop")
        .header("x-hop", "dropped")
        .body(full("hello"))
        .unwrap();
    let reply = rig.connect(HOME).await.send(request).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers["x-upstream"], "yes");
    assert!(!reply.headers.contains_key("x-internal"));
    let seen = reply.json();
    assert_eq!(seen["method"], "PUT");
    assert_eq!(seen["target"], "/items/1?sort=a%20b&x=%2F");
    assert_eq!(seen["body"], "hello");
    assert_eq!(seen["headers"]["host"], json!(["shop.test"]));
    assert_eq!(seen["headers"]["x-custom"], json!(["kept"]));
    assert!(seen["headers"]["x-hop"].is_null());
}

#[tokio::test]
async fn head_answers_keep_their_length_and_have_no_body() {
    let rig = Rig::start("").await;
    let request = Request::head("/").header(HOST, "a").body(full("")).unwrap();
    let reply = rig.connect(HOME).await.send(request).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.headers.contains_key("content-length"));
    assert!(reply.body.is_empty());
}

#[tokio::test]
async fn response_bodies_are_streamed() {
    let rig = Rig::start("").await;
    let request = Request::get("/stream").header(HOST, "a");
    let mut client = rig.connect(HOME).await;
    let response = client.open(request.body(full("")).unwrap()).await;
    let mut body = response.into_body();

    let first = within("the first chunk", body.frame()).await.unwrap();
    assert_eq!(first.unwrap().into_data().unwrap(), "first ");
    rig.upstream.release.notify_one();
    let rest = within("the rest", body.collect()).await.unwrap().to_bytes();
    assert_eq!(rest, "second");
}

#[tokio::test]
async fn request_bodies_are_streamed() {
    let rig = Rig::start("").await;
    let (mut sender, body) = Channel::<_, Infallible>::new(1);
    let mut client = rig.connect(HOME).await;
    let answer = tokio::spawn(async move { client.post("/upload", body).await });

    sender.send_data("first".into()).await.unwrap();
    within(
        "the upstream to see the first chunk",
        rig.upstream.first_chunk.notified(),
    )
    .await;
    assert!(!answer.is_finished());
    sender.send_data("second".into()).await.unwrap();
    drop(sender);
    assert_eq!(answer.await.unwrap().text(), "11");
}

#[tokio::test]
async fn oversized_bodies_are_refused_with_and_without_a_declared_length() {
    let rig = Rig::start("limits.max_body_bytes = 1000").await;
    let reply = rig
        .connect(HOME)
        .await
        .post("/upload", full(vec![0; 1001]))
        .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(rig.upstream.requests.load(SeqCst), 0);

    let (mut sender, body) = Channel::<_, Infallible>::new(8);
    tokio::spawn(async move {
        for _ in 0..8 {
            let _ = sender.send_data(vec![0; 200].into()).await;
        }
    });
    let reply = rig.connect(HOME).await.post("/upload", body).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);

    let reply = rig
        .connect(HOME)
        .await
        .post("/upload", full(vec![0; 1000]))
        .await;
    assert_eq!(reply.text(), "1000");
}

#[tokio::test]
async fn an_unreachable_upstream_gives_502() {
    let rig = Rig::start_without_upstream("").await;
    let reply = rig.get(HOME, "/").await;
    assert_eq!(reply.status, StatusCode::BAD_GATEWAY);
    let snapshot = rig.snapshot().await;
    assert_eq!(snapshot["totals"]["upstream_failed"], 1);
    assert_eq!(snapshot["occupancy"]["in_flight"], 0);
}

#[tokio::test]
async fn a_silent_upstream_gives_504() {
    let rig = Rig::start("upstream.response_timeout = \"200ms\"").await;
    let reply = rig.get(HOME, "/hold").await;
    assert_eq!(reply.status, StatusCode::GATEWAY_TIMEOUT);
}

#[tokio::test]
async fn ambiguous_and_malformed_requests_never_reach_the_upstream() {
    let rig = Rig::start("").await;
    let requests = [
        "GET / HTTP/1.1\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n",
        "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com\r\n\r\n",
        "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello",
        "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip\r\n\r\nhello",
        "GET / HTTP/1.1\r\nHost : a\r\n\r\n",
        "\u{0}\u{1}\u{2} nonsense\r\n\r\n",
    ];
    for request in requests {
        let mut stream = rig.dial(HOME).await;
        stream.write_all(request.as_bytes()).await.unwrap();
        let answer = read_to_close(&mut stream).await;
        assert!(
            answer.starts_with("HTTP/1.1 400"),
            "{request:?} gave {answer:?}"
        );
    }
    assert_eq!(rig.upstream.requests.load(SeqCst), 0);
}

#[tokio::test]
async fn a_smuggled_second_request_is_not_forwarded() {
    let rig = Rig::start("").await;
    let mut stream = rig.dial(HOME).await;
    let request = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 44\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\nGET /admin HTTP/1.1\r\nHost: a\r\nX: y\r\n\r\n";
    stream.write_all(request.as_bytes()).await.unwrap();
    let answer = read_to_close(&mut stream).await;
    assert!(!answer.contains("/admin"), "{answer}");
    assert!(rig.upstream.requests.load(SeqCst) <= 1);
}

#[tokio::test]
async fn oversized_headers_are_refused() {
    let rig = Rig::start("limits.max_header_bytes = 8192").await;
    let mut stream = rig.dial(HOME).await;
    let filler = "x".repeat(20_000);
    let request = format!("GET / HTTP/1.1\r\nHost: a\r\nX-Filler: {filler}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let answer = read_to_close(&mut stream).await;
    assert!(
        answer.is_empty() || answer.starts_with("HTTP/1.1 431"),
        "{answer}"
    );
    assert_eq!(rig.upstream.requests.load(SeqCst), 0);
}

#[tokio::test]
async fn a_client_that_leaves_frees_its_place() {
    let rig = Rig::start("").await;
    let mut stream = rig.dial(HOME).await;
    stream
        .write_all(b"GET /hold HTTP/1.1\r\nHost: a\r\n\r\n")
        .await
        .unwrap();
    rig.until("the request to start", |s| s["occupancy"]["in_flight"] == 1)
        .await;
    drop(stream);
    let snapshot = rig
        .until("the place to be freed", |s| {
            s["occupancy"]["in_flight"] == 0
        })
        .await;
    assert_eq!(snapshot["totals"]["abandoned"], 1);
}

#[tokio::test]
async fn stopping_lets_running_requests_finish() {
    let mut rig = Rig::start("").await;
    let mut client = rig.connect(HOME).await;
    let answer = tokio::spawn(async move { client.get("/hold", &[]).await });
    rig.until("the request to start", |s| s["occupancy"]["in_flight"] == 1)
        .await;
    rig.stop();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!rig.running.is_finished());
    rig.upstream.release.notify_one();
    assert_eq!(answer.await.unwrap().text(), "released");
    within("the server to stop", &mut rig.running)
        .await
        .unwrap();
}
