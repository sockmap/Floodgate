export type Sample = { passed: number; limited: number; blocked: number; failed: number };

export type ClientEntry = {
  client: string;
  requests: number;
  refused: number;
  active: number;
  tokens: number;
  strikes: number;
  idle_seconds: number;
  banned: boolean;
};

export type BanEntry = {
  client: string;
  remaining_seconds: number;
  offences: number;
  reason: "too_many_strikes" | "manual";
};

export type IncidentKind =
  | "banned"
  | "banned_by_hand"
  | "ban_lifted"
  | "slow_headers"
  | "slow_body"
  | "slow_reader"
  | "upstream_failed";

export type Incident = {
  id: number;
  at_ms: number;
  kind: IncidentKind;
  client: string | null;
  detail: string;
  count: number;
};

export type Totals = {
  forwarded: number;
  rate_limited: number;
  concurrency_limited: number;
  overloaded: number;
  banned: number;
  denied: number;
  bad_request: number;
  slow_body: number;
  body_too_large: number;
  upstream_failed: number;
  abandoned: number;
  connections_accepted: number;
  connections_refused: number;
  connections_open: number;
  slow_headers: number;
  slow_readers: number;
  bans_issued: number;
  bytes_received: number;
  bytes_sent: number;
};

export type Limits = {
  requests_per_second: number;
  burst: number;
  concurrent_requests: number;
  max_in_flight: number;
  max_connections: number;
  max_connections_per_peer: number;
  max_tracked_clients: number;
  max_ban_records: number;
  max_body_bytes: number;
  max_header_bytes: number;
  header_timeout_ms: number;
  body_idle_ms: number;
  min_body_rate: number;
  write_stall_ms: number;
  bans_enabled: boolean;
  ban_strikes: number;
  ban_window_ms: number;
  first_ban_seconds: number;
  ban_factor: number;
  longest_ban_seconds: number;
  allow: string[];
  deny: string[];
  trusted_proxies: string[];
};

export type Snapshot = {
  version: string;
  uptime_seconds: number;
  listen: string;
  upstream: string;
  occupancy: {
    in_flight: number;
    tracked_clients: number;
    active_bans: number;
    ban_records: number;
  };
  totals: Totals;
  history: Sample[];
  clients: ClientEntry[];
  bans: BanEntry[];
  incidents: Incident[];
  limits: Limits;
};

const TIMEOUT_MS = 4000;

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, { ...options, signal: AbortSignal.timeout(TIMEOUT_MS) });
  } catch {
    throw new Error("Floodgate is not answering");
  }
  const answer: unknown = await response.json().catch(() => null);
  if (response.ok && answer !== null) {
    return answer as T;
  }
  throw new Error(problemIn(answer) ?? `Floodgate answered with status ${response.status}`);
}

function problemIn(answer: unknown): string | undefined {
  if (typeof answer === "object" && answer !== null && "error" in answer) {
    return String(answer.error);
  }
  return undefined;
}

function command(path: string, body: object): Promise<{ client: string }> {
  return request(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export const loadSnapshot = () => request<Snapshot>("/api/snapshot");
export const setBan = (address: string, seconds: number) =>
  command("/api/bans", { address, seconds });
export const liftBan = (address: string) => command("/api/bans/lift", { address });
