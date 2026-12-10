import { useEffect, useRef, useState } from "react";
import { APP_NAME } from "../../brand";
import { commands, events, type FasterEngineView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { formatBytes } from "../first-run/format";

function isCancelled(e: unknown): boolean {
  return typeof e === "object" && e !== null && "kind" in e && e.kind === "cancelled";
}

/**
 * Settings, Advanced: the optional CUDA engine. Shown only on a PC with an
 * NVIDIA card.
 */
export function FasterEngine() {
  const [view, setView] = useState<FasterEngineView | null>(null);
  const [progress, setProgress] = useState<{ downloaded: number; total: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [paused, setPaused] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    commands.fasterEngineStatus().then(
      (v) => {
        if (mounted.current) setView(v);
      },
      () => undefined,
    );
    const unlisten = events.engineDownload.listen((e) => {
      if (mounted.current) setProgress(e.payload);
    });
    return () => {
      mounted.current = false;
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, []);

  if (view === null || !view.available) return null;

  const run = (action: () => Promise<FasterEngineView>) => {
    setBusy(true);
    setProblem(null);
    action().then(
      (v) => {
        if (!mounted.current) return;
        setView(v);
        setBusy(false);
      },
      (e: unknown) => {
        if (!mounted.current) return;
        setBusy(false);
        if (isCancelled(e)) {
          setPaused(true);
          setView((v) => (v === null ? v : { ...v, downloading: false }));
        } else {
          setView((v) => (v === null ? v : { ...v, downloading: false }));
          setProblem(errorText(e));
        }
      },
    );
  };

  const download = () => {
    setPaused(false);
    setView({ ...view, downloading: true });
    run(() => commands.downloadFasterEngine());
  };

  const downloading = view.downloading;
  const percent =
    progress !== null && progress.total > 0
      ? Math.min(100, Math.floor((progress.downloaded / progress.total) * 100))
      : 0;

  return (
    <div className="settings-sub" aria-labelledby="faster-engine-title" role="group">
      <h3 className="settings-sub__title" id="faster-engine-title">
        Faster engine for NVIDIA cards
      </h3>
      <p className="settings-sub__lead">
        About {formatBytes(view.sizeBytes)}. Only helps NVIDIA graphics cards.
      </p>
      {view.failed && (
        <p className="settings-note" role="status">
          The faster engine did not start on this PC, so {APP_NAME} is using the standard one.
        </p>
      )}
      {downloading && (
        <>
          <div
            className="download__track faster-engine__track"
            role="progressbar"
            aria-label="Downloading the faster engine"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
          >
            <div className="download__fill" style={{ width: `${String(percent)}%` }} />
          </div>
          <p className="settings-note" role="status">
            {progress === null
              ? "Starting the download..."
              : `${formatBytes(progress.downloaded)} of ${formatBytes(progress.total)}`}
          </p>
        </>
      )}
      {paused && !downloading && (
        <p className="settings-note" role="status">
          Paused. Resume to pick up where it stopped.
        </p>
      )}
      <div className="settings-actions">
        {downloading ? (
          <button
            type="button"
            className="secondary-button"
            onClick={() => {
              void commands.cancelFasterEngineDownload();
            }}
          >
            Pause
          </button>
        ) : view.installed ? (
          <>
            {view.failed && (
              <button
                type="button"
                className="secondary-button"
                disabled={busy}
                onClick={() => {
                  run(() => commands.retryFasterEngine());
                }}
              >
                Try it again
              </button>
            )}
            <button
              type="button"
              className="secondary-button"
              disabled={busy}
              onClick={() => {
                run(() => commands.removeFasterEngine());
              }}
            >
              Remove
            </button>
          </>
        ) : (
          <button type="button" className="secondary-button" disabled={busy} onClick={download}>
            {paused ? "Resume" : "Download"}
          </button>
        )}
      </div>
      {view.installed && !view.failed && !downloading && (
        <p className="settings-note">
          {view.running
            ? "Installed and running."
            : "Installed. It is used from the next time the engine starts."}
        </p>
      )}
      {problem !== null && (
        <p className="settings-note" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}
