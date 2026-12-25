use crate::support::{Rig, within};
use hyper::StatusCode;
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, task::JoinSet, time::sleep};

const FLOODER: &str = "127.0.0.2";
const VISITOR: &str = "127.0.0.3";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_is_limited_while_a_visitor_gets_through() {
    const CONNECTIONS: usize = 8;
    const REQUESTS: usize = 250;
    let rig =
        Rig::start("limits.requests_per_second = 20\nlimits.burst = 20\nbans.enabled = false")
            .await;

    let started = Instant::now();
    let mut flood = JoinSet::new();
    for _ in 0..CONNECTIONS {
        let mut client = rig.connect(FLOODER).await;
        flood.spawn(async move {
            let mut passed = 0;
            for _ in 0..REQUESTS {
                let reply = client.get("/", &[]).await;
                match reply.status {
                    StatusCode::OK => passed += 1,
                    StatusCode::TOO_MANY_REQUESTS => {
                        assert!(reply.headers.contains_key("retry-after"));
                    }
                    other => panic!("unexpected {other}"),
                }
            }
            passed
        });
    }

    let mut visitor = rig.connect(VISITOR).await;
    for _ in 0..15 {
        assert_eq!(visitor.get("/", &[]).await.status, StatusCode::OK);
        sleep(Duration::from_millis(10)).await;
    }

    let passed: usize = flood.join_all().await.into_iter().sum();
    let allowance = 20.0 + 20.0 * started.elapsed().as_secs_f64() + 1.0;
    assert!(
        passed >= 20 && (passed as f64) <= allowance,
        "{passed} passed, {allowance} allowed"
    );
    assert_eq!(rig.upstream.requests.load(SeqCst), passed + 15);

    let totals = rig.snapshot().await["totals"].clone();
    assert_eq!(totals["forwarded"], passed + 15);
    assert_eq!(totals["rate_limited"], CONNECTIONS * REQUESTS - passed);
}

#[tokio::test]
async fn repeat_offenders_are_banned_for_longer_each_time() {
    let rig = Rig::start(
        "limits.burst = 1\nlimits.requests_per_second = 1\nbans.strikes = 3\nbans.first = \"1s\"\nbans.factor = 3",
    )
    .await;

    for expected in ["1", "3"] {
        let mut statuses = Vec::new();
        let ban = loop {
            let reply = rig.get(FLOODER, "/").await;
            statuses.push(reply.status);
            if reply
                .headers
                .get("connection")
                .is_some_and(|value| value == "close")
            {
                break reply;
            }
            assert!(statuses.len() < 10, "{statuses:?}");
        };
        assert_eq!(ban.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(ban.headers["retry-after"], expected);

        let refused = rig.get(FLOODER, "/").await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);

        within("the ban to end", async {
            while rig.get(FLOODER, "/").await.status == StatusCode::FORBIDDEN {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
    }
}

#[tokio::test]
async fn banned_connections_can_be_dropped_without_an_answer() {
    let rig = Rig::start("bans.drop_connections = true").await;
    let body = serde_json::json!({ "address": FLOODER, "seconds": 60 });
    rig.command("/api/bans", body).await;
    let mut stream = rig.dial(FLOODER).await;
    let mut buffer = [0; 1];
    let read = within("the drop", stream.read(&mut buffer)).await;
    assert!(matches!(read, Ok(0) | Err(_)));
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn simultaneous_requests_are_capped_per_client() {
    let rig = Rig::start("limits.concurrent_requests = 2").await;
    let mut held = JoinSet::new();
    for _ in 0..2 {
        let mut client = rig.connect(FLOODER).await;
        held.spawn(async move { client.get("/hold", &[]).await.status });
    }
    rig.until("both requests to start", |s| {
        s["occupancy"]["in_flight"] == 2
    })
    .await;

    assert_eq!(
        rig.get(FLOODER, "/").await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);

    rig.until("both to reach the upstream", |_| {
        rig.upstream.requests.load(SeqCst) == 3
    })
    .await;
    rig.upstream.release.notify_waiters();
    assert_eq!(held.join_all().await, [StatusCode::OK; 2]);
    assert_eq!(rig.get(FLOODER, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_whole_service_is_capped() {
    let rig = Rig::start("server.max_in_flight = 1").await;
    let mut client = rig.connect(FLOODER).await;
    let held = tokio::spawn(async move { client.get("/hold", &[]).await.status });
    rig.until("the request to start", |s| s["occupancy"]["in_flight"] == 1)
        .await;
    let reply = rig.get(VISITOR, "/").await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    rig.upstream.release.notify_one();
    assert_eq!(held.await.unwrap(), StatusCode::OK);
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn idle_connections_are_capped_per_address() {
    let rig = Rig::start("server.max_connections_per_peer = 5").await;
    let mut kept = Vec::new();
    for _ in 0..20 {
        kept.push(rig.dial(FLOODER).await);
    }
    let snapshot = rig
        .until("the surplus to be refused", |s| {
            s["totals"]["connections_refused"] == 15
        })
        .await;
    assert_eq!(snapshot["totals"]["connections_open"], 5);
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);

    drop(kept);
    rig.until("the slots to be freed", |s| {
        s["totals"]["connections_open"] == 0
    })
    .await;
    assert_eq!(rig.get(FLOODER, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn listed_addresses_are_exempt_or_shut_out() {
    let rig = Rig::start(
        "limits.burst = 1\nlimits.requests_per_second = 0.01\naccess.allow = [\"127.0.0.3\"]\naccess.deny = [\"127.0.0.2\"]",
    )
    .await;
    let mut visitor = rig.connect(VISITOR).await;
    for _ in 0..50 {
        assert_eq!(visitor.get("/", &[]).await.status, StatusCode::OK);
    }
    let mut stream = rig.dial(FLOODER).await;
    let mut buffer = [0; 1];
    let read = within("the drop", stream.read(&mut buffer)).await;
    assert!(matches!(read, Ok(0) | Err(_)));
}
