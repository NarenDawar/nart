import { useEffect, useState } from "react";
import { commands, type EngineStatus } from "../ipc/bindings";
import "../features/first-run/firstRun.css";

/** How often the note asks again while the model loads, and otherwise. */
const LOADING_POLL_MS = 1000;
const IDLE_POLL_MS = 3000;

/**
 * One short line in the top bar about the model engine: loading, running on
 * the processor, or could not start (with Try again). Nothing when it is
 * simply ready. The full reason also shows when a message is sent.
 *
 * It keeps asking the whole time: a ready engine can stop for good later
 * (it crashed and could not be restarted), and the note must then offer
 * Try again.
 */
export function EngineNote() {
  const [status, setStatus] = useState<EngineStatus | null>(null);

  useEffect(() => {
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      commands.engineStatus().then(
        (s) => {
          if (stop) return;
          setStatus(s);
          timer = setTimeout(tick, s.phase === "starting" ? LOADING_POLL_MS : IDLE_POLL_MS);
        },
        () => {
          if (!stop) timer = setTimeout(tick, IDLE_POLL_MS);
        },
      );
    };
    tick();
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, []);

  if (!status) return null;
  switch (status.phase) {
    case "starting":
      return (
        <p className="engine-note" role="status">
          Loading the model
        </p>
      );
    case "ready":
      return status.cpuOnly ? (
        <p className="engine-note" data-tone="warn" role="status" title={status.message ?? ""}>
          Running on the processor. Replies will be slower.
        </p>
      ) : null;
    case "failed":
      return (
        <p className="engine-note" data-tone="problem" role="status" title={status.message ?? ""}>
          <span>
            {status.blocked ? "Antivirus may have blocked the model" : "The model is not running"}
          </span>
          <button
            type="button"
            className="quiet-button"
            onClick={() => {
              void commands.retryEngine().then(() => {
                setStatus({ ...status, phase: "starting", message: null });
              });
            }}
          >
            Try again
          </button>
        </p>
      );
    case "none":
      return null;
  }
}
