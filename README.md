<img src="brand/wordmark.svg" alt="Floodgate. Hold the surge, pass the stream." width="360">

Floodgate is an HTTP reverse proxy for one small web service. It limits what each client may do, cuts off clients that are slow on purpose, and bans the ones that keep pushing. A dashboard on localhost shows what passes and what does not.

![Dashboard during a small local flood](docs/dashboard.png)

## What it cannot do

Floodgate works on HTTP requests, after a connection has reached your machine.

- **It does not stop volumetric attacks.** SYN floods, UDP floods and anything that fills your network link are over before Floodgate sees them. You need your hosting provider or a scrubbing service for that.
- **A large botnet can stay under every per-client limit.** The global caps then keep memory and upstream load bounded, but real visitors are turned away along with the bots.
- People behind one shared IPv4 address (an office, a mobile carrier) share one allowance. Raise the limits or use the allow list if that hurts.

It also has no TLS, HTTP/2 or WebSocket support. Put a TLS terminator in front and list it in `trusted_proxies`.

## Build and run

You need Rust and, for the dashboard, Node. Floodgate was built and tested on Windows 11 with Rust 1.101 and Node 26; other systems are untested. The dashboard is compiled into the binary, so build it first. Without it, the proxy and the API still work.

```sh
cd dashboard
npm ci
npm run build
cd ..
cargo build --release
```

Write a `floodgate.toml`. Only the upstream is required:

```toml
[upstream]
url = "http://127.0.0.1:3000"
```

```console
$ ./target/release/floodgate check
floodgate.toml is valid
$ ./target/release/floodgate run
floodgate is guarding http://127.0.0.1:3000 on http://0.0.0.0:8080
dashboard on http://127.0.0.1:9090
```

`check` reports every mistake at once and exits with status 1:

```console
$ ./target/release/floodgate check --config bad.toml
floodgate: the configuration is not valid
  - upstream.url must start with http://
  - limits.burst must be at least 1
  - admin.listen must be a loopback address such as 127.0.0.1:9090
```

[`floodgate.example.toml`](floodgate.example.toml) lists every setting with its default. Misspelled keys are errors. Changes need a restart.

## What happens to a request

| Check | Answer | Settings |
| --- | --- | --- |
| Too many connections, in total or from one address | connection closed | `server.max_connections`, `server.max_connections_per_peer` |
| On the deny list | connection closed, or 403 behind a trusted proxy | `access.deny` |
| Banned | 403 with `Retry-After`, or connection closed | `bans.drop_connections` |
| Too much in flight overall | 503 | `server.max_in_flight` |
| Too many at once from one client | 429 | `limits.concurrent_requests` |
| Token bucket empty | 429 with `Retry-After` | `limits.requests_per_second`, `limits.burst` |
| Body too large | 413 | `limits.max_body_bytes` |
| Headers not complete in time | connection closed | `timeouts.headers` |
| Body pauses or drips | 408 | `timeouts.body_idle`, `timeouts.body_grace`, `timeouts.min_body_rate` |
| Client stops reading the answer | connection closed | `timeouts.write_stall` |

- **Bodies are streamed** in both directions. Time spent waiting for the upstream never counts against the client.
- **Strikes.** Every 429 and every slow client is one strike. `bans.strikes` strikes within `bans.window` cause a ban. Each further ban lasts `bans.factor` times longer, up to `bans.longest`, until the client has behaved for `bans.forget_after`.
- **The allow list** skips the per-client limits and bans, but not the global caps. The deny list wins over it.
- **IPv6** clients are counted per /64 network (`limits.ipv6_prefix`), because one customer usually owns a whole /64.
- **Memory is bounded.** At most `limits.max_tracked_clients` clients are remembered and the least recently seen is dropped first. Bans and running requests are kept apart, so filling the table with new addresses does not lift a ban or reset a concurrency cap. It can reset a token bucket. When the ban table is full, the ban closest to its end makes room.
- Bans and counters live in memory and are gone after a restart.

### Client addresses

`X-Forwarded-For` is ignored unless the connection comes from an address in `server.trusted_proxies`. If it does, Floodgate reads the header from right to left and takes the first address that is not a trusted proxy, so anything a client put in front has no effect.

The upstream receives fresh `X-Forwarded-For`, `X-Real-IP`, `X-Forwarded-Proto` and `X-Forwarded-Host` headers. Incoming copies are removed, including spellings such as `X_Forwarded_For` that some application servers treat as the same header.

## Admin interface

It only binds to a loopback address, only answers requests addressed to localhost, and refuses commands from other origins. It has no login: every local user of the machine can use it. For remote access, use an SSH tunnel.

| Request | Purpose |
| --- | --- |
| `GET /` | dashboard |
| `GET /api/snapshot` | everything the dashboard shows, as JSON |
| `POST /api/bans` | `{"address": "203.0.113.7", "seconds": 3600}` |
| `POST /api/bans/lift` | `{"address": "203.0.113.7"}` |
| `GET /metrics` | Prometheus text format |
| `GET /healthz` | `ok` |

With `log.incidents = true`, bans, slow clients and upstream trouble are also written to standard output as JSON lines.

## Test

```sh
cargo test
cd dashboard
npm test
npm run lint
```

The integration tests start a real proxy and upstream on 127.0.0.1, ports 41020 to 41099. They check, among other things, that:

- a bounded flood of 2,000 requests gets no more than its allowance while a second client loses nothing
- dripped headers, dripped bodies and clients that stop reading are cut off, while a steady slow upload finishes
- rotating forged `X-Forwarded-For` values gains nothing
- 1,000 distinct clients never occupy more than the configured 50 places

They use several addresses in 127.0.0.0/8.

`npm run e2e` drives the dashboard in Microsoft Edge against the release binary, with a short local flood. It uses ports 41000 to 41002.

## Measured

`cargo run --release --example measure`, on a Windows 11 desktop with 24 cores that was running other work at the same time. Load generator, proxy and upstream share one process, so read these as a rough comparison, not a capacity figure.

```
32 connections, 4 s per run, 1 KiB answers
                        requests/s         p50         p99
upstream directly            64165      389 us     1948 us
through floodgate            14060     1978 us     6911 us
refused with 429             27018      997 us     4032 us
```

A second run gave 12,026 requests per second through Floodgate and 27,710 refusals. Refusing is cheaper than forwarding, but not free.

## License

MIT
