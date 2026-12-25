use crate::support::Rig;
use hyper::StatusCode;
use serde_json::json;

const PROXY: &str = "127.0.0.1";
const STRANGER: &str = "127.0.0.2";
const TIGHT: &str = "limits.burst = 3\nlimits.requests_per_second = 0.01";

#[tokio::test]
async fn forged_headers_neither_reach_the_upstream_nor_change_the_client() {
    let rig = Rig::start(TIGHT).await;
    let mut client = rig.connect(STRANGER).await;
    let forged = [
        ("x-forwarded-for", "8.8.8.8"),
        ("x-real-ip", "8.8.8.8"),
        ("x_forwarded_for", "8.8.8.8"),
        ("forwarded", "for=8.8.8.8"),
        ("x-forwarded-proto", "https"),
    ];
    let reply = client.get("/", &forged).await;
    assert_eq!(reply.seen_header("x-forwarded-for"), json!([STRANGER]));
    assert_eq!(reply.seen_header("x-real-ip"), json!([STRANGER]));
    assert_eq!(reply.seen_header("x-forwarded-proto"), json!(["http"]));
    assert!(!reply.text().contains("8.8.8.8"));
}

#[tokio::test]
async fn rotating_forged_addresses_does_not_evade_the_limit() {
    let rig = Rig::start(TIGHT).await;
    let mut client = rig.connect(STRANGER).await;
    let mut passed = 0;
    for index in 0..40 {
        let forged = format!("203.0.113.{index}");
        let reply = client.get("/", &[("x-forwarded-for", &forged)]).await;
        passed += usize::from(reply.status == StatusCode::OK);
    }
    assert_eq!(passed, 3);
    let clients = rig.snapshot().await["clients"].clone();
    assert_eq!(clients.as_array().unwrap().len(), 1);
    assert_eq!(clients[0]["client"], STRANGER);
}

#[tokio::test]
async fn clients_behind_a_trusted_proxy_are_told_apart() {
    let rig = Rig::start(&format!("server.trusted_proxies = [\"{PROXY}\"]\n{TIGHT}")).await;
    let mut proxy = rig.connect(PROXY).await;
    for _ in 0..10 {
        proxy.get("/", &[("x-forwarded-for", "203.0.113.1")]).await;
    }
    let noisy = proxy.get("/", &[("x-forwarded-for", "203.0.113.1")]).await;
    assert_eq!(noisy.status, StatusCode::TOO_MANY_REQUESTS);
    let calm = proxy
        .get(
            "/",
            &[
                ("x-forwarded-for", "203.0.113.2"),
                ("x-forwarded-proto", "https"),
            ],
        )
        .await;
    assert_eq!(calm.status, StatusCode::OK);
    assert_eq!(calm.seen_header("x-forwarded-for"), json!(["203.0.113.2"]));
    assert_eq!(calm.seen_header("x-forwarded-proto"), json!(["https"]));
}

#[tokio::test]
async fn forged_hops_in_front_of_the_trusted_one_are_ignored() {
    let rig = Rig::start(&format!("server.trusted_proxies = [\"{PROXY}\"]\n{TIGHT}")).await;
    let mut proxy = rig.connect(PROXY).await;
    let mut passed = 0;
    for index in 0..20 {
        let chain = format!("8.8.8.{index}, 203.0.113.1");
        let reply = proxy.get("/", &[("x-forwarded-for", &chain)]).await;
        passed += usize::from(reply.status == StatusCode::OK);
    }
    assert_eq!(passed, 3);
}

#[tokio::test]
async fn memory_for_clients_stays_bounded() {
    let rig = Rig::start(&format!(
        "server.trusted_proxies = [\"{PROXY}\"]\nlimits.max_tracked_clients = 50"
    ))
    .await;
    let mut proxy = rig.connect(PROXY).await;
    for index in 0..1000_u32 {
        let [_, _, high, low] = index.to_be_bytes();
        let client = format!("198.18.{high}.{low}");
        let reply = proxy.get("/", &[("x-forwarded-for", &client)]).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    assert_eq!(rig.snapshot().await["occupancy"]["tracked_clients"], 50);
}
