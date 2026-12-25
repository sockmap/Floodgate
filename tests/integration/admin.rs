use crate::support::{Client, Rig, full};
use hyper::{Request, StatusCode, header::HOST};
use serde_json::json;

const VISITOR: &str = "127.0.0.2";

#[tokio::test]
async fn bans_can_be_set_and_lifted() {
    let rig = Rig::start("").await;
    let set = rig
        .command("/api/bans", json!({ "address": VISITOR, "seconds": 60 }))
        .await;
    assert_eq!(set.status, StatusCode::CREATED);
    let refused = rig.get(VISITOR, "/").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.headers.contains_key("retry-after"));

    let snapshot = rig.snapshot().await;
    assert_eq!(snapshot["bans"][0]["reason"], "manual");
    assert_eq!(snapshot["incidents"][0]["kind"], "banned_by_hand");

    let lift = json!({ "address": VISITOR });
    assert_eq!(
        rig.command("/api/bans/lift", lift.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(
        rig.command("/api/bans/lift", lift).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(rig.get(VISITOR, "/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn ipv6_networks_are_banned_as_one_client() {
    let rig = Rig::start("").await;
    let set = rig
        .command(
            "/api/bans",
            json!({ "address": "2001:db8::5", "seconds": 60 }),
        )
        .await;
    assert_eq!(set.json()["client"], "2001:db8::/64");
    let lift = rig
        .command("/api/bans/lift", json!({ "address": "2001:db8::/64" }))
        .await;
    assert_eq!(lift.status, StatusCode::OK);
}

#[tokio::test]
async fn bad_commands_are_explained() {
    let rig = Rig::start("access.allow = [\"10.0.0.0/8\"]").await;
    let cases = [
        (json!({ "address": "10.0.0.1", "seconds": 60 }), 422),
        (json!({ "address": "nonsense", "seconds": 60 }), 422),
        (json!({ "address": "192.0.2.0/24", "seconds": 60 }), 422),
        (json!({ "address": "192.0.2.1", "seconds": 0 }), 422),
        (json!({ "address": "192.0.2.1", "seconds": u64::MAX }), 422),
        (json!({ "address": "192.0.2.1", "seconds": -1 }), 400),
        (json!({ "address": "192.0.2.1" }), 400),
        (
            json!({ "address": "192.0.2.1", "seconds": 60, "extra": 1 }),
            400,
        ),
        (json!({ "address": "x".repeat(10_000), "seconds": 60 }), 413),
    ];
    for (command, status) in cases {
        let reply = rig.command("/api/bans", command.clone()).await;
        assert_eq!(reply.status, status, "{command}");
        assert!(reply.json()["error"].is_string());
    }
}

#[tokio::test]
async fn other_websites_cannot_reach_the_admin_interface() {
    let rig = Rig::start("").await;
    let body = json!({ "address": VISITOR, "seconds": 60 }).to_string();
    let host = rig.admin.to_string();
    let attempts = [
        ("evil.test", "application/json", "http://evil.test", 403),
        (host.as_str(), "application/json", "http://evil.test", 403),
        (host.as_str(), "application/json", "null", 403),
        (host.as_str(), "text/plain", "http://evil.test", 415),
    ];
    for (host, content_type, origin, status) in attempts {
        let request = Request::post("/api/bans")
            .header(HOST, host)
            .header("content-type", content_type)
            .header("origin", origin)
            .body(full(body.clone()))
            .unwrap();
        let mut client = Client::connect("127.0.0.1", rig.admin).await;
        assert_eq!(client.send(request).await.status, status);
    }
    assert_eq!(rig.snapshot().await["occupancy"]["active_bans"], 0);
}

#[tokio::test]
async fn metrics_are_served_in_the_prometheus_format() {
    let rig = Rig::start("").await;
    rig.get(VISITOR, "/").await;
    let mut client = Client::connect("127.0.0.1", rig.admin).await;
    let text = client.get("/metrics", &[]).await.text();
    assert!(text.contains("floodgate_requests_total{outcome=\"forwarded\"} 1\n"));
    assert!(text.contains("# TYPE floodgate_tracked_clients gauge\nfloodgate_tracked_clients 1\n"));
}

#[tokio::test]
async fn unknown_paths_and_methods_are_refused() {
    let rig = Rig::start("").await;
    let mut client = Client::connect("127.0.0.1", rig.admin).await;
    let missing = client.get("/../Cargo.toml", &[]).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let request = Request::delete("/api/bans")
        .header(HOST, "localhost")
        .body(full(""))
        .unwrap();
    let reply = client.send(request).await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply.headers["allow"], "POST");
}
