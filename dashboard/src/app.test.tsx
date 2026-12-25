import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "./app";
import type { Snapshot } from "./lib/api";

const calm: Snapshot = {
  version: "0.1.0",
  uptime_seconds: 65,
  listen: "127.0.0.1:41000",
  upstream: "http://127.0.0.1:41002",
  occupancy: { in_flight: 0, tracked_clients: 0, active_bans: 0, ban_records: 0 },
  totals: {
    forwarded: 0,
    rate_limited: 0,
    concurrency_limited: 0,
    overloaded: 0,
    banned: 0,
    denied: 0,
    bad_request: 0,
    slow_body: 0,
    body_too_large: 0,
    upstream_failed: 0,
    abandoned: 0,
    connections_accepted: 0,
    connections_refused: 0,
    connections_open: 0,
    slow_headers: 0,
    slow_readers: 0,
    bans_issued: 0,
    bytes_received: 0,
    bytes_sent: 0,
  },
  history: [],
  clients: [],
  bans: [],
  incidents: [],
  limits: {
    requests_per_second: 20,
    burst: 60,
    concurrent_requests: 32,
    max_in_flight: 1024,
    max_connections: 4096,
    max_connections_per_peer: 128,
    max_tracked_clients: 50000,
    max_ban_records: 10000,
    max_body_bytes: 10485760,
    max_header_bytes: 16384,
    header_timeout_ms: 10000,
    body_idle_ms: 15000,
    min_body_rate: 512,
    write_stall_ms: 30000,
    bans_enabled: true,
    ban_strikes: 50,
    ban_window_ms: 10000,
    first_ban_seconds: 60,
    ban_factor: 4,
    longest_ban_seconds: 86400,
    allow: [],
    deny: [],
    trusted_proxies: [],
  },
};

const busy: Snapshot = {
  ...calm,
  occupancy: { in_flight: 1, tracked_clients: 1, active_bans: 1, ban_records: 1 },
  history: [{ passed: 7, limited: 3, blocked: 2, failed: 0 }],
  bans: [{ client: "203.0.113.9", remaining_seconds: 90, offences: 2, reason: "too_many_strikes" }],
  clients: [
    {
      client: "203.0.113.5",
      requests: 1200,
      refused: 4,
      active: 1,
      tokens: 12.7,
      strikes: 3,
      idle_seconds: 0,
      banned: false,
    },
  ],
};

const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const server = vi.fn<typeof fetch>();

beforeEach(() => {
  vi.stubGlobal("fetch", server);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
    this.dispatchEvent(new Event("close"));
  };
});

afterEach(() => {
  cleanup();
  server.mockReset();
  vi.unstubAllGlobals();
});

it("explains each empty panel", async () => {
  server.mockImplementation(async () => reply(calm));
  render(<App />);
  expect(await screen.findByText(/Nobody is banned/)).toBeTruthy();
  expect(screen.getByText(/No clients yet/)).toBeTruthy();
  expect(screen.getByText(/Calm water/)).toBeTruthy();
});

it("offers a retry when Floodgate cannot be reached", async () => {
  server.mockRejectedValueOnce(new TypeError("failed"));
  server.mockImplementation(async () => reply(calm));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
  expect(await screen.findByText(/Nobody is banned/)).toBeTruthy();
});

it("keeps the last numbers when the connection is lost", async () => {
  server.mockImplementationOnce(async () => reply(busy));
  server.mockRejectedValue(new TypeError("failed"));
  render(<App />);
  await screen.findByText("203.0.113.9");
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("not answering"), {
    timeout: 3000,
  });
  expect(screen.getByText("203.0.113.9")).toBeTruthy();
});

it("bans a client from the list and shows why a ban was refused", async () => {
  server.mockImplementation(async (path) =>
    path === "/api/bans" ? reply({ error: "this address is on the allow list" }, 422) : reply(busy),
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Ban 203.0.113.5" }));
  const dialog = screen.getByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "Ban address" }));
  expect((await within(dialog).findByRole("alert")).textContent).toContain("allow list");

  server.mockImplementation(async (path) =>
    path === "/api/bans" ? reply({ client: "203.0.113.5" }, 201) : reply(busy),
  );
  fireEvent.click(within(dialog).getByRole("button", { name: "Ban address" }));
  expect(await screen.findByText("203.0.113.5 is banned")).toBeTruthy();
  expect(screen.queryByRole("dialog")).toBeNull();
  const sent = server.mock.calls.find(([path]) => path === "/api/bans")?.[1]?.body;
  expect(JSON.parse(String(sent))).toEqual({ address: "203.0.113.5", seconds: 3600 });
});

it("lifts a ban", async () => {
  server.mockImplementation(async (path) =>
    path === "/api/bans/lift" ? reply({ client: "203.0.113.9" }) : reply(busy),
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Lift the ban on 203.0.113.9" }));
  expect(await screen.findByText("203.0.113.9 may connect again")).toBeTruthy();
});

it("shows the traffic as a table on request", async () => {
  server.mockImplementation(async () => reply(busy));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Show table" }));
  const table = screen.getByRole("group", { name: "Requests per second as a table" });
  expect(within(table).getAllByRole("row")[1]?.textContent).toBe("0732");
});
