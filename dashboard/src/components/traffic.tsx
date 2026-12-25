import { ChartLineIcon, TableIcon } from "@phosphor-icons/react";
import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { Sample } from "../lib/api";
import { count } from "../lib/format";
import { linePath, niceCeiling, ticks } from "../lib/scale";
import { Button } from "./ui/button";
import { Panel } from "./ui/panel";

const WINDOW = 180;
const HEIGHT = 230;
const MARGIN = { top: 10, right: 12, bottom: 24, left: 46 };

const SERIES = [
  { key: "passed", label: "Passed", color: "var(--passed)" },
  { key: "limited", label: "Limited", color: "var(--limited)" },
  { key: "blocked", label: "Blocked", color: "var(--blocked)" },
] as const;

export function Traffic({ history }: { history: Sample[] }) {
  const [asTable, setAsTable] = useState(false);
  const latest = history.at(-1);

  return (
    <Panel
      title="Requests per second"
      note="The last three minutes"
      className="lg:col-span-8"
      action={
        <Button variant="bare" onClick={() => setAsTable(!asTable)}>
          {asTable ? (
            <ChartLineIcon weight="duotone" size={18} aria-hidden />
          ) : (
            <TableIcon weight="duotone" size={18} aria-hidden />
          )}
          {asTable ? "Show chart" : "Show table"}
        </Button>
      }
    >
      <dl className="mb-4 flex flex-wrap gap-x-10 gap-y-3">
        {SERIES.map((series) => (
          <div key={series.key}>
            <dt className="flex items-center gap-2 text-sm text-soft">
              <span aria-hidden className="h-0.5 w-4 rounded" style={{ background: series.color }} />
              {series.label}
            </dt>
            <dd className="font-sign text-4xl leading-none font-semibold">
              {count(latest?.[series.key] ?? 0)}
            </dd>
          </div>
        ))}
      </dl>
      {asTable ? <TrafficTable history={history} /> : <TrafficChart history={history} />}
    </Panel>
  );
}

function TrafficChart({ history }: { history: Sample[] }) {
  const frame = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(640);
  const [age, setAge] = useState<number | null>(null);

  useEffect(() => {
    if (!frame.current) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
    observer.observe(frame.current);
    return () => observer.disconnect();
  }, []);

  const right = width - MARGIN.right;
  const bottom = HEIGHT - MARGIN.bottom;
  const step = (right - MARGIN.left) / (WINDOW - 1);
  const samples = history.slice(-WINDOW);
  const highest = Math.max(0, ...samples.flatMap((s) => [s.passed, s.limited, s.blocked]));
  const ceiling = niceCeiling(highest);
  const x = (index: number) => right - (samples.length - 1 - index) * step;
  const y = (value: number) => bottom - (value / ceiling) * (bottom - MARGIN.top);

  const oldest = samples.length - 1;
  const shown = age === null || oldest < 0 ? null : Math.min(age, oldest);
  const pointed = shown === null ? undefined : samples[oldest - shown];

  const follow = (event: PointerEvent<SVGSVGElement>) => {
    const left = event.currentTarget.getBoundingClientRect().left;
    setAge(Math.max(0, Math.round((right - (event.clientX - left)) / step)));
  };
  const walk = (event: KeyboardEvent) => {
    const moves: Record<string, number> = { ArrowLeft: 1, ArrowRight: -1, PageUp: 10, PageDown: -10 };
    const move = moves[event.key];
    if (move === undefined) return;
    event.preventDefault();
    setAge(Math.max(0, Math.min(oldest, (shown ?? 0) + move)));
  };

  const pointedX = shown === null ? 0 : right - shown * step;

  return (
    <div ref={frame} className="relative">
      <svg
        role="img"
        tabIndex={0}
        aria-label="Line chart of passed, limited and blocked requests per second. Use the arrow keys to read single seconds, or show the table."
        width={width}
        height={HEIGHT}
        className="block touch-pan-y rounded"
        onPointerMove={follow}
        onPointerLeave={() => setAge(null)}
        onKeyDown={walk}
        onBlur={() => setAge(null)}
      >
        {ticks(ceiling).map((tick) => (
          <g key={tick}>
            <line x1={MARGIN.left} x2={right} y1={y(tick)} y2={y(tick)} stroke="var(--line)" />
            <text
              x={MARGIN.left - 8}
              y={y(tick) + 4}
              textAnchor="end"
              className="fill-soft text-xs tabular-nums"
            >
              {count(tick)}
            </text>
          </g>
        ))}
        {[180, 120, 60, 0].map((seconds) => (
          <text
            key={seconds}
            x={seconds === 180 ? MARGIN.left : right - seconds * step}
            y={HEIGHT - 5}
            textAnchor={seconds === 180 ? "start" : seconds === 0 ? "end" : "middle"}
            className="fill-soft text-xs"
          >
            {seconds === 0 ? "now" : `${seconds / 60} min ago`}
          </text>
        ))}
        {SERIES.map((series) => (
          <path
            key={series.key}
            d={linePath(samples.map((sample) => sample[series.key]), x, y)}
            fill="none"
            stroke={series.color}
            strokeWidth={2}
            strokeLinejoin="round"
            strokeLinecap="round"
          />
        ))}
        {pointed && (
          <g>
            <line x1={pointedX} x2={pointedX} y1={MARGIN.top} y2={bottom} stroke="var(--soft)" />
            {SERIES.map((series) => (
              <circle
                key={series.key}
                cx={pointedX}
                cy={y(pointed[series.key])}
                r={4.5}
                fill={series.color}
                stroke="var(--surface)"
                strokeWidth={2}
              />
            ))}
          </g>
        )}
      </svg>
      {pointed && shown !== null && (
        <div
          role="status"
          className="pointer-events-none absolute top-2 w-36 rounded-md border border-line bg-surface p-2 text-sm shadow-md"
          style={pointedX > width / 2 ? { right: width - pointedX + 10 } : { left: pointedX + 10 }}
        >
          <p className="mb-1 text-soft">{shown === 0 ? "Now" : `${shown} s ago`}</p>
          {SERIES.map((series) => (
            <p key={series.key} className="flex items-center gap-2">
              <span aria-hidden className="h-0.5 w-3" style={{ background: series.color }} />
              <span className="flex-1">{series.label}</span>
              <span className="font-medium tabular-nums">{count(pointed[series.key])}</span>
            </p>
          ))}
        </div>
      )}
    </div>
  );
}

function TrafficTable({ history }: { history: Sample[] }) {
  const newestFirst = history.slice(-WINDOW).reverse();
  return (
    <div tabIndex={0} role="group" aria-label="Requests per second as a table" className="h-[230px] overflow-auto rounded">
      <table className="w-full text-right text-sm tabular-nums">
        <thead className="sticky top-0 bg-surface text-soft">
          <tr>
            <th className="py-1.5 text-left font-medium">Seconds ago</th>
            {SERIES.map((series) => (
              <th key={series.key} className="font-medium">
                {series.label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {newestFirst.map((sample, age) => (
            <tr key={age} className="border-t border-line">
              <td className="py-1.5 text-left">{age}</td>
              {SERIES.map((series) => (
                <td key={series.key}>{count(sample[series.key])}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
