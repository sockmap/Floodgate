import { ProhibitInsetIcon } from "@phosphor-icons/react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { setBan } from "../lib/api";
import { Button } from "./ui/button";

const LENGTHS = [
  { label: "10 minutes", seconds: 600 },
  { label: "1 hour", seconds: 3600 },
  { label: "1 day", seconds: 86400 },
  { label: "30 days", seconds: 30 * 86400 },
];

type Props = { address: string; onClose: () => void; onDone: (client: string) => void };

export function BanDialog({ address: initial, onClose, onDone }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [address, setAddress] = useState(initial);
  const [seconds, setSeconds] = useState(3600);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const id = useId();

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true);
    setProblem(null);
    try {
      const { client } = await setBan(address, seconds);
      onDone(client);
    } catch (error) {
      setProblem(error instanceof Error ? error.message : "The ban could not be set");
      setBusy(false);
    }
  };

  const field = "mt-1 h-10 w-full rounded-md border border-line bg-raised px-3 text-base text-ink";

  return (
    <dialog
      ref={dialog}
      onClose={onClose}
      aria-labelledby={`${id}-title`}
      className="m-auto w-[min(26rem,calc(100vw-2rem))] animate-rise rounded-xl border border-line bg-surface p-5 text-ink"
    >
      <form onSubmit={submit}>
        <h2 id={`${id}-title`} className="flex items-center gap-2 font-sign text-2xl font-semibold">
          <ProhibitInsetIcon weight="duotone" aria-hidden />
          Ban an address
        </h2>
        <p className="mt-1 text-sm text-soft">
          Requests get a 403 until the ban ends. Bans are kept in memory and end when Floodgate
          restarts.
        </p>
        <label className="mt-4 block text-sm font-medium">
          IP address
          <input
            required
            autoFocus={!initial}
            autoComplete="off"
            spellCheck={false}
            value={address}
            onChange={(event) => setAddress(event.target.value)}
            aria-invalid={problem !== null}
            aria-describedby={problem ? `${id}-problem` : undefined}
            className={field}
          />
        </label>
        <label className="mt-3 block text-sm font-medium">
          Length
          <select
            value={seconds}
            onChange={(event) => setSeconds(Number(event.target.value))}
            className={field}
          >
            {LENGTHS.map((length) => (
              <option key={length.seconds} value={length.seconds}>
                {length.label}
              </option>
            ))}
          </select>
        </label>
        {problem && (
          <p id={`${id}-problem`} role="alert" className="mt-3 text-sm font-medium text-alarm">
            Not banned: {problem}.
          </p>
        )}
        <div className="mt-5 flex justify-end gap-2">
          <Button variant="bare" onClick={() => dialog.current?.close()}>
            Cancel
          </Button>
          <Button type="submit" variant="strong" disabled={busy}>
            {busy ? "Banning…" : "Ban address"}
          </Button>
        </div>
      </form>
    </dialog>
  );
}
