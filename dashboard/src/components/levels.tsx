import type { Snapshot } from "../lib/api";
import { count } from "../lib/format";
import { Panel } from "./ui/panel";

export function Levels({ snapshot }: { snapshot: Snapshot }) {
  const { occupancy, totals, limits } = snapshot;
  return (
    <Panel title="Water levels" note="How full each fixed limit is" className="lg:col-span-4">
      <div className="grid grid-cols-4 gap-3">
        <StaffGauge label="Requests in flight" value={occupancy.in_flight} limit={limits.max_in_flight} />
        <StaffGauge label="Open connections" value={totals.connections_open} limit={limits.max_connections} />
        <StaffGauge label="Clients tracked" value={occupancy.tracked_clients} limit={limits.max_tracked_clients} />
        <StaffGauge label="Ban records" value={occupancy.ban_records} limit={limits.max_ban_records} />
      </div>
    </Panel>
  );
}

function levelColor(share: number): string {
  if (share >= 0.9) return "var(--blocked)";
  if (share >= 0.75) return "var(--limited)";
  return "var(--water)";
}

export function StaffGauge({ label, value, limit }: { label: string; value: number; limit: number }) {
  const share = Math.min(1, value / limit);
  const marks = Array.from({ length: 21 }, (_, index) => index);
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={limit}
      aria-valuenow={Math.min(value, limit)}
      aria-valuetext={`${count(value)} of ${count(limit)}`}
      className="flex min-w-0 flex-col items-center text-center"
    >
      <div className="relative h-44 w-full max-w-16 overflow-hidden rounded-md border border-line bg-basin">
        <div
          className="absolute inset-x-0 bottom-0 transition-[height] duration-500 ease-out"
          style={{ height: `${share * 100}%`, minHeight: value > 0 ? 3 : 0, background: levelColor(share) }}
        />
        <svg aria-hidden viewBox="0 0 40 200" preserveAspectRatio="none" className="absolute inset-y-0 left-0 h-full w-1/2">
          {marks.map((mark) => (
            <line
              key={mark}
              x1={0}
              x2={mark % 5 === 0 ? 34 : 17}
              y1={200 - mark * 10}
              y2={200 - mark * 10}
              stroke="var(--ink)"
              strokeWidth={mark % 5 === 0 ? 2 : 1.2}
              opacity={0.55}
            />
          ))}
        </svg>
      </div>
      <p className="mt-2 font-sign text-2xl leading-none font-semibold">{count(value)}</p>
      <p className="text-xs text-soft">of {count(limit)}</p>
      <p className="mt-1 text-xs leading-tight font-medium">{label}</p>
    </div>
  );
}
