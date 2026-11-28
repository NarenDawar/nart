import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type ModelCard, type SetupDownload } from "../../../ipc/bindings";
import { errorText } from "../../../ipc/errors";
import { formatBytes, formatSpeed, formatTimeLeft } from "../format";

type Phase = "starting" | "running" | "pausing" | "paused" | "error";

interface Progress {
  downloaded: number;
  total: number;
  bytesPerSec: number;
}

interface DownloadProps {
  model: ModelCard;
  onDone: () => void;
  /** True while bytes are coming in, for the status line. */
  onOnline: (online: boolean) => void;
  onBack: () => void;
}

export function Download({ model, onDone, onOnline, onBack }: DownloadProps) {
  const [phase, setPhase] = useState<Phase>("starting");
  const [progress, setProgress] = useState<Progress>({
    downloaded: 0,
    total: model.sizeBytes,
    bytesPerSec: 0,
  });
  const [message, setMessage] = useState<string | null>(null);
  const handlers = useRef({ onDone, onOnline });
  useEffect(() => {
    handlers.current = { onDone, onOnline };
  });

  const start = useCallback(() => {
    setMessage(null);
    setPhase("running");
    handlers.current.onOnline(true);
    commands.startModelDownload(model.id).catch((e: unknown) => {
      setMessage(errorText(e));
      setPhase("error");
      handlers.current.onOnline(false);
    });
  }, [model.id]);

  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | null = null;
    const onEvent = (p: SetupDownload) => {
      if (!live || p.modelId !== model.id) return;
      setProgress({
        downloaded: p.downloaded,
        total: p.total ?? model.sizeBytes,
        bytesPerSec: p.bytesPerSec ?? 0,
      });
      switch (p.state) {
        case "running":
          setPhase((ph) => (ph === "pausing" ? ph : "running"));
          break;
        case "paused":
          setPhase("paused");
          handlers.current.onOnline(false);
          break;
        case "error":
          setMessage(p.message ?? "The download stopped. Try again.");
          setPhase("error");
          handlers.current.onOnline(false);
          break;
        case "done":
          handlers.current.onOnline(false);
          handlers.current.onDone();
          break;
      }
    };
    // Listen first, so no event from the new download is missed.
    void events.setupDownload
      .listen((e) => {
        onEvent(e.payload);
      })
      .then((u) => {
        if (live) {
          unlisten = u;
          start();
        } else {
          u();
        }
      });
    return () => {
      live = false;
      unlisten?.();
    };
  }, [model.id, model.sizeBytes, start]);

  const { downloaded, total, bytesPerSec } = progress;
  const percent = total > 0 ? Math.min(100, Math.floor((downloaded / total) * 100)) : 0;
  const checking = phase === "running" && total > 0 && downloaded >= total;
  const timeLeft = formatTimeLeft(Math.max(0, total - downloaded), bytesPerSec);

  return (
    <section className="setup-step" aria-labelledby="dl-title">
      <h1 id="dl-title" className="setup-step__title">
        Downloading {model.name}
      </h1>
      <p className="setup-step__lead">
        This is the only part of setup that uses the internet. If the connection drops, the download
        picks up where it stopped, and the file is checked once it arrives.
      </p>

      <div className="download" data-phase={phase}>
        <div
          className="download__track"
          role="progressbar"
          aria-label={`Downloading ${model.name}`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent}
        >
          <div className="download__fill" style={{ width: `${String(percent)}%` }} />
        </div>
        <p className="download__figures" aria-live="off">
          <span className="download__amount">
            {`${formatBytes(downloaded)} of ${formatBytes(total)}`}
          </span>
          {phase === "running" && !checking && bytesPerSec > 0 && (
            <>
              <span>{formatSpeed(bytesPerSec)}</span>
              {timeLeft !== null && <span>{timeLeft}</span>}
            </>
          )}
          {phase === "running" && !checking && bytesPerSec <= 0 && <span>Connecting</span>}
          {checking && <span>Checking the file</span>}
          {phase === "pausing" && <span>Pausing</span>}
          {phase === "paused" && <span>Paused. Resume to pick up where it stopped.</span>}
        </p>
      </div>

      {phase === "error" && message !== null && (
        <div className="setup-problem" role="alert">
          <p>{message}</p>
        </div>
      )}

      <div className="setup-step__actions">
        {(phase === "running" || phase === "pausing" || phase === "starting") && (
          <button
            type="button"
            className="secondary-button"
            disabled={phase !== "running" || checking}
            onClick={() => {
              setPhase("pausing");
              void commands.cancelModelDownload();
            }}
          >
            Pause
          </button>
        )}
        {phase === "paused" && (
          <button type="button" className="primary-button" onClick={start}>
            Resume
          </button>
        )}
        {phase === "error" && (
          <button type="button" className="primary-button" onClick={start}>
            Try again
          </button>
        )}
        {(phase === "paused" || phase === "error") && (
          <button type="button" className="quiet-button" onClick={onBack}>
            Choose another model
          </button>
        )}
      </div>
    </section>
  );
}
