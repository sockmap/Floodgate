import type { ReactNode } from "react";
import type { Limits, Totals } from "../lib/api";
import { bytes, count, duration } from "../lib/format";
import { Panel } from "./ui/panel";

function Row({ name, children }: { name: string; children: ReactNode }) {
  return (
    <div className="flex justify-between gap-4 border-t border-line py-1.5 first:border-t-0">
      <dt className="text-soft">{name}</dt>
      <dd className="text-right font-medium break-words tabular-nums">{children}</dd>
    </div>
  );
}

export function TurnedAway({ totals }: { totals: Totals }) {
  return (
    <Panel title="Totals" note="Since Floodgate started" className="lg:col-span-3">
      <dl className="text-sm">
        <Row name="Passed">{count(totals.forwarded)}</Row>
        <Row name="Over the rate">{count(totals.rate_limited)}</Row>
        <Row name="Too many at once">{count(totals.concurrency_limited)}</Row>
        <Row name="Service at capacity">{count(totals.overloaded)}</Row>
        <Row name="Banned">{count(totals.banned)}</Row>
        <Row name="On the deny list">{count(totals.denied)}</Row>
        <Row name="Not valid">{count(totals.bad_request)}</Row>
        <Row name="Body too large">{count(totals.body_too_large)}</Row>
        <Row name="Slow clients cut off">
          {count(totals.slow_headers + totals.slow_body + totals.slow_readers)}
        </Row>
        <Row name="Client left early">{count(totals.abandoned)}</Row>
        <Row name="Upstream failed">{count(totals.upstream_failed)}</Row>
        <Row name="Connections refused">{count(totals.connections_refused)}</Row>
        <Row name="Body bytes in, out">
          {bytes(totals.bytes_received)}, {bytes(totals.bytes_sent)}
        </Row>
      </dl>
    </Panel>
  );
}

export function LimitsInForce({ limits }: { limits: Limits }) {
  const seconds = (milliseconds: number) => duration(milliseconds / 1000);
  const list = (networks: string[]) => (networks.length === 0 ? "none" : networks.join(", "));
  return (
    <Panel title="Limits in force" note="Set in the configuration file" className="lg:col-span-4">
      <dl className="text-sm">
        <Row name="Rate per client">
          {limits.requests_per_second}/s, burst {count(limits.burst)}
        </Row>
        <Row name="At once per client">{count(limits.concurrent_requests)}</Row>
        <Row name="Connections per address">{count(limits.max_connections_per_peer)}</Row>
        <Row name="Largest body">{bytes(limits.max_body_bytes)}</Row>
        <Row name="Header time">{seconds(limits.header_timeout_ms)}</Row>
        <Row name="Body pause">{seconds(limits.body_idle_ms)}</Row>
        <Row name="Slowest upload">{bytes(limits.min_body_rate)}/s</Row>
        <Row name="Ban after">
          {limits.bans_enabled
            ? `${count(limits.ban_strikes)} strikes in ${seconds(limits.ban_window_ms)}`
            : "bans are off"}
        </Row>
        <Row name="Ban length">
          {duration(limits.first_ban_seconds)}, ×{limits.ban_factor} up to{" "}
          {duration(limits.longest_ban_seconds)}
        </Row>
        <Row name="Allow list">{list(limits.allow)}</Row>
        <Row name="Deny list">{list(limits.deny)}</Row>
        <Row name="Trusted proxies">{list(limits.trusted_proxies)}</Row>
      </dl>
    </Panel>
  );
}
