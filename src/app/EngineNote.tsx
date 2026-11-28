import { useEffect, useState } from "react";
import { commands, type EngineStatus } from "../ipc/bindings";
import "../features/first-run/firstRun.css";

/**
 * One short line in the top bar about the model engine: loading, running on
 * the processor, or could not start (with Try again). Nothing when it is
 * simply ready. The full reason also shows when a message is sent.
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
          // Keep watching while it loads; a failure or ready state is final
          // until the user acts.
          if (s.phase === "starting") timer = setTimeout(tick, 1000);
        },
        () => undefined,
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
            {status.blocked ? "Antivirus may have blocked the model" : "The model could not start"}
          </span>
          <button
            type="button"
            className="quiet-button"
            onClick={() => {
              void commands.retryEngine().then(() => {
                setStatus({ ...status, phase: "starting", message: null });
                const poll = () => {
                  void commands.engineStatus().then((s) => {
                    setStatus(s);
                    if (s.phase === "starting") setTimeout(poll, 1000);
                  });
                };
                setTimeout(poll, 500);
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
