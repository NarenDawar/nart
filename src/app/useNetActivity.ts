import { useEffect, useState } from "react";
import { commands, events } from "../ipc/bindings";

export interface NetNow {
  /** Requests in flight right now. Zero means nothing is leaving this computer. */
  active: number;
  /** What the latest request is for and where it goes, in plain words. */
  detail: string | null;
}

/**
 * The one source of truth for "is anything using the internet": the
 * `net://activity` events from the network door. The count comes from the
 * door itself, so this never has to add and subtract. It also asks for the
 * current count once, so a request already running when the window opens is
 * not missed.
 */
export function useNetActivity(): NetNow {
  const [now, setNow] = useState<NetNow>({ active: 0, detail: null });

  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | null = null;
    let heard = false;
    void events.netActivity
      .listen((e) => {
        if (!live) return;
        heard = true;
        const { active, host, purpose } = e.payload;
        setNow((prev) => ({
          active,
          detail:
            active === 0
              ? null
              : purpose !== null && host !== null
                ? `${purpose} from ${host}`
                : prev.detail,
        }));
      })
      .then((stop) => {
        if (live) unlisten = stop;
        else stop();
      });
    // A newer event wins over the snapshot.
    void Promise.resolve()
      .then(() => commands.netActivityNow())
      .then((active) => {
        if (live && !heard) setNow((prev) => ({ ...prev, active }));
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unlisten?.();
    };
  }, []);

  return now;
}
