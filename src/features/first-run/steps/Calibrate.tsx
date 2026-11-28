import { useCallback, useEffect, useRef, useState } from "react";
import { APP_NAME } from "../../../brand";
import { commands, type Calibration } from "../../../ipc/bindings";
import { errorText } from "../../../ipc/errors";
import { wordsPerSecond } from "../format";

type Phase = "loading" | "timing" | "done" | "error";

export function Calibrate({ onDone }: { onDone: () => void }) {
  const [phase, setPhase] = useState<Phase>("loading");
  const [result, setResult] = useState<Calibration | null>(null);
  const [error, setError] = useState<string | null>(null);
  const live = useRef(true);
  const skipped = useRef(false);

  // Asks for the check; state updates happen only when it answers.
  const request = useCallback(() => {
    commands.runCalibration().then(
      (c) => {
        if (!live.current || skipped.current) return;
        setResult(c);
        setPhase("done");
      },
      (e: unknown) => {
        if (!live.current || skipped.current) return;
        if (typeof e === "object" && e !== null && (e as { kind?: unknown }).kind === "cancelled")
          return;
        setError(errorText(e));
        setPhase("error");
      },
    );
  }, []);

  const run = useCallback(() => {
    setError(null);
    setPhase("loading");
    request();
  }, [request]);

  useEffect(() => {
    live.current = true;
    request();
    return () => {
      live.current = false;
    };
  }, [request]);

  // While it runs, say whether the model is still loading or already writing.
  useEffect(() => {
    if (phase !== "loading" && phase !== "timing") return;
    let stop = false;
    const tick = () => {
      commands.engineStatus().then(
        (s) => {
          if (stop) return;
          if (s.phase === "ready") setPhase((p) => (p === "loading" ? "timing" : p));
        },
        () => undefined,
      );
    };
    tick();
    const id = setInterval(tick, 700);
    return () => {
      stop = true;
      clearInterval(id);
    };
  }, [phase]);

  const skip = () => {
    skipped.current = true;
    void commands.cancelCalibration();
    onDone();
  };

  return (
    <section className="setup-step" aria-labelledby="cal-title">
      <h1 id="cal-title" className="setup-step__title" tabIndex={-1}>
        A quick speed check
      </h1>
      <p className="setup-step__lead">
        {APP_NAME} loads the model and has it write a few lines, to see how fast it runs on this PC.
        The writing takes about 10 seconds.
      </p>

      {(phase === "loading" || phase === "timing") && (
        <p className="calibrate__state" role="status">
          <span className="calibrate__pulse" aria-hidden="true" />
          {phase === "loading"
            ? "Loading the model. This usually takes under a minute, but on some PCs it takes a few minutes. You can skip this check."
            : "Writing a few lines to time them."}
        </p>
      )}

      {phase === "done" && result && (
        <div className="calibrate__result" role="status">
          <p>This PC writes about {wordsPerSecond(result.tokensPerSec ?? 0)} words a second.</p>
          {result.cpuOnly && (
            <p className="calibrate__note">Running on the processor. Replies will be slower.</p>
          )}
        </div>
      )}

      {phase === "error" && error !== null && (
        <div className="setup-problem" role="alert">
          <p>{error}</p>
        </div>
      )}

      <div className="setup-step__actions">
        {phase === "done" && (
          <button type="button" className="primary-button" onClick={onDone}>
            Start writing
          </button>
        )}
        {phase === "error" && (
          <>
            <button
              type="button"
              className="primary-button"
              onClick={() => {
                void commands.retryEngine().then(run, run);
              }}
            >
              Try again
            </button>
            <button type="button" className="quiet-button" onClick={skip}>
              Skip for now
            </button>
          </>
        )}
        {(phase === "loading" || phase === "timing") && (
          <button type="button" className="secondary-button" onClick={skip}>
            Skip
          </button>
        )}
      </div>
    </section>
  );
}
