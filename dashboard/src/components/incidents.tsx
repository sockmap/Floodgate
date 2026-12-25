import {
  BookOpenIcon,
  HandPalmIcon,
  HourglassLowIcon,
  LockSimpleOpenIcon,
  PlugsIcon,
  ProhibitInsetIcon,
  WavesIcon,
  type Icon,
} from "@phosphor-icons/react";
import type { Incident, IncidentKind } from "../lib/api";
import { time } from "../lib/format";
import { Empty, Panel } from "./ui/panel";

const KINDS: Record<IncidentKind, { label: string; icon: Icon }> = {
  banned: { label: "Banned", icon: ProhibitInsetIcon },
  banned_by_hand: { label: "Banned by hand", icon: HandPalmIcon },
  ban_lifted: { label: "Ban lifted", icon: LockSimpleOpenIcon },
  slow_headers: { label: "Slow headers", icon: HourglassLowIcon },
  slow_body: { label: "Slow body", icon: HourglassLowIcon },
  slow_reader: { label: "Slow reader", icon: BookOpenIcon },
  upstream_failed: { label: "Upstream trouble", icon: PlugsIcon },
};

export function Incidents({ incidents }: { incidents: Incident[] }) {
  return (
    <Panel title="Incidents" note="Newest first" className="lg:col-span-5">
      {incidents.length === 0 ? (
        <Empty icon={<WavesIcon weight="duotone" size={32} aria-hidden />}>
          Calm water. Bans, slow clients and upstream trouble are listed here.
        </Empty>
      ) : (
        <ol tabIndex={0} aria-label="Incidents" className="max-h-[26rem] divide-y divide-line overflow-auto">
          {incidents.map((incident) => {
            const { label, icon: KindIcon } = KINDS[incident.kind];
            return (
              <li key={incident.id} className="flex gap-3 py-2.5">
                <KindIcon weight="duotone" size={22} aria-hidden className="mt-0.5 shrink-0" />
                <div className="min-w-0 flex-1">
                  <p className="font-medium break-words">
                    {label}
                    {incident.client && `: ${incident.client}`}
                  </p>
                  <p className="text-sm text-soft">
                    {incident.detail}
                    {incident.count > 1 && `, ${incident.count} times`}
                  </p>
                </div>
                <time className="text-sm text-soft tabular-nums">{time(incident.at_ms)}</time>
              </li>
            );
          })}
        </ol>
      )}
    </Panel>
  );
}
