import { useCallback, useEffect, useRef, useState } from "react";
import { loadSnapshot, type Snapshot } from "./api";

const REFRESH_MS = 1000;

export type Feed = {
  snapshot: Snapshot | null;
  problem: string | null;
  readAt: number | null;
  refresh: () => Promise<void>;
};

export function useSnapshot(): Feed {
  const [state, setState] = useState<Omit<Feed, "refresh">>({
    snapshot: null,
    problem: null,
    readAt: null,
  });
  const latest = useRef(0);

  const refresh = useCallback(async () => {
    const turn = ++latest.current;
    try {
      const snapshot = await loadSnapshot();
      if (turn === latest.current) setState({ snapshot, problem: null, readAt: Date.now() });
    } catch (error) {
      const problem = error instanceof Error ? error.message : "Unknown problem";
      if (turn === latest.current) setState((previous) => ({ ...previous, problem }));
    }
  }, []);

  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async () => {
      if (!document.hidden) await refresh();
      if (!stopped) timer = setTimeout(tick, REFRESH_MS);
    };
    void tick();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [refresh]);

  return { ...state, refresh };
}
