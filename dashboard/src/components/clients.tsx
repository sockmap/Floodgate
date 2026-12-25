import { ProhibitInsetIcon, UsersThreeIcon } from "@phosphor-icons/react";
import type { Snapshot } from "../lib/api";
import { count } from "../lib/format";
import { Button } from "./ui/button";
import { Empty, Panel } from "./ui/panel";

type Props = { snapshot: Snapshot; onBan: (client: string) => void };

export function Clients({ snapshot, onBan }: Props) {
  const { clients, limits } = snapshot;
  return (
    <Panel
      title="Busiest clients"
      note="Counted since each client was first seen"
      className="lg:col-span-7"
    >
      {clients.length === 0 ? (
        <Empty icon={<UsersThreeIcon weight="duotone" size={32} aria-hidden />}>
          No clients yet. Send a request to {snapshot.listen} and it appears here.
        </Empty>
      ) : (
        <div tabIndex={0} role="group" aria-label="Busiest clients" className="max-h-96 overflow-auto">
          <table className="w-full text-sm">
            <thead className="sticky top-0 z-10 bg-surface text-right text-soft">
              <tr>
                <th className="py-1.5 pr-3 text-left font-medium">Client</th>
                <th className="px-2 font-medium">Requests</th>
                <th className="px-2 font-medium">Refused</th>
                <th className="hidden px-2 font-medium sm:table-cell">Tokens left</th>
                <th className="hidden px-2 font-medium sm:table-cell">Strikes</th>
                <th>
                  <span className="sr-only">Action</span>
                </th>
              </tr>
            </thead>
            <tbody className="text-right tabular-nums">
              {clients.map((client) => (
                <tr key={client.client} className="border-t border-line">
                  <td className="py-1.5 pr-3 text-left font-medium break-all">{client.client}</td>
                  <td className="px-2">{count(client.requests)}</td>
                  <td className="px-2">{count(client.refused)}</td>
                  <td className="hidden px-2 sm:table-cell">
                    {Math.floor(client.tokens)} of {limits.burst}
                  </td>
                  <td className="hidden px-2 sm:table-cell">
                    {client.strikes} of {limits.ban_strikes}
                  </td>
                  <td className="w-20">
                    {client.banned ? (
                      <span className="pr-3 text-soft">Banned</span>
                    ) : (
                      <Button
                        variant="bare"
                        aria-label={`Ban ${client.client}`}
                        onClick={() => onBan(client.client)}
                      >
                        <ProhibitInsetIcon weight="duotone" size={18} aria-hidden />
                        Ban
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
