import { ArrowClockwiseIcon, ArrowRightIcon, PlugsIcon } from "@phosphor-icons/react";
import { useEffect, useState } from "react";
import { BanDialog } from "./components/ban-dialog";
import { Bans } from "./components/bans";
import { Clients } from "./components/clients";
import { Incidents } from "./components/incidents";
import { LimitsInForce, TurnedAway } from "./components/ledger";
import { Levels } from "./components/levels";
import { Traffic } from "./components/traffic";
import { Button } from "./components/ui/button";
import type { Snapshot } from "./lib/api";
import { cn } from "./lib/cn";
import { duration, time } from "./lib/format";
import { useSnapshot, type Feed } from "./lib/use-snapshot";

const NOTICE_MS = 4000;

export function App() {
  const feed = useSnapshot();
  const [banning, setBanning] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const { snapshot, problem } = feed;

  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(null), NOTICE_MS);
    return () => clearTimeout(timer);
  }, [notice]);

  const changed = (message: string) => {
    setNotice(message);
    void feed.refresh();
  };

  return (
    <div className="mx-auto max-w-7xl px-4 pb-16 sm:px-6">
      <Masthead feed={feed} />
      <main>
        {snapshot ? (
          <>
            {problem && <LostConnection feed={feed} />}
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
              <Traffic history={snapshot.history} />
              <Levels snapshot={snapshot} />
              <Bans snapshot={snapshot} onBan={() => setBanning("")} onChanged={changed} />
              <Clients snapshot={snapshot} onBan={setBanning} />
              <Incidents incidents={snapshot.incidents} />
              <TurnedAway totals={snapshot.totals} />
              <LimitsInForce limits={snapshot.limits} />
            </div>
          </>
        ) : problem ? (
          <Unreachable problem={problem} retry={feed.refresh} />
        ) : (
          <Loading />
        )}
      </main>
      {banning !== null && (
        <BanDialog
          address={banning}
          onClose={() => setBanning(null)}
          onDone={(client) => {
            setBanning(null);
            changed(`${client} is banned`);
          }}
        />
      )}
      <div role="status" className="fixed inset-x-0 bottom-5 flex justify-center px-4">
        {notice && (
          <p className="animate-rise rounded-md bg-strong px-4 py-2 text-sm font-medium text-on-strong shadow-lg">
            {notice}
          </p>
        )}
      </div>
    </div>
  );
}

function Masthead({ feed }: { feed: Feed }) {
  const { snapshot, problem } = feed;
  return (
    <header className="flex flex-wrap items-center justify-between gap-x-8 gap-y-3 py-5">
      <div className="flex items-center gap-3">
        <img src="/logo.svg" alt="" width={44} height={44} />
        <div>
          <h1 className="font-sign text-3xl leading-none font-semibold">Floodgate</h1>
          <p className="text-sm text-soft">Hold the surge, pass the stream.</p>
        </div>
      </div>
      {snapshot && <Route snapshot={snapshot} live={!problem} />}
    </header>
  );
}

function Route({ snapshot, live }: { snapshot: Snapshot; live: boolean }) {
  return (
    <div className="text-sm sm:text-right">
      <p className="flex flex-wrap items-center gap-x-2 font-medium sm:justify-end">
        {snapshot.listen}
        <ArrowRightIcon weight="duotone" aria-label="forwards to" />
        {snapshot.upstream}
      </p>
      <p className="flex items-center gap-2 text-soft sm:justify-end">
        <span
          aria-hidden
          className={cn("size-2 rounded-full", live ? "bg-passed" : "bg-blocked")}
        />
        {live ? `Live, up ${duration(snapshot.uptime_seconds)}` : "Not live"}
      </p>
    </div>
  );
}

function LostConnection({ feed }: { feed: Feed }) {
  return (
    <div
      role="alert"
      className="mb-4 flex flex-wrap items-center gap-3 rounded-xl border border-blocked bg-surface px-4 py-3"
    >
      <PlugsIcon weight="duotone" size={24} aria-hidden className="text-alarm" />
      <p className="flex-1 text-sm">
        <strong className="font-semibold">{feed.problem}.</strong> These numbers are from{" "}
        {feed.readAt ? time(feed.readAt) : "earlier"}. Trying again every second.
      </p>
    </div>
  );
}

function Unreachable({ problem, retry }: { problem: string; retry: () => Promise<void> }) {
  return (
    <div role="alert" className="mx-auto mt-16 flex max-w-md flex-col items-center gap-3 text-center">
      <PlugsIcon weight="duotone" size={48} aria-hidden />
      <h2 className="font-sign text-2xl font-semibold">{problem}</h2>
      <p className="text-soft">
        Check that Floodgate is running and that admin.listen in its configuration matches this
        address.
      </p>
      <Button variant="strong" onClick={() => void retry()}>
        <ArrowClockwiseIcon weight="duotone" size={18} aria-hidden />
        Try again
      </Button>
    </div>
  );
}

function Loading() {
  return (
    <div role="status" className="grid grid-cols-1 gap-4 lg:grid-cols-12">
      <span className="sr-only">Reading the levels</span>
      {["lg:col-span-8 h-96", "lg:col-span-4 h-96", "lg:col-span-5 h-60", "lg:col-span-7 h-60"].map(
        (size) => (
          <div key={size} className={cn("animate-pulse rounded-xl border border-line bg-surface", size)} />
        ),
      )}
    </div>
  );
}
