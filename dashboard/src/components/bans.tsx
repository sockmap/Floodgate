import { LockSimpleOpenIcon, ProhibitInsetIcon, ShieldCheckIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { liftBan, type Snapshot } from "../lib/api";
import { duration } from "../lib/format";
import { Button } from "./ui/button";
import { Empty, Panel } from "./ui/panel";

type Props = {
  snapshot: Snapshot;
  onBan: () => void;
  onChanged: (message: string) => void;
};

export function Bans({ snapshot, onBan, onChanged }: Props) {
  const [lifting, setLifting] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const { bans, occupancy } = snapshot;

  const lift = async (client: string) => {
    setLifting(client);
    setProblem(null);
    try {
      await liftBan(client);
      onChanged(`${client} may connect again`);
    } catch (error) {
      setProblem(error instanceof Error ? error.message : "The ban could not be lifted");
    } finally {
      setLifting(null);
    }
  };

  return (
    <Panel
      title="Banned now"
      note={bans.length < occupancy.active_bans ? `Showing ${bans.length} of ${occupancy.active_bans}` : undefined}
      className="lg:col-span-5"
      action={
        <Button onClick={onBan}>
          <ProhibitInsetIcon weight="duotone" size={18} aria-hidden />
          Ban an address
        </Button>
      }
    >
      {problem && (
        <p role="alert" className="mb-3 text-sm font-medium text-alarm">
          Ban not lifted: {problem}.
        </p>
      )}
      {bans.length === 0 ? (
        <Empty icon={<ShieldCheckIcon weight="duotone" size={32} aria-hidden />}>
          Nobody is banned. Clients that keep hitting a limit show up here.
        </Empty>
      ) : (
        <ul className="max-h-96 divide-y divide-line overflow-auto">
          {bans.map((ban) => (
            <li key={ban.client} className="flex items-center gap-3 py-2">
              <div className="min-w-0 flex-1">
                <p className="font-medium break-all">{ban.client}</p>
                <p className="text-sm text-soft">
                  {duration(ban.remaining_seconds)} left,{" "}
                  {ban.reason === "manual" ? "set by hand" : `offence ${ban.offences}`}
                </p>
              </div>
              <Button
                variant="bare"
                disabled={lifting === ban.client}
                aria-label={`Lift the ban on ${ban.client}`}
                onClick={() => void lift(ban.client)}
              >
                <LockSimpleOpenIcon weight="duotone" size={18} aria-hidden />
                Lift
              </Button>
            </li>
          ))}
        </ul>
      )}
    </Panel>
  );
}
